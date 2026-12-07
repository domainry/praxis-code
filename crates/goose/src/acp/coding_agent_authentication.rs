use anyhow::{ensure, Result};
use domainry_code_protocol::{
    CodingAgentAuthentication, CodingAgentAuthenticationChallenge,
    CodingAgentAuthenticationDecision, CodingAgentAuthenticationState,
};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::oneshot;

struct AuthenticationState {
    status: CodingAgentAuthentication,
    pending: Option<oneshot::Sender<CodingAgentAuthenticationDecision>>,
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
        }
        rx.await
            .unwrap_or(CodingAgentAuthenticationDecision::Cancel)
    }

    pub fn resolve(
        &self,
        challenge_id: &str,
        decision: CodingAgentAuthenticationDecision,
    ) -> Result<CodingAgentAuthentication> {
        let mut state = self.state.lock().unwrap();
        let challenge = state
            .status
            .challenge
            .as_ref()
            .filter(|challenge| challenge.challenge_id == challenge_id);
        ensure!(challenge.is_some(), "Coding Agent login challenge is stale");
        let pending = state
            .pending
            .take()
            .ok_or_else(|| anyhow::anyhow!("Coding Agent login challenge was already resolved"))?;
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
        let _ = pending.send(decision);
        Ok(status)
    }

    pub fn authenticated(&self) {
        let mut state = self.state.lock().unwrap();
        state.pending.take();
        state.status.state = CodingAgentAuthenticationState::Authenticated;
        state.status.challenge = None;
        state.status.error = None;
    }

    pub fn failed(&self) {
        let mut state = self.state.lock().unwrap();
        state.pending.take();
        state.status.state = CodingAgentAuthenticationState::Failed;
        state.status.challenge = None;
        state.status.error = Some("Codex login failed".to_string());
    }
}

static RUNTIME_MANAGER: OnceLock<Arc<CodingAgentAuthenticationManager>> = OnceLock::new();

pub fn install_runtime_authentication_manager(
    manager: Arc<CodingAgentAuthenticationManager>,
) -> Result<()> {
    RUNTIME_MANAGER
        .set(manager)
        .map_err(|_| anyhow::anyhow!("Coding Agent authentication manager is already installed"))
}

pub fn runtime_authentication_manager() -> Option<Arc<CodingAgentAuthenticationManager>> {
    RUNTIME_MANAGER.get().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
