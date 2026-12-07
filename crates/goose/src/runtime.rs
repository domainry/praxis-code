use crate::acp::server::AcpBuiltinSelection;
use crate::acp::server_factory::{AcpServer, AcpServerFactoryConfig};
use crate::acp::transport::create_domainry_router;
use crate::agents::GoosePlatform;
use crate::config::paths::Paths;
use crate::config::Config;
use anyhow::{Context, Result};
use axum::http::HeaderValue;
pub use domainry_code_protocol::RuntimeBootstrap;
use domainry_code_protocol::RUNTIME_BOOTSTRAP_VERSION;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

pub struct WorkspaceRuntimeConfig {
    pub bootstrap: RuntimeBootstrap,
}

pub async fn serve(config: WorkspaceRuntimeConfig) -> Result<()> {
    let bootstrap = config.bootstrap;
    anyhow::ensure!(
        bootstrap.version == RUNTIME_BOOTSTRAP_VERSION,
        "Unsupported Workspace Runtime bootstrap version {}",
        bootstrap.version
    );
    anyhow::ensure!(
        !bootstrap.access_secret.trim().is_empty(),
        "Workspace Runtime requires an authentication secret"
    );
    anyhow::ensure!(
        !bootstrap.coding_agent.provider.trim().is_empty(),
        "Workspace Runtime requires an external Coding Agent Provider"
    );
    anyhow::ensure!(
        !bootstrap.model.model.trim().is_empty(),
        "Workspace Runtime requires a model"
    );
    anyhow::ensure!(
        !bootstrap.model.provider.trim().is_empty(),
        "Workspace Runtime requires a model provider"
    );
    if bootstrap.coding_agent.provider == "codex-acp" {
        anyhow::ensure!(
            bootstrap.model.secrets.is_empty(),
            "Codex Workspace Runtime must use ChatGPT login instead of model API credentials"
        );
    }
    anyhow::ensure!(
        !bootstrap.guard.endpoint.trim().is_empty()
            && !bootstrap.guard.service_token.trim().is_empty(),
        "Workspace Runtime requires Guard endpoint and service credential"
    );
    let coding_agent_entry =
        crate::providers::get_from_registry(&bootstrap.coding_agent.provider).await?;
    anyhow::ensure!(
        coding_agent_entry.session_bound() && coding_agent_entry.runs_own_tool_loop(),
        "Workspace Runtime provider {} is not an external Coding Agent Provider with a session-bound tool loop",
        bootstrap.coding_agent.provider
    );
    ensure_locked_coding_agent_binary(&bootstrap.coding_agent.provider)?;
    let conversation_scope = bootstrap.conversation.clone();
    crate::runtime_usage::RuntimeUsageClient::install(
        bootstrap.usage,
        &conversation_scope,
        &bootstrap.model.model,
    )?;
    crate::code_events::CodeEventClient::install(bootstrap.code_events)?;
    anyhow::ensure!(
        !matches!(
            bootstrap.model.provider.as_str(),
            "aws_bedrock" | "sagemaker_tgi"
        ),
        "Workspace Runtime model provider {} exports credentials to child-process environment",
        bootstrap.model.provider
    );
    let workspace_path = PathBuf::from(domainry_code_protocol::RUNTIME_WORKSPACE_PATH);
    anyhow::ensure!(
        workspace_path.is_dir(),
        "Workspace Runtime requires {} to be mounted",
        workspace_path.display()
    );
    if bootstrap.coding_agent.provider == "codex-acp" {
        let codex_home = workspace_path.join(".domainry/codex");
        std::fs::create_dir_all(&codex_home)?;
        #[cfg(unix)]
        std::fs::set_permissions(&codex_home, std::fs::Permissions::from_mode(0o700))?;
        std::fs::write(
            codex_home.join("config.toml"),
            "cli_auth_credentials_store = \"ephemeral\"\n",
        )?;
        crate::acp::install_runtime_authentication_manager(Arc::new(
            crate::acp::CodingAgentAuthenticationManager::new("codex-acp", "chat-gpt-device-code"),
        ))?;
    }
    let workspace_id = std::env::var(crate::session::session_manager::WORKSPACE_ID_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Workspace Runtime requires {}",
                crate::session::session_manager::WORKSPACE_ID_ENV
            )
        })?;
    anyhow::ensure!(
        conversation_scope.workspace_id.0 == workspace_id,
        "Workspace Runtime Conversation scope targets another Workspace"
    );
    let repository = bootstrap.repository;
    prepare_repository(&workspace_path, repository.as_ref()).await?;
    drop(repository);

    let provider = bootstrap.coding_agent.provider;
    let model = bootstrap.model.model;
    let mut params = HashMap::new();
    params.insert(
        "GOOSE_MODE".to_string(),
        serde_json::to_value(bootstrap.coding_agent.mode)?,
    );
    params.insert(
        "active_provider".to_string(),
        Value::String(provider.clone()),
    );
    let mut provider_config = Map::new();
    provider_config.insert("enabled".to_string(), Value::Bool(true));
    provider_config.insert("model".to_string(), Value::String(model));
    provider_config.insert("configured".to_string(), Value::Bool(true));
    let mut providers = Map::new();
    providers.insert(provider, Value::Object(provider_config));
    params.insert("providers".to_string(), Value::Object(providers));
    Config::global()
        .install_runtime_overrides(params, bootstrap.model.secrets.into_iter().collect())?;

    let conversation_guard = crate::conversation_guard::ConversationGuard::connect(
        bootstrap.guard.endpoint,
        bootstrap.guard.service_token,
        bootstrap.guard.conversation_context_public_key,
        conversation_scope,
    )
    .await?;

    let server = Arc::new(AcpServer::new(AcpServerFactoryConfig {
        builtins: AcpBuiltinSelection::from_requested(vec!["developer".to_string()]),
        config_dir: Paths::config_dir(),
        goose_platform: GoosePlatform::DomainryRuntime,
        additional_source_roots: Vec::new(),
        session_cwd: Some(workspace_path),
        enable_scheduler: false,
        conversation_guard: Some(conversation_guard),
    }));
    server.start_scheduler().await?;
    let router = create_domainry_router(
        server,
        bootstrap.access_secret,
        [
            "tauri://localhost",
            "http://tauri.localhost",
            "https://tauri.localhost",
        ]
        .into_iter()
        .map(HeaderValue::from_static)
        .collect(),
    );
    let address = SocketAddr::from(([0, 0, 0, 0], domainry_code_protocol::RUNTIME_SERVICE_PORT));
    let listener = tokio::net::TcpListener::bind(address).await?;
    tracing::info!(%address, "Starting Domainry Workspace Runtime");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn ensure_locked_coding_agent_binary(provider: &str) -> Result<()> {
    let binary = match provider {
        "codex-acp" => "codex-acp",
        "claude-acp" => "claude-agent-acp",
        "copilot-acp" => "copilot",
        "amp-acp" => "amp-acp",
        "pi-acp" => "pi-acp",
        _ => anyhow::bail!("Workspace Runtime does not package Coding Agent Provider {provider}"),
    };
    let package_root = Path::new("/opt/domainry-coding-agents/node_modules").canonicalize()?;
    let binary_path = package_root.join(".bin").join(binary);
    let resolved_binary = binary_path.canonicalize()?;
    anyhow::ensure!(
        resolved_binary.starts_with(&package_root),
        "Workspace Runtime Coding Agent binary {} escapes the version-locked package root",
        binary_path.display()
    );
    #[cfg(unix)]
    anyhow::ensure!(
        resolved_binary.metadata()?.permissions().mode() & 0o111 != 0,
        "Workspace Runtime Coding Agent binary {} is not executable",
        binary_path.display()
    );
    Ok(())
}

async fn prepare_repository(
    workspace_path: &std::path::Path,
    repository: Option<&domainry_code_protocol::RuntimeRepositoryBootstrap>,
) -> Result<()> {
    let Some(repository) = repository else {
        return Ok(());
    };
    let clone_url = repository.clone_url.trim();
    let parsed = url::Url::parse(clone_url)?;
    anyhow::ensure!(
        matches!(parsed.scheme(), "http" | "https")
            && parsed.host().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "Workspace repository must use a credential-free HTTP(S) URL without query or fragment"
    );
    if workspace_path.join(".git").is_dir() {
        let output = repository_git_command(workspace_path)
            .args(["remote", "get-url", "origin"])
            .output()
            .await?;
        anyhow::ensure!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == clone_url,
            "Workspace repository origin does not match its immutable Environment binding"
        );
        ensure_runtime_git_exclude(workspace_path)?;
        return Ok(());
    }
    anyhow::ensure!(
        std::fs::read_dir(workspace_path)?.next().is_none(),
        "Workspace Volume is not empty and does not contain the bound Git repository"
    );
    let mut command = tokio::process::Command::new("git");
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS");
    let credential_cache = match repository.credential.as_ref() {
        Some(credential) => Some(
            GitCredentialCache::prime(&parsed, credential)
                .await
                .context("Workspace Git credential helper failed")?,
        ),
        None => None,
    };
    if let Some(cache) = credential_cache.as_ref() {
        cache.configure(&mut command);
    }
    command.arg("clone");
    if let Some(revision) = repository
        .revision
        .as_deref()
        .map(str::trim)
        .filter(|revision| !revision.is_empty())
    {
        command.args(["--branch", revision, "--single-branch"]);
    }
    let output = command
        .arg("--")
        .arg(clone_url)
        .arg(workspace_path)
        .output()
        .await;
    if let Some(cache) = credential_cache {
        cache.clear().await?;
    }
    let output = output?;
    anyhow::ensure!(
        output.status.success(),
        "Workspace repository clone failed with status {}",
        output.status
    );
    ensure_runtime_git_exclude(workspace_path)?;
    Ok(())
}

struct GitCredentialCache {
    helper: String,
    socket_path: PathBuf,
    request: Vec<u8>,
}

impl GitCredentialCache {
    async fn prime(
        clone_url: &url::Url,
        credential: &domainry_code_protocol::RuntimeGitCredential,
    ) -> Result<Self> {
        anyhow::ensure!(
            clone_url.scheme() == "https",
            "Authenticated Workspace repository must use HTTPS"
        );
        let host = clone_url
            .host_str()
            .ok_or_else(|| anyhow::anyhow!("Workspace repository URL has no host"))?;
        let host = match clone_url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        let path = clone_url.path().trim_start_matches('/');
        anyhow::ensure!(!path.is_empty(), "Workspace repository URL has no path");
        let socket_path = PathBuf::from(format!(
            "/tmp/domainry-git-credential-{}",
            uuid::Uuid::new_v4()
        ));
        let helper = format!("cache --timeout=30 --socket={}", socket_path.display());
        let request = format!(
            "protocol=https\nhost={host}\npath={path}\nusername={}\npassword={}\n\n",
            credential.username, credential.password
        )
        .into_bytes();
        let cache = Self {
            helper,
            socket_path,
            request,
        };
        let mut command = tokio::process::Command::new("git");
        cache.configure(&mut command);
        command
            .args(["credential", "approve"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("Git credential helper has no stdin"))?
            .write_all(&cache.request)
            .await?;
        anyhow::ensure!(
            child.wait().await?.success(),
            "Git credential helper rejected the credential"
        );
        Ok(cache)
    }

    fn configure(&self, command: &mut tokio::process::Command) {
        command
            .arg("-c")
            .arg(format!("credential.helper={}", self.helper))
            .arg("-c")
            .arg("credential.useHttpPath=true");
    }

    async fn clear(self) -> Result<()> {
        let rejected = async {
            let mut reject = tokio::process::Command::new("git");
            self.configure(&mut reject);
            reject
                .args(["credential", "reject"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let mut child = reject.spawn()?;
            child
                .stdin
                .take()
                .ok_or_else(|| anyhow::anyhow!("Git credential helper has no stdin"))?
                .write_all(&self.request)
                .await?;
            Ok::<_, anyhow::Error>(child.wait().await?)
        }
        .await;
        let exited = tokio::process::Command::new("git")
            .arg("credential-cache")
            .arg(format!("--socket={}", self.socket_path.display()))
            .arg("exit")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        let _ = tokio::fs::remove_file(&self.socket_path).await;
        let rejected = rejected?;
        let exited = exited?;
        anyhow::ensure!(
            rejected.success() && exited.success(),
            "Git credential helper cleanup failed"
        );
        Ok(())
    }
}

fn ensure_runtime_git_exclude(workspace_path: &std::path::Path) -> Result<()> {
    let exclude_path = workspace_path.join(".git/info/exclude");
    let existing = std::fs::read_to_string(&exclude_path).unwrap_or_default();
    if existing.lines().any(|line| line.trim() == ".domainry/") {
        return Ok(());
    }
    if let Some(parent) = exclude_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut exclude = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(exclude_path)?;
    if !existing.is_empty() && !existing.ends_with('\n') {
        writeln!(exclude)?;
    }
    writeln!(exclude, ".domainry/")?;
    Ok(())
}

fn repository_git_command(workspace_path: &std::path::Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("git");
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(workspace_path);
    command
}
