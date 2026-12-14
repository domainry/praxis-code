#[cfg(unix)]
use crate::config::paths::Paths;
use crate::config::Config;
use include_dir::{include_dir, Dir};
use minijinja::{Environment, Error as MiniJinjaError, Value as MJValue};
use serde::Serialize;
use std::io;
#[cfg(unix)]
use std::path::Path;

const MAX_CUSTOM_PROMPT_BYTES: usize = 256 * 1024;

static CORE_PROMPTS_DIR: Dir = include_dir!("$CARGO_MANIFEST_DIR/src/prompts");

static TEMPLATE_REGISTRY: &[(&str, &str)] = &[
    (
        "system.md",
        "Main system prompt that defines goose's personality and behavior",
    ),
    (
        "compaction.md",
        "Prompt for summarizing conversation history when context limits are reached",
    ),
    (
        "compaction_summary.md",
        "Renders the structured compaction output into the post-compaction context",
    ),
    (
        "compaction_request.md",
        "Asks the model to summarize the conversation it is in when context limits are reached",
    ),
    (
        "subagent_system.md",
        "System prompt for subagents spawned to handle specific tasks",
    ),
    (
        "apps_create.md",
        "Prompt for generating new Goose apps based on the user instructions",
    ),
    (
        "apps_iterate.md",
        "Prompt for updating existing Goose apps based on feedback",
    ),
    (
        "tiny_model_system.md",
        "System prompt for tiny local models using shell command emulation",
    ),
    (
        "session_name.md",
        "System prompt for generating short session names from conversation history",
    ),
];

struct PromptStore;

impl PromptStore {
    fn read(name: &str) -> io::Result<Option<String>> {
        if Config::global().has_runtime_overrides() {
            return Ok(None);
        }
        read_custom_prompt(name)
    }

    fn write(name: &str, content: &str) -> io::Result<()> {
        if Config::global().has_runtime_overrides() {
            return Err(prompt_store_unavailable());
        }
        if content.len() > MAX_CUSTOM_PROMPT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "custom prompt is too large",
            ));
        }
        write_custom_prompt(name, content)
    }

    fn remove(name: &str) -> io::Result<()> {
        if Config::global().has_runtime_overrides() {
            return Err(prompt_store_unavailable());
        }
        remove_custom_prompt(name)
    }
}

fn prompt_store_unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "custom prompt storage is unavailable",
    )
}

#[cfg(unix)]
struct PromptDirectory {
    handle: std::fs::File,
}

#[cfg(unix)]
impl PromptDirectory {
    fn open(create: bool) -> io::Result<Option<Self>> {
        let config = match open_config_directory(create)? {
            Some(config) => config,
            None => return Ok(None),
        };
        let directory = match open_directory_at(&config, "prompts".as_ref()) {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                create_directory_at(&config, "prompts".as_ref())?;
                open_directory_at(&config, "prompts".as_ref())?
            }
            Err(error) => return Err(error),
        };
        validate_prompt_directory(&directory)?;
        Ok(Some(Self { handle: directory }))
    }

    fn read(&self, name: &str) -> io::Result<Option<String>> {
        use std::io::Read;
        use std::os::unix::fs::MetadataExt;

        let file = match open_at(
            &self.handle,
            name.as_ref(),
            libc::O_RDONLY | libc::O_NONBLOCK,
            0,
        ) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
            || metadata.nlink() != 1
            || metadata.len() > MAX_CUSTOM_PROMPT_BYTES as u64
        {
            return Err(prompt_store_unavailable());
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.take((MAX_CUSTOM_PROMPT_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_CUSTOM_PROMPT_BYTES {
            return Err(prompt_store_unavailable());
        }
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| prompt_store_unavailable())
    }

    fn write(&self, name: &str, content: &str) -> io::Result<()> {
        use std::io::Write;
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::PermissionsExt;

        if content.len() > MAX_CUSTOM_PROMPT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "custom prompt is too large",
            ));
        }
        let temporary_name = format!(".prompt-{}.tmp", uuid::Uuid::new_v4());
        let mut temporary = open_at(
            &self.handle,
            temporary_name.as_ref(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NONBLOCK,
            0o600,
        )?;
        let result = (|| {
            temporary.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            temporary.write_all(content.as_bytes())?;
            temporary.sync_all()?;
            let temporary_name = c_name(temporary_name.as_ref())?;
            let destination_name = c_name(name.as_ref())?;
            if unsafe {
                libc::renameat(
                    self.handle.as_raw_fd(),
                    temporary_name.as_ptr(),
                    self.handle.as_raw_fd(),
                    destination_name.as_ptr(),
                )
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = unlink_at(&self.handle, temporary_name.as_ref());
        }
        result
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        match unlink_at(&self.handle, name.as_ref()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

#[cfg(unix)]
fn read_custom_prompt(name: &str) -> io::Result<Option<String>> {
    match PromptDirectory::open(false)? {
        Some(directory) => directory.read(name),
        None => Ok(None),
    }
}

#[cfg(unix)]
fn write_custom_prompt(name: &str, content: &str) -> io::Result<()> {
    PromptDirectory::open(true)?
        .ok_or_else(prompt_store_unavailable)?
        .write(name, content)
}

#[cfg(unix)]
fn remove_custom_prompt(name: &str) -> io::Result<()> {
    match PromptDirectory::open(false)? {
        Some(directory) => directory.remove(name),
        None => Ok(()),
    }
}

#[cfg(not(unix))]
fn read_custom_prompt(_name: &str) -> io::Result<Option<String>> {
    Ok(None)
}

#[cfg(not(unix))]
fn write_custom_prompt(_name: &str, _content: &str) -> io::Result<()> {
    Err(prompt_store_unavailable())
}

#[cfg(not(unix))]
fn remove_custom_prompt(_name: &str) -> io::Result<()> {
    Err(prompt_store_unavailable())
}

#[cfg(unix)]
fn open_config_directory(create: bool) -> io::Result<Option<std::fs::File>> {
    use std::os::unix::fs::MetadataExt;

    let path = Paths::config_dir();
    let directory = match std::fs::symlink_metadata(&path) {
        Ok(_) => open_verified_directory_path(&path)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => create_directory_path(&path)?,
        Err(error) => return Err(error),
    };
    let opened = directory.metadata()?;
    if opened.uid() != unsafe { libc::geteuid() } || opened.mode() & 0o022 != 0 {
        return Err(prompt_store_unavailable());
    }
    Ok(Some(directory))
}

#[cfg(unix)]
fn open_verified_directory_path(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let expected = std::fs::symlink_metadata(path)?;
    if expected.file_type().is_symlink() || !expected.is_dir() {
        return Err(prompt_store_unavailable());
    }
    if path.canonicalize()? != std::path::absolute(path)? {
        return Err(prompt_store_unavailable());
    }
    let directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let opened = directory.metadata()?;
    if (opened.dev(), opened.ino()) != (expected.dev(), expected.ino()) {
        return Err(prompt_store_unavailable());
    }
    Ok(directory)
}

#[cfg(unix)]
fn create_directory_path(path: &Path) -> io::Result<std::fs::File> {
    let mut missing = Vec::new();
    let mut ancestor = path;
    let directory = loop {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => break open_verified_directory_path(ancestor)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let name = ancestor
                    .file_name()
                    .ok_or_else(prompt_store_unavailable)?
                    .to_os_string();
                missing.push(name);
                ancestor = ancestor.parent().ok_or_else(prompt_store_unavailable)?;
            }
            Err(error) => return Err(error),
        }
    };

    missing
        .into_iter()
        .rev()
        .try_fold(directory, |parent, name| {
            create_directory_at(&parent, &name)?;
            open_directory_at(&parent, &name)
        })
}

#[cfg(unix)]
fn validate_prompt_directory(directory: &std::fs::File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let metadata = directory.metadata()?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(prompt_store_unavailable());
    }
    Ok(())
}

#[cfg(unix)]
fn create_directory_at(parent: &std::fs::File, name: &std::ffi::OsStr) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let name = c_name(name)?;
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_directory_at(parent: &std::fs::File, name: &std::ffi::OsStr) -> io::Result<std::fs::File> {
    open_at(
        parent,
        name,
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NONBLOCK,
        0,
    )
}

#[cfg(unix)]
fn open_at(
    parent: &std::fs::File,
    name: &std::ffi::OsStr,
    flags: libc::c_int,
    mode: libc::mode_t,
) -> io::Result<std::fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};

    let name = c_name(name)?;
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            mode as libc::c_uint,
        )
    };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { std::fs::File::from_raw_fd(descriptor) })
}

#[cfg(unix)]
fn unlink_at(parent: &std::fs::File, name: &std::ffi::OsStr) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let name = c_name(name)?;
    if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn c_name(name: &std::ffi::OsStr) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;

    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(prompt_store_unavailable());
    }
    std::ffi::CString::new(name.as_bytes()).map_err(|_| prompt_store_unavailable())
}

/// Information about a template including its content and customization status
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Template {
    pub name: String,
    pub description: String,
    pub default_content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_content: Option<String>,
    pub is_customized: bool,
}

fn builtin_content(name: &str) -> Option<String> {
    CORE_PROMPTS_DIR
        .get_file(name)
        .map(|file| String::from_utf8_lossy(file.contents()).to_string())
        .or_else(|| oi_kit_context_management::templates::builtin_template(name))
}

fn is_registered(name: &str) -> bool {
    TEMPLATE_REGISTRY.iter().any(|(n, _)| *n == name)
}

/// Wrap code in a markdown fence longer than any backtick run it contains,
/// so embedded fences cannot close the block early.
fn code_fence(code: String) -> String {
    let longest_run = code
        .chars()
        .fold((0usize, 0usize), |(max, run), c| {
            if c == '`' {
                (max.max(run + 1), run + 1)
            } else {
                (max, 0)
            }
        })
        .0;
    let fence = "`".repeat((longest_run + 1).max(3));
    format!("{fence}\n{}\n{fence}", code.trim_end_matches('\n'))
}

pub fn render_string<T: Serialize>(
    template_str: &str,
    context: &T,
) -> Result<String, MiniJinjaError> {
    let mut env = Environment::new();
    env.set_trim_blocks(true);
    env.set_lstrip_blocks(true);
    env.add_filter("code_fence", code_fence);
    env.add_template("template", template_str)?;
    let tmpl = env.get_template("template")?;
    let ctx = MJValue::from_serialize(context);
    let rendered = tmpl.render(ctx)?;
    Ok(rendered.trim().to_string())
}

pub fn render_template<T: Serialize>(name: &str, context: &T) -> Result<String, MiniJinjaError> {
    if !is_registered(name) {
        return Err(MiniJinjaError::new(
            minijinja::ErrorKind::TemplateNotFound,
            "Prompt template is not registered",
        ));
    }

    let template_str = PromptStore::read(name)
        .map_err(|_| {
            MiniJinjaError::new(
                minijinja::ErrorKind::InvalidOperation,
                "Custom prompt template is unavailable",
            )
        })?
        .or_else(|| builtin_content(name))
        .ok_or_else(|| {
            MiniJinjaError::new(
                minijinja::ErrorKind::TemplateNotFound,
                "Built-in prompt template is unavailable",
            )
        })?;

    render_string(&template_str, context)
}

pub fn template_source(name: &str) -> Result<String, MiniJinjaError> {
    if !is_registered(name) {
        return Err(MiniJinjaError::new(
            minijinja::ErrorKind::TemplateNotFound,
            "Prompt template is not registered",
        ));
    }
    PromptStore::read(name)
        .map_err(|_| {
            MiniJinjaError::new(
                minijinja::ErrorKind::InvalidOperation,
                "Custom prompt template is unavailable",
            )
        })?
        .or_else(|| builtin_content(name))
        .ok_or_else(|| {
            MiniJinjaError::new(
                minijinja::ErrorKind::TemplateNotFound,
                "Built-in prompt template is unavailable",
            )
        })
}

pub fn get_template(name: &str) -> io::Result<Option<Template>> {
    let Some((_, description)) = TEMPLATE_REGISTRY.iter().find(|(n, _)| *n == name) else {
        return Ok(None);
    };

    let Some(default_content) = builtin_content(name) else {
        return Ok(None);
    };
    let user_content = PromptStore::read(name)?;
    let is_customized = user_content.is_some();

    Ok(Some(Template {
        name: name.to_string(),
        description: description.to_string(),
        default_content,
        user_content,
        is_customized,
    }))
}

pub fn save_template(name: &str, content: &str) -> std::io::Result<()> {
    if !is_registered(name) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Prompt template is not registered",
        ));
    }

    PromptStore::write(name, content)
}

/// Reset a template to its default by removing the user customization.
pub fn reset_template(name: &str) -> std::io::Result<()> {
    if !is_registered(name) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Prompt template is not registered",
        ));
    }

    PromptStore::remove(name)
}

pub fn list_templates() -> io::Result<Vec<Template>> {
    TEMPLATE_REGISTRY
        .iter()
        .filter_map(|(name, description)| {
            builtin_content(name).map(|default_content| (*name, *description, default_content))
        })
        .map(|(name, description, default_content)| {
            let user_content = PromptStore::read(name)?;
            let is_customized = user_content.is_some();

            Ok(Template {
                name: name.to_string(),
                description: description.to_string(),
                default_content,
                user_content,
                is_customized,
            })
        })
        .collect()
}

pub(crate) fn template_defaults() -> Vec<(String, String)> {
    TEMPLATE_REGISTRY
        .iter()
        .filter_map(|(name, _)| builtin_content(name).map(|content| ((*name).to_string(), content)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[cfg(unix)]
    fn test_prompt_directory() -> (tempfile::TempDir, PromptDirectory) {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let handle =
            open_verified_directory_path(&directory.path().canonicalize().unwrap()).unwrap();
        (directory, PromptDirectory { handle })
    }

    #[test]
    fn test_get_template() {
        assert!(is_registered("system.md"));
        assert!(!builtin_content("system.md").unwrap().is_empty());
    }

    #[test]
    fn test_render_template() {
        let context: HashMap<String, String> = HashMap::new();
        let result = render_string(&builtin_content("system.md").unwrap(), &context);
        assert!(result.is_ok(), "Should be able to render system.md");
        assert!(!result.unwrap().is_empty());
    }

    #[test]
    fn test_list_templates() {
        let templates = template_defaults();
        assert_eq!(templates.len(), TEMPLATE_REGISTRY.len());

        let has_system = templates.iter().any(|(name, _)| name == "system.md");
        assert!(has_system, "system.md should be in the template list");

        for (_, content) in templates {
            assert!(!content.is_empty(), "Each template should have content");
        }
    }

    #[cfg(unix)]
    #[test]
    fn prompt_store_rejects_symbolic_hard_link_and_fifo_sources() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::symlink;

        let (directory, store) = test_prompt_directory();
        let source = directory.path().join("prompt-secret-sentinel");
        std::fs::write(&source, "prompt-secret-sentinel").unwrap();
        symlink(&source, directory.path().join("system.md")).unwrap();
        assert!(store.read("system.md").is_err());

        std::fs::remove_file(directory.path().join("system.md")).unwrap();
        std::fs::hard_link(&source, directory.path().join("system.md")).unwrap();
        assert!(store.read("system.md").is_err());

        std::fs::remove_file(directory.path().join("system.md")).unwrap();
        let fifo = directory.path().join("system.md");
        let fifo = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(store.read("system.md").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn prompt_store_atomically_replaces_alias_without_touching_target() {
        use std::os::unix::fs::{symlink, MetadataExt};

        let (directory, store) = test_prompt_directory();
        let target = directory.path().join("target-secret");
        std::fs::write(&target, "target-secret").unwrap();
        symlink(&target, directory.path().join("system.md")).unwrap();

        store.write("system.md", "trusted prompt").unwrap();

        assert_eq!(std::fs::read_to_string(&target).unwrap(), "target-secret");
        assert_eq!(store.read("system.md").unwrap().unwrap(), "trusted prompt");
        let metadata = std::fs::metadata(directory.path().join("system.md")).unwrap();
        assert_eq!(metadata.mode() & 0o777, 0o600);
        assert_eq!(metadata.nlink(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn prompt_store_rejects_oversized_content_and_linked_root() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let (directory, store) = test_prompt_directory();
        assert!(store
            .write("system.md", &"x".repeat(MAX_CUSTOM_PROMPT_BYTES + 1))
            .is_err());

        let real = directory.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        let linked = directory.path().join("linked");
        symlink(&real, &linked).unwrap();
        assert!(open_verified_directory_path(&linked).is_err());
    }
}
