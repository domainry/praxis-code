use crate::agents::tool_snapshot::ToolSnapshot;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use tracing::warn;

use super::resource::McpAppResource;

const MAX_MCP_APP_HTML_BYTES: usize = 2 * 1024 * 1024;
const MAX_MCP_APP_PRD_BYTES: usize = 256 * 1024;
const MAX_MCP_APP_DESCRIPTION_BYTES: usize = 4096;
const MAX_MCP_APP_SERVERS: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppDocumentMetadata {
    #[serde(rename = "@context")]
    context: String,
    #[serde(rename = "@type")]
    kind: String,
    name: String,
    description: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    resizable: Option<bool>,
    #[serde(rename = "mcpServers", default)]
    mcp_servers: Vec<String>,
}

fn valid_app_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
}

fn valid_server_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn valid_plain_text(value: &str, maximum_bytes: usize) -> bool {
    value.len() <= maximum_bytes
        && !value
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
}

fn valid_window_dimension(value: Option<u32>) -> bool {
    value.is_none_or(|value| (100..=4096).contains(&value))
}

fn valid_ui_resource_uri(value: &str) -> bool {
    if value.is_empty() || value.len() > 2048 || value.chars().any(char::is_control) {
        return false;
    }
    let Ok(parsed) = url::Url::parse(value) else {
        return false;
    };
    parsed.scheme() == "ui"
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowProps {
    pub width: u32,
    pub height: u32,
    pub resizable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GooseApp {
    #[serde(flatten)]
    pub resource: McpAppResource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<String>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub window_props: Option<WindowProps>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prd: Option<String>,
    /// Whether this app can be deleted by the user (i.e. not a bundled default).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deletable: bool,
}

impl GooseApp {
    const METADATA_SCRIPT_TYPE: &'static str = "application/ld+json";
    const PRD_SCRIPT_TYPE: &'static str = "application/x-goose-prd";
    const GOOSE_APP_TYPE: &'static str = "GooseApp";
    const GOOSE_SCHEMA_CONTEXT: &'static str = "urn:goose.ai:schema";

    pub fn from_html(html: &str) -> Result<Self, String> {
        use regex::Regex;

        if html.len() > MAX_MCP_APP_HTML_BYTES {
            return Err("App document exceeds its size limit".to_string());
        }
        crate::security::prompt_source::PromptSourcePolicy::inspect(None, html)
            .map_err(|_| "App document contains unsafe content".to_string())?;

        let metadata_re = Regex::new(&format!(
            r#"(?s)<script type="{}"[^>]*>\s*(.*?)\s*</script>"#,
            regex::escape(Self::METADATA_SCRIPT_TYPE)
        ))
        .map_err(|e| format!("Regex error: {}", e))?;

        let prd_re = Regex::new(&format!(
            r#"(?s)<script type="{}"[^>]*>\s*(.*?)\s*</script>"#,
            regex::escape(Self::PRD_SCRIPT_TYPE)
        ))
        .map_err(|e| format!("Regex error: {}", e))?;

        let mut metadata_captures = metadata_re.captures_iter(html);
        let metadata_capture = metadata_captures
            .next()
            .and_then(|capture| capture.get(1))
            .ok_or_else(|| "App document has no metadata".to_string())?;
        if metadata_captures.next().is_some() {
            return Err("App document has duplicate metadata".to_string());
        }
        let metadata: AppDocumentMetadata = serde_json::from_str(metadata_capture.as_str())
            .map_err(|_| "App metadata is invalid".to_string())?;
        if metadata.context != Self::GOOSE_SCHEMA_CONTEXT || metadata.kind != Self::GOOSE_APP_TYPE {
            return Err("App metadata identity is invalid".to_string());
        }
        if !valid_app_name(&metadata.name)
            || metadata
                .description
                .as_deref()
                .is_some_and(|value| !valid_plain_text(value, MAX_MCP_APP_DESCRIPTION_BYTES))
            || metadata.mcp_servers.len() > MAX_MCP_APP_SERVERS
            || metadata
                .mcp_servers
                .iter()
                .any(|server| !valid_server_name(server))
            || !valid_window_dimension(metadata.width)
            || !valid_window_dimension(metadata.height)
        {
            return Err("App metadata fields are invalid".to_string());
        }

        let name = metadata.name;
        let description = metadata.description;
        let width = metadata.width;
        let height = metadata.height;
        let resizable = metadata.resizable;

        let window_props = if width.is_some() || height.is_some() || resizable.is_some() {
            Some(WindowProps {
                width: width.unwrap_or(800),
                height: height.unwrap_or(600),
                resizable: resizable.unwrap_or(true),
            })
        } else {
            None
        };

        let mcp_servers = metadata.mcp_servers;

        let mut prd_captures = prd_re.captures_iter(html);
        let prd = prd_captures
            .next()
            .and_then(|capture| capture.get(1))
            .map(|value| value.as_str().trim().to_string());
        if prd_captures.next().is_some()
            || prd
                .as_deref()
                .is_some_and(|value| !valid_plain_text(value, MAX_MCP_APP_PRD_BYTES))
        {
            return Err("App product description is invalid".to_string());
        }

        let clean_html = metadata_re.replace(html, "");
        let clean_html = prd_re.replace(&clean_html, "").to_string();

        Ok(GooseApp {
            resource: McpAppResource {
                uri: format!("ui://apps/{}", name),
                name,
                description,
                mime_type: "text/html;profile=mcp-app".to_string(),
                text: Some(clean_html),
                blob: None,
                meta: None,
            },
            mcp_servers,
            window_props,
            prd,
            deletable: false,
        })
    }

    pub fn to_html(&self) -> Result<String, String> {
        let html = self
            .resource
            .text
            .as_ref()
            .ok_or("App has no HTML content")?;

        let mut metadata = serde_json::json!({
            "@context": Self::GOOSE_SCHEMA_CONTEXT,
            "@type": Self::GOOSE_APP_TYPE,
            "name": self.resource.name,
        });

        if let Some(ref desc) = self.resource.description {
            metadata["description"] = serde_json::json!(desc);
        }

        if let Some(ref props) = self.window_props {
            metadata["width"] = serde_json::json!(props.width);
            metadata["height"] = serde_json::json!(props.height);
            metadata["resizable"] = serde_json::json!(props.resizable);
        }

        if !self.mcp_servers.is_empty() {
            metadata["mcpServers"] = serde_json::json!(self.mcp_servers);
        }

        let metadata_json = serde_json::to_string_pretty(&metadata)
            .map_err(|e| format!("Failed to serialize metadata: {}", e))?;

        let metadata_script = format!(
            "  <script type=\"{}\">\n{}\n  </script>",
            Self::METADATA_SCRIPT_TYPE,
            metadata_json
        );

        let prd_script = if let Some(ref prd) = self.prd {
            if !prd.is_empty() {
                format!(
                    "  <script type=\"{}\">\n{}\n  </script>",
                    Self::PRD_SCRIPT_TYPE,
                    prd
                )
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        let scripts = if prd_script.is_empty() {
            format!("{}\n", metadata_script)
        } else {
            format!("{}\n{}\n", metadata_script, prd_script)
        };

        let result = if let Some(head_pos) = html.find("</head>") {
            let mut result = html.clone();
            result.insert_str(head_pos, &scripts);
            result
        } else if let Some(html_pos) = html.find("<html") {
            let after_html = html
                .get(html_pos..)
                .and_then(|s| s.find('>'))
                .map(|p| html_pos + p + 1);
            if let Some(pos) = after_html {
                let mut result = html.clone();
                result.insert_str(pos, &format!("\n<head>\n{}</head>", scripts));
                result
            } else {
                format!("<head>\n{}</head>\n{}", scripts, html)
            }
        } else {
            format!(
                "<html>\n<head>\n{}</head>\n<body>\n{}\n</body>\n</html>",
                scripts, html
            )
        };

        Ok(result)
    }
}

pub async fn fetch_mcp_apps(lease: &ToolSnapshot) -> Vec<GooseApp> {
    let mut apps = Vec::new();

    for (extension_name, resource) in lease.ui_resources().await {
        if !valid_ui_resource_uri(&resource.uri)
            || !valid_plain_text(&resource.name, 256)
            || resource
                .description
                .as_deref()
                .is_some_and(|value| !valid_plain_text(value, MAX_MCP_APP_DESCRIPTION_BYTES))
            || crate::security::prompt_source::PromptSourcePolicy::inspect(None, &resource.name)
                .is_err()
        {
            warn!("Rejected invalid MCP App resource descriptor");
            continue;
        }
        match lease
            .read_resource(&resource.uri, &extension_name, CancellationToken::default())
            .await
        {
            Ok(read_result) => {
                let mut html = String::new();
                for content in read_result.contents {
                    if let rmcp::model::ResourceContents::TextResourceContents { text, .. } =
                        content
                    {
                        html = text;
                        break;
                    }
                }

                if !html.is_empty() {
                    if html.len() > MAX_MCP_APP_HTML_BYTES
                        || crate::security::prompt_source::PromptSourcePolicy::inspect(None, &html)
                            .is_err()
                    {
                        warn!("Rejected unsafe MCP App resource");
                        continue;
                    }
                    let mcp_resource = McpAppResource {
                        uri: resource.uri.clone(),
                        name: resource.name.clone(),
                        description: resource.description.clone(),
                        mime_type: "text/html;profile=mcp-app".to_string(),
                        text: Some(html),
                        blob: None,
                        meta: None,
                    };

                    let window_props =
                        match resource.meta.as_ref().and_then(|meta| meta.get("window")) {
                            Some(serde_json::Value::Object(window)) => {
                                let width = window
                                    .get("width")
                                    .and_then(serde_json::Value::as_u64)
                                    .and_then(|value| u32::try_from(value).ok());
                                let height = window
                                    .get("height")
                                    .and_then(serde_json::Value::as_u64)
                                    .and_then(|value| u32::try_from(value).ok());
                                let resizable =
                                    window.get("resizable").and_then(serde_json::Value::as_bool);
                                let (Some(width), Some(height), Some(resizable)) =
                                    (width, height, resizable)
                                else {
                                    warn!("Rejected invalid MCP App window metadata");
                                    continue;
                                };
                                if !valid_window_dimension(Some(width))
                                    || !valid_window_dimension(Some(height))
                                {
                                    warn!("Rejected invalid MCP App window metadata");
                                    continue;
                                }
                                Some(WindowProps {
                                    width,
                                    height,
                                    resizable,
                                })
                            }
                            Some(_) => {
                                warn!("Rejected invalid MCP App window metadata");
                                continue;
                            }
                            None => Some(WindowProps {
                                width: 800,
                                height: 600,
                                resizable: true,
                            }),
                        };

                    let app = GooseApp {
                        resource: mcp_resource,
                        mcp_servers: vec![extension_name],
                        window_props,
                        prd: None,
                        deletable: false,
                    };

                    apps.push(app);
                }
            }
            Err(_) => {
                warn!("Failed to read MCP App resource");
            }
        }
    }

    apps
}

#[cfg(test)]
mod tests {
    use super::{GooseApp, MAX_MCP_APP_HTML_BYTES};

    fn document(metadata: &str, body: &str) -> String {
        format!(
            r#"<!doctype html><html><head><script type="application/ld+json">{metadata}</script></head><body>{body}</body></html>"#
        )
    }

    #[test]
    fn parses_one_strict_bounded_app_document() {
        let html = document(
            r#"{"@context":"urn:goose.ai:schema","@type":"GooseApp","name":"safe-app","description":"Safe app","width":800,"height":600,"resizable":true}"#,
            "safe",
        );
        let app = GooseApp::from_html(&html).unwrap();
        assert_eq!(app.resource.name, "safe-app");
        assert_eq!(app.window_props.unwrap().width, 800);
    }

    #[test]
    fn rejects_oversized_duplicate_ambiguous_and_unsafe_app_documents() {
        assert!(GooseApp::from_html(&"x".repeat(MAX_MCP_APP_HTML_BYTES + 1)).is_err());

        let duplicate = format!(
            "{}{}",
            document(
                r#"{"@context":"urn:goose.ai:schema","@type":"GooseApp","name":"first"}"#,
                "",
            ),
            r#"<script type="application/ld+json">{"@context":"urn:goose.ai:schema","@type":"GooseApp","name":"second"}</script>"#
        );
        assert!(GooseApp::from_html(&duplicate).is_err());

        for metadata in [
            r#"{"@context":"urn:goose.ai:schema","@type":"GooseApp","name":"../escape"}"#,
            r#"{"@context":"urn:goose.ai:schema","@type":"GooseApp","name":"safe","unknown":true}"#,
            r#"{"@context":"urn:goose.ai:schema","@type":"GooseApp","name":"safe","width":99}"#,
        ] {
            assert!(GooseApp::from_html(&document(metadata, "safe")).is_err());
        }

        let credential = document(
            r#"{"@context":"urn:goose.ai:schema","@type":"GooseApp","name":"safe"}"#,
            "-----BEGIN PRIVATE KEY-----",
        );
        assert!(GooseApp::from_html(&credential).is_err());
    }
}
