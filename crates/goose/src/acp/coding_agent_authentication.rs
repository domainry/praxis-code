use anyhow::{ensure, Result};
use futures::future::BoxFuture;
use std::collections::HashMap;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;
use url::Url;

use crate::providers::external_agent_authentication::{
    CodingAgentAuthenticationChallenge, CodingAgentAuthenticationDecision,
    CodingAgentAuthenticationState, CodingAgentAuthenticationStatus,
    ExternalAgentAuthenticationSession,
};

const RUNTIME_BROWSER_OPEN_SOCKET_NAME: &str = "browser-open.sock";
pub(super) const MANAGED_RUNTIME_CODEX_HOME: &str = "/run/praxis-runtime/state/codex";
const CODEX_AUTHORIZATION_HOST: &str = "auth.openai.com";
const CODEX_BROWSER_AUTHORIZATION_PATH: &str = "/oauth/authorize";
const CODEX_BROWSER_CALLBACK_URL: &str = "http://127.0.0.1:1455/auth/callback";
const CODEX_DEVICE_AUTHORIZATION_PATH: &str = "/codex/device";
const CODEX_OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const CODEX_OAUTH_SCOPE: &str =
    "openid profile email offline_access api.connectors.read api.connectors.invoke";
const MAX_AUTHORIZATION_URL_BYTES: usize = 16 * 1024;
const MAX_AUTHENTICATION_CHALLENGE_ID_BYTES: usize = 256;
const MAX_AUTHENTICATION_MESSAGE_BYTES: usize = 4 * 1024;
const MAX_AUTHORIZATION_PARAMETER_BYTES: usize = 8 * 1024;
const MAX_OAUTH_STATE_BYTES: usize = 2 * 1024;

fn contains_disallowed_text_character(value: &str, allow_layout_whitespace: bool) -> bool {
    value.chars().any(|character| {
        let allowed_layout = allow_layout_whitespace && matches!(character, '\n' | '\r' | '\t');
        (!allowed_layout && character.is_control())
            || matches!(
                character,
                '\u{061c}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
    })
}

fn has_valid_percent_encoding(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len()
                || !bytes[index + 1].is_ascii_hexdigit()
                || !bytes[index + 2].is_ascii_hexdigit()
            {
                return false;
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    true
}

fn parse_codex_authorization_url(value: &str) -> Result<Url> {
    ensure!(
        !value.is_empty()
            && value.len() <= MAX_AUTHORIZATION_URL_BYTES
            && !value.chars().any(char::is_whitespace)
            && !contains_disallowed_text_character(value, false),
        "Codex returned an invalid authorization URL"
    );
    let parsed = Url::parse(value)
        .map_err(|_| anyhow::anyhow!("Codex returned an invalid authorization URL"))?;
    ensure!(
        parsed.scheme() == "https"
            && parsed.host_str() == Some(CODEX_AUTHORIZATION_HOST)
            && parsed.port_or_known_default() == Some(443)
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.fragment().is_none(),
        "Codex returned an unexpected authorization origin"
    );
    ensure!(
        parsed.query().is_none_or(has_valid_percent_encoding),
        "Codex returned an invalid authorization query"
    );
    Ok(parsed)
}

fn unique_authorization_parameters(parsed: &Url) -> Result<HashMap<String, String>> {
    let mut parameters = HashMap::new();
    for (key, value) in parsed.query_pairs() {
        ensure!(
            !key.is_empty()
                && key.len() <= MAX_AUTHORIZATION_PARAMETER_BYTES
                && value.len() <= MAX_AUTHORIZATION_PARAMETER_BYTES
                && !contains_disallowed_text_character(&key, false)
                && !contains_disallowed_text_character(&value, false),
            "Codex returned an invalid authorization parameter"
        );
        ensure!(
            parameters
                .insert(key.into_owned(), value.into_owned())
                .is_none(),
            "Codex returned duplicate authorization parameters"
        );
    }
    Ok(parameters)
}

fn validate_codex_device_challenge(challenge: &CodingAgentAuthenticationChallenge) -> Result<()> {
    ensure!(
        !challenge.challenge_id.is_empty()
            && challenge.challenge_id.len() <= MAX_AUTHENTICATION_CHALLENGE_ID_BYTES
            && !contains_disallowed_text_character(&challenge.challenge_id, false),
        "Codex returned an invalid login challenge identifier"
    );
    ensure!(
        !challenge.message.is_empty()
            && challenge.message.len() <= MAX_AUTHENTICATION_MESSAGE_BYTES
            && !contains_disallowed_text_character(&challenge.message, true),
        "Codex returned an invalid login challenge message"
    );
    let parsed = parse_codex_authorization_url(&challenge.url)?;
    ensure!(
        parsed.path() == CODEX_DEVICE_AUTHORIZATION_PATH && parsed.query().is_none(),
        "Codex returned an unexpected device login URL"
    );
    Ok(())
}

fn validate_codex_browser_authorization_url(value: &str) -> Result<String> {
    let parsed = parse_codex_authorization_url(value)?;
    ensure!(
        parsed.path() == CODEX_BROWSER_AUTHORIZATION_PATH,
        "Codex returned an unexpected browser login path"
    );
    let parameters = unique_authorization_parameters(&parsed)?;
    ensure!(
        parameters.keys().all(|key| matches!(
            key.as_str(),
            "response_type"
                | "client_id"
                | "redirect_uri"
                | "scope"
                | "code_challenge"
                | "code_challenge_method"
                | "id_token_add_organizations"
                | "codex_cli_simplified_flow"
                | "state"
                | "originator"
        )),
        "Codex returned an unexpected browser login parameter"
    );
    ensure!(
        parameters.get("response_type").map(String::as_str) == Some("code")
            && parameters.get("client_id").map(String::as_str) == Some(CODEX_OAUTH_CLIENT_ID)
            && parameters.get("redirect_uri").map(String::as_str)
                == Some(CODEX_BROWSER_CALLBACK_URL)
            && parameters.get("scope").map(String::as_str) == Some(CODEX_OAUTH_SCOPE)
            && parameters.get("code_challenge_method").map(String::as_str) == Some("S256")
            && parameters
                .get("id_token_add_organizations")
                .map(String::as_str)
                == Some("true")
            && parameters
                .get("codex_cli_simplified_flow")
                .map(String::as_str)
                == Some("true"),
        "Codex returned an unexpected browser login contract"
    );
    let code_challenge = parameters
        .get("code_challenge")
        .filter(|value| {
            value.len() == 43
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
        .ok_or_else(|| anyhow::anyhow!("Codex browser login has an invalid PKCE challenge"))?;
    ensure!(
        !code_challenge.is_empty()
            && parameters.get("originator").is_some_and(|value| {
                !value.is_empty()
                    && value.len() <= MAX_AUTHENTICATION_CHALLENGE_ID_BYTES
                    && value.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric()
                            || matches!(byte, b'-' | b'_' | b'.' | b'@' | b'/')
                    })
            }),
        "Codex browser login is missing required parameters"
    );
    parameters
        .get("state")
        .filter(|value| !value.is_empty() && value.len() <= MAX_OAUTH_STATE_BYTES)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("Codex browser login did not include valid OAuth state"))
}

struct AuthenticationState {
    status: CodingAgentAuthenticationStatus,
    pending: Option<oneshot::Sender<CodingAgentAuthenticationDecision>>,
    browser_callback_state: Option<String>,
    attempt: u64,
}

pub struct CodingAgentAuthenticationManager {
    state: Mutex<AuthenticationState>,
}

impl CodingAgentAuthenticationManager {
    pub fn new(provider: impl Into<String>, method: impl Into<String>) -> Self {
        Self {
            state: Mutex::new(AuthenticationState {
                status: CodingAgentAuthenticationStatus {
                    provider: provider.into(),
                    method: method.into(),
                    state: CodingAgentAuthenticationState::Idle,
                    challenge: None,
                    error: None,
                },
                pending: None,
                browser_callback_state: None,
                attempt: 0,
            }),
        }
    }

    pub fn status(&self) -> CodingAgentAuthenticationStatus {
        self.state.lock().unwrap().status.clone()
    }

    pub fn method(&self) -> String {
        self.state.lock().unwrap().status.method.clone()
    }

    pub fn set_method(&self, method: &str) -> Result<CodingAgentAuthenticationStatus> {
        ensure!(
            matches!(method, "chat-gpt" | "chat-gpt-device-code"),
            "Unsupported Codex authentication method"
        );
        let (pending, cancelled_browser_state, status) = {
            let mut state = self.state.lock().unwrap();
            if state.status.state == CodingAgentAuthenticationState::Authenticated {
                state.status.method = method.to_string();
                return Ok(state.status.clone());
            }
            let pending = state.pending.take();
            let cancelled_browser_state = state.browser_callback_state.take();
            state.attempt = state.attempt.wrapping_add(1);
            state.status.method = method.to_string();
            state.status.state = CodingAgentAuthenticationState::Idle;
            state.status.challenge = None;
            state.status.error = None;
            (pending, cancelled_browser_state, state.status.clone())
        };
        if let Some(pending) = pending {
            let _ = pending.send(CodingAgentAuthenticationDecision::Cancel);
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
                        ("error_description", "Praxis Code login method changed"),
                        ("state", callback_state.as_str()),
                    ]);
                    let _ = client.get(callback_url).send().await;
                }
            });
        }
        Ok(status)
    }

    pub fn begin(&self) -> u64 {
        let mut state = self.state.lock().unwrap();
        state.pending.take();
        state.attempt = state.attempt.wrapping_add(1);
        state.status.state = CodingAgentAuthenticationState::Authenticating;
        state.status.challenge = None;
        state.status.error = None;
        state.browser_callback_state = None;
        state.attempt
    }

    pub async fn request_user(
        &self,
        challenge: CodingAgentAuthenticationChallenge,
    ) -> CodingAgentAuthenticationDecision {
        if validate_codex_device_challenge(&challenge).is_err() {
            tracing::warn!("Codex authentication rejected an untrusted device login challenge");
            self.failed();
            return CodingAgentAuthenticationDecision::Cancel;
        }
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
        let callback_state = validate_codex_browser_authorization_url(&authorization_url)?;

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
            ) && state.browser_callback_state.is_some(),
            "Codex browser login is not awaiting a callback"
        );
        ensure!(
            state.browser_callback_state.as_deref() == Some(callback_state),
            "Codex browser login callback state does not match"
        );
        state.status.state = CodingAgentAuthenticationState::Authenticating;
        state.status.challenge = None;
        state.browser_callback_state = None;
        Ok(())
    }

    pub fn resolve(
        &self,
        challenge_id: &str,
        decision: CodingAgentAuthenticationDecision,
    ) -> Result<CodingAgentAuthenticationStatus> {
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
                state.status.challenge = None;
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

    pub fn finish_attempt(&self, attempt: u64, succeeded: bool) {
        let mut state = self.state.lock().unwrap();
        if state.attempt != attempt {
            return;
        }
        state.pending.take();
        state.status.challenge = None;
        state.browser_callback_state = None;
        if succeeded {
            state.status.state = CodingAgentAuthenticationState::Authenticated;
            state.status.error = None;
        } else {
            state.status.state = CodingAgentAuthenticationState::Failed;
            state.status.error = Some("Codex login failed".to_string());
        }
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
                    .take((MAX_AUTHORIZATION_URL_BYTES + 1) as u64)
                    .read_to_end(&mut authorization_url)
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|_| {
                        let authorization_url = String::from_utf8(authorization_url)?;
                        manager.request_browser(authorization_url)
                    });
                if result.is_err() {
                    tracing::error!("Codex browser bridge rejected an authorization request");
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

impl ExternalAgentAuthenticationSession for CodingAgentAuthenticationManager {
    fn status(&self) -> CodingAgentAuthenticationStatus {
        CodingAgentAuthenticationManager::status(self)
    }

    fn method(&self) -> String {
        CodingAgentAuthenticationManager::method(self)
    }

    fn set_method(&self, method: &str) -> Result<CodingAgentAuthenticationStatus> {
        CodingAgentAuthenticationManager::set_method(self, method)
    }

    fn begin(&self) -> u64 {
        CodingAgentAuthenticationManager::begin(self)
    }

    fn request_user(
        &self,
        challenge: CodingAgentAuthenticationChallenge,
    ) -> BoxFuture<'_, CodingAgentAuthenticationDecision> {
        Box::pin(CodingAgentAuthenticationManager::request_user(
            self, challenge,
        ))
    }

    fn resolve(
        &self,
        challenge_id: &str,
        decision: CodingAgentAuthenticationDecision,
    ) -> Result<CodingAgentAuthenticationStatus> {
        CodingAgentAuthenticationManager::resolve(self, challenge_id, decision)
    }

    fn authorize_browser_callback(&self, callback_state: &str) -> Result<()> {
        CodingAgentAuthenticationManager::authorize_browser_callback(self, callback_state)
    }

    fn finish_attempt(&self, attempt: u64, succeeded: bool) {
        CodingAgentAuthenticationManager::finish_attempt(self, attempt, succeeded)
    }

    fn authenticated(&self) {
        CodingAgentAuthenticationManager::authenticated(self)
    }

    fn failed(&self) {
        CodingAgentAuthenticationManager::failed(self)
    }
}

pub fn runtime_browser_open_socket_path(codex_home: &Path) -> PathBuf {
    codex_home.join(RUNTIME_BROWSER_OPEN_SOCKET_NAME)
}

pub fn runtime_codex_home(workspace_path: &Path) -> Result<PathBuf> {
    // Sessions can start below a workspace, including directories with Unicode names.
    let workspace_path = workspace_path
        .ancestors()
        .find(|p| p.parent() == Some(Path::new("/workspaces")))
        .unwrap_or(workspace_path);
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
    Ok(PathBuf::from(MANAGED_RUNTIME_CODEX_HOME))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser_authorization_url(state: &str, redirect_uri: &str) -> String {
        let mut url = Url::parse("https://auth.openai.com/oauth/authorize").unwrap();
        url.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", CODEX_OAUTH_CLIENT_ID),
            ("redirect_uri", redirect_uri),
            ("scope", CODEX_OAUTH_SCOPE),
            (
                "code_challenge",
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ",
            ),
            ("code_challenge_method", "S256"),
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
            ("state", state),
            ("originator", "codex_acp"),
        ]);
        url.into()
    }

    #[test]
    fn runtime_agent_state_is_ephemeral_and_shared_only_inside_one_user_runtime() {
        let first = runtime_codex_home(Path::new("/workspaces/workspace-a")).unwrap();
        let second = runtime_codex_home(Path::new("/workspaces/workspace-b")).unwrap();

        assert_eq!(first, second);
        assert_eq!(first, Path::new(MANAGED_RUNTIME_CODEX_HOME));
        assert!(!first.starts_with("/workspaces"));
        assert!(first.starts_with("/run/praxis-runtime/state"));
        assert!(!first.starts_with("/var/lib/praxis"));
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
                        url: "https://auth.openai.com/codex/device".to_string(),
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
            .request_browser(browser_authorization_url(
                "state-1",
                "https://example.com/callback",
            ))
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            "Codex returned an unexpected browser login contract"
        );
    }

    #[test]
    fn browser_authorization_accepts_matching_callback_state() {
        let manager = CodingAgentAuthenticationManager::new("codex-acp", "chat-gpt");
        manager.begin();
        manager
            .request_browser(browser_authorization_url(
                "state-1",
                CODEX_BROWSER_CALLBACK_URL,
            ))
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

    #[test]
    fn browser_authorization_accepts_scoped_package_originator() {
        let manager = CodingAgentAuthenticationManager::new("codex-acp", "chat-gpt");
        manager.begin();
        let mut url = Url::parse("https://auth.openai.com/oauth/authorize").unwrap();
        url.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", CODEX_OAUTH_CLIENT_ID),
            ("redirect_uri", CODEX_BROWSER_CALLBACK_URL),
            ("scope", CODEX_OAUTH_SCOPE),
            (
                "code_challenge",
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ",
            ),
            ("code_challenge_method", "S256"),
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
            ("state", "state-scoped"),
            ("originator", "@agentclientprotocol/codex-acp"),
        ]);
        manager.request_browser(url.into()).unwrap();
        assert_eq!(
            manager.status().state,
            CodingAgentAuthenticationState::AwaitingUser
        );
    }

    #[test]
    fn authentication_method_allows_only_supported_codex_methods() {
        let manager = CodingAgentAuthenticationManager::new("codex-acp", "chat-gpt");
        assert_eq!(manager.method(), "chat-gpt");
        let status = manager.set_method("chat-gpt-device-code").unwrap();
        assert_eq!(status.method, "chat-gpt-device-code");
        assert_eq!(manager.method(), "chat-gpt-device-code");
        assert!(manager.set_method("api-key").is_err());
        assert!(manager.set_method("arbitrary").is_err());
    }

    #[test]
    fn browser_authorization_rejects_duplicate_parameters() {
        let manager = CodingAgentAuthenticationManager::new("codex-acp", "chat-gpt");
        manager.begin();
        let authorization_url = format!(
            "{}&state=attacker-state",
            browser_authorization_url("state-1", CODEX_BROWSER_CALLBACK_URL)
        );

        let error = manager.request_browser(authorization_url).unwrap_err();

        assert_eq!(
            error.to_string(),
            "Codex returned duplicate authorization parameters"
        );
    }

    #[tokio::test]
    async fn device_challenge_rejects_untrusted_urls_without_exposing_them() {
        let manager = CodingAgentAuthenticationManager::new("codex-acp", "chat-gpt-device-code");
        manager.begin();

        let decision = manager
            .request_user(CodingAgentAuthenticationChallenge {
                challenge_id: "login-1".to_string(),
                url: "https://attacker.example/login".to_string(),
                message: "Enter the code".to_string(),
            })
            .await;

        assert_eq!(decision, CodingAgentAuthenticationDecision::Cancel);
        let status = manager.status();
        assert_eq!(status.state, CodingAgentAuthenticationState::Failed);
        assert!(status.challenge.is_none());
        assert_eq!(status.error.as_deref(), Some("Codex login failed"));
    }
}
