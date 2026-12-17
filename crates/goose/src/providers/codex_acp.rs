use anyhow::Result;
use futures::future::BoxFuture;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::acp::{
    extension_configs_to_mcp_servers, resolve_acp_command, resolve_runtime_acp_command,
    runtime_browser_open_socket_path, runtime_codex_home, AcpAuthentication, AcpProvider,
    AcpProviderConfig, CodingAgentAuthenticationManager, ACP_CURRENT_MODEL,
};
use crate::config::{Config, GooseMode};
use crate::providers::base::{
    current_working_dir, ExternalAgentAuthentication, ManagedRuntimePreparation,
    ManagedRuntimeProvider, ProviderCreationContext, ProviderDef, ProviderDescriptor,
    ProviderExecutionRoute, ProviderMetadata,
};
use crate::providers::catalog::ProviderSetupMetadata;

pub(crate) const CODEX_ACP_PROVIDER_NAME: &str = "codex-acp";
const CODEX_ACP_DOC_URL: &str = "https://github.com/agentclientprotocol/codex-acp";
pub(crate) const CODEX_RUNTIME_CONFIG: &str = r#"cli_auth_credentials_store = "ephemeral"
mcp_oauth_credentials_store = "keyring"
default_permissions = "praxis-runtime"
allow_login_shell = false

[features]
apps = false
plugins = false
remote_plugin = false
"#;

// Runtime keeps Codex rollouts on tmpfs. A failed ACP load alone does not prove
// the thread is gone (for example, another connection may still own it).
pub(crate) async fn rollout_missing(workspace: &std::path::Path, id: &str) -> anyhow::Result<bool> {
    let home = runtime_codex_home(workspace)?;
    let id = uuid::Uuid::parse_str(id)?;
    tokio::task::spawn_blocking(move || check_rollouts(&home, id)).await?
}

fn check_rollouts(home: &std::path::Path, id: uuid::Uuid) -> anyhow::Result<bool> {
    std::fs::read_dir(home)?;
    let suffix = format!("-{id}.jsonl");
    for name in ["sessions", "archived_sessions"] {
        let root = home.join(name);
        if !root.try_exists()? {
            continue;
        }
        for entry in ignore::WalkBuilder::new(root)
            .standard_filters(false)
            .build()
        {
            let entry = entry?;
            let kind = entry
                .file_type()
                .ok_or_else(|| anyhow::anyhow!("Unknown rollout file type"))?;
            anyhow::ensure!(!kind.is_symlink(), "Unexpected link in Codex sessions");
            if entry.file_name().to_string_lossy().ends_with(&suffix) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

#[test]
fn rollout_lookup_distinguishes_removed_threads_from_unreadable_storage() {
    let home = tempfile::tempdir().unwrap();
    let id = uuid::Uuid::now_v7();
    assert!(check_rollouts(home.path(), id).unwrap());
    for dir in ["sessions/2026/12/16", "archived_sessions"] {
        let folder = home.path().join(dir);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!("rollout-2026-12-16-{id}.jsonl"));
        std::fs::write(&file, "").unwrap();
        assert!(!check_rollouts(home.path(), id).unwrap());
        std::fs::remove_file(file).unwrap();
    }
    assert!(check_rollouts(home.path().join("missing").as_path(), id).is_err());
}

pub struct CodexAcpProvider;

impl oi_kit_providers::base::ProviderDescriptor for CodexAcpProvider {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::new(
            CODEX_ACP_PROVIDER_NAME,
            "Codex ACP",
            "Use goose with ChatGPT Plus/Pro or OpenAI API credits via the codex-acp adapter.",
            ACP_CURRENT_MODEL,
            vec![],
            CODEX_ACP_DOC_URL,
            vec![],
        )
        .with_setup_steps(vec![
            "Verify `codex-acp --version` shows `@agentclientprotocol/codex-acp`",
            "If `--version` is rejected, remove `@agentclientprotocol/codex-acp`: `npm uninstall -g @agentclientprotocol/codex-acp`",
            "If `codex-acp` is missing or was removed, install `@agentclientprotocol/codex-acp`: `npm install -g @agentclientprotocol/codex-acp`",
            "Authenticate with OpenAI: run `codex` and follow the prompts",
        ])
        .with_setup(
            ProviderSetupMetadata::cli_agent(CODEX_ACP_PROVIDER_NAME, &["codex-acp", "codex_cli", "codex"])
                .with_acp()
                .with_docs_url("https://github.com/openai/codex")
                .with_capabilities(true, true, true),
        )
    }
}

impl ProviderDef for CodexAcpProvider {
    type Provider = AcpProvider;
    const SESSION_BOUND: bool = true;
    const EXECUTION_ROUTE: ProviderExecutionRoute = ProviderExecutionRoute::ExternalAgent;
    const MANAGED_RUNTIME: Option<ManagedRuntimeProvider> = Some(
        ManagedRuntimeProvider::new(
            CODEX_ACP_PROVIDER_NAME,
            ExternalAgentAuthentication::BrowserLoopback,
        )
        .with_prepare(prepare_managed_runtime),
    );

    fn from_env(
        extensions: Vec<crate::config::ExtensionConfig>,
        tls_config: Option<crate::providers::api_client::TlsConfig>,
    ) -> BoxFuture<'static, Result<AcpProvider>> {
        Self::from_env_with_working_dir(extensions, current_working_dir(), tls_config)
    }

    fn from_env_with_working_dir(
        extensions: Vec<crate::config::ExtensionConfig>,
        working_dir: PathBuf,
        _tls_config: Option<crate::providers::api_client::TlsConfig>,
    ) -> BoxFuture<'static, Result<AcpProvider>> {
        connect(extensions, working_dir, ProviderCreationContext::default())
    }

    fn from_env_with_working_dir_and_context(
        extensions: Vec<crate::config::ExtensionConfig>,
        working_dir: PathBuf,
        _tls_config: Option<crate::providers::api_client::TlsConfig>,
        context: ProviderCreationContext,
    ) -> BoxFuture<'static, Result<AcpProvider>> {
        connect(extensions, working_dir, context)
    }
}

fn connect(
    extensions: Vec<crate::config::ExtensionConfig>,
    working_dir: PathBuf,
    context: ProviderCreationContext,
) -> BoxFuture<'static, Result<AcpProvider>> {
    Box::pin(async move {
        let config = Config::global();
        let goose_mode = config.resolve_goose_mode()?;
        let mcp_servers = extension_configs_to_mcp_servers(&extensions);
        let authentication_manager = context.external_agent_authentication();
        let runtime = authentication_manager.is_some();
        let resolved_command = if runtime {
            resolve_runtime_acp_command(CODEX_ACP_PROVIDER_NAME)?
        } else {
            resolve_acp_command(CODEX_ACP_PROVIDER_NAME)?
        };
        let codex_home = if runtime {
            runtime_codex_home(&working_dir)?
        } else {
            working_dir.join(".praxis/codex")
        };

        let mode_mapping = HashMap::from([
            (
                GooseMode::Auto,
                vec!["permission-profile:praxis-runtime".to_string()],
            ),
            (
                GooseMode::SmartApprove,
                vec!["permission-profile:praxis-runtime".to_string()],
            ),
            (
                GooseMode::Approve,
                vec!["permission-profile:praxis-runtime".to_string()],
            ),
        ]);

        let provider_config = AcpProviderConfig {
            command: resolved_command,
            args: vec![],
            env: if runtime {
                vec![("CODEX_HOME".to_string(), codex_home.display().to_string())]
            } else {
                vec![]
            },
            env_remove: vec![],
            clear_env: runtime,
            suppress_diagnostic_content: runtime,
            require_permission_confirmation: runtime,
            authentication: authentication_manager
                .as_ref()
                .map(|manager| AcpAuthentication::new(manager.method())),
            authentication_manager,
            work_dir: working_dir,
            mcp_servers,
            session_mode_id: None,
            session_config_options: vec![],
            model_config_option_id: Some("model".to_string()),
            mode_mapping,
            notification_callback: None,
        };

        let metadata = CodexAcpProvider::metadata();
        AcpProvider::connect_scoped(
            metadata.name,
            goose_mode,
            provider_config,
            runtime.then_some(context.process),
        )
        .await
    })
}

fn prepare_managed_runtime(workspace_path: &Path) -> Result<ManagedRuntimePreparation> {
    let codex_home = runtime_codex_home(workspace_path)?;
    crate::runtime_plugins::prepare_codex(&codex_home)?;
    let authentication_manager = Arc::new(CodingAgentAuthenticationManager::new(
        CODEX_ACP_PROVIDER_NAME,
        "chat-gpt",
    ));
    authentication_manager
        .start_browser_open_bridge(&runtime_browser_open_socket_path(&codex_home))?;
    Ok(ManagedRuntimePreparation::with_authentication(
        authentication_manager,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConfigError;
    #[cfg(unix)]
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::{symlink, PermissionsExt};
    #[cfg(unix)]
    use std::process::Command;

    #[cfg(unix)]
    const CHILD_ENV: &str = "GOOSE_CODEX_ACP_MODE_TEST_CHILD";
    #[cfg(unix)]
    const EXPECT_CONFIG_ERROR_ENV: &str = "GOOSE_CODEX_ACP_EXPECT_CONFIG_ERROR";

    #[test]
    fn managed_runtime_profile_denies_user_state_and_secret_mounts() {
        let requirements = include_str!("../../../../deploy/runtime/codex-requirements.toml");
        assert!(!CODEX_RUNTIME_CONFIG.contains("[permissions."));
        assert!(CODEX_RUNTIME_CONFIG.contains(r#"default_permissions = "praxis-runtime""#));
        assert!(requirements
            .contains("\":workspace_roots\" = { \".\" = \"write\", \".praxis\" = \"deny\" }"));
        for (package, arch) in [("arm64", "aarch64"), ("x64", "x86_64")] {
            let binary = format!(
                "/opt/praxis-coding-agents/node_modules/@openai/codex-linux-{package}/vendor/{arch}-unknown-linux-musl/bin/codex"
            );
            assert!(requirements.contains(&format!(r#""{binary}" = "read""#)));
        }
        for path in [
            "/home/praxis",
            "/var/lib/praxis",
            "/run/praxis-runtime",
            "/run/secrets",
            "/var/run/secrets",
            "/workspaces/.praxis-runtime",
        ] {
            assert!(
                requirements.contains(&format!("\"{path}\" = \"deny\"")),
                "Codex Runtime profile does not deny {path}"
            );
        }
        assert!(!requirements.contains("\":root\" = \"read\""));
        assert!(!requirements.contains("\":root\" = \"write\""));
    }

    #[cfg(unix)]
    #[derive(Clone, Copy)]
    enum ConfigFixture {
        Absent,
        File(&'static str),
        Directory,
        DanglingSymlink,
        DanglingParentSymlink,
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn goose_mode_validation_precedes_codex_acp_launch() {
        if std::env::var_os(CHILD_ENV).is_some() {
            let error = CodexAcpProvider::from_env(vec![], None)
                .await
                .expect_err("marker executable should fail ACP initialization");
            let is_config_error = matches!(
                error.downcast_ref::<ConfigError>(),
                Some(ConfigError::DeserializeError(_) | ConfigError::FileError(_))
            );
            assert_eq!(
                is_config_error,
                std::env::var_os(EXPECT_CONFIG_ERROR_ENV).is_some(),
                "unexpected provider error: {error:#}"
            );
            return;
        }

        let fixture = tempfile::tempdir().unwrap();
        let executable = fixture.path().join(CODEX_ACP_PROVIDER_NAME);
        fs::write(
            &executable,
            "#!/bin/sh\n: > \"$GOOSE_CODEX_ACP_MARKER\"\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();

        let search_paths = serde_json::to_string(&vec![fixture.path()]).unwrap();
        for (name, mode, config_fixture, should_launch) in [
            ("unset", None, ConfigFixture::Absent, true),
            ("auto", Some("auto"), ConfigFixture::Absent, true),
            (
                "smart_approve",
                Some("smart_approve"),
                ConfigFixture::Absent,
                true,
            ),
            ("approve", Some("approve"), ConfigFixture::Absent, true),
            ("invalid", Some("invalid"), ConfigFixture::Absent, false),
            (
                "configured_file",
                None,
                ConfigFixture::File("GOOSE_MODE: approve\n"),
                true,
            ),
            (
                "malformed_file",
                None,
                ConfigFixture::File("GOOSE_MODE: ["),
                false,
            ),
            ("unreadable_file", None, ConfigFixture::Directory, false),
            (
                "dangling_symlink",
                None,
                ConfigFixture::DanglingSymlink,
                false,
            ),
            (
                "dangling_parent_symlink",
                None,
                ConfigFixture::DanglingParentSymlink,
                false,
            ),
        ] {
            let marker = fixture.path().join(format!("launched-{name}"));
            let path_root = fixture.path().join(format!("config-{name}"));
            let config_dir = path_root.join("config");
            fs::create_dir_all(&config_dir).unwrap();
            let config_path = config_dir.join("config.yaml");
            match config_fixture {
                ConfigFixture::Absent => {}
                ConfigFixture::File(content) => {
                    fs::write(&config_path, content).unwrap();
                    fs::set_permissions(&config_path, fs::Permissions::from_mode(0o600)).unwrap();
                }
                ConfigFixture::Directory => fs::create_dir(&config_path).unwrap(),
                ConfigFixture::DanglingSymlink => {
                    symlink(config_dir.join("missing.yaml"), &config_path).unwrap()
                }
                ConfigFixture::DanglingParentSymlink => {
                    fs::remove_dir(&config_dir).unwrap();
                    symlink(path_root.join("missing-config"), &config_dir).unwrap();
                }
            }
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .arg("--exact")
                .arg("providers::codex_acp::tests::goose_mode_validation_precedes_codex_acp_launch")
                .arg("--nocapture")
                .env(CHILD_ENV, "1")
                .env("GOOSE_SEARCH_PATHS", &search_paths)
                .env("GOOSE_CODEX_ACP_MARKER", &marker)
                .env("GOOSE_PATH_ROOT", &path_root)
                .env(
                    crate::config::base::TEST_SYSTEM_CONFIG_PATH_ENV,
                    path_root.join("system-config.yaml"),
                )
                .env_remove("GOOSE_ADDITIONAL_CONFIG_FILES")
                .env("GOOSE_DISABLE_KEYRING", "1");
            if should_launch {
                command.env_remove(EXPECT_CONFIG_ERROR_ENV);
            } else {
                command.env(EXPECT_CONFIG_ERROR_ENV, "1");
            }
            match mode {
                Some(mode) => {
                    command.env("GOOSE_MODE", mode);
                }
                None => {
                    command.env_remove("GOOSE_MODE");
                }
            }
            let output = command.output().unwrap();

            assert!(
                output.status.success(),
                "{name} child test failed:\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                marker.exists(),
                should_launch,
                "unexpected codex-acp launch result for {name} GOOSE_MODE"
            );
        }
    }
}
