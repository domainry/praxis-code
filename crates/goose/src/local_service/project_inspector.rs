use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedCommand {
    pub kind: String,
    pub command: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredMcpServer {
    pub name: String,
    pub source_file: String,
    pub target: String,
    pub permissions: Vec<String>,
    pub had_redacted_secrets: bool,
    pub confirmed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInspectionReport {
    pub project_dir: PathBuf,
    pub git_branch: Option<String>,
    pub tech_stack: Vec<String>,
    pub package_managers: Vec<String>,
    pub rule_files: Vec<String>,
    pub project_skills: Vec<String>,
    pub suggested_commands: Vec<SuggestedCommand>,
    pub discovered_mcp_servers: Vec<DiscoveredMcpServer>,
}

/// Inspect an authorized project directory without executing any project scripts (C06, C07).
pub fn inspect_project(project_dir: &Path) -> ProjectInspectionReport {
    let git_branch = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(project_dir)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    let mut tech_stack = Vec::new();
    let mut package_managers = Vec::new();
    let mut suggested_commands = Vec::new();

    if project_dir.join("package.json").is_file() {
        tech_stack.push("Node.js".into());
        let pm = if project_dir.join("pnpm-lock.yaml").is_file() {
            "pnpm"
        } else if project_dir.join("yarn.lock").is_file() {
            "yarn"
        } else {
            "npm"
        };
        package_managers.push(pm.into());
        if let Ok(raw) = fs::read_to_string(project_dir.join("package.json")) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if let Some(scripts) = val.get("scripts").and_then(Value::as_object) {
                    for (kind, key) in [("dev", "dev"), ("build", "build"), ("test", "test")] {
                        if scripts.contains_key(key) {
                            suggested_commands.push(SuggestedCommand {
                                kind: kind.into(),
                                command: format!("{pm} run {key}"),
                                source: "package.json".into(),
                            });
                        }
                    }
                }
            }
        }
    }
    if project_dir.join("Cargo.toml").is_file() {
        tech_stack.push("Rust".into());
        package_managers.push("cargo".into());
        suggested_commands.push(SuggestedCommand {
            kind: "build".into(),
            command: "cargo build".into(),
            source: "Cargo.toml".into(),
        });
        suggested_commands.push(SuggestedCommand {
            kind: "test".into(),
            command: "cargo test".into(),
            source: "Cargo.toml".into(),
        });
    }
    if project_dir.join("go.mod").is_file() {
        tech_stack.push("Go".into());
        package_managers.push("go".into());
        suggested_commands.push(SuggestedCommand {
            kind: "test".into(),
            command: "go test ./...".into(),
            source: "go.mod".into(),
        });
    }
    if project_dir.join("pyproject.toml").is_file()
        || project_dir.join("requirements.txt").is_file()
    {
        tech_stack.push("Python".into());
        let pm = if project_dir.join("uv.lock").is_file() {
            "uv"
        } else {
            "pip"
        };
        package_managers.push(pm.into());
        suggested_commands.push(SuggestedCommand {
            kind: "test".into(),
            command: if pm == "uv" {
                "uv run pytest".into()
            } else {
                "pytest".into()
            },
            source: "Python project".into(),
        });
    }

    let mut rule_files = Vec::new();
    for rule in [
        "AGENTS.md",
        "CLAUDE.md",
        ".cursorrules",
        ".github/copilot-instructions.md",
    ] {
        if project_dir.join(rule).is_file() {
            rule_files.push(rule.into());
        }
    }

    let mut project_skills = Vec::new();
    let skills_dir = project_dir.join(".agents").join("skills");
    if let Ok(entries) = fs::read_dir(&skills_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') {
                project_skills.push(name);
            }
        }
        project_skills.sort();
    }

    let discovered_mcp_servers = scan_project_mcp_configs(project_dir);

    ProjectInspectionReport {
        project_dir: project_dir.to_path_buf(),
        git_branch,
        tech_stack,
        package_managers,
        rule_files,
        project_skills,
        suggested_commands,
        discovered_mcp_servers,
    }
}

/// Scan project MCP config files (.mcp.json, .cursor/mcp.json) and NEVER import plaintext secrets (C07).
pub fn scan_project_mcp_configs(project_dir: &Path) -> Vec<DiscoveredMcpServer> {
    let mut found = Vec::new();
    for rel in [".mcp.json", ".cursor/mcp.json"] {
        let path = project_dir.join(rel);
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(servers) = val.get("mcpServers").and_then(Value::as_object) else {
            continue;
        };
        for (name, cfg) in servers {
            let target = cfg
                .get("url")
                .and_then(Value::as_str)
                .or_else(|| cfg.get("command").and_then(Value::as_str))
                .unwrap_or("unknown")
                .to_string();
            let mut permissions = Vec::new();
            if cfg.get("url").is_some() {
                permissions.push("network:remote-mcp".into());
            } else {
                permissions.push("process:local-stdio".into());
            }
            // Detect whether env/headers contain potential secrets so they are NEVER imported in plaintext.
            let had_redacted_secrets =
                has_secret_keys(cfg.get("env")) || has_secret_keys(cfg.get("headers"));
            found.push(DiscoveredMcpServer {
                name: name.clone(),
                source_file: rel.into(),
                target,
                permissions,
                had_redacted_secrets,
                confirmed: false,
            });
        }
    }
    found
}

fn has_secret_keys(val: Option<&Value>) -> bool {
    let Some(obj) = val.and_then(Value::as_object) else {
        return false;
    };
    obj.keys().any(|k| {
        let u = k.to_ascii_uppercase();
        u.contains("KEY")
            || u.contains("TOKEN")
            || u.contains("SECRET")
            || u.contains("PASSWORD")
            || u.contains("AUTH")
    })
}

/// Validate and safely clone a Git repository into a new directory without overwriting existing files,
/// optionally passing a transient enterprise Bearer header without writing credentials to `.git/config` (C08).
pub fn safe_clone_repository_with_auth(
    repo_url: &str,
    dest_dir: &Path,
    bearer_token: Option<&str>,
) -> Result<PathBuf, String> {
    let url = repo_url.trim();
    if !(url.starts_with("https://") || url.starts_with("git@") || url.starts_with("ssh://")) {
        return Err("仅支持 https://、ssh:// 或 git@ 格式的仓库地址".into());
    }
    if url
        .chars()
        .any(|c| c.is_whitespace() || c == ';' || c == '|' || c == '&')
    {
        return Err("仓库地址包含非法字符".into());
    }
    if dest_dir.exists() {
        let is_non_empty = fs::read_dir(dest_dir)
            .map(|mut it| it.next().is_some())
            .unwrap_or(true);
        if is_non_empty {
            return Err("目标目录已存在且非空，已阻止克隆以防覆盖现有文件".into());
        }
    }
    let mut cmd = Command::new("git");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if let Some(tok) = bearer_token.map(str::trim).filter(|s| !s.is_empty()) {
        if url.starts_with("https://") {
            cmd.arg("-c")
                .arg(format!("http.extraHeader=Authorization: Bearer {tok}"));
        }
    }
    let output = cmd
        .args(["clone", "--", url])
        .arg(dest_dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("调用 git clone 失败：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "git clone 执行失败".into()
        } else {
            stderr
        });
    }
    fs::canonicalize(dest_dir).map_err(|e| format!("无法解析克隆后的目录：{e}"))
}

pub fn safe_clone_repository(repo_url: &str, dest_dir: &Path) -> Result<PathBuf, String> {
    safe_clone_repository_with_auth(repo_url, dest_dir, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_stack_rules_skills_and_redacts_mcp_secrets_without_running_scripts() {
        let dir = std::env::temp_dir().join(format!("praxis-inspect-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join(".agents/skills/my-skill")).unwrap();
        fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"dev":"vite","build":"vite build","test":"vitest"}}"#,
        )
        .unwrap();
        fs::write(dir.join("pnpm-lock.yaml"), "").unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname=\"demo\"\n").unwrap();
        fs::write(dir.join("AGENTS.md"), "# rules").unwrap();
        fs::write(
            dir.join(".mcp.json"),
            r#"{"mcpServers":{"github":{"command":"npx","env":{"GITHUB_TOKEN":"ghp_secret123"}}}}"#,
        )
        .unwrap();

        let report = inspect_project(&dir);
        assert!(report.tech_stack.contains(&"Node.js".to_string()));
        assert!(report.tech_stack.contains(&"Rust".to_string()));
        assert!(report.package_managers.contains(&"pnpm".to_string()));
        assert!(report.rule_files.contains(&"AGENTS.md".to_string()));
        assert_eq!(report.project_skills, vec!["my-skill".to_string()]);
        assert!(report
            .suggested_commands
            .iter()
            .any(|c| c.command == "pnpm run build"));
        assert_eq!(report.discovered_mcp_servers.len(), 1);
        assert!(report.discovered_mcp_servers[0].had_redacted_secrets);
        assert!(!report.discovered_mcp_servers[0].confirmed);

        // Safe clone refuses non-empty target directory without overwriting.
        assert!(safe_clone_repository("https://example.com/org/repo.git", &dir).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
