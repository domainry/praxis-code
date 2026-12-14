use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::paths::Paths;
use crate::providers::private_file::write_private_file;

pub(crate) const MAX_SCHEDULE_RECIPE_BYTES: u64 = 1024 * 1024;
#[cfg_attr(not(feature = "scheduler"), allow(dead_code))]
pub(crate) const MAX_SCHEDULER_STATE_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_SCHEDULE_ID_BYTES: usize = 128;

#[cfg_attr(not(feature = "scheduler"), allow(dead_code))]
pub struct ValidatedScheduleRecipe {
    pub(super) bytes: Vec<u8>,
    pub(super) source: PathBuf,
}

#[cfg_attr(not(feature = "scheduler"), allow(dead_code))]
impl ValidatedScheduleRecipe {
    pub(crate) fn new(bytes: Vec<u8>, source: PathBuf) -> Self {
        Self { bytes, source }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg_attr(not(feature = "scheduler"), allow(dead_code))]
pub(crate) fn open_regular_schedule_recipe(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use winapi::um::winbase::FILE_FLAG_OPEN_REPARSE_POINT;

        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Recipe path must reference a regular file",
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o022 != 0
            || metadata.nlink() != 1
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Recipe file ownership or permissions are invalid",
            ));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use winapi::um::winnt::FILE_ATTRIBUTE_REPARSE_POINT;

        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Recipe path must not reference a reparse point",
            ));
        }
    }
    Ok(file)
}

#[cfg_attr(not(feature = "scheduler"), allow(dead_code))]
pub(super) fn write_schedule_recipe_bytes(
    destination: &Path,
    bytes: &[u8],
) -> Result<(), SchedulerError> {
    if bytes.len() as u64 > MAX_SCHEDULE_RECIPE_BYTES {
        return Err(SchedulerError::RecipeLoadError(format!(
            "Recipe file exceeds the {MAX_SCHEDULE_RECIPE_BYTES} byte limit"
        )));
    }
    let contents = std::str::from_utf8(bytes).map_err(|_| {
        SchedulerError::RecipeLoadError("Recipe file must be valid UTF-8".to_string())
    })?;
    write_private_file(destination, contents).map_err(SchedulerError::StorageError)
}

pub fn get_default_scheduler_storage_path() -> Result<PathBuf, io::Error> {
    Ok(Paths::data_dir().join("schedule.json"))
}

pub fn get_default_scheduled_recipes_dir() -> Result<PathBuf, SchedulerError> {
    Ok(Paths::data_dir().join("scheduled_recipes"))
}

pub(crate) fn schedule_origin_key(path: &Path) -> io::Result<String> {
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Recipe path is invalid"))?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    let identity = parent.join(file_name);
    let mut digest = Sha256::new();
    digest.update(b"praxis-schedule-origin-v1\0");
    digest.update(identity.to_string_lossy().as_bytes());
    let mut encoded = String::with_capacity(64);
    for byte in digest.finalize() {
        use std::fmt::Write as _;
        write!(encoded, "{byte:02x}").expect("writing to a string cannot fail");
    }
    Ok(encoded)
}

pub(crate) fn validate_schedule_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_SCHEDULE_ID_BYTES
        && id.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | ' ')
        })
}

#[derive(Debug)]
pub enum SchedulerError {
    JobIdExists(String),
    JobNotFound(String),
    JobAlreadyRunning,
    JobRunning,
    JobNotRunning,
    JobCancelled,
    StorageError(io::Error),
    ScheduleValidationError(String),
    RecipeLoadError(String),
    AgentSetupError(String),
    PersistError(String),
    CronParseError(String),
    SchedulerInternalError(String),
    AnyhowError(anyhow::Error),
}

impl std::fmt::Display for SchedulerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SchedulerError::JobIdExists(_) => write!(f, "Schedule already exists"),
            SchedulerError::JobNotFound(_) => write!(f, "Schedule was not found"),
            SchedulerError::JobAlreadyRunning => write!(f, "Schedule is already running"),
            SchedulerError::JobRunning => write!(f, "Schedule is currently running"),
            SchedulerError::JobNotRunning => write!(f, "Schedule is not running"),
            SchedulerError::JobCancelled => write!(f, "Schedule was cancelled"),
            SchedulerError::StorageError(_) => write!(f, "Scheduler storage failed"),
            SchedulerError::ScheduleValidationError(_) => {
                write!(f, "Schedule definition is invalid")
            }
            SchedulerError::RecipeLoadError(_) => write!(f, "Schedule recipe is invalid"),
            SchedulerError::AgentSetupError(_) => write!(f, "Scheduler agent setup failed"),
            SchedulerError::PersistError(_) => write!(f, "Schedule persistence failed"),
            SchedulerError::CronParseError(_) => write!(f, "Cron expression is invalid"),
            SchedulerError::SchedulerInternalError(_) => {
                write!(f, "Scheduler internal operation failed")
            }
            SchedulerError::AnyhowError(_) => write!(f, "Scheduler operation failed"),
        }
    }
}

impl std::error::Error for SchedulerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SchedulerError::StorageError(e) => Some(e),
            SchedulerError::AnyhowError(e) => Some(e.as_ref()),
            _ => None,
        }
    }
}

impl From<io::Error> for SchedulerError {
    fn from(err: io::Error) -> Self {
        SchedulerError::StorageError(err)
    }
}

impl From<serde_json::Error> for SchedulerError {
    fn from(err: serde_json::Error) -> Self {
        SchedulerError::PersistError(err.to_string())
    }
}

impl From<anyhow::Error> for SchedulerError {
    fn from(err: anyhow::Error) -> Self {
        SchedulerError::AnyhowError(err)
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ScheduledJob {
    pub id: String,
    pub source: String,
    pub cron: String,
    pub last_run: Option<DateTime<Utc>>,
    pub currently_running: bool,
    pub paused: bool,
    pub current_session_id: Option<String>,
    pub process_start_time: Option<DateTime<Utc>>,
    pub parameters: Vec<(String, String)>,
    pub origin_key: Option<String>,
    pub recipe_sha256: String,
}
