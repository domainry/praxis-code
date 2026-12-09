use anyhow::{ensure, Result};
use praxis_protocol::{
    CodingAgentAuthentication, CodingAgentAuthenticationChallenge,
    CodingAgentAuthenticationDecision, CodingAgentAuthenticationState,
};
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
#[cfg(unix)]
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;
use url::Url;

const RUNTIME_BROWSER_OPEN_SOCKET_NAME: &str = "browser-open.sock";
const RUNTIME_CODING_AGENT_STATE_ROOT: &str = "/var/lib/praxis/coding-agents";
const CODEX_BROWSER_CALLBACK_URL: &str = "http://127.0.0.1:1455/auth/callback";
const MAX_BROWSER_URL_BYTES: u64 = 16 * 1024;

struct AuthenticationState {
    status: CodingAgentAuthentication,
    pending: Option<oneshot::Sender<CodingAgentAuthenticationDecision>>,
    browser_callback_state: Option<String>,
}

pub struct CodingAgentAuthenticationManager {
    state: Mutex<AuthenticationState>,
}

impl CodingAgentAuthenticationManager {
    pub fn new(provider: impl Into<String>, method: impl Into<String>) -> Self {
        Self {
            state: Mutex::new(AuthenticationState {
                status: CodingAgentAuthentication {
                    provider: provider.into(),
                    method: method.into(),
                    state: CodingAgentAuthenticationState::Idle,
                    challenge: None,
                    error: None,
                },
                pending: None,
                browser_callback_state: None,
            }),
        }
    }

    pub fn status(&self) -> CodingAgentAuthentication {
        self.state.lock().unwrap().status.clone()
    }

    pub fn begin(&self) {
        let mut state = self.state.lock().unwrap();
        state.pending.take();
        state.status.state = CodingAgentAuthenticationState::Authenticating;
        state.status.challenge = None;
        state.status.error = None;
        state.browser_callback_state = None;
    }

    pub async fn request_user(
        &self,
        challenge: CodingAgentAuthenticationChallenge,
    ) -> CodingAgentAuthenticationDecision {
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap();
            state.pending.take();
            state.status.state = CodingAgentAuthenticationState::AwaitingUser;
            state.status.challenge = Some(challenge);
            state.status.error = None;
            state.pending = Some(tx);
            state.browser_callback_state = None;
        }
        rx.await
            .unwrap_or(CodingAgentAuthenticationDecision::Cancel)
    }

    pub fn request_browser(&self, authorization_url: String) -> Result<()> {
        let parsed = Url::parse(&authorization_url)?;
        ensure!(
            parsed.scheme() == "https"
                && parsed.host_str() == Some("auth.openai.com")
                && parsed.port_or_known_default() == Some(443)
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.fragment().is_none(),
            "Codex returned an unexpected browser login origin"
        );
        let callback = parsed
            .query_pairs()
            .find_map(|(key, value)| (key == "redirect_uri").then(|| value.into_owned()));
        ensure!(
            callback.as_deref() == Some(CODEX_BROWSER_CALLBACK_URL),
            "Codex returned an unexpected browser login callback"
        );
        let callback_state = parsed
            .query_pairs()
            .find_map(|(key, value)| (key == "state").then(|| value.into_owned()))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Codex browser login did not include OAuth state"))?;

        let mut state = self.state.lock().unwrap();
        ensure!(
            state.status.state == CodingAgentAuthenticationState::Authenticating
                && state.status.challenge.is_none(),
            "Codex browser login is not awaiting an authorization URL"
        );
        state.pending.take();
        state.status.state = CodingAgentAuthenticationState::AwaitingUser;
        state.status.challenge = Some(CodingAgentAuthenticationChallenge {
            challenge_id: nanoid::nanoid!(),
            url: authorization_url,
            message: "请在默认浏览器完成 ChatGPT 登录，授权后会自动返回 Praxis Code。".to_string(),
        });
        state.status.error = None;
        state.browser_callback_state = Some(callback_state);
        Ok(())
    }

    pub fn authorize_browser_callback(&self, callback_state: &str) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        ensure!(
            matches!(
                state.status.state,
                CodingAgentAuthenticationState::AwaitingUser
                    | CodingAgentAuthenticationState::Authenticating
            ) && state.status.challenge.is_some(),
            "Codex browser login is not awaiting a callback"
        );
        ensure!(
            state.browser_callback_state.as_deref() == Some(callback_state),
            "Codex browser login callback state does not match"
        );
        state.status.state = CodingAgentAuthenticationState::Authenticating;
        Ok(())
    }

    pub fn resolve(
        &self,
        challenge_id: &str,
        decision: CodingAgentAuthenticationDecision,
    ) -> Result<CodingAgentAuthentication> {
        let mut state = self.state.lock().unwrap();
        ensure!(
            state.status.state == CodingAgentAuthenticationState::AwaitingUser,
            "Coding Agent login challenge was already resolved"
        );
        let challenge = state
            .status
            .challenge
            .as_ref()
            .filter(|challenge| challenge.challenge_id == challenge_id);
        ensure!(challenge.is_some(), "Coding Agent login challenge is stale");
        let pending = state.pending.take();
        ensure!(
            pending.is_some() || state.browser_callback_state.is_some(),
            "Coding Agent login challenge was already resolved"
        );
        let cancelled_browser_state = match decision {
            CodingAgentAuthenticationDecision::Cancel if pending.is_none() => {
                state.browser_callback_state.clone()
            }
            _ => None,
        };
        match decision {
            CodingAgentAuthenticationDecision::Accept => {
                state.status.state = CodingAgentAuthenticationState::Authenticating;
            }
            CodingAgentAuthenticationDecision::Cancel => {
                state.status.state = CodingAgentAuthenticationState::Failed;
                state.status.challenge = None;
                state.status.error = Some("Codex login was cancelled".to_string());
            }
        }
        let status = state.status.clone();
        if let Some(pending) = pending {
            let _ = pending.send(decision);
        }
        if let Some(callback_state) = cancelled_browser_state {
            tokio::spawn(async move {
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .timeout(std::time::Duration::from_secs(10))
                    .build();
                if let Ok(client) = client {
                    let mut callback_url =
                        reqwest::Url::parse("http://127.0.0.1:1455/auth/callback")
                            .expect("fixed Codex callback URL must parse");
                    callback_url.query_pairs_mut().extend_pairs([
                        ("error", "access_denied"),
                        ("error_description", "Praxis Code login was cancelled"),
                        ("state", callback_state.as_str()),
                    ]);
                    let _ = client.get(callback_url).send().await;
                }
            });
        }
        Ok(status)
    }

    pub fn authenticated(&self) {
        let mut state = self.state.lock().unwrap();
        state.pending.take();
        state.status.state = CodingAgentAuthenticationState::Authenticated;
        state.status.challenge = None;
        state.status.error = None;
        state.browser_callback_state = None;
    }

    pub fn failed(&self) {
        let mut state = self.state.lock().unwrap();
        state.pending.take();
        state.status.state = CodingAgentAuthenticationState::Failed;
        state.status.challenge = None;
        state.status.error = Some("Codex login failed".to_string());
        state.browser_callback_state = None;
    }

    #[cfg(unix)]
    pub fn start_browser_open_bridge(self: &Arc<Self>, socket_path: &Path) -> Result<()> {
        if let Ok(metadata) = std::fs::symlink_metadata(socket_path) {
            ensure!(
                metadata.file_type().is_socket(),
                "Codex browser bridge path is not a Unix socket"
            );
            std::fs::remove_file(socket_path)?;
        }
        let listener = tokio::net::UnixListener::bind(socket_path)?;
        std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600))?;
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut authorization_url = Vec::new();
                let result = stream
                    .take(MAX_BROWSER_URL_BYTES)
                    .read_to_end(&mut authorization_url)
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|_| {
                        let authorization_url = String::from_utf8(authorization_url)?;
                        manager.request_browser(authorization_url)
                    });
                if let Err(error) = result {
                    tracing::error!(%error, "Codex browser bridge rejected an authorization URL");
                    manager.failed();
                }
            }
        });
        Ok(())
    }

    #[cfg(not(unix))]
    pub fn start_browser_open_bridge(self: &Arc<Self>, _socket_path: &Path) -> Result<()> {
        anyhow::bail!("Codex browser login bridge requires a Unix Praxis Runtime")
    }
}

struct RuntimeAuthenticationRegistry {
    manager: Option<Arc<CodingAgentAuthenticationManager>>,
    workspaces: std::collections::HashSet<PathBuf>,
}

static RUNTIME_AUTHENTICATION: LazyLock<Mutex<RuntimeAuthenticationRegistry>> =
    LazyLock::new(|| {
        Mutex::new(RuntimeAuthenticationRegistry {
            manager: None,
            workspaces: std::collections::HashSet::new(),
        })
    });

pub fn runtime_browser_open_socket_path(codex_home: &Path) -> PathBuf {
    codex_home.join(RUNTIME_BROWSER_OPEN_SOCKET_NAME)
}

pub fn runtime_codex_home(workspace_path: &Path) -> Result<PathBuf> {
    workspace_path
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 128
                && value.as_bytes()[0].is_ascii_alphanumeric()
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
        .ok_or_else(|| anyhow::anyhow!("Runtime Workspace path has an invalid identifier"))?;
    Ok(Path::new(RUNTIME_CODING_AGENT_STATE_ROOT).join("codex"))
}

pub fn install_runtime_authentication_manager(
    workspace_path: &Path,
    manager: Arc<CodingAgentAuthenticationManager>,
) -> Result<()> {
    let workspace_path = workspace_path.to_path_buf();
    let socket_path = runtime_browser_open_socket_path(&runtime_codex_home(&workspace_path)?);
    let mut registry = RUNTIME_AUTHENTICATION.lock().unwrap();
    if registry.workspaces.contains(&workspace_path) {
        return Ok(());
    }
    if registry.manager.is_none() {
        manager.start_browser_open_bridge(&socket_path)?;
        registry.manager = Some(manager);
    }
    registry.workspaces.insert(workspace_path);
    Ok(())
}

pub fn runtime_authentication_manager(
    workspace_path: &Path,
) -> Option<Arc<CodingAgentAuthenticationManager>> {
    let registry = RUNTIME_AUTHENTICATION.lock().unwrap();
    registry
        .workspaces
        .contains(workspace_path)
        .then(|| registry.manager.clone())
        .flatten()
}

pub fn remove_runtime_authentication_manager(workspace_path: &Path) {
    RUNTIME_AUTHENTICATION
        .lock()
        .unwrap()
        .workspaces
        .remove(workspace_path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_agent_state_is_shared_by_the_user_runtime_not_the_workspace() {
        let first = runtime_codex_home(Path::new("/workspaces/workspace-a")).unwrap();
        let second = runtime_codex_home(Path::new("/workspaces/workspace-b")).unwrap();

        assert_eq!(first, second);
        assert_eq!(first, Path::new("/var/lib/praxis/coding-agents/codex"));
        assert!(!first.starts_with("/workspaces"));
        assert!(!first.starts_with("/run"));
    }

    #[tokio::test]
    async fn challenge_must_be_resolved_exactly_once() {
        let manager = Arc::new(CodingAgentAuthenticationManager::new(
            "codex-acp",
            "chat-gpt-device-code",
        ));
        manager.begin();
        let waiting = {
            let manager = Arc::clone(&manager);
            tokio::spawn(async move {
                manager
                    .request_user(CodingAgentAuthenticationChallenge {
                        challenge_id: "login-1".to_string(),
                        url: "https://example.com/device".to_string(),
                        message: "Enter ABCD".to_string(),
                    })
                    .await
            })
        };
        tokio::task::yield_now().await;

        let status = manager.status();
        assert_eq!(status.state, CodingAgentAuthenticationState::AwaitingUser);
        assert_eq!(status.challenge.unwrap().challenge_id, "login-1");
        manager
            .resolve("login-1", CodingAgentAuthenticationDecision::Accept)
            .unwrap();
        assert_eq!(
            waiting.await.unwrap(),
            CodingAgentAuthenticationDecision::Accept
        );
        assert!(manager
            .resolve("login-1", CodingAgentAuthenticationDecision::Accept)
            .is_err());
    }

    #[test]
    fn browser_authorization_requires_openai_loopback_callback() {
        let manager = CodingAgentAuthenticationManager::new("codex-acp", "chat-gpt");
        manager.begin();

        let error = manager
            .request_browser(
                "https://auth.openai.com/oauth/authorize?state=state-1&redirect_uri=https%3A%2F%2Fexample.com%2Fcallback"
                    .to_string(),
            )
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            "Codex returned an unexpected browser login callback"
        );
    }

    #[test]
    fn browser_authorization_accepts_matching_callback_state() {
        let manager = CodingAgentAuthenticationManager::new("codex-acp", "chat-gpt");
        manager.begin();
        manager
            .request_browser(
                "https://auth.openai.com/oauth/authorize?state=state-1&redirect_uri=http%3A%2F%2F127.0.0.1%3A1455%2Fauth%2Fcallback"
                    .to_string(),
            )
            .unwrap();
        let status = manager.status();
        let challenge = status.challenge.unwrap();

        manager
            .resolve(
                &challenge.challenge_id,
                CodingAgentAuthenticationDecision::Accept,
            )
            .unwrap();
        manager.authorize_browser_callback("state-1").unwrap();

        assert_eq!(
            manager.status().state,
            CodingAgentAuthenticationState::Authenticating
        );
        assert!(manager.authorize_browser_callback("other-state").is_err());
    }
}
