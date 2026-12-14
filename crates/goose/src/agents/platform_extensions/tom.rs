use crate::agents::extension::PlatformExtensionContext;
use crate::agents::platform_extensions::PlatformExtension;
use crate::agents::tool_execution::ToolCallContext;
use crate::config::Config;
use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::mcp::client::Error;
use rmcp::model::Tool;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, InitializeResult, JsonObject, ServerCapabilities,
};
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub static EXTENSION_NAME: &str = "tom";

const MAX_BYTES: usize = 65_536;

pub struct TomClient {
    info: InitializeResult,
}

impl TomClient {
    pub fn new(_context: PlatformExtensionContext) -> Result<Self> {
        Ok(Self {
            info: InitializeResult::new(ServerCapabilities::builder().build()).with_server_info(
                Implementation::new(EXTENSION_NAME.to_string(), "1.0.0".to_string())
                    .with_title("Top Of Mind"),
            ),
        })
    }
}

#[async_trait]
impl PlatformExtension for TomClient {
    async fn list_tools(&self, _session_id: &str) -> Result<Vec<Tool>, Error> {
        Ok(vec![])
    }

    async fn call_tool(
        &self,
        _ctx: &ToolCallContext,
        name: &str,
        _arguments: Option<JsonObject>,
        _cancellation_token: CancellationToken,
    ) -> Result<CallToolResult, Error> {
        Ok(CallToolResult::error(vec![ContentBlock::text(format!(
            "tom has no tools (called: {name})"
        ))]))
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        Some(&self.info)
    }

    async fn get_moim(&self, _session_id: &str) -> Option<String> {
        let mut parts = Vec::new();

        if let Ok(text) = Config::global().get_param::<String>("GOOSE_MOIM_MESSAGE_TEXT") {
            if let Some(text) = validate_moim_content(None, text) {
                parts.push(text);
            }
        }

        if let Ok(path) = Config::global().get_param::<String>("GOOSE_MOIM_MESSAGE_FILE") {
            let expanded = shellexpand::tilde(&path);
            if let Some(content) = read_moim_file(Path::new(expanded.as_ref())) {
                parts.push(content);
            }
        }

        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n"))
        }
    }
}

fn read_moim_file(path: &Path) -> Option<String> {
    let content = crate::providers::private_file::read_private_text_file(path, MAX_BYTES).ok()?;
    validate_moim_content(Some(path), content)
}

fn validate_moim_content(path: Option<&Path>, content: String) -> Option<String> {
    if content.trim().is_empty() || content.len() > MAX_BYTES {
        return None;
    }
    crate::security::prompt_source::PromptSourcePolicy::inspect(path, &content).ok()?;
    Some(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_moim_rejects_secrets_hidden_controls_and_oversize() {
        assert!(validate_moim_content(None, "ordinary reminder".to_string()).is_some());
        assert!(validate_moim_content(
            None,
            "OPENAI_API_KEY=sk-abcdefghijklmnopqrstuvwxyz012345".to_string()
        )
        .is_none());
        assert!(validate_moim_content(None, "visible\u{202e}hidden".to_string()).is_none());
        assert!(validate_moim_content(None, "x".repeat(MAX_BYTES + 1)).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn moim_file_requires_a_private_regular_single_link_file() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("guardrails.md");
        std::fs::write(&source, "private guardrail").unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_moim_file(&source).as_deref(),
            Some("private guardrail")
        );

        let hard_link = directory.path().join("hard-link.md");
        std::fs::hard_link(&source, &hard_link).unwrap();
        assert!(read_moim_file(&source).is_none());
        assert!(read_moim_file(&hard_link).is_none());

        let symbolic_link = directory.path().join("symbolic-link.md");
        std::os::unix::fs::symlink(&source, &symbolic_link).unwrap();
        assert!(read_moim_file(&symbolic_link).is_none());
    }
}
