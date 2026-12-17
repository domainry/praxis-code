mod coding_agent_authentication;
mod common;
mod handoff;
#[cfg(feature = "acp-http")]
mod mcp_app_proxy;
mod praxis_workspace;
mod provider;
mod response_builder;
pub mod server;
pub mod server_factory;
pub(crate) mod tool_call_notifier;
#[cfg(feature = "acp-http")]
pub mod transport;

pub use crate::providers::external_agent_authentication::{
    CodingAgentAuthenticationChallenge, CodingAgentAuthenticationDecision,
    CodingAgentAuthenticationState, CodingAgentAuthenticationStatus,
    ExternalAgentAuthenticationSession,
};
pub use coding_agent_authentication::{
    runtime_browser_open_socket_path, runtime_codex_home, CodingAgentAuthenticationManager,
};
pub use common::{map_permission_response, PermissionDecision};
pub use goose_acp_types::{custom_notifications, custom_requests};
pub use provider::{
    extension_configs_to_mcp_servers, AcpAuthentication, AcpProvider, AcpProviderConfig,
    ACP_CURRENT_MODEL,
};
pub(crate) use provider::{resolve_acp_command, resolve_runtime_acp_command, SharedAcpProcess};

/// `data.reason` on a prompt error raised because the agent's account is out of credits.
/// Set by the ACP server, read by the provider to tell a spent account apart from a
/// prompt the agent could not accept.
pub(crate) const CREDITS_EXHAUSTED_REASON: &str = "credits_exhausted";
pub(crate) const TURN_FAILED_REASON: &str = "turn_failed";

pub(crate) fn configured_model_for_provider(
    config: &crate::config::Config,
    provider_name: &str,
) -> Result<String, crate::config::ConfigError> {
    match config.get_goose_provider() {
        Ok(active_provider) if active_provider == provider_name => match config.get_goose_model() {
            Ok(model) => Ok(model),
            Err(crate::config::ConfigError::NotFound(_)) => Ok(ACP_CURRENT_MODEL.to_string()),
            Err(error) => Err(error),
        },
        Ok(_) | Err(crate::config::ConfigError::NotFound(_)) => Ok(ACP_CURRENT_MODEL.to_string()),
        Err(error) => Err(error),
    }
}

pub(crate) fn is_auth_required(error: &anyhow::Error) -> bool {
    error.chain().any(|source| {
        source
            .downcast_ref::<agent_client_protocol::Error>()
            .is_some_and(|error| {
                error.code == agent_client_protocol::schema::v1::ErrorCode::AuthRequired
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_model_is_not_reused_for_another_provider() {
        let directory = tempfile::tempdir().unwrap();
        let config =
            crate::config::Config::new(directory.path().join("config.yaml"), "test").unwrap();
        config.set_goose_provider("openai").unwrap();
        config.set_goose_model("gpt-5").unwrap();

        assert_eq!(
            configured_model_for_provider(&config, "copilot-acp").unwrap(),
            ACP_CURRENT_MODEL
        );
    }

    #[test]
    fn configured_model_is_used_for_the_active_provider() {
        let directory = tempfile::tempdir().unwrap();
        let config =
            crate::config::Config::new(directory.path().join("config.yaml"), "test").unwrap();
        config.set_goose_provider("pi-acp").unwrap();
        config.set_goose_model("anthropic/claude-sonnet-4").unwrap();

        assert_eq!(
            configured_model_for_provider(&config, "pi-acp").unwrap(),
            "anthropic/claude-sonnet-4"
        );
    }

    #[test]
    fn corrupt_active_provider_model_does_not_fall_back_to_current() {
        let directory = tempfile::tempdir().unwrap();
        let config =
            crate::config::Config::new(directory.path().join("config.yaml"), "test").unwrap();
        config.set_goose_provider("pi-acp").unwrap();
        config.set_param("providers", "invalid").unwrap();

        assert!(configured_model_for_provider(&config, "pi-acp").is_err());
    }

    #[test]
    fn identifies_typed_auth_required_errors() {
        let error = anyhow::Error::new(agent_client_protocol::Error::auth_required());

        assert!(is_auth_required(&error));
    }

    #[test]
    fn does_not_classify_other_acp_errors_as_authentication() {
        let error = anyhow::Error::new(agent_client_protocol::Error::internal_error());

        assert!(!is_auth_required(&error));
    }
}
