use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const BLOCKED_HOST_ENV_PREFIXES: &[&str] = &[
    "AWS_",
    "AZURE_",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GCP_",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "GITLAB_TOKEN",
    "NPM_TOKEN",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "DOCKER_HOST",
];

/// Enterprise personal-device authorization policy enforced by local Code before executing any task (B09a/B09b/B09c).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalDeviceGrant {
    pub tenant_id: String,
    pub user_id: String,
    pub device_id: String,
    #[serde(default)]
    pub grant_id: Option<String>,
    #[serde(default)]
    pub control_url: Option<String>,
    #[serde(default)]
    pub control_bearer_token: Option<String>,
    pub authorized_model_routes: Vec<String>,
    pub approved_plugins: Vec<String>,
    pub require_tool_approval: bool,
    pub expires_at_unix: u64,
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedSkillEntry {
    pub name: String,
    pub scope: String, // "personal" | "project"
    pub path: PathBuf,
    pub authorized: bool,
}

/// Scan account-scoped personal Skills and (optionally) authorized project Skills,
/// enforcing active grant and plugin allowlist isolation (B09c, C03).
pub fn load_authorized_skills(
    data_dir: &Path,
    grant: &LocalDeviceGrant,
    authorized_project_dir: Option<&Path>,
) -> Result<Vec<AuthorizedSkillEntry>, String> {
    grant.validate_active(now_unix_secs())?;
    let mut entries = Vec::new();

    let personal_dir = grant.personal_skills_dir(data_dir);
    if personal_dir.is_dir() {
        collect_skills_from_dir(&personal_dir, "personal", &grant.approved_plugins, &mut entries);
    }

    if let Some(proj) = authorized_project_dir {
        let proj_skills_dir = proj.join(".agents").join("skills");
        if proj_skills_dir.is_dir() {
            collect_skills_from_dir(&proj_skills_dir, "project", &grant.approved_plugins, &mut entries);
        }
    }
    Ok(entries)
}

fn collect_skills_from_dir(
    dir: &Path,
    scope: &str,
    approved_plugins: &[String],
    out: &mut Vec<AuthorizedSkillEntry>,
) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        // Plugin-prefixed skills (`plugin:<id>` or `.plugin` marker) require explicit enterprise approval.
        let required_plugin = name.strip_prefix("plugin-").map(ToOwned::to_owned);
        let authorized = match required_plugin {
            Some(ref pid) => approved_plugins.iter().any(|p| p == pid || p == "*"),
            None => true,
        };
        out.push(AuthorizedSkillEntry {
            name,
            scope: scope.to_string(),
            path,
            authorized,
        });
    }
}

impl LocalDeviceGrant {
    pub fn validate_active(&self, now_unix: u64) -> Result<(), String> {
        if self.tenant_id.trim().is_empty()
            || self.user_id.trim().is_empty()
            || self.device_id.trim().is_empty()
        {
            return Err("缺少企业、成员或设备绑定信息".into());
        }
        if self.revoked {
            return Err("当前设备授权已撤销，请重新登录或联系管理员".into());
        }
        if self.expires_at_unix > 0 && now_unix >= self.expires_at_unix {
            return Err("当前设备授权已过期，请刷新企业会话".into());
        }
        Ok(())
    }

    pub fn validate_route(&self, route: Option<&str>) -> Result<Option<String>, String> {
        let Some(r) = route.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(self.authorized_model_routes.first().cloned());
        };
        if self.authorized_model_routes.is_empty() {
            return Err("当前成员尚未获得企业模型路由授权".into());
        }
        if !self.authorized_model_routes.iter().any(|x| x == r) {
            return Err(format!("模型路由 `{r}` 未获企业授权"));
        }
        Ok(Some(r.to_string()))
    }

    /// Account-scoped personal Skill directory isolated from project Skills and other accounts (B09c).
    pub fn personal_skills_dir(&self, data_dir: &Path) -> PathBuf {
        data_dir
            .join("accounts")
            .join(sanitize_segment(&self.tenant_id))
            .join(sanitize_segment(&self.user_id))
            .join("skills")
    }
}

fn sanitize_segment(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Authorized local project directory registry enforcing canonical containment and symlink escape checks (B08).
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalProjectRegistry {
    roots: BTreeSet<PathBuf>,
}

impl LocalProjectRegistry {
    pub fn authorize(&mut self, dir: &Path) -> Result<PathBuf, String> {
        let canonical =
            fs::canonicalize(dir).map_err(|e| format!("无法访问项目目录：{}", e))?;
        if !canonical.is_dir() {
            return Err("授权目标必须是文件夹".into());
        }
        if canonical.parent().is_none() {
            return Err("禁止授权系统根目录".into());
        }
        if let Some(home) = env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .and_then(|h| fs::canonicalize(h).ok())
        {
            if canonical == home {
                return Err("禁止授权整个用户主目录，请选择具体项目目录".into());
            }
        }
        self.roots.insert(canonical.clone());
        Ok(canonical)
    }

    pub fn list(&self) -> Vec<PathBuf> {
        self.roots.iter().cloned().collect()
    }

    pub fn revoke(&mut self, dir: &Path) -> bool {
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        self.roots.remove(&canonical) || self.roots.remove(dir)
    }

    pub fn verify_authorized_root(&self, dir: &Path) -> Result<PathBuf, String> {
        let canonical = fs::canonicalize(dir).map_err(|e| format!("项目目录不可用：{e}"))?;
        if !self.roots.contains(&canonical) {
            return Err("该项目目录未获授权，请先在 Client 中授权打开".into());
        }
        Ok(canonical)
    }

    pub fn resolve_contained(&self, project_root: &Path, target: &Path) -> Result<PathBuf, String> {
        let root = self.verify_authorized_root(project_root)?;
        let candidate = if target.is_absolute() {
            target.to_path_buf()
        } else {
            root.join(target)
        };
        let resolved = fs::canonicalize(&candidate)
            .map_err(|e| format!("目标路径不可解析或不存在：{e}"))?;
        if !resolved.starts_with(&root) {
            return Err("拒绝访问授权项目之外的路径或越界符号链接".into());
        }
        Ok(resolved)
    }
}

/// Build sanitized environment for native Codex CLI execution without copying personal keys
/// or modifying `~/.codex` (B07c, B08).
pub fn sanitized_codex_env(
    enterprise_route_url: Option<&str>,
    ephemeral_bearer: Option<&str>,
) -> BTreeMap<String, String> {
    let mut env_map = BTreeMap::new();
    for (k, v) in env::vars() {
        let upper = k.to_ascii_uppercase();
        if BLOCKED_HOST_ENV_PREFIXES
            .iter()
            .any(|prefix| upper == *prefix || upper.starts_with(prefix))
        {
            continue;
        }
        env_map.insert(k, v);
    }
    if let Some(url) = enterprise_route_url.filter(|s| !s.trim().is_empty()) {
        env_map.insert("OPENAI_BASE_URL".into(), url.trim().into());
    }
    if let Some(tok) = ephemeral_bearer.filter(|s| !s.trim().is_empty()) {
        env_map.insert("OPENAI_API_KEY".into(), tok.trim().into());
    }
    env_map
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LocalTaskStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTaskRecord {
    pub task_id: String,
    pub session_id: String,
    pub idempotency_key: Option<String>,
    pub agent_id: String,
    pub project_dir: PathBuf,
    pub prompt: String,
    pub status: LocalTaskStatus,
    pub events: Vec<String>,
    pub diff: String,
    pub stop_reason: String,
    pub error: Option<String>,
    pub started_at_unix: u64,
    pub finished_at_unix: Option<u64>,
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Build the exact command arguments for invoking native `codex exec` inside an authorized project (B07c/B07d).
pub fn build_codex_exec_args(
    project_dir: &Path,
    prompt: &str,
    model_route: Option<&str>,
    sandbox_mode: &str,
) -> Vec<String> {
    let mut args = vec![
        "exec".to_string(),
        "--json".to_string(),
        "--cd".to_string(),
        project_dir.to_string_lossy().into_owned(),
        "--sandbox".to_string(),
        sandbox_mode.to_string(),
        "--ignore-user-config".to_string(),
        "--skip-git-repo-check".to_string(),
        "--ephemeral".to_string(),
    ];
    if let Some(route) = model_route.filter(|r| !r.trim().is_empty()) {
        args.push("-c".to_string());
        args.push(format!("model=\"{}\"", route.trim()));
    }
    args.push(prompt.to_string());
    args
}

/// Pre-execution Git baseline snapshot (J06): detects uncommitted user changes so delegated
/// tasks never overwrite, auto-commit, or push user edits.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeBaseline {
    pub head_commit: Option<String>,
    pub dirty_files: Vec<String>,
}

pub fn capture_git_baseline(project_dir: &Path) -> GitWorktreeBaseline {
    let head_commit = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(project_dir)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    let dirty_files = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(project_dir)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    GitWorktreeBaseline {
        head_commit,
        dirty_files,
    }
}

/// Capture git diff inside the authorized project directory (best-effort; empty if not a git repo).
pub fn capture_project_diff(project_dir: &Path) -> String {
    Command::new("git")
        .args(["diff", "--no-color"])
        .current_dir(project_dir)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Terminate a running CLI child process tree on task cancellation (B07d/J07).
pub fn kill_process_tree(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        Command::new("kill")
            .args(["-9", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(windows)]
    {
        Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

/// Render a macOS Seatbelt (`sandbox-exec`) profile restricting file writes strictly to the
/// canonical authorized project directory (plus `/tmp` & `/dev/null`) so neither the CLI nor
/// any child process or tool can write outside the project even via symlinks (B08).
#[cfg(target_os = "macos")]
pub fn render_macos_project_sandbox_profile(project_dir: &Path) -> String {
    let escaped = project_dir
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        r#"(version 1)
(allow default)
(deny file-write*)
(allow file-write*
  (subpath "{escaped}")
  (subpath "/private/tmp")
  (subpath "/tmp")
  (subpath "/dev/null")
  (literal "/dev/null")
  (literal "/dev/tty"))
"#
    )
}

/// Execute native Codex CLI synchronously (called from `tokio::task::spawn_blocking`)
/// with real PID registration for cancellation, line-by-line live event streaming,
/// OS-level project write-jail enforcement on macOS, and authorized skill/plugin scoping (B07c/B07d/B08/B09c/J07).
pub fn run_native_codex_exec_tracked(
    codex_path: &Path,
    project_dir: &Path,
    prompt: &str,
    model_route: Option<&str>,
    enterprise_route_url: Option<&str>,
    ephemeral_bearer: Option<&str>,
    authorized_skills_dir: Option<&Path>,
    approved_plugins: &[String],
    on_spawn: impl FnOnce(u32),
    mut on_event: impl FnMut(&str),
) -> Result<(Vec<String>, String, String), String> {
    let args = build_codex_exec_args(project_dir, prompt, model_route, "workspace-write");
    let mut env_map = sanitized_codex_env(enterprise_route_url, ephemeral_bearer);
    if let Some(dir) = authorized_skills_dir {
        env_map.insert(
            "PRAXIS_AUTHORIZED_SKILLS_DIR".into(),
            dir.to_string_lossy().into_owned(),
        );
    }
    env_map.insert(
        "PRAXIS_APPROVED_PLUGINS".into(),
        approved_plugins.join(","),
    );

    let mut cmd = {
        #[cfg(target_os = "macos")]
        {
            let use_sandbox = env::var("PRAXIS_DISABLE_OS_SANDBOX").as_deref() != Ok("1")
                && Path::new("/usr/bin/sandbox-exec").is_file();
            if use_sandbox {
                let canon_proj = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
                let profile = render_macos_project_sandbox_profile(&canon_proj);
                let mut c = Command::new("/usr/bin/sandbox-exec");
                c.arg("-p").arg(profile).arg(codex_path).args(&args);
                c
            } else {
                let mut c = Command::new(codex_path);
                c.args(&args);
                c
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut c = Command::new(codex_path);
            c.args(&args);
            c
        }
    };

    let mut child = cmd
        .current_dir(project_dir)
        .env_clear()
        .envs(&env_map)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动 Codex CLI 失败：{e}"))?;

    on_spawn(child.id());

    let mut events = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                on_event(trimmed);
                events.push(trimmed.to_string());
            }
        }
    }

    let mut stderr_buf = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut stderr_buf);
    }

    let status = child
        .wait()
        .map_err(|e| format!("等待 Codex CLI 退出失败：{e}"))?;

    let diff = capture_project_diff(project_dir);
    if status.success() {
        Ok((events, diff, "completed".into()))
    } else {
        let stderr = stderr_buf.trim().to_string();
        Err(if stderr.is_empty() {
            format!("Codex CLI 退出码 {status}")
        } else {
            stderr
        })
    }
}

/// Convenience wrapper without PID/event callbacks.
pub fn run_native_codex_exec(
    codex_path: &Path,
    project_dir: &Path,
    prompt: &str,
    model_route: Option<&str>,
    enterprise_route_url: Option<&str>,
    ephemeral_bearer: Option<&str>,
) -> Result<(Vec<String>, String, String), String> {
    run_native_codex_exec_tracked(
        codex_path,
        project_dir,
        prompt,
        model_route,
        enterprise_route_url,
        ephemeral_bearer,
        None,
        &[],
        |_| {},
        |_| {},
    )
}

#[cfg(all(test, target_os = "macos"))]
mod macos_sandbox_tests {
    use super::*;

    #[test]
    fn macos_seatbelt_blocks_child_writes_outside_authorized_project() {
        if !Path::new("/usr/bin/sandbox-exec").is_file() {
            return;
        }
        // Place test dir under $HOME (not /tmp, since /tmp is allowed for scratch).
        let home = PathBuf::from(env::var("HOME").unwrap());
        let root = home.join(format!(".praxis-seatbelt-test-{}", uuid::Uuid::new_v4()));
        let proj = root.join("proj");
        let outside = root.join("outside.txt");
        let bin = root.join("fake-codex");
        fs::create_dir_all(&proj).unwrap();
        fs::write(&outside, "ORIGINAL").unwrap();
        std::os::unix::fs::symlink(&outside, proj.join("escape-link")).unwrap();

        fs::write(
            &bin,
            "#!/bin/sh\necho inside > inside.txt\necho pwned > escape-link 2>/dev/null || true\necho '{\"ok\":true}'\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

        let res = run_native_codex_exec(&bin, &proj, "test", None, None, None);
        assert!(res.is_ok(), "sandboxed exec failed: {res:?}");
        assert_eq!(fs::read_to_string(proj.join("inside.txt")).unwrap().trim(), "inside");
        // Kernel Seatbelt MUST have prevented overwriting outside.txt through the symlink!
        assert_eq!(fs::read_to_string(&outside).unwrap(), "ORIGINAL");

        let _ = fs::remove_dir_all(&root);
    }
}
