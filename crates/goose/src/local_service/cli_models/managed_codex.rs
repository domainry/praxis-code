//! Native Codex stdio protocol. Listing models must not create a thread,
//! start a login flow, or inherit the runtime service's credentials.
use super::valid;
pub(crate) mod turn;
use anyhow::{ensure, Context, Result};
use futures::StreamExt;
use serde_json::{json, Value};
use std::{collections::HashSet, process::Stdio};
use tokio::{io::AsyncWriteExt, process::Command};
use tokio_util::codec::{FramedRead, LinesCodec};

use praxis_protocol::{
    CodingAgentAuthentication as Status, CodingAgentAuthenticationChallenge as Challenge,
    CodingAgentAuthenticationState as State,
};
use tokio::{
    process::{Child, ChildStdin, ChildStdout},
    sync::{mpsc, oneshot, watch, Mutex, MutexGuard},
    time::Duration,
};

struct Server {
    child: Child,
    input: ChildStdin,
    output: FramedRead<ChildStdout, LinesCodec>,
    id: u64,
    challenge: Option<Challenge>,
    failed: bool,
}

impl Server {
    async fn spawn(mut cmd: Command) -> Result<Self> {
        let mut child = cmd
            .arg("app-server")
            .current_dir("/")
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take().context("missing Codex stdin")?;
        let output = FramedRead::new(
            child.stdout.take().context("missing Codex stdout")?,
            LinesCodec::new_with_max_length(2 * 1024 * 1024),
        );
        let mut server = Self {
            child,
            input,
            output,
            id: 0,
            challenge: None,
            failed: false,
        };
        server
            .call(
                "initialize",
                json!({"clientInfo":{"name":"verdent","version":"1.0"}}),
            )
            .await?;
        server
            .input
            .write_all(b"{\"method\":\"initialized\"}\n")
            .await?;
        Ok(server)
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        let request = json!({"id":self.id,"method":method,"params":params});
        self.input
            .write_all(format!("{request}\n").as_bytes())
            .await?;
        loop {
            let line = self
                .output
                .next()
                .await
                .context("Codex closed before response")??;
            let mut msg: Value = serde_json::from_str(&line)?;
            if msg.get("id").is_none() {
                if msg["method"] == "account/login/completed"
                    && self
                        .challenge
                        .as_ref()
                        .is_some_and(|c| msg["params"]["loginId"] == c.challenge_id)
                {
                    self.failed = msg["params"]["success"] != true;
                }
                continue;
            }
            // A read sent just before turn completion can reply after the next RPC starts.
            if read_reply_id(&msg).is_some() {
                continue;
            }
            ensure!(
                msg["id"] == self.id && msg.get("method").is_none() && msg["result"].is_object(),
                "invalid Codex response"
            );
            return Ok(msg["result"].take());
        }
    }

    async fn models(&mut self) -> Result<Vec<Value>> {
        model_pages(CatalogSource::Idle(self)).await
    }
}

enum CatalogSource<'a> {
    Idle(&'a mut Server),
    Active(&'a mpsc::Sender<ReadRequest>),
}

async fn model_pages(mut source: CatalogSource<'_>) -> Result<Vec<Value>> {
    let mut cursor = Value::Null;
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let mut cursors = HashSet::new();
    loop {
        let params = json!({"includeHidden":false,"limit":100,"cursor":cursor});
        let result = match &mut source {
            CatalogSource::Idle(server) => server.call("model/list", params).await?,
            CatalogSource::Active(reads) => query(reads, "model/list", params).await?,
        };
        for model in result["data"].as_array().context("invalid model list")? {
            let Some(name) = model["model"].as_str() else {
                continue;
            };
            if model["hidden"] != false
                || !valid(name)
                || name == "default"
                || !seen.insert(name.to_owned())
            {
                continue;
            }
            let label = model["displayName"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(name);
            let mut row = json!({"id":name,"label":label});
            let efforts: Vec<_> = model["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["reasoningEffort"].as_str())
                .filter(|e| valid(e))
                .collect();
            if !efforts.is_empty() {
                if let Some(default) = model["defaultReasoningEffort"]
                    .as_str()
                    .filter(|e| efforts.contains(e))
                {
                    row["defaultEffort"] = json!(default);
                }
                row["efforts"] = json!(efforts);
            }
            rows.push(row);
        }
        if result["nextCursor"].is_null() {
            break;
        }
        let next = result["nextCursor"].as_str().context("invalid cursor")?;
        ensure!(
            !next.is_empty()
                && next.len() <= 4096
                && cursors.len() < 32
                && cursors.insert(next.to_owned()),
            "invalid Codex pagination"
        );
        cursor = json!(next);
    }
    Ok(rows)
}

pub(super) async fn catalog(cmd: Command) -> Result<Vec<Value>> {
    let mut server = Server::spawn(cmd).await?;
    let rows = server.models().await?;
    drop(server.input);
    ensure!(
        server.child.wait().await?.success(),
        "Codex exited unsuccessfully"
    );
    Ok(rows)
}

#[derive(serde::Deserialize)]
#[serde(tag = "native", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Start {},
    Cancel {
        #[serde(rename = "challengeId")]
        challenge_id: String,
    },
    Logout {},
    #[serde(skip)]
    Status,
}

fn status(state: State, challenge: Option<Challenge>) -> Status {
    Status {
        provider: "codex".into(),
        method: "chat-gpt-device-code".into(),
        state,
        challenge,
        error: None,
    }
}

fn device_challenge(result: &Value) -> Result<Challenge> {
    ensure!(
        result["type"] == "chatgptDeviceCode"
            && result["verificationUrl"] == "https://auth.openai.com/codex/device",
        "unexpected verification URL"
    );
    let code = result["userCode"].as_str().context("missing device code")?;
    let id = result["loginId"].as_str().context("missing login id")?;
    ensure!(
        (4..=32).contains(&code.len())
            && code.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'-')
            && valid(id),
        "invalid device challenge"
    );
    Ok(Challenge {
        challenge_id: id.to_owned(),
        url: "https://auth.openai.com/codex/device".into(),
        message: code.to_owned(),
    })
}

// Only an explicit device login keeps the process alive. The process is the
// credential store and is owned by one workspace, never a global CLI pool.
#[derive(Default)]
pub(crate) struct WorkspaceCodex {
    server: Mutex<Option<Server>>,
    reads: watch::Sender<Option<mpsc::Sender<ReadRequest>>>,
    active_turn: watch::Sender<Option<std::sync::Arc<turn::ActiveTurn>>>,
}

struct ReadRequest {
    method: &'static str,
    params: Value,
    reply: oneshot::Sender<Value>,
}

fn read_reply_id(msg: &Value) -> Option<&str> {
    if msg.get("method").is_some() {
        return None;
    }
    msg["id"].as_str().filter(|id| id.starts_with("read-"))
}

async fn query(
    reads: &mpsc::Sender<ReadRequest>,
    method: &'static str,
    params: Value,
) -> Result<Value> {
    let (reply, result) = oneshot::channel();
    reads
        .send(ReadRequest {
            method,
            params,
            reply,
        })
        .await
        .map_err(|_| anyhow::anyhow!("Codex turn ended"))?;
    let value = result.await.context("Codex read interrupted")?;
    ensure!(value.is_object(), "invalid Codex read response");
    Ok(value)
}

enum Reader<'a> {
    Idle(MutexGuard<'a, Option<Server>>),
    Active(mpsc::Sender<ReadRequest>),
}

impl WorkspaceCodex {
    // Subscribe before waiting for the slot so that a turn starting concurrently
    // can accept reads as soon as it owns the CLI's output stream.
    async fn reader(&self) -> Reader<'_> {
        let mut active = self.reads.subscribe();
        tokio::select! {
            slot = self.server.lock() => Reader::Idle(slot),
            Ok(sender) = active.wait_for(|v| v.as_ref().is_some_and(|s| !s.is_closed())) =>
                Reader::Active(sender.as_ref().unwrap().clone()),
        }
    }

    pub(crate) async fn close(&self) {
        self.server.lock().await.take();
    }

    pub(crate) async fn models(&self, cmd: Command) -> Result<Vec<Value>> {
        let mut slot = loop {
            match self.reader().await {
                Reader::Idle(slot) => break slot,
                Reader::Active(reads) => {
                    let result = model_pages(CatalogSource::Active(&reads)).await;
                    // Turn completion can close the receiver between catalog pages.
                    if result.is_err() && reads.is_closed() {
                        continue;
                    }
                    return result;
                }
            }
        };
        let Some(mut server) = slot.take() else {
            return catalog(cmd).await;
        };
        let rows = server.models().await?;
        *slot = Some(server);
        Ok(rows)
    }

    pub(crate) async fn auth(
        self: &std::sync::Arc<Self>,
        cmd: Command,
        action: Action,
    ) -> Result<Status> {
        let mut slot =
            if matches!(action, Action::Status) {
                loop {
                    match self.reader().await {
                        Reader::Idle(slot) => break slot,
                        Reader::Active(reads) => {
                            let result =
                                match query(&reads, "account/read", json!({"refreshToken":false}))
                                    .await
                                {
                                    Err(_) if reads.is_closed() => continue,
                                    result => result?,
                                };
                            let state = if result["account"]["type"] == "chatgpt" {
                                State::Authenticated
                            } else if result.get("account").is_some_and(Value::is_null) {
                                State::Idle
                            } else {
                                anyhow::bail!("invalid Codex account")
                            };
                            return Ok(status(state, None));
                        }
                    }
                }
            } else {
                self.server.lock().await
            };
        match action {
            Action::Logout {} => {
                slot.take();
                return Ok(status(State::Idle, None));
            }
            Action::Cancel { challenge_id } => {
                ensure!(
                    slot.as_ref()
                        .and_then(|s| s.challenge.as_ref())
                        .is_some_and(|c| c.challenge_id == challenge_id),
                    "stale device login"
                );
                slot.take();
                return Ok(status(State::Idle, None));
            }
            _ => {}
        }
        // Taking the process out of the slot also makes cancellation/timeout
        // discard an RPC stream with an unread reply.
        let mut server = match slot.take() {
            Some(server) => server,
            None if matches!(action, Action::Start {}) => Server::spawn(cmd).await?,
            None => return Ok(status(State::Idle, None)),
        };
        let account = server
            .call("account/read", json!({"refreshToken":false}))
            .await?;
        let result = if account["account"]["type"] == "chatgpt" {
            server.challenge = None;
            status(State::Authenticated, None)
        } else if server.failed {
            return Ok(status(State::Failed, None));
        } else if let Some(challenge) = &server.challenge {
            status(State::AwaitingUser, Some(challenge.clone()))
        } else if matches!(action, Action::Start {}) {
            ensure!(
                account.get("account").is_some_and(Value::is_null),
                "unsupported Codex account"
            );
            let result = server
                .call("account/login/start", json!({"type":"chatgptDeviceCode"}))
                .await?;
            let challenge = device_challenge(&result)?;
            server.challenge = Some(challenge.clone());
            let weak = std::sync::Arc::downgrade(self);
            let expected = challenge.challenge_id.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(900)).await;
                if let Some(session) = weak.upgrade() {
                    let mut slot = session.server.lock().await;
                    if slot
                        .as_ref()
                        .and_then(|s| s.challenge.as_ref())
                        .is_some_and(|c| c.challenge_id == expected)
                    {
                        slot.take();
                    }
                }
            });
            status(State::AwaitingUser, Some(challenge))
        } else {
            return Ok(status(State::Idle, None));
        };
        *slot = Some(server);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{timeout, Duration};

    #[tokio::test]
    #[ignore = "requires PRAXIS_TEST_CODEX_CONTAINER pointing at a running development runtime"]
    async fn native_cli_image_catalog() -> Result<()> {
        let name = std::env::var("PRAXIS_TEST_CODEX_CONTAINER")?;
        ensure!(
            name.starts_with("praxis-runtime-")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        );
        let mut cmd = Command::new("docker");
        cmd.args([
            "exec",
            "-i",
            "-w",
            "/",
            &name,
            "env",
            "-i",
            "HOME=/home/praxis",
            "PATH=/usr/bin:/bin",
            "CODEX_HOME=/run/praxis-runtime/state/codex",
            "/opt/praxis-coding-agents/node_modules/.bin/codex",
        ]);
        let rows = timeout(Duration::from_secs(12), catalog(cmd)).await??;
        ensure!(!rows.is_empty() && rows.iter().all(|row| row["id"].as_str().is_some_and(valid)));
        ensure!(rows
            .iter()
            .any(|row| row["efforts"].is_array() && row["defaultEffort"].is_string()));
        println!("Codex model/list returned {} visible models", rows.len());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_cli_rejects_repeated_cursor_and_mismatched_id() {
        for second in [3, 4] {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(format!(
                r#"
                read -r init
                echo '{{"id":1,"result":{{}}}}'
                read -r ready
                read -r first
                echo '{{"id":2,"result":{{"data":[],"nextCursor":"again"}}}}'
                read -r next
                echo '{{"id":{second},"result":{{"data":[],"nextCursor":"again"}}}}'
            "#
            ));
            let error = catalog(cmd).await.unwrap_err();
            assert!(error.to_string().contains(if second == 3 {
                "pagination"
            } else {
                "response"
            }));
        }
    }
}

#[cfg(all(test, unix))]
mod auth_tests {
    use super::*;
    use std::sync::Arc;
    #[tokio::test]
    async fn read_rechecks_workspace_when_turn_ends_before_reply() {
        let owner = Arc::new(WorkspaceCodex::default());
        let guard = owner.server.lock().await;
        let (tx, mut rx) = mpsc::channel(1);
        owner.reads.send_replace(Some(tx));
        let request = owner.auth(Command::new("unused"), Action::Status);
        let finish = async {
            let read = rx.recv().await.unwrap();
            assert_eq!(read.method, "account/read");
            drop(rx);
            drop(read);
            drop(guard);
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(request, finish)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap().state, State::Idle);
    }

    fn fixture() -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(r#"
            read -r init
            echo '{"id":1,"result":{}}'
            read -r ready
            read -r account && echo "$account" | grep -q account/read || exit 1
            echo '{"id":2,"result":{"account":null}}'
            read -r login && echo "$login" | grep -q chatgptDeviceCode || exit 2
            echo '{"id":3,"result":{"type":"chatgptDeviceCode","loginId":"login-a","verificationUrl":"https://auth.openai.com/codex/device","userCode":"ABCD-EFGH"}}'
            read -r next && echo "$next" | grep -q account/read || exit 3
            echo '{"method":"account/login/completed","params":{"loginId":"login-a","success":true}}'
            echo '{"id":4,"result":{"account":{"type":"chatgpt","email":"not-for-ui@example.invalid"}}}'
            read -r models && echo "$models" | grep -q model/list || exit 4
            echo '{"id":5,"result":{"data":[{"model":"subscription","hidden":false}],"nextCursor":null}}'
            read -r last
        "#);
        cmd
    }
    #[tokio::test]
    async fn native_cli_login_reuses_workspace_process_and_never_exports_account() -> Result<()> {
        let owner = Arc::new(WorkspaceCodex::default());
        let other = Arc::new(WorkspaceCodex::default());
        let unused = || Command::new("/nonexistent");
        assert_eq!(
            owner.auth(unused(), Action::Status).await?.state,
            State::Idle
        );
        let result = owner.auth(fixture(), Action::Start {}).await?;
        assert_eq!(result.state, State::AwaitingUser);
        assert_eq!(result.challenge.unwrap().message, "ABCD-EFGH");
        assert_eq!(
            other.auth(unused(), Action::Status).await?.state,
            State::Idle
        );
        assert!(owner
            .auth(
                unused(),
                Action::Cancel {
                    challenge_id: "stale".into()
                }
            )
            .await
            .is_err());
        let result = owner.auth(unused(), Action::Status).await?;
        assert_eq!(result.state, State::Authenticated);
        assert!(result.challenge.is_none());
        assert!(!serde_json::to_string(&result)?.contains("not-for-ui"));
        assert_eq!(owner.models(unused()).await?[0]["id"], "subscription");
        owner.auth(unused(), Action::Logout {}).await?;
        assert_eq!(
            owner.auth(unused(), Action::Status).await?.state,
            State::Idle
        );
        owner.auth(fixture(), Action::Start {}).await?;
        owner
            .auth(
                unused(),
                Action::Cancel {
                    challenge_id: "login-a".into(),
                },
            )
            .await?;
        assert_eq!(
            owner.auth(unused(), Action::Status).await?.state,
            State::Idle
        );
        Ok(())
    }
    #[test]
    fn native_cli_login_rejects_foreign_urls_and_unexpected_payloads() {
        let mut result = json!({"type":"chatgptDeviceCode","loginId":"a","verificationUrl":"https://auth.openai.com/codex/device?next=other","userCode":"ABCD-EFGH"});
        assert!(device_challenge(&result).is_err());
        result["verificationUrl"] = json!("https://auth.openai.com/codex/device");
        result["userCode"] = json!("ABCD\nEFGH");
        assert!(device_challenge(&result).is_err());
        assert!(
            serde_json::from_value::<Action>(json!({"native":"start","token":"invalid"})).is_err()
        );
    }
}
