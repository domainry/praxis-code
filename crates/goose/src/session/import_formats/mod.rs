//! Importers for non-goose session formats.
//!
//! Goose's native session export is a JSON-serialized [`crate::session::Session`].
//! These submodules let users also import sessions exported by other coding
//! agents — currently:
//!
//! - **Claude Code** (`.jsonl` files under `~/.claude/projects/...`)
//! - **Codex** (`.jsonl` rollouts under `~/.codex/sessions/YYYY/MM/DD/...`)
//! - **Pi** (`.jsonl` files under `~/.pi/agent/sessions/...`)
//!
//! The strategy is to convert any supported foreign format into goose's
//! native [`Session`] JSON, then hand it off to the existing
//! `SessionManager::import_session` pipeline.

use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use oi_kit_providers::conversation::token_usage::Usage;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::conversation::Conversation;
use crate::session::Session;

pub mod claude_code;
pub mod codex;
pub mod pi;

/// Session-level fields harvested from a foreign transcript, used to build
/// the goose-native session JSON handed to `SessionManager::import_session`.
pub(crate) struct ImportedSession<'a> {
    pub session_id: &'a str,
    pub working_dir: &'a str,
    pub name: &'a str,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub usage: Usage,
    pub accumulated_cost: Option<f64>,
    pub conversation: Conversation,
}

pub(crate) fn build_session_json(session: ImportedSession) -> Value {
    let usage = serde_json::to_value(session.usage).unwrap();
    let mut obj = Map::new();
    obj.insert("id".into(), json!(session.session_id));
    obj.insert("working_dir".into(), json!(session.working_dir));
    obj.insert("name".into(), json!(session.name));
    obj.insert("user_set_name".into(), json!(false));
    obj.insert("session_type".into(), json!("user"));
    obj.insert("created_at".into(), json!(session.created_at.to_rfc3339()));
    obj.insert("updated_at".into(), json!(session.updated_at.to_rfc3339()));
    obj.insert("extension_data".into(), json!({}));
    obj.insert("usage".into(), usage.clone());
    obj.insert("accumulated_usage".into(), usage);
    obj.insert("accumulated_cost".into(), json!(session.accumulated_cost));
    obj.insert("schedule_id".into(), json!(null));
    obj.insert("recipe".into(), json!(null));
    obj.insert("user_recipe_values".into(), json!(null));
    obj.insert(
        "conversation".into(),
        serde_json::to_value(&session.conversation).unwrap(),
    );
    obj.insert(
        "message_count".into(),
        json!(session.conversation.messages().len()),
    );
    obj.insert("provider_name".into(), json!(null));
    obj.insert("model_config".into(), json!(null));
    obj.insert("goose_mode".into(), json!("auto"));
    obj.insert("archived_at".into(), json!(null));
    obj.insert("project_id".into(), json!(null));
    Value::Object(obj)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    Native,
    ClaudeCode,
    Codex,
    Pi,
}

const MAX_SESSION_IMPORT_BYTES: usize = 64 * 1024 * 1024;

pub(crate) struct ImportedTranscript {
    pub name: String,
    pub conversation: Conversation,
}

#[derive(Deserialize)]
struct ConvertedTranscript {
    name: String,
    conversation: Conversation,
}

pub(crate) fn import_transcript(content: &str, format: ImportFormat) -> Result<ImportedTranscript> {
    if content.is_empty() || content.len() > MAX_SESSION_IMPORT_BYTES {
        return Err(anyhow!("Session import size is invalid"));
    }
    match format {
        ImportFormat::Native => {
            let session: Session = serde_json::from_str(content)
                .map_err(|_| anyhow!("Native session import is invalid"))?;
            let conversation = session
                .conversation
                .ok_or_else(|| anyhow!("Native session import has no conversation"))?;
            Ok(ImportedTranscript {
                name: session.name,
                conversation,
            })
        }
        foreign => {
            let normalized = convert_to_goose_session_json(content, foreign)?;
            let transcript: ConvertedTranscript = serde_json::from_str(&normalized)
                .map_err(|_| anyhow!("Converted session transcript is invalid"))?;
            Ok(ImportedTranscript {
                name: transcript.name,
                conversation: transcript.conversation,
            })
        }
    }
}

pub(crate) fn parse_json_lines(content: &str) -> Result<Vec<Value>> {
    let lines = content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str::<Value>(line)
                .map_err(|_| anyhow!("Session import contains invalid JSON"))
        })
        .collect::<Result<Vec<_>>>()?;
    if lines.is_empty() {
        return Err(anyhow!("Session import is empty"));
    }
    if lines.iter().any(|line| !line.is_object()) {
        return Err(anyhow!("Session import lines must be JSON objects"));
    }
    Ok(lines)
}

/// Convert any supported foreign format to a goose-native session JSON string.
pub fn convert_to_goose_session_json(content: &str, format: ImportFormat) -> Result<String> {
    if content.is_empty() || content.len() > MAX_SESSION_IMPORT_BYTES {
        return Err(anyhow!("Session import size is invalid"));
    }
    match format {
        ImportFormat::Native => Ok(content.to_string()),
        ImportFormat::ClaudeCode => claude_code::convert(content),
        ImportFormat::Codex => codex::convert(content),
        ImportFormat::Pi => pi::convert(content),
    }
}

/// Squeeze a string down to a short session-name candidate: take the first
/// non-empty line and cap it at ~80 chars.
pub(crate) fn summarize_first_line(s: &str) -> String {
    let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or(s).trim();
    if line.chars().count() <= 80 {
        line.to_string()
    } else {
        let truncated: String = line.chars().take(77).collect();
        format!("{}...", truncated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_format_does_not_reinterpret_json_lines() {
        let claude = r#"{"type":"user","sessionId":"s","message":{"content":"hi"}}"#;
        assert_eq!(
            convert_to_goose_session_json(claude, ImportFormat::Native).unwrap(),
            claude
        );
        assert!(convert_to_goose_session_json(claude, ImportFormat::Codex).is_err());
        assert!(convert_to_goose_session_json(claude, ImportFormat::Pi).is_err());
    }

    #[test]
    fn json_lines_reject_malformed_or_mixed_records() {
        let malformed = "{\"type\":\"user\",\"sessionId\":\"s\"}\nnot-json";
        assert!(convert_to_goose_session_json(malformed, ImportFormat::ClaudeCode).is_err());

        let mixed = concat!(
            "{\"type\":\"user\",\"sessionId\":\"s1\"}\n",
            "{\"type\":\"assistant\",\"sessionId\":\"s2\"}"
        );
        assert!(convert_to_goose_session_json(mixed, ImportFormat::ClaudeCode).is_err());
    }

    #[test]
    fn foreign_headers_are_current_and_mandatory() {
        let old_pi = r#"{"type":"session","id":"s","cwd":"/tmp"}"#;
        assert!(convert_to_goose_session_json(old_pi, ImportFormat::Pi).is_err());

        let codex_without_header = r#"{"type":"response_item","payload":{}}"#;
        assert!(convert_to_goose_session_json(codex_without_header, ImportFormat::Codex).is_err());
    }

    #[test]
    fn native_import_requires_current_session_fields() {
        let mut session = Session {
            name: "Current".to_string(),
            conversation: Some(Conversation::new_unvalidated(Vec::new())),
            ..Session::default()
        };
        let current = serde_json::to_string(&session).unwrap();
        let imported = import_transcript(&current, ImportFormat::Native).unwrap();
        assert_eq!(imported.name, "Current");

        let mut legacy = serde_json::to_value(&session).unwrap();
        let object = legacy.as_object_mut().unwrap();
        let name = object.remove("name").unwrap();
        object.insert("description".to_string(), name);
        assert!(import_transcript(&legacy.to_string(), ImportFormat::Native).is_err());

        session.conversation = None;
        assert!(import_transcript(
            &serde_json::to_string(&session).unwrap(),
            ImportFormat::Native
        )
        .is_err());
    }
}
