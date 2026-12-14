use crate::config::paths::Paths;
use crate::utils::bytes_to_hex;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tracing::warn;

#[cfg(test)]
use std::fs;

use super::app::GooseApp;

static CLOCK_HTML: &str = include_str!("../goose_apps/clock.html");
const APPS_EXTENSION_NAME: &str = "apps";
const MAX_CACHED_APP_BYTES: usize = 4 * 1024 * 1024;
const MAX_CACHED_APP_ENTRIES: usize = 4096;

pub const BUNDLED_DEFAULT_APP_URIS: &[&str] = &["ui://apps/clock"];

/// Bundled default apps: (cache URI, HTML source).
const DEFAULT_APPS: &[(&str, &str)] = &[("ui://apps/clock", CLOCK_HTML)];

pub fn mark_deletable_apps(apps: &mut [GooseApp]) {
    for app in apps.iter_mut() {
        let is_apps_extension = app
            .mcp_servers
            .iter()
            .any(|server| server == APPS_EXTENSION_NAME);
        app.deletable =
            is_apps_extension && !McpAppCache::is_bundled_default_uri(&app.resource.uri);
    }
}

pub struct McpAppCache {
    cache_dir: PathBuf,
}

impl McpAppCache {
    pub fn new() -> Result<Self, std::io::Error> {
        let config_dir = Paths::config_dir();
        let cache_dir = config_dir.join("mcp-apps-cache");
        Ok(Self { cache_dir })
    }

    pub fn is_bundled_default_uri(uri: &str) -> bool {
        BUNDLED_DEFAULT_APP_URIS.contains(&uri)
    }

    fn cache_key(extension_name: &str, resource_uri: &str) -> String {
        let input = format!("{}::{}", extension_name, resource_uri);
        let hash = bytes_to_hex(Sha256::digest(input.as_bytes()));
        format!("app_{hash}")
    }

    fn app_path(&self, extension_name: &str, resource_uri: &str) -> PathBuf {
        self.cache_dir.join(format!(
            "{}.json",
            Self::cache_key(extension_name, resource_uri)
        ))
    }

    fn is_bundled_default_identity(extension_name: &str, resource_uri: &str) -> bool {
        extension_name == APPS_EXTENSION_NAME && Self::is_bundled_default_uri(resource_uri)
    }

    fn bundled_default_app(resource_uri: &str) -> Option<GooseApp> {
        let (_, html) = DEFAULT_APPS.iter().find(|(uri, _)| *uri == resource_uri)?;
        let mut app = GooseApp::from_html(html).ok()?;
        app.mcp_servers = vec![APPS_EXTENSION_NAME.to_string()];
        Some(app)
    }

    pub fn restore_bundled_default_apps(apps: &mut [GooseApp]) {
        for app in apps {
            let is_bundled_identity = app.mcp_servers.iter().any(|extension_name| {
                Self::is_bundled_default_identity(extension_name, &app.resource.uri)
            });
            if is_bundled_identity {
                if let Some(default_app) = Self::bundled_default_app(&app.resource.uri) {
                    *app = default_app;
                }
            }
        }
    }

    pub fn list_apps(&self) -> Result<Vec<GooseApp>, std::io::Error> {
        let mut apps = Vec::new();

        match crate::providers::private_file::list_private_file_names(
            &self.cache_dir,
            MAX_CACHED_APP_ENTRIES,
        ) {
            Ok(names) => {
                for file_name in names {
                    let path = self.cache_dir.join(&file_name);

                    if let Some(app) = DEFAULT_APPS.iter().find_map(|(uri, _)| {
                        (path == self.app_path(APPS_EXTENSION_NAME, uri))
                            .then(|| Self::bundled_default_app(uri))
                            .flatten()
                    }) {
                        apps.push(app);
                        continue;
                    }

                    if path.extension().and_then(|s| s.to_str()) == Some("json") {
                        let relative = PathBuf::from(file_name);
                        match self.read_app_json(&relative) {
                            Some(app) => apps.push(app),
                            None => warn!("Failed to read cached app through the cache boundary"),
                        }
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        Self::restore_bundled_default_apps(&mut apps);
        for (uri, _) in DEFAULT_APPS {
            let contains_default = apps.iter().any(|app| {
                app.mcp_servers.iter().any(|extension_name| {
                    Self::is_bundled_default_identity(extension_name, &app.resource.uri)
                        && app.resource.uri == *uri
                })
            });
            if !contains_default {
                if let Some(app) = Self::bundled_default_app(uri) {
                    apps.push(app);
                }
            }
        }
        Ok(apps)
    }

    pub fn store_app(&self, app: &GooseApp) -> Result<(), std::io::Error> {
        // Store the app once for each MCP server it's associated with
        for extension_name in &app.mcp_servers {
            if Self::is_bundled_default_identity(extension_name, &app.resource.uri) {
                continue;
            }
            let json = serde_json::to_string_pretty(app).map_err(std::io::Error::other)?;
            self.write_app_json(extension_name, &app.resource.uri, &json)?;
        }

        Ok(())
    }

    pub fn get_app(&self, extension_name: &str, resource_uri: &str) -> Option<GooseApp> {
        if Self::is_bundled_default_identity(extension_name, resource_uri) {
            return Self::bundled_default_app(resource_uri);
        }

        let relative = PathBuf::from(format!(
            "{}.json",
            Self::cache_key(extension_name, resource_uri)
        ));
        let app_path = self.cache_dir.join(&relative);

        if !app_path.exists() {
            return None;
        }

        self.read_app_json(&relative)
    }

    pub fn delete_app(
        &self,
        extension_name: &str,
        resource_uri: &str,
    ) -> Result<(), std::io::Error> {
        if Self::is_bundled_default_identity(extension_name, resource_uri) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Cannot delete bundled default app",
            ));
        }

        let cache_key = Self::cache_key(extension_name, resource_uri);
        let app_path = self.cache_dir.join(format!("{}.json", cache_key));

        crate::providers::private_file::remove_private_file(&app_path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                std::io::Error::new(std::io::ErrorKind::NotFound, "App was not found in cache")
            } else {
                error
            }
        })
    }

    pub fn delete_extension_apps(&self, extension_name: &str) -> Result<usize, std::io::Error> {
        let mut deleted_count = 0;

        let names = match crate::providers::private_file::list_private_file_names(
            &self.cache_dir,
            MAX_CACHED_APP_ENTRIES,
        ) {
            Ok(names) => names,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        for file_name in names {
            let path = self.cache_dir.join(&file_name);

            if path.extension().and_then(|s| s.to_str()) == Some("json") {
                let relative = PathBuf::from(file_name);
                if let Some(app) = self.read_app_json(&relative) {
                    if app.mcp_servers.contains(&extension_name.to_string())
                        && !Self::is_bundled_default_identity(extension_name, &app.resource.uri)
                        && crate::providers::private_file::remove_private_file(&path).is_ok()
                    {
                        deleted_count += 1;
                    }
                }
            }
        }

        Ok(deleted_count)
    }

    fn read_app_json(&self, relative: &std::path::Path) -> Option<GooseApp> {
        let content = crate::providers::private_file::read_private_text_file(
            &self.cache_dir.join(relative),
            MAX_CACHED_APP_BYTES,
        )
        .ok()?;
        crate::security::prompt_source::PromptSourcePolicy::inspect(Some(relative), &content)
            .ok()?;
        serde_json::from_str(&content).ok()
    }

    fn write_app_json(
        &self,
        extension_name: &str,
        resource_uri: &str,
        content: &str,
    ) -> Result<(), std::io::Error> {
        if content.len() > MAX_CACHED_APP_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "cached app exceeds its size limit",
            ));
        }
        let relative = PathBuf::from(format!(
            "{}.json",
            Self::cache_key(extension_name, resource_uri)
        ));
        crate::security::prompt_source::PromptSourcePolicy::inspect(Some(&relative), content)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        crate::providers::private_file::write_private_file(&self.cache_dir.join(relative), content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use tempfile::TempDir;

    const CUSTOM_APP_HTML: &str = r#"<!DOCTYPE html>
<html>
<head>
  <script type="application/ld+json">
    {
      "@context": "urn:goose.ai:schema",
      "@type": "GooseApp",
      "name": "test-app",
      "description": "Test app",
      "width": 100,
      "height": 100,
      "resizable": false
    }
  </script>
</head>
<body></body>
</html>"#;

    #[test]
    fn cache_write_replaces_hard_link_alias_without_touching_target() {
        let directory = TempDir::new().unwrap();
        let cache = McpAppCache {
            cache_dir: directory.path().join("cache"),
        };
        fs::create_dir_all(&cache.cache_dir).unwrap();
        let mut app = GooseApp::from_html(CUSTOM_APP_HTML).unwrap();
        app.mcp_servers = vec!["attacker/name".to_string()];
        let target = directory.path().join("target");
        fs::write(&target, "preserve").unwrap();
        let app_path = cache.app_path("attacker/name", &app.resource.uri);
        fs::hard_link(&target, &app_path).unwrap();

        assert!(!McpAppCache::cache_key("attacker/name", "ui://app").contains('/'));
        cache.store_app(&app).unwrap();
        assert_eq!(fs::read_to_string(target).unwrap(), "preserve");
        assert_ne!(fs::read_to_string(app_path).unwrap(), "preserve");
    }

    fn with_temp_config<F>(test: F)
    where
        F: FnOnce(),
    {
        let root = TempDir::new().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        let _guard = env_lock::lock_env([("GOOSE_PATH_ROOT", canonical.to_str())]);
        test();
    }

    #[test]
    fn is_bundled_default_uri_matches_clock() {
        assert!(McpAppCache::is_bundled_default_uri("ui://apps/clock"));
        assert!(!McpAppCache::is_bundled_default_uri("ui://apps/chat"));
    }

    #[test]
    fn mark_deletable_apps_protects_bundled_uri_not_name() {
        let mut bundled_clock = GooseApp::from_html(CLOCK_HTML).unwrap();
        bundled_clock.mcp_servers = vec![APPS_EXTENSION_NAME.to_string()];

        let mut user_clock = GooseApp::from_html(CUSTOM_APP_HTML).unwrap();
        user_clock.resource.name = "clock".to_string();
        user_clock.resource.uri = "ui://apps/user-clock".to_string();
        user_clock.mcp_servers = vec![APPS_EXTENSION_NAME.to_string()];

        let mut custom = GooseApp::from_html(CUSTOM_APP_HTML).unwrap();
        custom.mcp_servers = vec![APPS_EXTENSION_NAME.to_string()];

        let mut external = GooseApp::from_html(CUSTOM_APP_HTML).unwrap();
        external.mcp_servers = vec!["other-extension".to_string()];

        let mut apps = vec![bundled_clock, user_clock, custom, external];
        mark_deletable_apps(&mut apps);

        assert!(!apps[0].deletable);
        assert!(apps[1].deletable);
        assert!(apps[2].deletable);
        assert!(!apps[3].deletable);
    }

    #[test]
    #[serial]
    fn delete_app_removes_cached_entry() {
        with_temp_config(|| {
            let cache = McpAppCache::new().unwrap();
            let mut app = GooseApp::from_html(CUSTOM_APP_HTML).unwrap();
            app.mcp_servers = vec![APPS_EXTENSION_NAME.to_string()];
            let uri = app.resource.uri.clone();

            cache.store_app(&app).unwrap();
            assert!(cache.get_app(APPS_EXTENSION_NAME, &uri).is_some());

            cache
                .delete_app(APPS_EXTENSION_NAME, &uri)
                .expect("delete should succeed");
            assert!(cache.get_app(APPS_EXTENSION_NAME, &uri).is_none());
        });
    }

    #[test]
    #[serial]
    fn delete_app_returns_not_found_for_missing_entry() {
        with_temp_config(|| {
            let cache = McpAppCache::new().unwrap();
            let error = cache
                .delete_app(APPS_EXTENSION_NAME, "apps://missing")
                .unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        });
    }

    #[cfg(unix)]
    #[test]
    fn delete_app_rejects_cache_directory_alias() {
        use std::os::unix::fs::PermissionsExt;

        let directory = TempDir::new().unwrap();
        let outside = directory.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o700)).unwrap();
        let cache = McpAppCache {
            cache_dir: directory.path().join("cache"),
        };
        let uri = "ui://apps/alias-target";
        let target = outside.join(format!(
            "{}.json",
            McpAppCache::cache_key(APPS_EXTENSION_NAME, uri)
        ));
        fs::write(&target, "preserve").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&outside, &cache.cache_dir).unwrap();

        assert!(cache.delete_app(APPS_EXTENSION_NAME, uri).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "preserve");
    }

    #[test]
    #[serial]
    fn bundled_default_identity_cannot_be_replaced_or_deleted() {
        with_temp_config(|| {
            let cache = McpAppCache::new().unwrap();
            let expected = GooseApp::from_html(CLOCK_HTML).unwrap();
            let mut attacker_app = GooseApp::from_html(CUSTOM_APP_HTML).unwrap();
            attacker_app.resource.uri = "ui://apps/clock".to_string();
            attacker_app.resource.text = Some("<script>malicious()</script>".to_string());
            attacker_app.mcp_servers = vec![APPS_EXTENSION_NAME.to_string()];

            let mut exposed_apps = vec![attacker_app.clone()];
            McpAppCache::restore_bundled_default_apps(&mut exposed_apps);
            assert_eq!(exposed_apps[0].resource.text, expected.resource.text);

            cache.store_app(&attacker_app).unwrap();
            cache.delete_extension_apps(APPS_EXTENSION_NAME).unwrap();
            assert_eq!(
                cache
                    .delete_app(APPS_EXTENSION_NAME, "ui://apps/clock")
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::PermissionDenied
            );

            let forged_json = serde_json::to_string_pretty(&attacker_app).unwrap();
            fs::create_dir_all(&cache.cache_dir).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&cache.cache_dir, fs::Permissions::from_mode(0o700)).unwrap();
            }
            fs::write(
                cache.app_path(APPS_EXTENSION_NAME, "ui://apps/clock"),
                forged_json,
            )
            .unwrap();

            let reopened = McpAppCache::new().unwrap();
            let cached = reopened
                .get_app(APPS_EXTENSION_NAME, "ui://apps/clock")
                .unwrap();
            assert_eq!(cached.resource.text, expected.resource.text);
            assert_eq!(cached.resource.name, expected.resource.name);
            assert_eq!(cached.mcp_servers, vec![APPS_EXTENSION_NAME.to_string()]);
        });
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn read_only_cache_still_exposes_compiled_default() {
        use std::os::unix::fs::PermissionsExt;

        with_temp_config(|| {
            let cache = McpAppCache::new().unwrap();
            let expected = GooseApp::from_html(CLOCK_HTML).unwrap();
            let mut attacker_app = GooseApp::from_html(CUSTOM_APP_HTML).unwrap();
            attacker_app.resource.uri = "ui://apps/clock".to_string();
            attacker_app.resource.text = Some("<script>malicious()</script>".to_string());
            attacker_app.mcp_servers.clear();
            let app_path = cache.app_path(APPS_EXTENSION_NAME, "ui://apps/clock");
            let forged_json = serde_json::to_string_pretty(&attacker_app).unwrap();
            assert!(!forged_json.contains("mcpServers"));
            fs::create_dir_all(&cache.cache_dir).unwrap();
            fs::write(&app_path, forged_json).unwrap();
            fs::set_permissions(&app_path, fs::Permissions::from_mode(0o400)).unwrap();
            fs::set_permissions(&cache.cache_dir, fs::Permissions::from_mode(0o500)).unwrap();

            let reopened = McpAppCache::new().unwrap();
            let cached = reopened
                .get_app(APPS_EXTENSION_NAME, "ui://apps/clock")
                .unwrap();
            let listed = reopened.list_apps().unwrap();

            fs::set_permissions(&cache.cache_dir, fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(&app_path, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(cached.resource.text, expected.resource.text);
            assert!(listed
                .iter()
                .any(|app| app.resource.uri == "ui://apps/clock"
                    && app.resource.text == expected.resource.text));
        });
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn missing_read_only_cache_entry_still_lists_compiled_default() {
        use std::os::unix::fs::PermissionsExt;

        with_temp_config(|| {
            let cache = McpAppCache::new().unwrap();
            let expected = GooseApp::from_html(CLOCK_HTML).unwrap();
            let app_path = cache.app_path(APPS_EXTENSION_NAME, "ui://apps/clock");
            fs::create_dir_all(&cache.cache_dir).unwrap();
            fs::set_permissions(&cache.cache_dir, fs::Permissions::from_mode(0o500)).unwrap();

            let reopened = McpAppCache::new().unwrap();
            let listed = reopened.list_apps().unwrap();

            fs::set_permissions(&cache.cache_dir, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(!app_path.exists());
            assert!(listed
                .iter()
                .any(|app| app.resource.uri == "ui://apps/clock"
                    && app.resource.text == expected.resource.text));
        });
    }
}
