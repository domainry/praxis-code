use crate::config::base::Config;
use crate::config::extensions::get_enabled_extensions;
use crate::config::paths::Paths;
#[cfg(unix)]
use crate::prompt_template::template_defaults;
#[cfg(unix)]
use crate::providers::utils::LOGS_TO_KEEP;
use crate::session::SessionManager;
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

#[cfg(unix)]
const LLM_LOG_MAX_BYTES: usize = 2 * 1024 * 1024;
#[cfg(unix)]
const CLI_LOG_MAX_BYTES: usize = 2 * 1024 * 1024;
#[cfg(unix)]
const CONFIG_MAX_BYTES: usize = 256 * 1024;
#[cfg(unix)]
const PROMPT_MAX_BYTES: usize = 256 * 1024;
#[cfg(unix)]
const SCHEDULE_MAX_BYTES: usize = 2 * 1024 * 1024;
#[cfg(unix)]
const SCHEDULE_RECIPE_MAX_BYTES: usize = 1024 * 1024;
#[cfg(unix)]
const CLI_LOG_TAIL_LINES: usize = 400;
#[cfg(unix)]
const CLI_LOGS_TO_INCLUDE: usize = 3;
#[cfg(unix)]
const MAX_DIRECTORY_ENTRIES: usize = 128;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticsLevel {
    #[default]
    Summary,
    Full,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SystemInfo {
    pub app_version: String,
    pub os: String,
    pub os_version: String,
    pub architecture: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub enabled_extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsConfig {
    pub config_path: String,
    pub config_yaml: Option<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsExtensions {
    pub enabled: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsTextFile {
    pub path: String,
    pub content: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsLogs {
    pub cli: Vec<DiagnosticsTextFile>,
    pub llm: Vec<DiagnosticsTextFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsPrompt {
    pub name: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsScheduledRecipe {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsError {
    pub path: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsReport {
    pub schema_version: u32,
    pub generated_at: String,
    pub level: DiagnosticsLevel,
    pub system: SystemInfo,
    pub config: Option<DiagnosticsConfig>,
    pub extensions: DiagnosticsExtensions,
    pub session: Option<serde_json::Value>,
    pub logs: DiagnosticsLogs,
    pub prompts: Vec<DiagnosticsPrompt>,
    pub schedule: Option<serde_json::Value>,
    pub scheduled_recipes: Vec<DiagnosticsScheduledRecipe>,
    pub errors: Vec<DiagnosticsError>,
}

impl SystemInfo {
    pub fn collect() -> anyhow::Result<Self> {
        let config = Config::global();
        let provider = crate::config::providers::get_active_provider(config)?;
        let model = crate::config::providers::get_active_model(config)?;
        let enabled_extensions = get_enabled_extensions()?
            .into_iter()
            .map(|ext| ext.name().to_string())
            .collect();

        Ok(Self {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            os_version: sys_info::os_release().unwrap_or_else(|_| "unknown".to_string()),
            architecture: std::env::consts::ARCH.to_string(),
            provider,
            model,
            enabled_extensions,
        })
    }

    pub fn to_text(&self) -> String {
        format!(
            "App Version: {}\n\
             OS: {}\n\
             OS Version: {}\n\
             Architecture: {}\n\
             Provider: {}\n\
             Model: {}\n\
             Enabled Extensions: {}\n\
             Timestamp: {}\n",
            self.app_version,
            self.os,
            self.os_version,
            self.architecture,
            self.provider.as_deref().unwrap_or("unknown"),
            self.model.as_deref().unwrap_or("unknown"),
            self.enabled_extensions.join(", "),
            chrono::Utc::now().to_rfc3339()
        )
    }
}

pub fn get_system_info() -> anyhow::Result<SystemInfo> {
    SystemInfo::collect()
}

pub fn config_path() -> PathBuf {
    Paths::config_dir().join("config.yaml")
}

#[cfg(unix)]
fn llm_log_index(name: &str) -> Option<usize> {
    name.strip_prefix("llm_request.")
        .and_then(|name| name.strip_suffix(".jsonl"))
        .and_then(|name| name.parse::<usize>().ok())
}

#[cfg(unix)]
fn is_request_log_name(name: &str) -> bool {
    if llm_log_index(name).is_some() {
        return true;
    }
    name.strip_prefix("llm_request.")
        .and_then(|name| name.strip_suffix(".jsonl"))
        .is_some_and(|value| uuid::Uuid::parse_str(value).is_ok())
}

#[cfg(unix)]
struct DiagnosticsDirectory {
    path: PathBuf,
    handle: fs::File,
}

#[cfg(unix)]
struct DiagnosticsFile {
    handle: fs::File,
    modified: std::time::SystemTime,
}

#[cfg(unix)]
struct CappedText {
    content: String,
    truncated: bool,
}

#[cfg(unix)]
impl DiagnosticsDirectory {
    fn open_optional(path: PathBuf) -> std::io::Result<Option<Self>> {
        let expected = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if expected.file_type().is_symlink() || !expected.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "diagnostics directory is invalid",
            ));
        }
        let absolute = std::path::absolute(&path)?;
        if path.canonicalize()? != absolute {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "diagnostics directory traverses a symbolic link",
            ));
        }

        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let handle = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&path)?;
        let opened = handle.metadata()?;
        if (opened.dev(), opened.ino()) != (expected.dev(), expected.ino()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "diagnostics directory changed while opening",
            ));
        }
        validate_diagnostics_directory(&opened)?;
        Ok(Some(Self { path, handle }))
    }

    fn open_directory(&self, name: &std::ffi::OsStr) -> std::io::Result<Self> {
        let handle = self.open_at(name, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NONBLOCK)?;
        validate_diagnostics_directory(&handle.metadata()?)?;
        Ok(Self {
            path: self.path.join(name),
            handle,
        })
    }

    fn open_file(&self, name: &std::ffi::OsStr) -> std::io::Result<DiagnosticsFile> {
        use std::os::unix::fs::MetadataExt;

        let handle = self.open_at(name, libc::O_RDONLY | libc::O_NONBLOCK)?;
        let metadata = handle.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o022 != 0
            || metadata.nlink() != 1
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "diagnostics file is not an owner-controlled unlinked regular file",
            ));
        }
        Ok(DiagnosticsFile {
            modified: metadata
                .modified()
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH),
            handle,
        })
    }

    fn entry_names(&self) -> std::io::Result<Vec<std::ffi::OsString>> {
        fs::read_dir(&self.path)?
            .take(MAX_DIRECTORY_ENTRIES)
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect()
    }

    fn open_at(&self, name: &std::ffi::OsStr, flags: libc::c_int) -> std::io::Result<fs::File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;

        let mut components = Path::new(name).components();
        if !matches!(components.next(), Some(std::path::Component::Normal(_)))
            || components.next().is_some()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "diagnostics entry name is invalid",
            ));
        }
        let name = std::ffi::CString::new(name.as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "diagnostics entry name is invalid",
            )
        })?;
        let descriptor = unsafe {
            libc::openat(
                self.handle.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                0,
            )
        };
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { fs::File::from_raw_fd(descriptor) })
    }
}

#[cfg(unix)]
fn validate_diagnostics_directory(metadata: &fs::Metadata) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o022 != 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "diagnostics directory is not owner controlled",
        ));
    }
    Ok(())
}

#[cfg(unix)]
impl DiagnosticsFile {
    fn read_capped(mut self, max_bytes: usize) -> std::io::Result<CappedText> {
        use std::io::{Read, Seek, SeekFrom};

        let length = self.handle.metadata()?.len();
        if length <= max_bytes as u64 {
            let mut bytes = Vec::with_capacity(length as usize);
            self.handle
                .take((max_bytes + 1) as u64)
                .read_to_end(&mut bytes)?;
            if bytes.len() > max_bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "diagnostics file changed while reading",
                ));
            }
            return String::from_utf8(bytes)
                .map(|content| CappedText {
                    content,
                    truncated: false,
                })
                .map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "diagnostics file is not UTF-8",
                    )
                });
        }

        let half = max_bytes / 2;
        let mut head = vec![0; half];
        self.handle.read_exact(&mut head)?;
        self.handle.seek(SeekFrom::Start(length - half as u64))?;
        let mut tail = vec![0; half];
        self.handle.read_exact(&mut tail)?;
        let head = utf8_head(head)?;
        let tail = utf8_tail(tail)?;
        Ok(CappedText {
            content: format!(
                "{}\n\n... ({} bytes omitted) ...\n\n{}",
                head,
                length.saturating_sub((head.len() + tail.len()) as u64),
                tail
            ),
            truncated: true,
        })
    }

    fn read_tail(self, max_bytes: usize, max_lines: usize) -> std::io::Result<CappedText> {
        let capped = self.read_capped(max_bytes)?;
        let lines: Vec<&str> = capped.content.lines().collect();
        let start = lines.len().saturating_sub(max_lines);
        Ok(CappedText {
            content: lines[start..].join("\n"),
            truncated: capped.truncated || start > 0,
        })
    }
}

#[cfg(unix)]
fn utf8_head(mut bytes: Vec<u8>) -> std::io::Result<String> {
    match std::str::from_utf8(&bytes) {
        Ok(_) => Ok(String::from_utf8(bytes).expect("validated UTF-8")),
        Err(error) if error.error_len().is_none() => {
            bytes.truncate(error.valid_up_to());
            Ok(String::from_utf8(bytes).expect("validated UTF-8 prefix"))
        }
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "diagnostics file is not UTF-8",
        )),
    }
}

#[cfg(unix)]
fn utf8_tail(mut bytes: Vec<u8>) -> std::io::Result<String> {
    let first = bytes
        .iter()
        .position(|byte| byte & 0b1100_0000 != 0b1000_0000)
        .unwrap_or(bytes.len());
    bytes.drain(..first);
    String::from_utf8(bytes).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "diagnostics file is not UTF-8",
        )
    })
}

#[cfg(unix)]
struct LogCandidate {
    path: String,
    file: DiagnosticsFile,
}

#[cfg(unix)]
fn collect_cli_log_candidates(logs: &DiagnosticsDirectory) -> Vec<LogCandidate> {
    let Ok(cli) = logs.open_directory("cli".as_ref()) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for name in cli.entry_names().unwrap_or_default() {
        let Some(name_text) = name.to_str() else {
            continue;
        };
        if name_text.ends_with(".log") {
            if let Ok(file) = cli.open_file(&name) {
                candidates.push(LogCandidate {
                    path: format!("cli/{name_text}"),
                    file,
                });
            }
            continue;
        }
        let Ok(day) = cli.open_directory(&name) else {
            continue;
        };
        for file_name in day.entry_names().unwrap_or_default() {
            let Some(file_name_text) = file_name.to_str() else {
                continue;
            };
            if !file_name_text.ends_with(".log") {
                continue;
            }
            if let Ok(file) = day.open_file(&file_name) {
                candidates.push(LogCandidate {
                    path: format!("cli/{name_text}/{file_name_text}"),
                    file,
                });
            }
        }
    }
    candidates.sort_by(|left, right| {
        right
            .file
            .modified
            .cmp(&left.file.modified)
            .then_with(|| left.path.cmp(&right.path))
    });
    candidates.truncate(CLI_LOGS_TO_INCLUDE);
    candidates
}

#[cfg(unix)]
fn collect_llm_log_candidates(logs: &DiagnosticsDirectory) -> Vec<LogCandidate> {
    let mut candidates = logs
        .entry_names()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|name| {
            let name_text = name.to_str()?.to_string();
            if !is_request_log_name(&name_text) {
                return None;
            }
            logs.open_file(&name).ok().map(|file| LogCandidate {
                path: name_text,
                file,
            })
        })
        .collect::<Vec<_>>();
    let (mut numbered, mut temporary): (Vec<_>, Vec<_>) = candidates
        .drain(..)
        .partition(|candidate| llm_log_index(&candidate.path).is_some());
    numbered.sort_by_key(|candidate| llm_log_index(&candidate.path).unwrap_or(usize::MAX));
    temporary.sort_by(|left, right| {
        right
            .file
            .modified
            .cmp(&left.file.modified)
            .then_with(|| left.path.cmp(&right.path))
    });
    if temporary.is_empty() || numbered.len() < LOGS_TO_KEEP {
        numbered.extend(temporary);
        numbered.truncate(LOGS_TO_KEEP);
        numbered
    } else {
        temporary.truncate(1);
        numbered.truncate(LOGS_TO_KEEP.saturating_sub(1));
        temporary.extend(numbered);
        temporary
    }
}

#[cfg(unix)]
fn stable_error(errors: &mut Vec<DiagnosticsError>, path: &str, message: &str) {
    errors.push(DiagnosticsError {
        path: Some(path.to_string()),
        message: message.to_string(),
    });
}

#[cfg(unix)]
fn open_diagnostics_root(
    path: PathBuf,
    label: &str,
    errors: &mut Vec<DiagnosticsError>,
) -> Option<DiagnosticsDirectory> {
    match DiagnosticsDirectory::open_optional(path) {
        Ok(directory) => directory,
        Err(_) => {
            stable_error(errors, label, "Diagnostics source directory is unavailable");
            None
        }
    }
}

pub async fn generate_diagnostics(
    session_manager: &SessionManager,
    session_id: &str,
    level: DiagnosticsLevel,
) -> anyhow::Result<DiagnosticsReport> {
    let system_info = SystemInfo::collect()?;
    let is_full = matches!(level, DiagnosticsLevel::Full);
    #[cfg(not(unix))]
    if is_full {
        anyhow::bail!("Full diagnostics are unavailable on this platform");
    }

    #[cfg(unix)]
    let (session, config, logs, prompts, schedule, scheduled_recipes, errors) = if is_full {
        collect_full_diagnostics(session_manager, session_id).await?
    } else {
        (
            None,
            None,
            DiagnosticsLogs::default(),
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
        )
    };

    #[cfg(not(unix))]
    let (session, config, logs, prompts, schedule, scheduled_recipes, errors) = (
        None,
        None,
        DiagnosticsLogs::default(),
        Vec::new(),
        None,
        Vec::new(),
        Vec::new(),
    );

    Ok(DiagnosticsReport {
        schema_version: 1,
        generated_at: chrono::Utc::now().to_rfc3339(),
        level,
        system: system_info.clone(),
        config,
        extensions: DiagnosticsExtensions {
            enabled: system_info.enabled_extensions,
        },
        session,
        logs,
        prompts,
        schedule,
        scheduled_recipes,
        errors,
    })
}

#[cfg(unix)]
#[allow(clippy::type_complexity)]
async fn collect_full_diagnostics(
    session_manager: &SessionManager,
    session_id: &str,
) -> anyhow::Result<(
    Option<serde_json::Value>,
    Option<DiagnosticsConfig>,
    DiagnosticsLogs,
    Vec<DiagnosticsPrompt>,
    Option<serde_json::Value>,
    Vec<DiagnosticsScheduledRecipe>,
    Vec<DiagnosticsError>,
)> {
    let session_data = session_manager.export_session(session_id).await?;
    let session = Some(serde_json::from_str(&session_data)?);
    let mut errors = Vec::new();

    let config_dir = open_diagnostics_root(Paths::config_dir(), "config", &mut errors);
    let config_text = config_dir.as_ref().and_then(|directory| {
        match directory.open_file("config.yaml".as_ref()) {
            Ok(file) => match file.read_capped(CONFIG_MAX_BYTES) {
                Ok(content) => Some(content),
                Err(_) => {
                    stable_error(
                        &mut errors,
                        "config.yaml",
                        "Configuration file is unavailable",
                    );
                    None
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => {
                stable_error(
                    &mut errors,
                    "config.yaml",
                    "Configuration file is unavailable",
                );
                None
            }
        }
    });
    let config = Some(DiagnosticsConfig {
        config_path: "config.yaml".to_string(),
        config_yaml: config_text.as_ref().map(|content| content.content.clone()),
        truncated: config_text.is_some_and(|content| content.truncated),
    });

    let logs_dir = open_diagnostics_root(Paths::in_state_dir("logs"), "logs", &mut errors);
    let logs = if let Some(logs_dir) = logs_dir.as_ref() {
        DiagnosticsLogs {
            cli: collect_cli_log_candidates(logs_dir)
                .into_iter()
                .filter_map(|candidate| {
                    candidate
                        .file
                        .read_tail(CLI_LOG_MAX_BYTES, CLI_LOG_TAIL_LINES)
                        .ok()
                        .map(|content| DiagnosticsTextFile {
                            path: candidate.path,
                            content: content.content,
                            truncated: content.truncated,
                        })
                })
                .collect(),
            llm: collect_llm_log_candidates(logs_dir)
                .into_iter()
                .filter_map(|candidate| {
                    candidate
                        .file
                        .read_capped(LLM_LOG_MAX_BYTES)
                        .ok()
                        .map(|content| DiagnosticsTextFile {
                            path: candidate.path,
                            content: content.content,
                            truncated: content.truncated,
                        })
                })
                .collect(),
        }
    } else {
        DiagnosticsLogs::default()
    };

    let prompts_dir = config_dir
        .as_ref()
        .and_then(|directory| directory.open_directory("prompts".as_ref()).ok());
    let prompts = template_defaults()
        .into_iter()
        .map(|(name, default_content)| {
            let content = prompts_dir
                .as_ref()
                .and_then(|directory| directory.open_file(name.as_ref()).ok())
                .and_then(|file| file.read_capped(PROMPT_MAX_BYTES).ok())
                .map(|content| content.content)
                .unwrap_or(default_content);
            DiagnosticsPrompt { name, content }
        })
        .collect();

    let data_dir = open_diagnostics_root(Paths::data_dir(), "data", &mut errors);
    let schedule = data_dir.as_ref().and_then(|directory| {
        let file = match directory.open_file("schedule.json".as_ref()) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) => {
                stable_error(&mut errors, "schedule.json", "Schedule file is unavailable");
                return None;
            }
        };
        let content = match file.read_capped(SCHEDULE_MAX_BYTES) {
            Ok(content) if !content.truncated => content.content,
            _ => {
                stable_error(&mut errors, "schedule.json", "Schedule file is unavailable");
                return None;
            }
        };
        serde_json::from_str(&content).ok().or_else(|| {
            stable_error(&mut errors, "schedule.json", "Schedule file is invalid");
            None
        })
    });

    let mut scheduled_recipes = Vec::new();
    if let Some(directory) = data_dir
        .as_ref()
        .and_then(|directory| directory.open_directory("scheduled_recipes".as_ref()).ok())
    {
        for name in directory.entry_names().unwrap_or_default() {
            let Some(name_text) = name.to_str() else {
                continue;
            };
            if !matches!(
                Path::new(name_text)
                    .extension()
                    .and_then(|value| value.to_str()),
                Some("yaml" | "yml" | "json")
            ) {
                continue;
            }
            match directory
                .open_file(&name)
                .and_then(|file| file.read_capped(SCHEDULE_RECIPE_MAX_BYTES))
            {
                Ok(content) if !content.truncated => {
                    scheduled_recipes.push(DiagnosticsScheduledRecipe {
                        path: format!("scheduled_recipes/{name_text}"),
                        content: content.content,
                    });
                }
                _ => stable_error(
                    &mut errors,
                    &format!("scheduled_recipes/{name_text}"),
                    "Scheduled recipe is unavailable",
                ),
            }
        }
    }

    Ok((
        session,
        config,
        logs,
        prompts,
        schedule,
        scheduled_recipes,
        errors,
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn private_directory() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        directory
    }

    #[test]
    fn diagnostics_reader_rejects_symbolic_and_hard_link_aliases() {
        let directory = private_directory();
        let outside = directory.path().join("diagnostics-secret-sentinel");
        fs::write(&outside, "diagnostics-secret-sentinel").unwrap();
        let linked = directory.path().join("linked.log");
        symlink(&outside, &linked).unwrap();
        let hard_link = directory.path().join("hard-linked.log");
        fs::hard_link(&outside, &hard_link).unwrap();

        let root = DiagnosticsDirectory::open_optional(directory.path().canonicalize().unwrap())
            .unwrap()
            .unwrap();
        assert!(root.open_file("linked.log".as_ref()).is_err());
        assert!(root.open_file("hard-linked.log".as_ref()).is_err());
    }

    #[test]
    fn diagnostics_reader_rejects_fifo_and_bounds_regular_files() {
        let directory = private_directory();
        let fifo = directory.path().join("blocked.log");
        let fifo_name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_name.as_ptr(), 0o600) }, 0);
        let oversized = directory.path().join("oversized.log");
        fs::write(&oversized, "x".repeat(4096)).unwrap();

        let root = DiagnosticsDirectory::open_optional(directory.path().canonicalize().unwrap())
            .unwrap()
            .unwrap();
        assert!(root.open_file("blocked.log".as_ref()).is_err());
        let content = root
            .open_file("oversized.log".as_ref())
            .unwrap()
            .read_capped(128)
            .unwrap();
        assert!(content.truncated);
        assert!(content.content.len() < 512);
    }

    #[test]
    fn diagnostics_root_rejects_a_symbolic_directory() {
        let parent = private_directory();
        let real = parent.path().join("real");
        fs::create_dir(&real).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
        let linked = parent.path().join("linked");
        symlink(&real, &linked).unwrap();

        assert!(DiagnosticsDirectory::open_optional(linked).is_err());
    }
}
