use super::*;
use crate::config::paths::Paths;
use crate::goose_apps::{fetch_mcp_apps, mark_deletable_apps, GooseApp, McpAppCache};

const APPS_EXTENSION_NAME: &str = "apps";

impl AcpConnection {
    pub(super) async fn on_list_apps(
        &self,
        req: AppsListRequest,
    ) -> Result<AppsListResponse, agent_client_protocol::Error> {
        let cache = McpAppCache::new().ok();

        let Some(session_id) = req.session_id else {
            let mut apps = cache
                .as_ref()
                .and_then(|cache| cache.list_apps().ok())
                .unwrap_or_default();
            mark_deletable_apps(&mut apps);
            return Ok(AppsListResponse {
                apps: apps_to_values(apps)?,
            });
        };

        self.open_session(&session_id).await?;
        let lease = self
            .services
            .current_tools(&session_id)
            .await
            .internal_err()?;
        let mut apps = fetch_mcp_apps(&lease).await;

        McpAppCache::restore_bundled_default_apps(&mut apps);

        if let Some(cache) = cache.as_ref() {
            let active_extensions = apps
                .iter()
                .flat_map(|app| app.mcp_servers.iter().cloned())
                .collect::<std::collections::HashSet<_>>();

            for extension_name in active_extensions {
                if cache.delete_extension_apps(&extension_name).is_err() {
                    warn!("Failed to clean MCP app cache for extension");
                }
            }

            for app in &apps {
                if cache.store_app(app).is_err() {
                    warn!("Failed to cache MCP app");
                }
            }
        }

        mark_deletable_apps(&mut apps);

        Ok(AppsListResponse {
            apps: apps_to_values(apps)?,
        })
    }

    pub(super) async fn on_export_app(
        &self,
        req: AppsExportRequest,
    ) -> Result<AppsExportResponse, agent_client_protocol::Error> {
        let cache = McpAppCache::new().internal_err_ctx("Failed to access app cache")?;
        let apps = cache.list_apps().internal_err_ctx("Failed to list apps")?;

        let app = apps
            .into_iter()
            .find(|app| app.resource.name == req.name)
            .ok_or_else(|| {
                agent_client_protocol::Error::resource_not_found(None).data("App was not found")
            })?;

        let html = app.to_html().map_err(|_| {
            agent_client_protocol::Error::internal_error().data("App could not be exported")
        })?;
        Ok(AppsExportResponse { html })
    }

    pub(super) async fn on_import_app(
        &self,
        req: AppsImportRequest,
    ) -> Result<AppsImportResponse, agent_client_protocol::Error> {
        let cache = McpAppCache::new().internal_err_ctx("Failed to access app cache")?;
        let mut app = GooseApp::from_html(&req.html).map_err(|_| {
            agent_client_protocol::Error::invalid_params().data("App document is invalid")
        })?;

        let original_name = app.resource.name.clone();
        let mut counter = 1;
        let existing_names = existing_app_names(&cache)?;

        while existing_names.contains(&normalized_app_name(&app.resource.name)) {
            app.resource.name = format!("{}_{}", original_name, counter);
            app.resource.uri = format!("ui://apps/{}", app.resource.name);
            counter += 1;
        }

        app.mcp_servers = vec![APPS_EXTENSION_NAME.to_string()];
        let name = app.resource.name.clone();
        cache
            .store_app(&app)
            .internal_err_ctx("Failed to store imported app")?;

        Ok(AppsImportResponse {
            name: name.clone(),
            message: "App was imported".to_string(),
        })
    }

    pub(super) async fn on_delete_app(
        &self,
        req: AppsDeleteRequest,
    ) -> Result<AppsDeleteResponse, agent_client_protocol::Error> {
        let cache = McpAppCache::new().internal_err_ctx("Failed to access app cache")?;
        let apps = cache.list_apps().internal_err_ctx("Failed to list apps")?;

        let app = apps
            .into_iter()
            .find(|app| {
                app.resource.name == req.name
                    && app.mcp_servers.contains(&APPS_EXTENSION_NAME.to_string())
            })
            .ok_or_else(|| {
                agent_client_protocol::Error::resource_not_found(None).data("App was not found")
            })?;

        if McpAppCache::is_bundled_default_uri(&app.resource.uri) {
            return Err(agent_client_protocol::Error::invalid_params()
                .data("Bundled default apps cannot be deleted"));
        }

        for extension_name in &app.mcp_servers {
            cache
                .delete_app(extension_name, &app.resource.uri)
                .internal_err()?;
        }

        delete_app_html_file(&app.resource.name)?;

        Ok(AppsDeleteResponse {
            name: app.resource.name.clone(),
            message: "App was deleted".to_string(),
        })
    }
}

fn existing_app_names(
    cache: &McpAppCache,
) -> Result<std::collections::HashSet<String>, agent_client_protocol::Error> {
    let mut names = cache
        .list_apps()
        .internal_err_ctx("Failed to list apps")?
        .into_iter()
        .map(|app| normalized_app_name(&app.resource.name))
        .collect::<std::collections::HashSet<_>>();

    for name in list_filesystem_app_names()? {
        names.insert(name);
    }

    Ok(names)
}

fn list_filesystem_app_names() -> Result<Vec<String>, agent_client_protocol::Error> {
    let apps_dir = Paths::in_data_dir(APPS_EXTENSION_NAME);
    let mut names = Vec::new();
    let file_names = match crate::providers::private_file::list_private_file_names(&apps_dir, 4096)
    {
        Ok(file_names) => file_names,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(names),
        Err(_) => {
            return Err(agent_client_protocol::Error::internal_error()
                .data("App directory could not be read"))
        }
    };
    for file_name in file_names {
        let path = std::path::Path::new(&file_name);
        if path.extension().and_then(|s| s.to_str()) == Some("html") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                names.push(normalized_app_name(stem));
            }
        }
    }

    Ok(names)
}

fn app_html_file_path(app_name: &str) -> Option<std::path::PathBuf> {
    if app_name.contains('/')
        || app_name.contains('\\')
        || app_name.contains('\0')
        || app_name == "."
        || app_name == ".."
    {
        return None;
    }

    Some(Paths::in_data_dir(APPS_EXTENSION_NAME).join(format!("{app_name}.html")))
}

fn normalized_app_name(app_name: &str) -> String {
    app_name.to_lowercase()
}

fn exact_app_html_file_path(
    app_name: &str,
) -> Result<Option<std::path::PathBuf>, agent_client_protocol::Error> {
    let Some(html_path) = app_html_file_path(app_name) else {
        return Ok(None);
    };
    let Some(file_name) = html_path.file_name() else {
        return Ok(None);
    };
    let apps_dir = Paths::in_data_dir(APPS_EXTENSION_NAME);
    let names = match crate::providers::private_file::list_private_file_names(&apps_dir, 4096) {
        Ok(names) => names,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(agent_client_protocol::Error::internal_error()
                .data("App directory could not be read"))
        }
    };
    for name in names {
        if name == file_name {
            return Ok(Some(apps_dir.join(name)));
        }
    }

    Ok(None)
}

fn delete_app_html_file(app_name: &str) -> Result<(), agent_client_protocol::Error> {
    if let Some(html_path) = exact_app_html_file_path(app_name)? {
        crate::providers::private_file::remove_private_file(&html_path).map_err(|_| {
            agent_client_protocol::Error::internal_error().data("App could not be deleted")
        })?;
    }

    Ok(())
}

fn apps_to_values(
    apps: Vec<GooseApp>,
) -> Result<Vec<serde_json::Value>, agent_client_protocol::Error> {
    apps.into_iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .internal_err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use tempfile::TempDir;

    fn with_temp_root<F>(test: F)
    where
        F: FnOnce(),
    {
        let root = TempDir::new().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        let _guard = env_lock::lock_env([("GOOSE_PATH_ROOT", canonical.to_str())]);
        test();
    }

    #[cfg(unix)]
    fn create_private_dir(path: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;

        std::fs::create_dir_all(path).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[cfg(not(unix))]
    fn create_private_dir(path: &std::path::Path) {
        std::fs::create_dir_all(path).unwrap();
    }

    #[test]
    #[serial]
    fn existing_app_names_normalizes_cache_and_filesystem_names() {
        with_temp_root(|| {
            let cache = McpAppCache::new().unwrap();
            let apps_dir = Paths::in_data_dir(APPS_EXTENSION_NAME);
            create_private_dir(&apps_dir);
            std::fs::write(apps_dir.join("Clock.html"), "<html></html>").unwrap();

            let names = existing_app_names(&cache).unwrap();

            assert!(names.contains("clock"));
        });
    }

    #[test]
    #[serial]
    fn delete_app_html_file_requires_exact_file_name_match() {
        with_temp_root(|| {
            let apps_dir = Paths::in_data_dir(APPS_EXTENSION_NAME);
            create_private_dir(&apps_dir);
            let clock_path = apps_dir.join("clock.html");
            std::fs::write(&clock_path, "<html></html>").unwrap();

            delete_app_html_file("Clock").unwrap();

            assert!(clock_path.exists());
        });
    }
}
