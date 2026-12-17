use anyhow::Result;
use futures::future::BoxFuture;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodingAgentAuthenticationState {
    Idle,
    Authenticating,
    AwaitingUser,
    Authenticated,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodingAgentAuthenticationChallenge {
    pub challenge_id: String,
    pub url: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodingAgentAuthenticationStatus {
    pub provider: String,
    pub method: String,
    pub state: CodingAgentAuthenticationState,
    pub challenge: Option<CodingAgentAuthenticationChallenge>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodingAgentAuthenticationDecision {
    Accept,
    Cancel,
}

pub trait ExternalAgentAuthenticationSession: Send + Sync {
    fn status(&self) -> CodingAgentAuthenticationStatus;
    fn method(&self) -> String;
    fn set_method(&self, method: &str) -> Result<CodingAgentAuthenticationStatus>;
    fn begin(&self) -> u64;
    fn request_user(
        &self,
        challenge: CodingAgentAuthenticationChallenge,
    ) -> BoxFuture<'_, CodingAgentAuthenticationDecision>;
    fn resolve(
        &self,
        challenge_id: &str,
        decision: CodingAgentAuthenticationDecision,
    ) -> Result<CodingAgentAuthenticationStatus>;
    fn authorize_browser_callback(&self, callback_state: &str) -> Result<()>;
    fn finish_attempt(&self, attempt: u64, succeeded: bool);
    fn authenticated(&self);
    fn failed(&self);
}
