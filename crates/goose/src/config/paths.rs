use etcetera::{choose_app_strategy, AppStrategy, AppStrategyArgs};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static RUNTIME_PATH_ROOT: OnceLock<PathBuf> = OnceLock::new();

pub struct Paths;

impl Paths {
    fn get_dir(dir_type: DirType) -> PathBuf {
        if let Some(base) = Self::path_root() {
            match dir_type {
                DirType::Config => base.join("config"),
                DirType::Data => base.join("data"),
                DirType::State => base.join("state"),
                DirType::Plugins => base.join(".agents").join("plugins"),
                DirType::Agents => base.join(".agents").join("agents"),
                DirType::AgentsHome => base.join(".agents"),
            }
        } else {
            let strategy = choose_app_strategy(AppStrategyArgs {
                top_level_domain: "com".to_string(),
                author: "Domainry".to_string(),
                app_name: "Praxis Code".to_string(),
            })
            .expect("Praxis Code requires a home directory");

            match dir_type {
                DirType::Config => strategy.config_dir(),
                DirType::Data => strategy.data_dir(),
                DirType::State => strategy.state_dir().unwrap_or(strategy.data_dir()),
                DirType::Plugins => strategy.home_dir().join(".agents").join("plugins"),
                DirType::Agents => strategy.home_dir().join(".agents").join("agents"),
                DirType::AgentsHome => strategy.home_dir().join(".agents"),
            }
        }
    }

    pub(crate) fn install_runtime_root(root: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            root.is_absolute(),
            "Praxis Runtime path root must be absolute"
        );
        let metadata = std::fs::symlink_metadata(root)?;
        anyhow::ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Praxis Runtime path root must be a real directory"
        );
        let canonical = root.canonicalize()?;
        anyhow::ensure!(
            canonical == root,
            "Praxis Runtime path root must not traverse symbolic links"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};

            anyhow::ensure!(
                metadata.permissions().mode() & 0o077 == 0,
                "Praxis Runtime path root must be private"
            );
            // SAFETY: geteuid has no arguments and only returns process identity metadata.
            let effective_uid = unsafe { libc::geteuid() };
            anyhow::ensure!(
                metadata.uid() == effective_uid,
                "Praxis Runtime path root must belong to the Runtime user"
            );
        }
        RUNTIME_PATH_ROOT
            .set(canonical)
            .map_err(|_| anyhow::anyhow!("Praxis Runtime path root is already sealed"))
    }

    pub(crate) fn path_root() -> Option<PathBuf> {
        Self::resolve_path_root(
            RUNTIME_PATH_ROOT.get().map(PathBuf::as_path),
            std::env::var_os("GOOSE_PATH_ROOT"),
        )
    }

    fn resolve_path_root(runtime_root: Option<&Path>, value: Option<OsString>) -> Option<PathBuf> {
        runtime_root
            .map(Path::to_path_buf)
            .or_else(|| Self::validated_path_root(value))
    }

    fn validated_path_root(value: Option<OsString>) -> Option<PathBuf> {
        value.map(PathBuf::from).filter(|path| path.is_absolute())
    }

    pub fn config_dir() -> PathBuf {
        Self::get_dir(DirType::Config)
    }

    pub fn data_dir() -> PathBuf {
        Self::get_dir(DirType::Data)
    }

    pub fn state_dir() -> PathBuf {
        Self::get_dir(DirType::State)
    }

    pub fn plugins_dir() -> PathBuf {
        Self::get_dir(DirType::Plugins)
    }

    pub fn agents_dir() -> PathBuf {
        Self::get_dir(DirType::Agents)
    }

    pub fn agents_home_dir() -> PathBuf {
        Self::get_dir(DirType::AgentsHome)
    }

    pub fn in_agents_home_dir(subpath: &str) -> PathBuf {
        Self::agents_home_dir().join(subpath)
    }

    pub fn in_state_dir(subpath: &str) -> PathBuf {
        Self::state_dir().join(subpath)
    }

    pub fn in_config_dir(subpath: &str) -> PathBuf {
        Self::config_dir().join(subpath)
    }

    pub fn in_data_dir(subpath: &str) -> PathBuf {
        Self::data_dir().join(subpath)
    }
}

enum DirType {
    Config,
    Data,
    State,
    Plugins,
    Agents,
    AgentsHome,
}

#[cfg(test)]
mod tests {
    use super::Paths;
    use std::ffi::OsString;

    #[test]
    fn path_root_requires_an_absolute_path() {
        assert_eq!(Paths::validated_path_root(None), None);
        assert_eq!(Paths::validated_path_root(Some(OsString::new())), None);
        assert_eq!(
            Paths::validated_path_root(Some(OsString::from("relative/root"))),
            None
        );

        let absolute = std::env::current_dir()
            .unwrap()
            .join("nonexistent-praxis-root");
        assert_eq!(
            Paths::validated_path_root(Some(absolute.clone().into_os_string())),
            Some(absolute)
        );
    }

    #[test]
    fn sealed_runtime_root_ignores_process_environment() {
        let runtime_root = std::env::current_dir()
            .unwrap()
            .join("managed-runtime-root");
        let injected_root = std::env::current_dir().unwrap().join("injected-root");

        assert_eq!(
            Paths::resolve_path_root(
                Some(runtime_root.as_path()),
                Some(injected_root.into_os_string())
            ),
            Some(runtime_root)
        );
    }
}
