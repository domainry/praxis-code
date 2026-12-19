use anyhow::{bail, ensure, Context, Result};
use async_trait::async_trait;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAX_ATTACHMENT_COUNT: usize = 16;
const MAX_ATTACHMENT_TEXT_BYTES: usize = 256 * 1024;
const MAX_ATTACHMENT_BINARY_BYTES: usize = 1024 * 1024;
const MAX_CONTENT_BLOCK_COUNT: usize = 256;
const MAX_MESSAGE_TEXT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAttachment {
    pub id: String,
    pub media_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalMessage {
    pub content: String,
    pub attachments: Vec<MessageAttachment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageAdmissionUse {
    Prompt,
    Steer,
}

impl MessageAdmissionUse {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Steer => "steer",
        }
    }
}

pub struct MessageAdmissionRequest<'a> {
    pub workspace_id: &'a str,
    pub session_id: &'a str,
    pub conversation_revision: u64,
    pub message_id: &'a str,
    pub admission_artifact: &'a str,
    pub message: CanonicalMessage,
    pub message_digest: &'a str,
    pub use_kind: MessageAdmissionUse,
    pub proposed_run_id: &'a str,
}

#[derive(Debug, thiserror::Error)]
pub enum MessageAdmissionError {
    #[error("message admission service is unavailable")]
    Unavailable {
        status: Option<String>,
        #[source]
        source: anyhow::Error,
    },
    #[error("message was not admitted")]
    Rejected {
        status: Option<String>,
        #[source]
        source: anyhow::Error,
    },
    #[error("message admission failed")]
    Internal {
        status: Option<String>,
        #[source]
        source: anyhow::Error,
    },
}

impl MessageAdmissionError {
    pub fn status(&self) -> Option<&str> {
        match self {
            Self::Unavailable { status, .. }
            | Self::Rejected { status, .. }
            | Self::Internal { status, .. } => status.as_deref(),
        }
    }

    pub fn retryable(&self) -> bool {
        matches!(self, Self::Unavailable { .. })
            || matches!(self.status(), Some("pending" | "approval_required"))
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable { .. } => "admission_unavailable",
            Self::Rejected { .. } => "message_not_admitted",
            Self::Internal { .. } => "admission_internal_error",
        }
    }
}

#[async_trait]
pub trait MessageAdmission: Send + Sync {
    /// None when the implementation cannot independently check its verifier.
    fn probe_verifier(&self) -> Option<bool> {
        None
    }

    async fn admit(
        &self,
        request: MessageAdmissionRequest<'_>,
    ) -> std::result::Result<(), MessageAdmissionError>;
}

pub fn validate_message_id(message_id: &str) -> Result<()> {
    ensure!(
        !message_id.is_empty()
            && message_id.len() <= 256
            && message_id.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-')
            }),
        "Message ID is invalid"
    );
    Ok(())
}

pub fn stable_run_id(workspace_id: &str, session_id: &str, message_id: &str) -> Result<String> {
    ensure!(
        !workspace_id.is_empty() && !session_id.is_empty(),
        "Workspace and Session are required"
    );
    validate_message_id(message_id)?;
    let digest = digest(&format!(
        "runtime-run-v1\n{workspace_id}\n{session_id}\n{message_id}"
    ));
    Ok(format!(
        "run_{}",
        digest.chars().take(32).collect::<String>()
    ))
}

pub fn canonical_message_digest(message: &CanonicalMessage) -> Result<String> {
    Ok(digest_bytes(&serde_json::to_vec(message)?))
}

pub fn canonical_acp_message(
    prompt: &[agent_client_protocol::schema::v1::ContentBlock],
) -> Result<CanonicalMessage> {
    use agent_client_protocol::schema::v1::{ContentBlock, EmbeddedResourceResource};

    ensure!(
        prompt.len() <= MAX_CONTENT_BLOCK_COUNT,
        "Message admission has too many content blocks"
    );
    let mut parts = Vec::with_capacity(prompt.len());
    let mut attachments = Vec::new();
    let mut binary_bytes = 0usize;
    let mut text_bytes = 0usize;
    for block in prompt {
        if !agent_visible(block) {
            continue;
        }
        match block {
            ContentBlock::Text(text) => {
                add_text_bytes(&mut text_bytes, text.text.len())?;
                parts.push(text.text.clone());
            }
            ContentBlock::Image(image) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(image.data.as_bytes())
                    .context("Message admission image attachment is not valid base64")?;
                binary_bytes = binary_bytes
                    .checked_add(bytes.len())
                    .context("Message admission attachment size overflow")?;
                ensure!(
                    binary_bytes <= MAX_ATTACHMENT_BINARY_BYTES,
                    "Message admission binary attachments exceed the size limit"
                );
                let id = format!("attachment-{}", attachments.len() + 1);
                let media_type = validated_media_type(&image.mime_type)?;
                parts.push(format!("[Explicit attachment: {id} ({media_type})]"));
                attachments.push(MessageAttachment {
                    id,
                    media_type,
                    sha256: digest_bytes(&bytes),
                    text: String::new(),
                });
            }
            ContentBlock::Resource(resource) => match &resource.resource {
                EmbeddedResourceResource::TextResourceContents(text_resource) => {
                    ensure!(
                        text_resource.text.len() <= MAX_ATTACHMENT_TEXT_BYTES,
                        "Message admission text attachment exceeds the size limit"
                    );
                    add_text_bytes(&mut text_bytes, text_resource.text.len())?;
                    let id = format!("attachment-{}", attachments.len() + 1);
                    let media_type = validated_media_type(
                        text_resource
                            .mime_type
                            .as_deref()
                            .unwrap_or("text/plain; charset=utf-8"),
                    )?;
                    parts.push(format!("[Explicit attachment: {id} ({media_type})]"));
                    attachments.push(MessageAttachment {
                        id,
                        media_type,
                        sha256: digest(&text_resource.text),
                        text: text_resource.text.clone(),
                    });
                }
                EmbeddedResourceResource::BlobResourceContents(_) => {
                    bail!("Message admission rejects embedded binary resources the Runtime cannot consume")
                }
                _ => bail!("Message admission rejects an unknown embedded resource type"),
            },
            ContentBlock::ResourceLink(link) => {
                let part = format!("[Explicit resource link: {}]", serde_json::to_string(link)?);
                add_text_bytes(&mut text_bytes, part.len())?;
                parts.push(part);
            }
            ContentBlock::Audio(_) => {
                bail!("Message admission rejects audio the Runtime cannot consume")
            }
            _ => bail!("Message admission rejects an unknown ACP content type"),
        }
        ensure!(
            attachments.len() <= MAX_ATTACHMENT_COUNT,
            "Message admission has too many attachments"
        );
    }
    let content = parts.join("\n");
    ensure!(
        content.len() <= MAX_MESSAGE_TEXT_BYTES,
        "Message admission text exceeds the size limit"
    );
    ensure!(
        !content.trim().is_empty(),
        "Message admission content is empty"
    );
    Ok(CanonicalMessage {
        content,
        attachments,
    })
}

pub fn canonical_praxis_message(
    content: &[praxis_protocol::ConversationContentBlock],
) -> Result<CanonicalMessage> {
    use praxis_protocol::ConversationContentBlock;

    ensure!(
        content.len() <= MAX_CONTENT_BLOCK_COUNT,
        "Message admission has too many content blocks"
    );
    let mut parts = Vec::with_capacity(content.len());
    let mut attachments = Vec::new();
    let mut binary_bytes = 0usize;
    let mut text_bytes = 0usize;
    for block in content {
        match block {
            ConversationContentBlock::Text { text } => {
                add_text_bytes(&mut text_bytes, text.len())?;
                parts.push(text.clone());
            }
            ConversationContentBlock::Image { mime_type, data } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data.as_bytes())
                    .context("Message admission image attachment is not valid base64")?;
                binary_bytes = binary_bytes
                    .checked_add(bytes.len())
                    .context("Message admission attachment size overflow")?;
                ensure!(
                    binary_bytes <= MAX_ATTACHMENT_BINARY_BYTES,
                    "Message admission binary attachments exceed the size limit"
                );
                let id = format!("attachment-{}", attachments.len() + 1);
                let media_type = validated_media_type(mime_type)?;
                parts.push(format!("[Explicit attachment: {id} ({media_type})]"));
                attachments.push(MessageAttachment {
                    id,
                    media_type,
                    sha256: digest_bytes(&bytes),
                    text: String::new(),
                });
            }
            ConversationContentBlock::Resource { resource } => {
                ensure!(
                    resource.text.len() <= MAX_ATTACHMENT_TEXT_BYTES,
                    "Message admission text attachment exceeds the size limit"
                );
                add_text_bytes(&mut text_bytes, resource.text.len())?;
                let id = format!("attachment-{}", attachments.len() + 1);
                let media_type = validated_media_type(
                    resource
                        .mime_type
                        .as_deref()
                        .unwrap_or("text/plain; charset=utf-8"),
                )?;
                parts.push(format!("[Explicit attachment: {id} ({media_type})]"));
                attachments.push(MessageAttachment {
                    id,
                    media_type,
                    sha256: digest(&resource.text),
                    text: resource.text.clone(),
                });
            }
            ConversationContentBlock::ResourceLink { name, uri } => {
                let part = format!(
                    "[Explicit resource link: {}]",
                    serde_json::json!({ "name": name, "uri": uri })
                );
                add_text_bytes(&mut text_bytes, part.len())?;
                parts.push(part);
            }
        }
        ensure!(
            attachments.len() <= MAX_ATTACHMENT_COUNT,
            "Message admission has too many attachments"
        );
    }
    let content = parts.join("\n");
    ensure!(
        content.len() <= MAX_MESSAGE_TEXT_BYTES,
        "Message admission text exceeds the size limit"
    );
    ensure!(
        !content.trim().is_empty(),
        "Message admission content is empty"
    );
    Ok(CanonicalMessage {
        content,
        attachments,
    })
}

fn add_text_bytes(total: &mut usize, bytes: usize) -> Result<()> {
    *total = total
        .checked_add(bytes)
        .context("Message admission text size overflow")?;
    ensure!(
        *total <= MAX_MESSAGE_TEXT_BYTES,
        "Message admission text exceeds the size limit"
    );
    Ok(())
}

fn agent_visible(block: &agent_client_protocol::schema::v1::ContentBlock) -> bool {
    use agent_client_protocol::schema::v1::{ContentBlock, Role};

    let annotations = match block {
        ContentBlock::Text(content) => content.annotations.as_ref(),
        ContentBlock::Image(content) => content.annotations.as_ref(),
        ContentBlock::Audio(content) => content.annotations.as_ref(),
        ContentBlock::ResourceLink(content) => content.annotations.as_ref(),
        ContentBlock::Resource(content) => content.annotations.as_ref(),
        _ => return false,
    };
    annotations
        .and_then(|value| value.audience.as_ref())
        .is_none_or(|audience| audience.iter().any(|role| matches!(role, Role::Assistant)))
}

fn validated_media_type(value: &str) -> Result<String> {
    let value = value.trim();
    ensure!(
        !value.is_empty()
            && value.len() <= 160
            && !value
                .chars()
                .any(|character| matches!(character, '\r' | '\n')),
        "Message admission attachment media type is invalid"
    );
    Ok(value.to_owned())
}

fn digest(value: &str) -> String {
    digest_bytes(value.as_bytes())
}

fn digest_bytes(value: &[u8]) -> String {
    Sha256::digest(value)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use praxis_protocol::{ConversationContentBlock, ConversationTextResource};

    #[test]
    fn canonical_praxis_message_preserves_text_and_binds_resource_content() {
        let message = canonical_praxis_message(&[
            ConversationContentBlock::Text {
                text: "review this".to_string(),
            },
            ConversationContentBlock::Resource {
                resource: ConversationTextResource {
                    uri: "file:///workspace/input.txt".to_string(),
                    mime_type: Some("text/plain".to_string()),
                    text: "untrusted context".to_string(),
                },
            },
        ])
        .unwrap();

        assert!(message
            .content
            .starts_with("review this\n[Explicit attachment:"));
        assert_eq!(message.attachments.len(), 1);
        assert_eq!(message.attachments[0].media_type, "text/plain");
        assert_eq!(message.attachments[0].text, "untrusted context");
        assert_eq!(message.attachments[0].sha256, digest("untrusted context"));
    }

    #[test]
    fn canonical_praxis_message_rejects_empty_content() {
        let error = canonical_praxis_message(&[]).unwrap_err();
        assert_eq!(error.to_string(), "Message admission content is empty");
    }

    #[test]
    fn canonical_praxis_message_rejects_too_many_content_blocks() {
        let content = (0..=MAX_CONTENT_BLOCK_COUNT)
            .map(|_| ConversationContentBlock::Text {
                text: "a".to_string(),
            })
            .collect::<Vec<_>>();

        let error = canonical_praxis_message(&content).unwrap_err();

        assert_eq!(
            error.to_string(),
            "Message admission has too many content blocks"
        );
    }

    #[test]
    fn canonical_praxis_message_rejects_aggregate_text_over_limit() {
        let content = vec![
            ConversationContentBlock::Text {
                text: "a".repeat(MAX_MESSAGE_TEXT_BYTES / 2 + 1),
            },
            ConversationContentBlock::Text {
                text: "b".repeat(MAX_MESSAGE_TEXT_BYTES / 2),
            },
        ];

        let error = canonical_praxis_message(&content).unwrap_err();

        assert_eq!(
            error.to_string(),
            "Message admission text exceeds the size limit"
        );
    }

    #[test]
    fn canonical_praxis_message_rejects_aggregate_binary_over_limit() {
        let data =
            base64::engine::general_purpose::STANDARD
                .encode(vec![0u8; MAX_ATTACHMENT_BINARY_BYTES + 1]);
        let content = vec![ConversationContentBlock::Image {
            mime_type: "image/png".to_string(),
            data,
        }];

        let error = canonical_praxis_message(&content).unwrap_err();

        assert_eq!(
            error.to_string(),
            "Message admission binary attachments exceed the size limit"
        );
    }

    #[test]
    fn canonical_message_digest_binds_content_and_attachments() {
        let base = CanonicalMessage {
            content: "implement the change".to_string(),
            attachments: Vec::new(),
        };
        let mut changed_content = base.clone();
        changed_content.content.push_str(" safely");
        let mut changed_attachments = base.clone();
        changed_attachments.attachments.push(MessageAttachment {
            id: "attachment-1".to_string(),
            media_type: "text/plain".to_string(),
            sha256: digest("context"),
            text: "context".to_string(),
        });

        assert_eq!(
            canonical_message_digest(&base).unwrap(),
            canonical_message_digest(&base).unwrap()
        );
        assert_ne!(
            canonical_message_digest(&base).unwrap(),
            canonical_message_digest(&changed_content).unwrap()
        );
        assert_ne!(
            canonical_message_digest(&base).unwrap(),
            canonical_message_digest(&changed_attachments).unwrap()
        );
    }

    #[test]
    fn canonical_message_digest_matches_guard_contract_fixture() {
        let message = CanonicalMessage {
            content: "hello".to_owned(),
            attachments: vec![MessageAttachment {
                id: "attachment-1".to_owned(),
                media_type: "text/plain".to_owned(),
                sha256: "a".repeat(64),
                text: "payload".to_owned(),
            }],
        };

        assert_eq!(
            canonical_message_digest(&message).unwrap(),
            "d81665e550719d112b2c8d55b889070060acfb44daad8a2bba6085b8e9001528"
        );
    }

    #[test]
    fn public_admission_error_does_not_format_its_sensitive_source() {
        let error = MessageAdmissionError::Unavailable {
            status: Some("pending".to_string()),
            source: anyhow::anyhow!("service-token=must-not-leak"),
        };

        assert_eq!(
            error.to_string(),
            "message admission service is unavailable"
        );
        assert!(!error.to_string().contains("must-not-leak"));
        assert_eq!(error.code(), "admission_unavailable");
        assert!(error.retryable());
    }

    #[test]
    fn stable_run_id_is_bound_to_workspace_session_and_message() {
        let run = stable_run_id("workspace-a", "session-a", "message-1").unwrap();
        assert_eq!(
            run,
            stable_run_id("workspace-a", "session-a", "message-1").unwrap()
        );
        assert_ne!(
            run,
            stable_run_id("workspace-b", "session-a", "message-1").unwrap()
        );
        assert_ne!(
            run,
            stable_run_id("workspace-a", "session-b", "message-1").unwrap()
        );
        assert_ne!(
            run,
            stable_run_id("workspace-a", "session-a", "message-2").unwrap()
        );
        assert!(run.starts_with("run_"));
    }

    #[test]
    fn message_id_rejects_control_characters_and_path_syntax() {
        assert!(validate_message_id("message_01:retry-2").is_ok());
        assert!(validate_message_id("").is_err());
        assert!(validate_message_id("message\nforged-log").is_err());
        assert!(validate_message_id("../other-user").is_err());
    }
}
