//! A managed turn runs only on the authenticated workspace process. The
//! session store, never a renderer argument, supplies the resume handle.
use super::*;
use std::path::PathBuf;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(crate) const PROVIDER: &str = "praxis-native-codex";

pub(crate) struct Turn {
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub input: Vec<Value>,
}

pub(crate) enum ToolOutcome {
    Completed,
    Failed,
    Denied,
}

pub(crate) trait TurnSink: Sync {
    async fn thread(&self) -> Result<Option<Uuid>>;
    async fn bind(&self, thread: Uuid) -> Result<()>;
    async fn text(&self, text: &str) -> Result<()>;
    async fn tool_started(&self, id: Uuid, kind: &'static str) -> Result<()>;
    async fn tool_finished(&self, id: Uuid, outcome: ToolOutcome) -> Result<()>;
}

// A handle stays bound to its original receiver even if the workspace
// has started another task by the time Control finishes admission.
pub(crate) struct ActiveTurn {
    session: String,
    run: String,
    thread: String,
    turn: String,
    sender: mpsc::Sender<ReadRequest>,
    confirmed: Mutex<HashSet<String>>,
    cancel: CancellationToken,
}

impl ActiveTurn {
    pub(crate) async fn steer(&self, id: &str, input: Vec<Value>, duplicate: bool) -> Result<()> {
        let mut confirmed = self.confirmed.lock().await;
        if duplicate {
            ensure!(confirmed.contains(id), "unconfirmed Codex steer");
            return Ok(());
        }
        let params = json!({"threadId":self.thread, "expectedTurnId":self.turn,
            "clientUserMessageId":id, "input":input});
        let result = timeout(
            Duration::from_secs(10),
            query(&self.sender, "turn/steer", params),
        )
        .await;
        if !matches!(result, Ok(Ok(ref reply)) if reply["turnId"] == self.turn) {
            self.cancel.cancel();
            anyhow::bail!("Codex did not acknowledge the active turn");
        }
        confirmed.insert(id.to_owned());
        Ok(())
    }
}

impl WorkspaceCodex {
    pub(crate) fn active_turn(
        &self,
        session: &str,
        run: &str,
    ) -> Option<std::sync::Arc<ActiveTurn>> {
        self.active_turn
            .borrow()
            .as_ref()
            .filter(|active| {
                active.session == session
                    && active.run == run
                    && !active.sender.is_closed()
                    && !active.cancel.is_cancelled()
            })
            .cloned()
    }

    pub(crate) async fn run(
        &self,
        session: &str,
        run: &str,
        task: Turn,
        sink: &impl TurnSink,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let mut slot = tokio::select! {
            biased;
            _=cancel.cancelled()=>return Ok(()),
            slot=self.server.lock()=>slot,
        };
        let mut server = slot.take().context("Codex login required")?;
        if server.challenge.is_some() {
            *slot = Some(server);
            anyhow::bail!("Codex login incomplete");
        }
        let start = tokio::select! {
            biased;
            _=cancel.cancelled()=>return Ok(()),
            result=timeout(Duration::from_secs(45), server.start(task,sink))=>result??,
        };
        let (thread, turn) = start;
        let (tx, reads) = mpsc::channel(8);
        self.active_turn
            .send_replace(Some(std::sync::Arc::new(ActiveTurn {
                session: session.into(),
                run: run.into(),
                thread: thread.clone(),
                turn: turn.clone(),
                sender: tx.clone(),
                confirmed: Mutex::default(),
                cancel: cancel.clone(),
            })));
        self.reads.send_replace(Some(tx));
        let outcome = tokio::select! {
            biased;
            _=cancel.cancelled()=>{
                // Only return the process to the pool after the interrupt is
                // acknowledged. Drop it if the CLI is unresponsive.
                if matches!(timeout(Duration::from_secs(5),server.call("turn/interrupt",json!({"threadId":thread,"turnId":turn}))).await,Ok(Ok(_))) {
                    *slot=Some(server);
                }
                return Ok(());
            },
            result=server.receive_turn(&thread,&turn,sink,reads)=>result?,
        };
        *slot = Some(server);
        ensure!(outcome, "Codex turn did not complete");
        Ok(())
    }
}

fn verify_thread(r: &Value, task: &Turn, saved: Option<Uuid>) -> Result<Uuid> {
    let id = Uuid::parse_str(r["thread"]["id"].as_str().context("missing Codex thread")?)?;
    ensure!(
        saved.is_none_or(|expected| expected == id),
        "unexpected Codex thread"
    );
    ensure!(
        r["modelProvider"] == "openai"
            && task
                .model
                .as_ref()
                .is_none_or(|model| r["model"] == model.as_str()),
        "unexpected Codex model"
    );
    ensure!(
        r["cwd"] == json!(task.cwd)
            && r["runtimeWorkspaceRoots"] == json!([task.cwd])
            && r["activePermissionProfile"]["id"] == "praxis-runtime"
            && r["approvalPolicy"] == "on-request"
            && r["approvalsReviewer"] == "user"
            && r["sandbox"]["type"] == "workspaceWrite"
            && r["sandbox"]["networkAccess"] == false
            && r["sandbox"]["writableRoots"] == json!([])
            && r["sandbox"]["excludeSlashTmp"] == true
            && r["sandbox"]["excludeTmpdirEnvVar"] == true,
        "Codex workspace policy mismatch"
    );
    Ok(id)
}

impl Server {
    async fn start(&mut self, task: Turn, sink: &impl TurnSink) -> Result<(String, String)> {
        let account = self
            .call("account/read", json!({"refreshToken":false}))
            .await?;
        ensure!(
            account["account"]["type"] == "chatgpt",
            "Codex login required"
        );
        let saved = sink.thread().await?;
        let mut request = json!({"cwd":task.cwd,"approvalPolicy":"on-request","approvalsReviewer":"user","model":task.model});
        let method = if let Some(id) = saved {
            request["threadId"] = json!(id.to_string());
            "thread/resume"
        } else {
            "thread/start"
        };
        let result = self.call(method, request).await?;
        let id = verify_thread(&result, &task, saved)?;
        if saved.is_none() {
            sink.bind(id).await?;
        }
        let thread = id.to_string();
        let result=self.call("turn/start",json!({"threadId":thread,"input":task.input,
            "model":task.model,"effort":task.effort,"approvalPolicy":"on-request","approvalsReviewer":"user"})).await?;
        let turn = result["turn"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("missing Codex turn")?;
        Ok((thread, turn.to_owned()))
    }

    async fn receive_turn(
        &mut self,
        thread: &str,
        turn: &str,
        sink: &impl TurnSink,
        mut reads: mpsc::Receiver<ReadRequest>,
    ) -> Result<bool> {
        let mut streamed = HashSet::new();
        let mut tools = std::collections::HashMap::new();
        let mut finished = HashSet::new();
        let mut pending = std::collections::HashMap::new();
        loop {
            let line = tokio::select! {
                line = self.output.next() => line.context("Codex disconnected")??,
                Some(read) = reads.recv() => {
                    pending.retain(|_, reply: &mut oneshot::Sender<Value>| !reply.is_closed());
                    if read.reply.is_closed() || (read.method != "turn/steer" && pending.len() >= 8) {continue;}
                    let id = format!("read-{}",Uuid::now_v7());
                    let request = json!({"id":id,"method":read.method,"params":read.params});
                    self.input.write_all(format!("{request}\n").as_bytes()).await?;
                    pending.insert(id,read.reply);
                    continue;
                }
            };
            let mut msg: Value = serde_json::from_str(&line)?;
            if let Some(id) = read_reply_id(&msg) {
                if let Some(reply) = pending.remove(id) {
                    let _ = reply.send(msg["result"].take());
                }
                continue;
            }
            let p = &msg["params"];
            let method = msg["method"].as_str().unwrap_or_default();
            if let Some(id) = msg.get("id") {
                // A managed process must never grant an out-of-sandbox
                // escalation or extra roots based on a personal CLI setting.
                let response = match method {
                    "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                        json!({"id":id,"result":{"decision":"decline"}})
                    }
                    "item/permissions/requestApproval" => {
                        json!({"id":id,"result":{"permissions":{},"scope":"turn"}})
                    }
                    "mcpServer/elicitation/request" => {
                        json!({"id":id,"result":{"action":"decline","content":null}})
                    }
                    _ => json!({"id":id,"error":{"code":-32601,"message":"Unsupported request"}}),
                };
                self.input
                    .write_all(format!("{response}\n").as_bytes())
                    .await?;
                if p["threadId"] == thread && p["turnId"] == turn {
                    let kind = match method {
                        "item/commandExecution/requestApproval" => "execute",
                        "item/fileChange/requestApproval" => "edit",
                        "item/permissions/requestApproval" => "permissions",
                        _ => continue,
                    };
                    let Some(key) = p["itemId"].as_str().filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    if finished.insert(key.to_owned()) {
                        let id = match tools.remove(key) {
                            Some(id) => id,
                            None => {
                                let id = Uuid::now_v7();
                                sink.tool_started(id, kind).await?;
                                id
                            }
                        };
                        sink.tool_finished(id, ToolOutcome::Denied).await?;
                    }
                }
                continue;
            }
            if p["threadId"] != thread {
                continue;
            }
            if method == "turn/completed" && p["turn"]["id"] == turn {
                return Ok(p["turn"]["status"] == "completed");
            }
            if p["turnId"] != turn {
                continue;
            }
            match method {
                "item/agentMessage/delta" => {
                    if let (Some(id), Some(text)) = (
                        p["itemId"].as_str(),
                        p["delta"].as_str().filter(|s| !s.is_empty()),
                    ) {
                        streamed.insert(id.to_owned());
                        sink.text(text).await?;
                    }
                }
                "item/completed" if p["item"]["type"] == "agentMessage" => {
                    let item = &p["item"];
                    if let (Some(id), Some(text)) = (item["id"].as_str(), item["text"].as_str()) {
                        if streamed.insert(id.to_owned()) && !text.is_empty() {
                            sink.text(text).await?;
                        }
                    }
                }
                "item/started" | "item/completed" => {
                    let item = &p["item"];
                    let Some(key) = item["id"].as_str().filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let kind = match item["type"].as_str() {
                        Some("commandExecution") => "execute",
                        Some("fileChange") => "edit",
                        Some("mcpToolCall") => "other",
                        Some("webSearch") => "search",
                        _ => continue,
                    };
                    if finished.contains(key) {
                        continue;
                    }
                    // Never persist CLI-supplied IDs, arguments, paths or tool output.
                    let id = if let Some(id) = tools.get(key) {
                        *id
                    } else {
                        let id = Uuid::now_v7();
                        sink.tool_started(id, kind).await?;
                        tools.insert(key.to_owned(), id);
                        id
                    };
                    if method == "item/completed" {
                        let failed = (item["status"] != "completed"
                            && !(kind == "search" && item["status"].is_null()))
                            || item["exitCode"].as_i64().is_some_and(|code| code != 0)
                            || !item["error"].is_null()
                            || item["result"]["isError"] == true;
                        sink.tool_finished(
                            id,
                            if failed {
                                ToolOutcome::Failed
                            } else {
                                ToolOutcome::Completed
                            },
                        )
                        .await?;
                        finished.insert(key.to_owned());
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod installed;
