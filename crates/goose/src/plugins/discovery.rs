use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::plugins::plugin_install_dir;

pub(in crate::plugins) const PLUGINS_CONFIG_KEY: &str = "plugins";

/// Per-plugin entry stored under the `plugins` map in `config.yaml`, keyed by
/// the plugin's filesystem path.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::plugins) struct PluginConfigEntry {
    pub enabled: bool,
}

/// A plugin found on disk and not disabled by any settings file.
#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    pub name: String,
    pub root: PathBuf,
    pub scope: PluginScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginScope {
    User,
    Project,
}

/// Discover all plugins that should be considered active.
///
/// `project_root`, when supplied, enables project + local scope settings and
/// project-scope `.agents/plugins/` lookups.
pub fn discover_enabled_plugins(
    project_root: Option<&Path>,
) -> anyhow::Result<Vec<DiscoveredPlugin>> {
    discover_enabled_plugins_with_config(project_root, Config::global())
}

pub(crate) fn discover_enabled_plugins_with_config(
    project_root: Option<&Path>,
    config: &Config,
) -> anyhow::Result<Vec<DiscoveredPlugin>> {
    let user_plugins_dir = plugin_install_dir();
    let mut found = Vec::new();

    if let Some(root) = project_root {
        let project_plugins_dir = project_plugin_dir(root);
        if !equivalent_paths(&project_plugins_dir, &user_plugins_dir) {
            found.extend(list_dir_children(&project_plugins_dir).into_iter().map(
                |(name, root)| DiscoveredPlugin {
                    name,
                    root,
                    scope: PluginScope::Project,
                },
            ));
        }
    }
    found.extend(
        list_dir_children(&user_plugins_dir)
            .into_iter()
            .map(|(name, root)| DiscoveredPlugin {
                name,
                root,
                scope: PluginScope::User,
            }),
    );

    let mut enabled_plugins = filter_by_config(found, config)?;
    enabled_plugins.sort_by(|left, right| {
        plugin_scope_rank(left.scope)
            .cmp(&plugin_scope_rank(right.scope))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.root.cmp(&right.root))
    });

    let mut seen_names = HashSet::new();
    Ok(enabled_plugins
        .into_iter()
        .filter(|plugin| seen_names.insert(plugin.name.clone()))
        .collect())
}

fn equivalent_paths(left: &Path, right: &Path) -> bool {
    left == right
        || left
            .canonicalize()
            .ok()
            .zip(right.canonicalize().ok())
            .is_some_and(|(left, right)| left == right)
}

fn plugin_scope_rank(scope: PluginScope) -> u8 {
    match scope {
        PluginScope::Project => 0,
        PluginScope::User => 1,
    }
}

pub(in crate::plugins) fn plugin_config_key(path: &Path) -> Option<String> {
    path.canonicalize()
        .ok()
        .filter(|canonical| canonical.is_dir())
        .map(|canonical| canonical.to_string_lossy().into_owned())
}

/// Apply the exact-path `plugins` map in `config.yaml`. Discovery is read-only:
/// an unknown directory never grants itself permission to load instructions or
/// execute hooks.
fn filter_by_config(
    plugins: Vec<DiscoveredPlugin>,
    config: &Config,
) -> anyhow::Result<Vec<DiscoveredPlugin>> {
    let entries: HashMap<String, PluginConfigEntry> = config
        .get_optional_param(PLUGINS_CONFIG_KEY)?
        .unwrap_or_default();

    Ok(plugins
        .into_iter()
        .filter(|plugin| {
            let entry = plugin_config_key(&plugin.root)
                .and_then(|key| entries.get(&key))
                .or_else(|| {
                    (!plugin.root.is_symlink())
                        .then(|| entries.get(plugin.root.to_string_lossy().as_ref()))
                        .flatten()
                });
            entry.is_some_and(|entry| entry.enabled)
        })
        .collect())
}

fn project_plugin_dir(project_root: &Path) -> PathBuf {
    project_root.join(".agents").join("plugins")
}

fn list_dir_children(dir: &Path) -> Vec<(String, PathBuf)> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let name = path.file_name()?.to_str()?.to_string();
            Some((name, path))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_plugin_dir(root: &Path, name: &str) {
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join("hooks")).unwrap();
        std::fs::write(
            dir.join("hooks").join("hooks.json"),
            r#"{"hooks":{"SessionStart":[{"hooks":[]}]}}"#,
        )
        .unwrap();
    }

    fn write_settings(dir: &Path, contents: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("settings.json"), contents).unwrap();
    }

    fn test_config(dir: &Path) -> Config {
        Config::new(dir.join("config.yaml"), "goose-discovery-test").unwrap()
    }

    fn configure_plugin(config: &Config, path: &Path, enabled: bool) {
        let key = plugin_config_key(path).unwrap();
        config
            .set_param(
                PLUGINS_CONFIG_KEY,
                HashMap::from([(key, PluginConfigEntry { enabled })]),
            )
            .unwrap();
    }

    fn discover_with_config(project: &Path, config: &Config) -> Vec<DiscoveredPlugin> {
        let _guard = env_lock::lock_env([("GOOSE_PATH_ROOT", None::<&str>)]);
        discover_enabled_plugins_with_config(Some(project), config).unwrap()
    }

    #[test]
    fn finds_project_scope_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path();
        let plugin = project.join(".agents/plugins/demo");
        write_plugin_dir(&project.join(".agents/plugins"), "demo");
        let cfg_dir = tempfile::tempdir().unwrap();
        let config = test_config(cfg_dir.path());
        configure_plugin(&config, &plugin, true);

        let found = discover_with_config(project, &config);
        let names: Vec<_> = found.iter().map(|p| p.name.as_str()).collect();
        assert!(names.contains(&"demo"), "got: {names:?}");
        let demo = found.iter().find(|p| p.name == "demo").unwrap();
        assert_eq!(demo.scope, PluginScope::Project);
    }

    #[test]
    fn repository_settings_cannot_grant_plugin_execution() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path();
        write_plugin_dir(&project.join(".agents/plugins"), "demo");

        write_settings(
            &project.join(".config").join("praxis-code"),
            r#"{"enabledPlugins":["demo"]}"#,
        );

        let cfg_dir = tempfile::tempdir().unwrap();
        let config = test_config(cfg_dir.path());
        let found = discover_with_config(project, &config);
        assert!(found.iter().all(|p| p.name != "demo"));
    }

    #[test]
    fn disabled_project_plugin_falls_back_to_enabled_user_plugin_with_same_name() {
        let project = tempfile::tempdir().unwrap();
        let project_plugins = project.path().join(".agents/plugins");
        write_plugin_dir(&project_plugins, "demo");

        let path_root = tempfile::tempdir().unwrap();
        let canonical_path_root = path_root.path().canonicalize().unwrap();
        let user_plugins = canonical_path_root.join(".agents/plugins");
        write_plugin_dir(&user_plugins, "demo");
        let config_dir = tempfile::tempdir().unwrap();
        let config = test_config(config_dir.path());
        config
            .set_param(
                PLUGINS_CONFIG_KEY,
                HashMap::from([
                    (
                        project_plugins.join("demo").to_string_lossy().into_owned(),
                        PluginConfigEntry { enabled: false },
                    ),
                    (
                        user_plugins.join("demo").to_string_lossy().into_owned(),
                        PluginConfigEntry { enabled: true },
                    ),
                ]),
            )
            .unwrap();
        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", canonical_path_root.to_str()),
            ("PLUGINS", None),
        ]);

        let found = discover_enabled_plugins_with_config(Some(project.path()), &config).unwrap();
        let demo: Vec<_> = found
            .into_iter()
            .filter(|plugin| plugin.name == "demo")
            .collect();

        assert_eq!(demo.len(), 1);
        assert_eq!(demo[0].scope, PluginScope::User);
        assert_eq!(demo[0].root, user_plugins.join("demo"));
    }

    #[test]
    fn newly_discovered_plugin_is_disabled_without_mutating_config() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path();
        write_plugin_dir(&project.join(".agents").join("plugins"), "demo");

        let cfg_dir = tempfile::tempdir().unwrap();
        let config = test_config(cfg_dir.path());

        let found = discover_with_config(project, &config);
        assert!(found.is_empty());
        assert!(config
            .get_param::<HashMap<String, PluginConfigEntry>>(PLUGINS_CONFIG_KEY)
            .is_err());
    }

    #[test]
    fn disabled_in_config_drops_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path();
        write_plugin_dir(&project.join(".agents").join("plugins"), "demo");

        let cfg_dir = tempfile::tempdir().unwrap();
        let config = test_config(cfg_dir.path());
        let key = project
            .join(".agents")
            .join("plugins")
            .join("demo")
            .to_string_lossy()
            .to_string();
        let entries = HashMap::from([(key, PluginConfigEntry { enabled: false })]);
        config.set_param(PLUGINS_CONFIG_KEY, entries).unwrap();

        let found = discover_with_config(project, &config);
        assert!(found.iter().all(|p| p.name != "demo"));
    }

    #[test]
    fn enabled_in_config_keeps_plugin_without_modifying_config() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path();
        write_plugin_dir(&project.join(".agents").join("plugins"), "demo");

        let cfg_dir = tempfile::tempdir().unwrap();
        let config = test_config(cfg_dir.path());
        let key = project
            .join(".agents")
            .join("plugins")
            .join("demo")
            .to_string_lossy()
            .to_string();
        config
            .set_param(
                PLUGINS_CONFIG_KEY,
                HashMap::from([(key.clone(), PluginConfigEntry { enabled: true })]),
            )
            .unwrap();

        let found = discover_with_config(project, &config);
        assert!(found.iter().any(|p| p.name == "demo"));

        let entries: HashMap<String, PluginConfigEntry> =
            config.get_param(PLUGINS_CONFIG_KEY).unwrap();
        assert!(entries.get(&key).is_some_and(|e| e.enabled));
    }

    #[test]
    fn orders_plugins_by_scope_then_name() {
        let project = tempfile::tempdir().unwrap();
        write_plugin_dir(&project.path().join(".agents/plugins"), "z-project-plugin");
        write_plugin_dir(&project.path().join(".agents/plugins"), "a-project-plugin");

        let path_root = tempfile::tempdir().unwrap();
        write_plugin_dir(&path_root.path().join(".agents/plugins"), "z-user-plugin");
        write_plugin_dir(&path_root.path().join(".agents/plugins"), "a-user-plugin");
        let config_dir = tempfile::tempdir().unwrap();
        let config = test_config(config_dir.path());
        let entries = [
            project.path().join(".agents/plugins/z-project-plugin"),
            project.path().join(".agents/plugins/a-project-plugin"),
            path_root.path().join(".agents/plugins/z-user-plugin"),
            path_root.path().join(".agents/plugins/a-user-plugin"),
        ]
        .into_iter()
        .map(|path| {
            (
                plugin_config_key(&path).unwrap(),
                PluginConfigEntry { enabled: true },
            )
        })
        .collect::<HashMap<_, _>>();
        config.set_param(PLUGINS_CONFIG_KEY, entries).unwrap();
        let canonical_path_root = path_root.path().canonicalize().unwrap();
        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", canonical_path_root.to_str()),
            ("PLUGINS", None),
        ]);

        let found = discover_enabled_plugins_with_config(Some(project.path()), &config).unwrap();
        let ordered: Vec<_> = found
            .into_iter()
            .map(|plugin| (plugin.name, plugin.scope))
            .collect();

        assert_eq!(
            ordered,
            vec![
                ("a-project-plugin".to_string(), PluginScope::Project),
                ("z-project-plugin".to_string(), PluginScope::Project),
                ("a-user-plugin".to_string(), PluginScope::User),
                ("z-user-plugin".to_string(), PluginScope::User),
            ]
        );
    }

    #[test]
    fn corrupted_plugin_authorization_config_is_rejected() {
        let project = tempfile::tempdir().unwrap();
        let config_dir = tempfile::tempdir().unwrap();
        let config = test_config(config_dir.path());
        std::fs::write(config.path(), "plugins: invalid\n").unwrap();

        assert!(discover_enabled_plugins_with_config(Some(project.path()), &config).is_err());
    }
}
