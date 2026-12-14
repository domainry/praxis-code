use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag, TagEnd};
use serde_json::Value;
use url::{ParseError, Url};

use crate::session::session_manager::Session;

const TEMPLATE_HTML: &str = include_str!("template.html");
const TEMPLATE_CSS: &str = include_str!("template.css");
const TEMPLATE_JS: &str = include_str!("template.js");
const RENDERED_MARKDOWN_FIELD: &str = "_praxis_rendered_markdown";

/// Render a session to a self-contained HTML file.
///
/// The session is serialized to JSON, base64-encoded, and embedded in the
/// template. Markdown is rendered and sanitized before the browser receives
/// the document; the embedded script only handles local presentation state.
pub fn export_session_to_html(session: &Session) -> anyhow::Result<String> {
    let mut session_value = serde_json::to_value(session)?;
    attach_rendered_markdown(&mut session_value);
    let session_json = serde_json::to_string(&session_value)?;
    let session_base64 = STANDARD.encode(session_json.as_bytes());
    let csp_nonce = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 18]>());

    let html = TEMPLATE_HTML
        .replace("{{CSS}}", TEMPLATE_CSS)
        .replace("{{JS}}", TEMPLATE_JS)
        .replace("{{CSP_NONCE}}", &csp_nonce)
        .replace("{{SESSION_DATA}}", &session_base64);

    Ok(html)
}

fn attach_rendered_markdown(value: &mut Value) {
    match value {
        Value::Array(values) => {
            for value in values {
                attach_rendered_markdown(value);
            }
        }
        Value::Object(fields) => {
            let rendered = (fields.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| fields.get("text").and_then(Value::as_str))
                .flatten()
                .map(render_markdown);
            if let Some(rendered) = rendered {
                fields.insert(RENDERED_MARKDOWN_FIELD.to_string(), Value::String(rendered));
            }
            for value in fields.values_mut() {
                attach_rendered_markdown(value);
            }
        }
        _ => {}
    }
}

fn render_markdown(source: &str) -> String {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let events = Parser::new_ext(source, options).map(sanitize_markdown_event);
    let mut rendered = String::new();
    html::push_html(&mut rendered, events);
    rendered
}

fn sanitize_markdown_event(event: Event<'_>) -> Event<'_> {
    match event {
        Event::Html(value) | Event::InlineHtml(value) => Event::Text(value),
        Event::SoftBreak => Event::HardBreak,
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: safe_markdown_destination(dest_url),
            title,
            id,
        }),
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: safe_markdown_destination(dest_url),
            title,
            id,
        }),
        Event::End(TagEnd::Image) => Event::End(TagEnd::Link),
        event => event,
    }
}

fn safe_markdown_destination(destination: CowStr<'_>) -> CowStr<'_> {
    let value = destination.as_ref();
    let has_forbidden_character = value.chars().any(char::is_control) || value.contains('\\');
    if value.is_empty()
        || value != value.trim()
        || value.starts_with("//")
        || has_forbidden_character
    {
        return CowStr::Borrowed("#");
    }

    match Url::parse(value) {
        Ok(url) => {
            let permitted_scheme = matches!(url.scheme(), "http" | "https" | "mailto");
            let no_credentials = url.username().is_empty() && url.password().is_none();
            if permitted_scheme && no_credentials {
                destination
            } else {
                CowStr::Borrowed("#")
            }
        }
        Err(ParseError::RelativeUrlWithoutBase) => destination,
        Err(_) => CowStr::Borrowed("#"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::message::Message;
    use crate::conversation::Conversation;
    use crate::session::session_manager::SessionType;
    use base64::Engine;
    use chrono::Utc;
    use std::path::PathBuf;

    fn sample_session() -> Session {
        let conversation = Conversation::new_unvalidated(vec![
            Message::user().with_text("hello"),
            Message::assistant().with_text("hi there"),
        ]);
        Session {
            id: "20260910_1".to_string(),
            working_dir: PathBuf::from("/tmp/proj"),
            name: "Greeting".to_string(),
            user_set_name: false,
            session_type: SessionType::User,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            extension_data: Default::default(),
            usage: Default::default(),
            accumulated_usage: Default::default(),
            accumulated_cost: Some(0.01),
            schedule_id: None,
            recipe: None,
            user_recipe_values: None,
            conversation: Some(conversation),
            message_count: 2,
            last_message_at: None,
            provider_name: Some("databricks".to_string()),
            model_config: None,
            goose_mode: Default::default(),
            archived_at: None,
            project_id: None,
            parent_session_id: None,
            last_message_snippet: None,
            ..Default::default()
        }
    }

    #[test]
    fn embeds_session_json_as_base64() {
        let session = sample_session();
        let html = export_session_to_html(&session).unwrap();

        assert!(html.contains("<script id=\"session-data\""));
        assert!(!html.contains("{{SESSION_DATA}}"));
        assert!(!html.contains("{{CSS}}"));
        assert!(!html.contains("{{JS}}"));
        assert!(!html.contains("{{CSP_NONCE}}"));

        let (_, session_data) = html.split_once("application/json\">").unwrap();
        let (session_base64, _) = session_data.split_once("</script>").unwrap();
        let decoded = STANDARD.decode(session_base64).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(value["id"], "20260910_1");
        assert_eq!(value["conversation"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn renders_markdown_without_executable_user_html() {
        let source = "**safe** <img src=x onerror=alert(1)> [unsafe](javascript:alert(1))";
        let mut session = sample_session();
        session.conversation = Some(Conversation::new_unvalidated(vec![
            Message::user().with_text(source)
        ]));

        let html = export_session_to_html(&session).unwrap();
        let (_, session_data) = html.split_once("application/json\">").unwrap();
        let (session_base64, _) = session_data.split_once("</script>").unwrap();
        let decoded = STANDARD.decode(session_base64).unwrap();
        let value: Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(value["conversation"][0]["content"][0]["text"], source);
        let rendered = value["conversation"][0]["content"][0][RENDERED_MARKDOWN_FIELD]
            .as_str()
            .unwrap();

        assert!(rendered.contains("<strong>safe</strong>"));
        assert!(rendered.contains("&lt;img src=x onerror=alert(1)&gt;"));
        assert!(rendered.contains("href=\"#\""));
        assert!(!rendered.contains("javascript:"));
        assert!(html.contains("Content-Security-Policy"));
        assert!(html.contains("script-src 'nonce-"));
        assert!(!html.contains("script-src 'unsafe-inline'"));
        assert!(!html.contains("marked v"));
        assert!(!html.contains("highlight.js"));
    }

    #[test]
    fn html_export_has_no_vendored_executable_dependencies() {
        let vendor =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/session/export_html/vendor");
        assert!(
            !vendor.exists(),
            "vendored browser runtime restored at {}",
            vendor.display()
        );
    }
}
