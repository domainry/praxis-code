//! BYOW model names belong to the selected CLI. Never resolve these as enterprise routes.
#[cfg(feature = "acp-http")]
pub(crate) mod managed_codex;
use super::*;
use std::process::Stdio;
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    time::{timeout, Duration},
};

#[derive(Default, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Options {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub approval_mode: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub review: bool,
    #[serde(default)]
    pub images: Vec<String>,
    // Never accept a settings path from the caller. Hold the file for the lifetime of this task.
    #[serde(skip)]
    pub roles: Vec<subagents::Role>,
    #[serde(skip)]
    pub claude_permissions: Option<tempfile::NamedTempFile>,
}
pub(crate) fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 180
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-/:[]".contains(&c))
}
impl Options {
    pub fn validate(&self) -> bool {
        (!self.review || self.read_only)
            && self
                .approval_mode
                .as_deref()
                .is_none_or(|m| !self.read_only && matches!(m, "ask" | "auto" | "full"))
            && self.model.as_deref().is_none_or(valid)
            && self
                .effort
                .as_deref()
                .is_none_or(|e| self.model.is_some() && valid(e))
    }
}

fn parse(data: &[u8], claude: bool) -> Option<Vec<Value>> {
    let value: Value = if claude {
        data.split(|c| *c == b'\n')
            .filter_map(|l| serde_json::from_slice::<Value>(l).ok())
            .find(|v| v["type"] == "control_response" && v["response"]["request_id"] == "models")?
            ["response"]["response"]
            .clone()
    } else {
        serde_json::from_slice(data).ok()?
    };
    let mut seen = std::collections::BTreeSet::new();
    let rows = value["models"]
        .as_array()?
        .iter()
        .filter_map(|m| {
            if !claude && m["visibility"] != "list" {
                return None;
            }
            let id = m[if claude { "value" } else { "slug" }].as_str()?;
            if !valid(id) || id == "default" || !seen.insert(id) {
                return None;
            }
            let label = m[if claude {
                "displayName"
            } else {
                "display_name"
            }]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(id);
            let mut row = json!({"id":id,"label":label});
            if !claude {
                let efforts: Vec<_> = m["supported_reasoning_levels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v["effort"].as_str())
                    .filter(|e| valid(e))
                    .collect();
                if !efforts.is_empty() {
                    row["efforts"] = json!(efforts);
                    row["defaultEffort"] = m["default_reasoning_level"].clone();
                }
            }
            Some(row)
        })
        .collect();
    Some(rows)
}

async fn query(mut cmd: Command, claude: bool) -> Option<Vec<Value>> {
    cmd.kill_on_drop(true)
        .current_dir(std::env::temp_dir())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    if claude {
        cmd.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--setting-sources",
            "user",
        ])
        .stdin(Stdio::piped());
    } else {
        cmd.args(["debug", "models"]).stdin(Stdio::null());
    }
    let mut child = cmd.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let request = json!({"type":"control_request","request_id":"models","request":{"subtype":"initialize"}});
        stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .ok()?;
    }
    let output = child.wait_with_output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    parse(&output.stdout, claude)
}

#[cfg(feature = "acp-http")]
pub(crate) fn managed_command(
    path: PathBuf,
    codex: bool,
    workspace: &std::path::Path,
) -> Option<Command> {
    // Only the member home and image tools belong to the CLI. In particular,
    // no runtime principal, service secret or gateway credential is inherited.
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .env("HOME", "/home/praxis")
        .env("PATH", "/usr/bin:/bin");
    if codex {
        cmd.env(
            "CODEX_HOME",
            crate::acp::runtime_codex_home(workspace).ok()?,
        );
    }
    Some(cmd)
}

#[cfg(feature = "acp-http")]
pub(crate) async fn managed_catalog(
    path: PathBuf,
    codex: Option<&managed_codex::WorkspaceCodex>,
    workspace: &std::path::Path,
) -> Option<Vec<Value>> {
    static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let _permit = PROBES.try_acquire().ok()?;
    let cmd = managed_command(path, codex.is_some(), workspace)?;
    if let Some(session) = codex {
        return timeout(Duration::from_secs(12), session.models(cmd))
            .await
            .ok()?
            .ok();
    }
    timeout(Duration::from_secs(12), query(cmd, true))
        .await
        .ok()
        .flatten()
}

pub(super) async fn list(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    AxumPath(agent): AxumPath<String>,
) -> Result<Json<Vec<Value>>, (StatusCode, Json<Value>)> {
    let path = {
        let g = state.inner.lock().await;
        check_bearer(&headers, &g.bearer_token)?;
        if !g
            .grant
            .as_ref()
            .is_some_and(|v| v.validate_active(now_unix_secs()).is_ok())
        {
            return Err((StatusCode::FORBIDDEN, Json(json!({"error":"请先登录"}))));
        }
        discover_agents(
            &g.custom_cli_paths,
            &g.selected_cli_paths,
            &g.projects.list(),
            &[],
            true,
            false,
        )
        .into_iter()
        .find(|a| a.id == agent && matches!(agent.as_str(), "codex" | "claude"))
        .and_then(|a| a.selected_path)
        .ok_or_else(|| (StatusCode::NOT_FOUND, Json(json!({"error":"未找到客户端"}))))?
    };
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .envs(codex_runner::sanitized_codex_env(None, None));
    timeout(Duration::from_secs(12), query(cmd, agent == "claude"))
        .await
        .ok()
        .flatten()
        .map(Json)
        .ok_or_else(|| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error":"无法获取 CLI 模型列表"})),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(feature = "acp-http", unix))]
    #[tokio::test]
    async fn native_cli_catalog_uses_isolated_home_and_exact_command() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("codex");
        std::fs::write(
            &binary,
            r#"#!/bin/sh
test "$HOME" = /home/praxis && test "$PATH" = /usr/bin:/bin || exit 1
test "$*" = "app-server" && test "$CODEX_HOME" = /run/praxis-runtime/state/codex || exit 2
read -r init && echo "$init" | grep -q initialize || exit 3
echo '{"id":1,"result":{}}'
read -r ready && echo "$ready" | grep -q initialized || exit 4
read -r list && echo "$list" | grep -q model/list || exit 5
echo '{"method":"notice"}'
echo '{"id":2,"result":{"data":[{"model":"example","displayName":"Example","hidden":false},{"model":"private","hidden":true}],"nextCursor":"second"}}'
read -r list && echo "$list" | grep -q second || exit 6
echo '{"id":3,"result":{"data":[{"model":"example","hidden":false},{"model":"fast","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"low"}],"defaultReasoningEffort":"low"}],"nextCursor":null}}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let rows = managed_catalog(
            binary,
            Some(&managed_codex::WorkspaceCodex::default()),
            std::path::Path::new("/workspaces/ws-alpha"),
        )
        .await
        .unwrap();
        assert_eq!(
            rows,
            vec![
                json!({"id":"example","label":"Example"}),
                json!({"id":"fast","label":"fast","efforts":["low"],"defaultEffort":"low"})
            ]
        );
    }

    #[test]
    fn codex_reports_native_efforts_and_requires_a_model_for_overrides() {
        let data = json!({"models":[{
            "slug":"example","visibility":"list","default_reasoning_level":"medium",
            "supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"},{"effort":"--help"}]
        }]});
        let rows = parse(data.to_string().as_bytes(), false).unwrap();
        assert_eq!(rows[0]["efforts"], json!(["low", "medium"]));
        assert_eq!(rows[0]["defaultEffort"], "medium");
        let mut opts = Options {
            effort: Some("medium".into()),
            ..Default::default()
        };
        assert!(!opts.validate());
        opts.model = Some("example".into());
        assert!(opts.validate());
    }

    #[test]
    fn catalogs_exclude_private_models_and_default_alias() {
        let data = json!({"models":[{"slug":"hidden","visibility":"hide"},{"slug":"gpt-a","display_name":"GPT A","visibility":"list"},{"slug":"--help","visibility":"list"}]});
        assert_eq!(
            parse(data.to_string().as_bytes(), false).unwrap(),
            vec![json!({"id":"gpt-a","label":"GPT A"})]
        );
        let cc = json!({"type":"control_response","response":{"request_id":"models","response":{"models":[{"value":"default"},{"value":"sonnet[1m]","displayName":"Sonnet"}]}}});
        assert_eq!(
            parse(cc.to_string().as_bytes(), true).unwrap(),
            vec![json!({"id":"sonnet[1m]","label":"Sonnet"})]
        );
    }
}
