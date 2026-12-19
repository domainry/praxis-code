use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, UNIX_EPOCH},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentReadiness {
    Ready,
    Discovered,
    LoginRequired,
    Incompatible,
    Unauthorized,
    NotInstalled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalCliCandidate {
    pub command: String,
    pub raw_path: PathBuf,
    pub resolved_path: PathBuf,
    pub version: Option<String>,
    pub source: String,
    pub is_symlink: bool,
    pub is_windows_wrapper: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalAgentStatus {
    pub id: String,
    pub display_name: String,
    pub readiness: AgentReadiness,
    pub reason: String,
    pub selected_path: Option<PathBuf>,
    pub selected_version: Option<String>,
    pub selected_source: Option<String>,
    pub native_exec_supported: bool,
    pub candidates: Vec<LocalCliCandidate>,
}

#[derive(Debug, Clone)]
pub struct RegisteredCliSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub commands: &'static [&'static str],
    pub native_exec_supported: bool,
}

pub const REGISTERED_CLIS: &[RegisteredCliSpec] = &[
    RegisteredCliSpec {
        id: "codex",
        display_name: "Codex CLI",
        commands: &["codex"],
        native_exec_supported: true,
    },
    RegisteredCliSpec {
        id: "claude",
        display_name: "Claude Code (CC)",
        commands: &["claude"],
        native_exec_supported: true,
    },
    RegisteredCliSpec {
        id: "goose",
        display_name: "Goose / Praxis CLI",
        commands: &["goose"],
        native_exec_supported: true,
    },
    RegisteredCliSpec {
        id: "copilot",
        display_name: "GitHub Copilot CLI",
        commands: &["copilot", "github-copilot-cli"],
        native_exec_supported: false,
    },
    RegisteredCliSpec {
        id: "cursor-agent",
        display_name: "Cursor Agent",
        commands: &["cursor-agent"],
        native_exec_supported: false,
    },
    RegisteredCliSpec {
        id: "pi",
        display_name: "Pi Agent",
        commands: &["pi"],
        native_exec_supported: false,
    },
    RegisteredCliSpec {
        id: "amp",
        display_name: "Amp CLI",
        commands: &["amp"],
        native_exec_supported: false,
    },
];

/// Build search directories covering desktop vs shell PATH, Homebrew, nvm, volta,
/// asdf/mise, Cargo, npm global, and Windows shims (B07a).
pub fn build_search_dirs(extra_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push = |p: PathBuf| {
        if !p.as_os_str().is_empty() && seen.insert(p.clone()) {
            out.push(p);
        }
    };
    for d in extra_dirs {
        push(d.clone());
    }
    if let Some(path_var) = env::var_os("PATH") {
        for p in env::split_paths(&path_var) {
            push(p);
        }
    }
    if let Some(home) = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    {
        for rel in [
            ".local/bin",
            ".cargo/bin",
            ".npm-global/bin",
            ".volta/bin",
            ".asdf/shims",
            ".mise/shims",
            ".bun/bin",
            "bin",
        ] {
            push(home.join(rel));
        }
        let nvm = home.join(".nvm/versions/node");
        if let Ok(entries) = fs::read_dir(nvm) {
            let mut vers: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path().join("bin"))
                .filter(|p| p.is_dir())
                .collect();
            vers.sort();
            vers.reverse();
            for v in vers {
                push(v);
            }
        }
    }
    #[cfg(unix)]
    {
        for sys in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
            push(PathBuf::from(sys));
        }
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = env::var_os("APPDATA") {
            push(PathBuf::from(appdata).join("npm"));
        }
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            push(PathBuf::from(local).join("Programs"));
        }
    }
    out
}

/// Prevent executing a trojan same-name binary located inside a project workspace (B07a).
pub fn is_inside_any_project(candidate: &Path, project_roots: &[PathBuf]) -> bool {
    let resolved = fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
    project_roots.iter().any(|root| {
        let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        resolved.starts_with(&canon_root)
    })
}

pub fn is_executable_file(path: &Path) -> (bool, bool) {
    let Ok(meta) = fs::metadata(path) else {
        return (false, false);
    };
    if !meta.is_file() {
        return (false, false);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let is_win_wrapper = matches!(ext.as_str(), "cmd" | "bat" | "ps1");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (
            (meta.permissions().mode() & 0o111) != 0 || is_win_wrapper,
            is_win_wrapper,
        )
    }
    #[cfg(not(unix))]
    {
        (
            matches!(ext.as_str(), "exe" | "cmd" | "bat" | "ps1" | "com"),
            is_win_wrapper,
        )
    }
}

pub fn classify_source(path: &Path, custom: bool) -> String {
    if custom {
        return "custom".into();
    }
    let s = path.to_string_lossy().to_ascii_lowercase();
    if s.contains("/opt/homebrew/") || s.contains("/cellar/") {
        "homebrew".into()
    } else if s.contains("/.nvm/") {
        "nvm".into()
    } else if s.contains("/.volta/") {
        "volta".into()
    } else if s.contains("/.asdf/") || s.contains("/.mise/") {
        "version-manager".into()
    } else if s.contains("/.cargo/") {
        "cargo".into()
    } else if s.contains("npm") || s.contains("node_modules") {
        "npm".into()
    } else if s.contains("/.local/bin") {
        "user-local".into()
    } else {
        "system".into()
    }
}

fn run_command_with_timeout(
    path: &Path,
    args: &[&str],
    timeout: Duration,
) -> Option<std::process::Output> {
    let mut child = Command::new(path)
        .args(args)
        .env("BROWSER", "false")
        .env("NO_BROWSER", "1")
        .env("CI", "1")
        .env("TERM", "dumb")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

#[derive(Clone)]
struct CachedCodexProbe {
    version: Option<String>,
    exec_ok: Result<(), String>,
}

fn mtime_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Probe `codex --version` and `codex exec --help` concurrently once per `(resolved_path, mtime)`
/// so cold discovery stays within AT13 (<= 2s) and repeated checks return in < 5ms.
fn probe_codex_cached(path: &Path) -> CachedCodexProbe {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, u64), CachedCodexProbe>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (path.to_path_buf(), mtime_secs(path));
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&key) {
            return hit.clone();
        }
    }
    let (version, exec_ok) = std::thread::scope(|s| {
        let ver_handle = s.spawn(|| probe_version(path));
        let cap_handle = s.spawn(|| verify_codex_exec_capability(path));
        (
            ver_handle.join().ok().flatten(),
            cap_handle
                .join()
                .unwrap_or_else(|_| Err("探测 Codex 执行能力线程异常".into())),
        )
    });
    let result = CachedCodexProbe { version, exec_ok };
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, result.clone());
    }
    result
}

fn safe_probe_version(spec_id: &str, path: &Path) -> Option<String> {
    if spec_id == "codex" {
        return probe_codex_cached(path).version;
    }
    if spec_id == "goose" {
        return probe_version(path);
    }
    // For npm/node-installed CLIs, read sibling package.json version without executing the wrapper.
    let pkg = path
        .parent()
        .and_then(|d| d.parent())
        .map(|d| d.join("package.json"));
    if let Some(pkg_path) = pkg.filter(|p| p.is_file()) {
        if let Ok(raw) = fs::read_to_string(pkg_path) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(v) = val.get("version").and_then(|v| v.as_str()) {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn probe_version(path: &Path) -> Option<String> {
    let out = run_command_with_timeout(path, &["--version"], Duration::from_secs(2))?;
    let raw = if !out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stdout).to_string()
    } else {
        String::from_utf8_lossy(&out.stderr).to_string()
    };
    raw.lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().chars().take(120).collect())
}

/// Verify that a native `codex` binary actually supports `codex exec --json` (B07c).
pub fn verify_codex_exec_capability(path: &Path) -> Result<(), String> {
    let out = run_command_with_timeout(path, &["exec", "--help"], Duration::from_secs(2))
        .ok_or_else(|| "检测 Codex CLI 执行能力超时或失败".to_string())?;
    if !out.status.success() {
        return Err("Codex CLI 不支持 `exec` 非交互执行子命令".into());
    }
    let help = String::from_utf8_lossy(&out.stdout);
    if !help.contains("--json") || !help.contains("--cd") {
        return Err("当前 Codex CLI 版本缺少 `--json` 或 `--cd` 参数，不兼容本机受控执行".into());
    }
    Ok(())
}

/// Discover all registered CLIs and evaluate B07c readiness states (`ready`, `discovered`,
/// `login_required`, `incompatible`, `unauthorized`, `not_installed`).
pub fn discover_agents(
    custom_paths: &BTreeMap<String, PathBuf>,
    selected_paths: &BTreeMap<String, PathBuf>,
    project_roots: &[PathBuf],
    extra_dirs: &[PathBuf],
    enterprise_authorized: bool,
    probe_capabilities: bool,
) -> Vec<LocalAgentStatus> {
    let search_dirs = build_search_dirs(extra_dirs);
    // Prefer the signed desktop CLI for the same model catalog as the Mac app.
    // Explicit paths retain precedence in the candidate selection below.
    #[cfg(target_os = "macos")]
    let desktop = ["ChatGPT", "Codex"]
        .iter()
        .flat_map(|app| {
            let root = PathBuf::from(format!("/Applications/{app}.app/Contents/Resources"));
            [
                root.join("codex-cli/CodexCLI.app/Contents/MacOS/codex"),
                root.join("codex"),
            ]
        })
        .find(|p| {
            p.is_file()
                && !is_inside_any_project(p, project_roots)
                && super::codex_runner::signed_codex(p).is_some()
        });
    REGISTERED_CLIS
        .iter()
        .map(|spec| {
            let mut candidates: Vec<LocalCliCandidate> = Vec::new();
            let mut seen = BTreeSet::new();

            // 1. Custom user path (refuse if inside a project workspace).
            if let Some(custom) = custom_paths.get(spec.id) {
                if !is_inside_any_project(custom, project_roots) {
                    let (exec, is_win_wrapper) = is_executable_file(custom);
                    if exec {
                        let resolved = fs::canonicalize(custom).unwrap_or_else(|_| custom.clone());
                        if seen.insert(resolved.clone()) {
                            let is_symlink = fs::symlink_metadata(custom)
                                .map(|m| m.file_type().is_symlink())
                                .unwrap_or(false);
                            candidates.push(LocalCliCandidate {
                                command: spec.commands[0].into(),
                                raw_path: custom.clone(),
                                resolved_path: resolved.clone(),
                                version: if probe_capabilities {
                                    safe_probe_version(spec.id, &resolved)
                                } else {
                                    None
                                },
                                source: classify_source(custom, true),
                                is_symlink,
                                is_windows_wrapper: is_win_wrapper,
                            });
                        }
                    }
                }
            }

            #[cfg(target_os = "macos")]
            if spec.id == "codex" {
                if let Some(path) = desktop.as_ref() {
                    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                    if seen.insert(resolved.clone()) {
                        candidates.push(LocalCliCandidate {
                            command: "codex".into(),
                            raw_path: path.clone(),
                            version: if probe_capabilities {
                                safe_probe_version(spec.id, &resolved)
                            } else {
                                None
                            },
                            source: classify_source(path, false),
                            resolved_path: resolved,
                            is_symlink: false,
                            is_windows_wrapper: false,
                        });
                    }
                }
            }
            // 2. Search registered command names across safe directories.
            for cmd in spec.commands {
                let names: Vec<String> = if cfg!(windows) {
                    vec![
                        format!("{cmd}.exe"),
                        format!("{cmd}.cmd"),
                        format!("{cmd}.bat"),
                        format!("{cmd}.ps1"),
                        (*cmd).into(),
                    ]
                } else {
                    vec![(*cmd).into()]
                };
                for dir in &search_dirs {
                    for name in &names {
                        let cand = dir.join(name);
                        if is_inside_any_project(&cand, project_roots) {
                            continue;
                        }
                        let (exec, is_win_wrapper) = is_executable_file(&cand);
                        if !exec {
                            continue;
                        }
                        let resolved = fs::canonicalize(&cand).unwrap_or_else(|_| cand.clone());
                        if !seen.insert(resolved.clone()) {
                            continue;
                        }
                        let is_symlink = fs::symlink_metadata(&cand)
                            .map(|m| m.file_type().is_symlink())
                            .unwrap_or(false);
                        candidates.push(LocalCliCandidate {
                            command: (*cmd).into(),
                            raw_path: cand.clone(),
                            resolved_path: resolved.clone(),
                            version: if probe_capabilities {
                                safe_probe_version(spec.id, &resolved)
                            } else {
                                None
                            },
                            source: classify_source(&cand, false),
                            is_symlink,
                            is_windows_wrapper: is_win_wrapper,
                        });
                    }
                }
            }

            // Relay npm wrappers can launch browser authentication even for --version.
            if spec.id == "claude" {
                candidates.retain(|c| !c.resolved_path.ends_with("claude-code/start.js"));
            }
            let selected = selected_paths
                .get(spec.id)
                .and_then(|p| {
                    candidates
                        .iter()
                        .find(|c| &c.raw_path == p || &c.resolved_path == p)
                })
                .or_else(|| candidates.first());

            let (readiness, reason) = match selected {
                None => (
                    AgentReadiness::NotInstalled,
                    format!("本机未检测到 {}", spec.display_name),
                ),
                Some(chosen) => {
                    if !enterprise_authorized {
                        (
                            AgentReadiness::Unauthorized,
                            "当前设备或成员未获得企业本机执行授权".into(),
                        )
                    } else if spec.id == "codex" {
                        if probe_capabilities {
                            match probe_codex_cached(&chosen.resolved_path).exec_ok {
                                Ok(()) => (
                                    AgentReadiness::Ready,
                                    "已识别原生 Codex CLI 并验证 exec 执行能力，可直接发起任务"
                                        .into(),
                                ),
                                Err(err) => (AgentReadiness::Incompatible, err),
                            }
                        } else {
                            (
                                AgentReadiness::Ready,
                                "已识别原生 Codex CLI（exec 执行路径）".into(),
                            )
                        }
                    } else if spec.native_exec_supported {
                        (
                            AgentReadiness::Ready,
                            format!("{} 已就绪", spec.display_name),
                        )
                    } else {
                        (
                            AgentReadiness::Discovered,
                            format!(
                                "已发现 {}，第一阶段优先支持 Codex CLI，后续按 Code 支持情况开放",
                                spec.display_name
                            ),
                        )
                    }
                }
            };

            LocalAgentStatus {
                id: spec.id.into(),
                display_name: spec.display_name.into(),
                readiness,
                reason,
                selected_path: selected.map(|c| c.resolved_path.clone()),
                selected_version: selected.and_then(|c| c.version.clone()),
                selected_source: selected.map(|c| c.source.clone()),
                native_exec_supported: spec.native_exec_supported,
                candidates,
            }
        })
        .collect()
}
