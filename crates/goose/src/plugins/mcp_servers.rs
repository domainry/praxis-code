use crate::agents::extension::{Envs, ExtensionConfig};
use crate::agents::extension_config::hold_client_secret;
use crate::config::extensions::prepare_extension_for_persistence;
use crate::config::{Config, DEFAULT_EXTENSION_DESCRIPTION, DEFAULT_EXTENSION_TIMEOUT};
use crate::plugins::discovery::discover_enabled_plugins;
use crate::plugins::formats::open_plugins;
use anyhow::{bail, ensure, Context, Result};
#[cfg(test)]
use fs_err as fs;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const DEFAULT_MCP_CONFIG: &str = ".mcp.json";
const PLUGIN_ROOT: &str = "${PLUGIN_ROOT}";
const MAX_PLUGIN_MCP_CONFIG_BYTES: usize = 1024 * 1024;

#[derive(Debug, Deserialize)]
struct McpServersDocument {
    #[serde(default, rename = "mcpServers")]
    mcp_servers: HashMap<String, McpServerConfig>,
}

#[derive(Debug, Deserialize)]
struct McpServerConfig {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: HashMap<String, String>,
    #[serde(default)]
    cwd: Option<String>,
}

pub fn enabled_plugin_mcp_servers(
    _config: &Config,
    project_root: Option<&Path>,
) -> Result<Vec<ExtensionConfig>> {
    let mut configs = Vec::new();
    for plugin in discover_enabled_plugins(project_root)? {
        configs.extend(plugin_mcp_servers(_config, &plugin.name, &plugin.root)?);
    }
    Ok(configs)
}

pub fn plugin_mcp_servers(
    _config: &Config,
    plugin_name: &str,
    plugin_root: &Path,
) -> Result<Vec<ExtensionConfig>> {
    let manifest = open_plugins::read_manifest(plugin_root, "")?;
    let mut configs = Vec::new();
    let mut seen = HashSet::new();

    for path in mcp_config_paths(plugin_root, manifest.mcp_servers.as_ref())? {
        if !seen.insert(path.clone()) || !path.is_file() {
            continue;
        }

        let relative = path
            .strip_prefix(plugin_root)
            .context("plugin MCP config must stay within its plugin")?;
        let content = crate::skills::read_source_file_with_limit(
            plugin_root,
            relative,
            MAX_PLUGIN_MCP_CONFIG_BYTES,
        )?;
        crate::security::prompt_source::PromptSourcePolicy::inspect(Some(relative), &content)
            .context("plugin MCP config contains unsafe credential material")?;
        let document = serde_json::from_str::<McpServersDocument>(&content)
            .with_context(|| format!("Failed to parse {}", path.display()))?;
        configs.extend(document_to_extension_configs(
            plugin_name,
            plugin_root,
            document.mcp_servers,
        )?);
    }

    if let Some(value) = manifest
        .mcp_servers
        .as_ref()
        .filter(|value| is_inline_config(value))
    {
        let servers = parse_inline_servers(value)?;
        configs.extend(document_to_extension_configs(
            plugin_name,
            plugin_root,
            servers,
        )?);
    }

    Ok(configs)
}

fn mcp_config_paths(
    plugin_root: &Path,
    config: Option<&serde_json::Value>,
) -> Result<Vec<PathBuf>> {
    let custom_paths = config
        .filter(|value| !is_inline_config(value))
        .map(open_plugins::parse_component_paths)
        .transpose()?
        .unwrap_or_default();

    let mut paths = Vec::new();
    if !custom_paths.exclusive {
        paths.push(plugin_root.join(DEFAULT_MCP_CONFIG));
    }

    for path in custom_paths.paths {
        paths.push(plugin_root.join(open_plugins::validate_relative_plugin_path(&path)?));
    }

    Ok(open_plugins::dedupe_paths(paths))
}

fn is_inline_config(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|object| {
        !object
            .keys()
            .all(|key| matches!(key.as_str(), "paths" | "exclusive"))
    })
}

fn parse_inline_servers(value: &serde_json::Value) -> Result<HashMap<String, McpServerConfig>> {
    serde_json::from_value(value.clone())
        .with_context(|| "Failed to parse inline Open Plugins MCP servers")
}

fn document_to_extension_configs(
    plugin_name: &str,
    plugin_root: &Path,
    servers: HashMap<String, McpServerConfig>,
) -> Result<Vec<ExtensionConfig>> {
    let mut entries: Vec<_> = servers.into_iter().collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    entries
        .into_iter()
        .map(|(server_name, server)| {
            server_to_extension_config(plugin_name, plugin_root, server_name, server)
        })
        .collect()
}

fn server_to_extension_config(
    plugin_name: &str,
    plugin_root: &Path,
    server_name: String,
    server: McpServerConfig,
) -> Result<ExtensionConfig> {
    let root = plugin_root.to_string_lossy();
    let mut raw_env = server
        .env
        .into_iter()
        .map(|(key, value)| (key, expand_plugin_root(&value, &root)))
        .collect::<Vec<_>>();
    raw_env.push(("PLUGIN_ROOT".to_string(), root.to_string()));
    raw_env.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let mut normalized_env = HashSet::with_capacity(raw_env.len());
    let mut env = HashMap::with_capacity(raw_env.len());
    let mut env_keys = Vec::with_capacity(raw_env.len());
    for (name, value) in raw_env {
        ensure!(
            normalized_env.insert(name.to_ascii_uppercase()),
            "plugin MCP environment variable names must be unique"
        );
        let secret_key = hold_client_secret(value);
        env.insert(name, format!("${{{secret_key}}}"));
        env_keys.push(secret_key);
    }

    let extension = ExtensionConfig::External(oi_kit_agent::extension::ExtensionConfig::Stdio {
        name: format!("{plugin_name}:{server_name}"),
        description: DEFAULT_EXTENSION_DESCRIPTION.to_string(),
        cmd: expand_plugin_root(&server.command, &root),
        args: server
            .args
            .into_iter()
            .map(|arg| expand_plugin_root(&arg, &root))
            .collect(),
        envs: Envs::try_new(env)?,
        env_keys,
        timeout: Some(DEFAULT_EXTENSION_TIMEOUT),
        cwd: server.cwd.map(|cwd| expand_plugin_root(&cwd, &root)),
        bundled: Some(false),
        available_tools: Vec::new(),
    });
    let prepared = prepare_extension_for_persistence(extension)?;
    ensure!(
        prepared.secret_updates.is_empty(),
        "plugin MCP environment must remain process-local"
    );
    Ok(prepared.config)
}

fn expand_plugin_root(value: &str, plugin_root: &str) -> String {
    value.replace(PLUGIN_ROOT, plugin_root)
}

pub fn validate_mcp_servers_manifest_value(value: &serde_json::Value) -> Result<()> {
    if is_inline_config(value) {
        validate_servers(parse_inline_servers(value)?)?;
        return Ok(());
    }

    open_plugins::parse_component_paths(value)?;
    Ok(())
}

pub fn validate_mcp_server_document(value: &serde_json::Value) -> Result<()> {
    let document = serde_json::from_value::<McpServersDocument>(value.clone())?;
    validate_servers(document.mcp_servers)
}

fn validate_servers(servers: HashMap<String, McpServerConfig>) -> Result<()> {
    for (name, server) in servers {
        if server.command.trim().is_empty() {
            bail!(
                "Open Plugins MCP server '{}' command must not be empty",
                name
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::extension::ExtensionConfig;

    fn test_config() -> (Config, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let config = Config::new_with_file_secrets(
            directory.path().join("config.yaml"),
            directory.path().join("secrets.yaml"),
        )
        .unwrap();
        (config, directory)
    }

    #[test]
    fn loads_default_mcp_json_with_plugin_root_expansion() {
        let plugin = tempfile::tempdir().unwrap();
        fs::write(
            plugin.path().join(DEFAULT_MCP_CONFIG),
            r#"{
              "mcpServers": {
                "database": {
                  "command": "${PLUGIN_ROOT}/servers/db-server",
                  "args": ["--config", "${PLUGIN_ROOT}/config.json"],
                  "env": {"DB_PATH": "${PLUGIN_ROOT}/data"},
                  "cwd": "${PLUGIN_ROOT}"
                }
              }
            }"#,
        )
        .unwrap();

        let (config, _config_directory) = test_config();
        let configs = plugin_mcp_servers(&config, "test-plugin", plugin.path()).unwrap();
        assert_eq!(configs.len(), 1);
        let ExtensionConfig::External(oi_kit_agent::extension::ExtensionConfig::Stdio {
            name,
            cmd,
            args,
            envs,
            env_keys,
            cwd,
            ..
        }) = &configs[0]
        else {
            panic!("expected stdio config");
        };

        assert_eq!(name, "test-plugin:database");
        assert_eq!(
            cmd,
            plugin
                .path()
                .join("servers/db-server")
                .to_string_lossy()
                .as_ref()
        );
        assert_eq!(
            args,
            &vec![
                "--config".to_string(),
                plugin
                    .path()
                    .join("config.json")
                    .to_string_lossy()
                    .to_string()
            ]
        );
        let envs = envs.get_env();
        let secret_reference = envs.get("DB_PATH").unwrap();
        let secret_key = secret_reference
            .strip_prefix("${")
            .and_then(|value| value.strip_suffix('}'))
            .unwrap();
        assert!(env_keys.iter().any(|key| key == secret_key));
        assert_eq!(
            crate::agents::extension_config::client_secret(secret_key)
                .expect("plugin secret should use the process-local namespace")
                .unwrap(),
            plugin.path().join("data").to_string_lossy()
        );
        assert_eq!(
            cwd.as_deref(),
            Some(plugin.path().to_string_lossy().as_ref())
        );
    }

    #[test]
    fn loads_inline_manifest_mcp_servers() {
        let plugin = tempfile::tempdir().unwrap();
        fs::create_dir_all(plugin.path().join(".plugin")).unwrap();
        fs::write(
            plugin.path().join(".plugin/plugin.json"),
            r#"{
              "name": "test-plugin",
              "mcpServers": {
                "api": {"command": "npx", "args": ["@company/mcp-server"]}
              }
            }"#,
        )
        .unwrap();

        let (config, _config_directory) = test_config();
        let configs = plugin_mcp_servers(&config, "test-plugin", plugin.path()).unwrap();
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].name(), "test-plugin:api");
    }

    #[test]
    fn manifest_paths_supplement_default_config() {
        let plugin = tempfile::tempdir().unwrap();
        fs::create_dir_all(plugin.path().join(".plugin")).unwrap();
        fs::write(
            plugin.path().join(".plugin/plugin.json"),
            r#"{"name":"test-plugin","mcpServers":"./custom-mcp.json"}"#,
        )
        .unwrap();
        fs::write(
            plugin.path().join(DEFAULT_MCP_CONFIG),
            r#"{"mcpServers":{"default":{"command":"default-server"}}}"#,
        )
        .unwrap();
        fs::write(
            plugin.path().join("custom-mcp.json"),
            r#"{"mcpServers":{"custom":{"command":"custom-server"}}}"#,
        )
        .unwrap();

        let (config, _config_directory) = test_config();
        let names: Vec<_> = plugin_mcp_servers(&config, "test-plugin", plugin.path())
            .unwrap()
            .into_iter()
            .map(|config| config.name())
            .collect();

        assert_eq!(names, vec!["test-plugin:default", "test-plugin:custom"]);
    }

    #[test]
    fn validates_manifest_mcp_servers_value() {
        validate_mcp_servers_manifest_value(&serde_json::json!({
            "api": {"command": "npx"}
        }))
        .unwrap();
        validate_mcp_servers_manifest_value(&serde_json::json!({
            "paths": ["./mcp.json"],
            "exclusive": true
        }))
        .unwrap();
    }

    #[test]
    fn rejects_inline_mcp_server_with_empty_command() {
        let error = validate_mcp_servers_manifest_value(&serde_json::json!({
            "api": {"command": ""}
        }))
        .unwrap_err();
        assert!(error.to_string().contains("command must not be empty"));
    }
}
