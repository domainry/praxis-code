use crate::acp::server::{AcpBuiltinSelection, RuntimeApplicationConfig};
use crate::acp::server_factory::{AcpServer, AcpServerFactoryConfig};
use crate::acp::transport::create_praxis_router;
use crate::agents::GoosePlatform;
use crate::config::paths::Paths;
use crate::config::GooseMode;
use crate::providers::base::ProviderExecutionRoute;
use crate::runtime_metadata::{RuntimeMetadataStore, StoredRuntimeWorkspace};
use anyhow::Result;
use axum::http::HeaderValue;
use base64::Engine;
pub use praxis_protocol::RuntimeBootstrap;
use praxis_protocol::{
    CodingAgentMode, CommandId, DeleteRuntimeWorkspaceCommand, EnsureRuntimeWorkspaceCommand,
    RuntimeExecutionRoute, RuntimeIdentityBootstrap, RuntimePrincipalAccess,
    RuntimeRepositoryRoute, RuntimeWorkspace, RuntimeWorkspaceCommand,
    RuntimeWorkspaceCommandResult, RuntimeWorkspaceIdentityCommand, RuntimeWorkspacePolicy,
    RuntimeWorkspaceStatus, SafeCheckpoint, UnixMillis, WorkspaceActivity, WorkspaceId,
    RUNTIME_BOOTSTRAP_VERSION, RUNTIME_WORKSPACES_PATH,
};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::net::SocketAddr;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use zeroize::Zeroizing;

const FORBIDDEN_RUNTIME_CREDENTIAL_MOUNTS: [&str; 7] = [
    "/var/run/docker.sock",
    "/run/docker.sock",
    "/run/containerd/containerd.sock",
    "/var/run/secrets/kubernetes.io/serviceaccount/token",
    "/var/run/secrets/eks.amazonaws.com/serviceaccount/token",
    "/var/run/secrets/azure/tokens/azure-identity-token",
    "/var/run/secrets/tokens",
];

pub struct PraxisRuntimeConfig {
    pub bootstrap: RuntimeBootstrap,
    pub admission_trust_bundle: Option<PathBuf>,
    pub development_gateway_host: Option<String>,
    pub development_git_broker_host: Option<String>,
}

struct RuntimePrincipal {
    identity: Arc<crate::runtime_gateway::RuntimeIdentityPrincipal>,
}

struct RuntimeWorkspaceEntry {
    workspace: RwLock<RuntimeWorkspace>,
    policy: RuntimeWorkspacePolicy,
    path: PathBuf,
    server: Arc<AcpServer>,
    checkpoint: RwLock<Option<SafeCheckpoint>>,
    _git_proxy: Option<crate::runtime_git::RuntimeGitProxy>,
}

pub(crate) struct PraxisRuntimeHost {
    runtime_id: praxis_protocol::RuntimeId,
    runtime_owner_key: praxis_protocol::RuntimeOwnerKey,
    workspaces_root: PathBuf,
    workspaces: RwLock<HashMap<String, Arc<RuntimeWorkspaceEntry>>>,
    command_gate: Mutex<()>,
    metadata: RuntimeMetadataStore,
    principal: RuntimePrincipal,
    message_admission: Option<Arc<dyn crate::message_admission::MessageAdmission>>,
    development_gateway_host: Option<String>,
    development_git_broker_host: Option<String>,
}

impl PraxisRuntimeHost {
    async fn new(
        runtime_id: praxis_protocol::RuntimeId,
        runtime_owner_key: praxis_protocol::RuntimeOwnerKey,
        identity: RuntimeIdentityBootstrap,
        message_admission: Option<Arc<dyn crate::message_admission::MessageAdmission>>,
        development_gateway_host: Option<String>,
        development_git_broker_host: Option<String>,
    ) -> Result<Self> {
        let workspaces_root = PathBuf::from(RUNTIME_WORKSPACES_PATH).canonicalize()?;
        anyhow::ensure!(
            workspaces_root.is_dir(),
            "Praxis Runtime requires {} to be mounted",
            workspaces_root.display()
        );
        let principal = exchange_runtime_identity(runtime_id.clone(), identity).await?;
        let metadata =
            RuntimeMetadataStore::open(&workspaces_root, &runtime_id, &runtime_owner_key).await?;
        let host = Self {
            runtime_id,
            runtime_owner_key,
            workspaces_root,
            workspaces: RwLock::new(HashMap::new()),
            command_gate: Mutex::new(()),
            metadata,
            principal,
            message_admission,
            development_gateway_host,
            development_git_broker_host,
        };
        host.recover_pending_deletes().await?;
        cleanup_runtime_trash(host.metadata.private_root()).await?;
        host.restore_workspaces().await?;
        Ok(host)
    }

    pub(crate) fn instance_identity(&self) -> praxis_protocol::RuntimeInstanceIdentity {
        praxis_protocol::RuntimeInstanceIdentity {
            runtime_id: self.runtime_id.clone(),
        }
    }

    async fn recover_pending_deletes(&self) -> Result<()> {
        for record in self.metadata.pending_commands().await? {
            let RuntimeWorkspaceCommand::Delete(request) = record.command else {
                continue;
            };
            validate_workspace_id(&request.workspace_id)?;
            let stored = self
                .metadata
                .load_workspace(&request.workspace_id.0)
                .await?
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "Pending Runtime Workspace delete has no durable Workspace state"
                    )
                })?;
            let mut workspace = stored.workspace;
            workspace.status = RuntimeWorkspaceStatus::Deleting;
            workspace.updated_at = now_unix_millis();
            let result = RuntimeWorkspaceCommandResult {
                command_id: request.command_id.clone(),
                workspace,
            };
            let tombstone = if request.delete_data {
                Some(stage_workspace_deletion(
                    &self.workspaces_root,
                    self.metadata.private_root(),
                    &request.workspace_id,
                    &self
                        .metadata
                        .deletion_tombstone(&request.workspace_id.0, &request.command_id.0),
                )?)
            } else {
                None
            };
            self.metadata
                .delete_workspace_and_complete(&request.workspace_id.0, &result)
                .await?;
            if let Some(tombstone) = tombstone {
                remove_deletion_tombstone(&tombstone).await?;
            }
        }
        Ok(())
    }

    async fn restore_workspaces(&self) -> Result<()> {
        let stored_workspaces = self.metadata.load_workspaces().await?;
        let mut restored = HashMap::with_capacity(stored_workspaces.len());
        for stored in stored_workspaces {
            validate_workspace_id(&stored.workspace.workspace_id)?;
            validate_workspace_policy(&stored.workspace.policy_revision, &stored.policy)?;
            anyhow::ensure!(
                matches!(
                    stored.workspace.status,
                    RuntimeWorkspaceStatus::Ready | RuntimeWorkspaceStatus::Quiesced
                ),
                "Praxis Runtime refuses an incomplete durable Workspace state"
            );
            let workspace_id = stored.workspace.workspace_id.0.clone();
            let entry = self
                .build_workspace_entry(stored.workspace, stored.policy, stored.checkpoint)
                .await?;
            anyhow::ensure!(
                restored.insert(workspace_id, entry).is_none(),
                "Praxis Runtime metadata contains a duplicate Workspace"
            );
        }
        *self.workspaces.write().await = restored;
        Ok(())
    }

    pub(crate) async fn principal_access(&self) -> Result<RuntimePrincipalAccess> {
        self.principal.identity.access().await
    }

    pub(crate) async fn workspace_context(
        &self,
        workspace_id: &str,
    ) -> Option<(Arc<AcpServer>, PathBuf)> {
        self.workspaces
            .read()
            .await
            .get(workspace_id)
            .map(|entry| (Arc::clone(&entry.server), entry.path.clone()))
    }

    pub(crate) async fn record_activity(&self) -> Result<()> {
        self.metadata.record_activity().await
    }

    pub(crate) async fn execute_workspace_command(
        &self,
        command: RuntimeWorkspaceCommand,
    ) -> Result<RuntimeWorkspaceCommandResult> {
        let command_id = workspace_command_id(&command).0.clone();
        let _gate = self.command_gate.lock().await;
        self.record_activity().await?;
        let record = self.metadata.begin_command(&command_id, &command).await?;
        if let Some(result) = record.result {
            return Ok(result);
        }

        match &command {
            RuntimeWorkspaceCommand::Ensure(request) => self.ensure_workspace(request).await,
            RuntimeWorkspaceCommand::Quiesce(request) => self.quiesce_workspace(request).await,
            RuntimeWorkspaceCommand::Resume(request) => self.resume_workspace(request).await,
            RuntimeWorkspaceCommand::Delete(request) => self.delete_workspace(request).await,
        }
    }

    async fn ensure_workspace(
        &self,
        request: &EnsureRuntimeWorkspaceCommand,
    ) -> Result<RuntimeWorkspaceCommandResult> {
        validate_workspace_id(&request.workspace_id)?;
        validate_workspace_policy(&request.policy_revision, &request.policy)?;
        let existing = self
            .workspaces
            .read()
            .await
            .get(&request.workspace_id.0)
            .cloned();
        if let Some(existing) = &existing {
            let current = existing.workspace.read().await.clone();
            if current.policy_revision == request.policy_revision
                && existing.policy == request.policy
            {
                let result = RuntimeWorkspaceCommandResult {
                    command_id: request.command_id.clone(),
                    workspace: current.clone(),
                };
                self.metadata
                    .save_workspace_and_complete(
                        &StoredRuntimeWorkspace {
                            workspace: current,
                            policy: existing.policy.clone(),
                            checkpoint: existing.checkpoint.read().await.clone(),
                        },
                        &result,
                    )
                    .await?;
                return Ok(result);
            }
            anyhow::ensure!(
                current.status == RuntimeWorkspaceStatus::Quiesced,
                "Runtime Workspace policy can change only while the Workspace is quiesced"
            );
        }

        let created_at = if let Some(existing) = &existing {
            existing.workspace.read().await.created_at
        } else {
            now_unix_millis()
        };
        let workspace = RuntimeWorkspace {
            workspace_id: request.workspace_id.clone(),
            policy_revision: request.policy_revision.clone(),
            status: RuntimeWorkspaceStatus::Ready,
            created_at,
            updated_at: now_unix_millis(),
        };
        let entry = self
            .build_workspace_entry(workspace.clone(), request.policy.clone(), None)
            .await?;
        let workspace = entry.workspace.read().await.clone();
        let result = RuntimeWorkspaceCommandResult {
            command_id: request.command_id.clone(),
            workspace: workspace.clone(),
        };
        self.metadata
            .save_workspace_and_complete(
                &StoredRuntimeWorkspace {
                    workspace,
                    policy: request.policy.clone(),
                    checkpoint: None,
                },
                &result,
            )
            .await?;
        self.workspaces
            .write()
            .await
            .insert(request.workspace_id.0.clone(), entry);
        Ok(result)
    }

    async fn build_workspace_entry(
        &self,
        workspace: RuntimeWorkspace,
        policy: RuntimeWorkspacePolicy,
        checkpoint: Option<SafeCheckpoint>,
    ) -> Result<Arc<RuntimeWorkspaceEntry>> {
        let workspace_path =
            ensure_workspace_directory(&self.workspaces_root, &workspace.workspace_id)?;
        anyhow::ensure!(
            directory_size(&workspace_path)? <= policy.workspace_disk_bytes,
            "Runtime Workspace already exceeds its disk budget"
        );
        let git_proxy = prepare_repository(
            &workspace_path,
            &workspace.workspace_id,
            policy.repository.as_ref(),
            Arc::clone(&self.principal.identity),
            self.development_git_broker_host.as_deref(),
        )
        .await?;
        let route = validate_workspace_route(
            &policy,
            &workspace.workspace_id,
            &workspace_path,
            Arc::clone(&self.principal.identity),
            self.development_gateway_host.as_deref(),
        )
        .await?;
        let state_directory = workspace_path.join(".praxis/state");
        std::fs::create_dir_all(&state_directory)?;
        secure_directory(&state_directory)?;
        let server = Arc::new(AcpServer::new_runtime_workspace(
            AcpServerFactoryConfig {
                builtins: AcpBuiltinSelection::from_requested(vec!["developer".to_string()]),
                config_dir: Paths::config_dir(),
                goose_platform: GoosePlatform::PraxisRuntime,
                additional_source_roots: Vec::new(),
                session_cwd: Some(workspace_path.clone()),
                enable_scheduler: false,
                message_admission: self.message_admission.clone(),
            },
            state_directory,
            RuntimeApplicationConfig {
                workspace_id: workspace.workspace_id.clone(),
                provider: route.provider,
                model_config: route.model,
                mode: route.mode,
            },
        ));
        server.start_scheduler().await?;
        let entry = Arc::new(RuntimeWorkspaceEntry {
            workspace: RwLock::new(workspace.clone()),
            policy,
            path: workspace_path,
            server,
            checkpoint: RwLock::new(checkpoint),
            _git_proxy: git_proxy,
        });
        if workspace.status == RuntimeWorkspaceStatus::Quiesced {
            entry
                .server
                .runtime_application()
                .await?
                .quiesce_workspace()
                .await
                .map_err(|error| anyhow::anyhow!(error.message))?;
        }
        Ok(entry)
    }

    async fn quiesce_workspace(
        &self,
        request: &RuntimeWorkspaceIdentityCommand,
    ) -> Result<RuntimeWorkspaceCommandResult> {
        let entry = self.require_workspace(&request.workspace_id).await?;
        let application = entry.server.runtime_application().await?;
        let activity = application
            .quiesce_workspace()
            .await
            .map_err(|error| anyhow::anyhow!(error.message))?;
        *entry.checkpoint.write().await = activity.safe_checkpoint;
        let mut workspace = entry.workspace.write().await;
        workspace.status = RuntimeWorkspaceStatus::Quiesced;
        workspace.updated_at = now_unix_millis();
        let result = RuntimeWorkspaceCommandResult {
            command_id: request.command_id.clone(),
            workspace: workspace.clone(),
        };
        let stored = StoredRuntimeWorkspace {
            workspace: workspace.clone(),
            policy: entry.policy.clone(),
            checkpoint: entry.checkpoint.read().await.clone(),
        };
        drop(workspace);
        self.metadata
            .save_workspace_and_complete(&stored, &result)
            .await?;
        Ok(result)
    }

    async fn resume_workspace(
        &self,
        request: &RuntimeWorkspaceIdentityCommand,
    ) -> Result<RuntimeWorkspaceCommandResult> {
        let entry = self.require_workspace(&request.workspace_id).await?;
        entry
            .server
            .runtime_application()
            .await?
            .resume_workspace()
            .await
            .map_err(|error| anyhow::anyhow!(error.message))?;
        *entry.checkpoint.write().await = None;
        let mut workspace = entry.workspace.write().await;
        workspace.status = RuntimeWorkspaceStatus::Ready;
        workspace.updated_at = now_unix_millis();
        let result = RuntimeWorkspaceCommandResult {
            command_id: request.command_id.clone(),
            workspace: workspace.clone(),
        };
        let stored = StoredRuntimeWorkspace {
            workspace: workspace.clone(),
            policy: entry.policy.clone(),
            checkpoint: None,
        };
        drop(workspace);
        self.metadata
            .save_workspace_and_complete(&stored, &result)
            .await?;
        Ok(result)
    }

    async fn delete_workspace(
        &self,
        request: &DeleteRuntimeWorkspaceCommand,
    ) -> Result<RuntimeWorkspaceCommandResult> {
        let entry = self.require_workspace(&request.workspace_id).await?;
        let activity = entry
            .server
            .runtime_application()
            .await?
            .workspace_activity()
            .await
            .map_err(|error| anyhow::anyhow!(error.message))?;
        anyhow::ensure!(
            activity.active_runs == 0,
            "Runtime Workspace cannot be deleted while Runs are active"
        );
        let mut workspace = entry.workspace.write().await;
        workspace.status = RuntimeWorkspaceStatus::Deleting;
        workspace.updated_at = now_unix_millis();
        let result_workspace = workspace.clone();
        drop(workspace);
        let result = RuntimeWorkspaceCommandResult {
            command_id: request.command_id.clone(),
            workspace: result_workspace,
        };
        let tombstone = if request.delete_data {
            Some(stage_workspace_deletion(
                &self.workspaces_root,
                self.metadata.private_root(),
                &request.workspace_id,
                &self
                    .metadata
                    .deletion_tombstone(&request.workspace_id.0, &request.command_id.0),
            )?)
        } else {
            None
        };
        if let Err(error) = self
            .metadata
            .delete_workspace_and_complete(&request.workspace_id.0, &result)
            .await
        {
            if let Some(tombstone) = tombstone.as_ref() {
                restore_staged_workspace(&entry.path, tombstone)?;
            }
            return Err(error);
        }
        self.workspaces
            .write()
            .await
            .remove(&request.workspace_id.0);
        crate::acp::remove_runtime_authentication_manager(&entry.path);
        if let Some(tombstone) = tombstone {
            remove_deletion_tombstone(&tombstone).await?;
        }
        Ok(result)
    }

    async fn require_workspace(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Arc<RuntimeWorkspaceEntry>> {
        self.workspaces
            .read()
            .await
            .get(&workspace_id.0)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Runtime Workspace was not found"))
    }

    pub(crate) async fn aggregate_activity(&self) -> Result<WorkspaceActivity> {
        let entries = self.sorted_workspaces().await;
        let mut active_runs = 0u32;
        let mut last_activity_at = self.metadata.last_activity_at().await?;
        let mut checkpoints = Vec::new();
        for entry in entries {
            let activity = entry
                .server
                .runtime_application()
                .await?
                .workspace_activity()
                .await
                .map_err(|error| anyhow::anyhow!(error.message))?;
            active_runs = active_runs.saturating_add(activity.active_runs);
            let workspace = entry.workspace.read().await;
            last_activity_at = last_activity_at
                .max(activity.last_activity_at)
                .max(workspace.updated_at);
            if let Some(checkpoint) = entry.checkpoint.read().await.clone() {
                checkpoints.push((workspace.workspace_id.0.clone(), checkpoint));
            }
        }
        let safe_checkpoint =
            if active_runs == 0 && checkpoints.len() == self.workspaces.read().await.len() {
                Some(aggregate_checkpoint(
                    &self.runtime_id.0,
                    &self.runtime_owner_key.0,
                    &checkpoints,
                ))
            } else {
                None
            };
        Ok(WorkspaceActivity {
            active_runs,
            last_activity_at,
            safe_checkpoint,
        })
    }

    pub(crate) async fn quiesce_runtime(&self) -> Result<WorkspaceActivity> {
        let entries = self.sorted_workspaces().await;
        let mut quiesced = Vec::new();
        for entry in entries {
            let application = entry.server.runtime_application().await?;
            match application.quiesce_workspace().await {
                Ok(activity) => {
                    *entry.checkpoint.write().await = activity.safe_checkpoint;
                    let mut workspace = entry.workspace.write().await;
                    workspace.status = RuntimeWorkspaceStatus::Quiesced;
                    workspace.updated_at = now_unix_millis();
                    let stored = StoredRuntimeWorkspace {
                        workspace: workspace.clone(),
                        policy: entry.policy.clone(),
                        checkpoint: entry.checkpoint.read().await.clone(),
                    };
                    drop(workspace);
                    self.metadata.save_workspace(&stored).await?;
                    quiesced.push(entry);
                }
                Err(error) => {
                    for previous in quiesced {
                        if let Ok(application) = previous.server.runtime_application().await {
                            let _ = application.resume_workspace().await;
                        }
                        *previous.checkpoint.write().await = None;
                        let mut workspace = previous.workspace.write().await;
                        workspace.status = RuntimeWorkspaceStatus::Ready;
                        workspace.updated_at = now_unix_millis();
                        let stored = StoredRuntimeWorkspace {
                            workspace: workspace.clone(),
                            policy: previous.policy.clone(),
                            checkpoint: None,
                        };
                        drop(workspace);
                        self.metadata.save_workspace(&stored).await?;
                    }
                    anyhow::bail!(error.message);
                }
            }
        }
        self.aggregate_activity().await
    }

    pub(crate) async fn resume_runtime(&self) -> Result<WorkspaceActivity> {
        for entry in self.sorted_workspaces().await {
            entry
                .server
                .runtime_application()
                .await?
                .resume_workspace()
                .await
                .map_err(|error| anyhow::anyhow!(error.message))?;
            *entry.checkpoint.write().await = None;
            let mut workspace = entry.workspace.write().await;
            workspace.status = RuntimeWorkspaceStatus::Ready;
            workspace.updated_at = now_unix_millis();
            let stored = StoredRuntimeWorkspace {
                workspace: workspace.clone(),
                policy: entry.policy.clone(),
                checkpoint: None,
            };
            drop(workspace);
            self.metadata.save_workspace(&stored).await?;
        }
        self.record_activity().await?;
        self.aggregate_activity().await
    }

    async fn sorted_workspaces(&self) -> Vec<Arc<RuntimeWorkspaceEntry>> {
        let mut entries = self
            .workspaces
            .read()
            .await
            .values()
            .cloned()
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| left.path.cmp(&right.path));
        entries
    }
}

struct ValidatedWorkspaceRoute {
    provider: crate::acp::server::RuntimeApplicationProvider,
    model: oi_kit_providers::model::ModelConfig,
    mode: GooseMode,
}

pub async fn serve(config: PraxisRuntimeConfig) -> Result<()> {
    disable_process_memory_inspection()?;
    set_private_file_creation_mask();
    validate_runtime_environment(std::env::vars_os())?;
    validate_runtime_credential_mounts()?;
    let message_admission = config
        .admission_trust_bundle
        .as_deref()
        .map(crate::message_admission::SignedArtifactAdmission::from_trust_bundle_file)
        .transpose()?
        .map(|admission| {
            Arc::new(admission) as Arc<dyn crate::message_admission::MessageAdmission>
        });
    let development_gateway_host = config
        .development_gateway_host
        .as_deref()
        .map(crate::runtime_gateway::normalize_development_gateway_host)
        .transpose()?;
    let development_git_broker_host = config
        .development_git_broker_host
        .as_deref()
        .map(crate::runtime_git::normalize_development_git_broker_host)
        .transpose()?;
    let RuntimeBootstrap {
        version,
        access_secret,
        runtime_id,
        runtime_owner_key,
        identity,
    } = config.bootstrap;
    anyhow::ensure!(
        version == RUNTIME_BOOTSTRAP_VERSION,
        "Unsupported Praxis Runtime bootstrap version {}",
        version
    );
    anyhow::ensure!(
        !access_secret.trim().is_empty(),
        "Praxis Runtime requires an authentication secret"
    );
    validate_runtime_identity_bootstrap(&identity)?;
    let host = Arc::new(
        PraxisRuntimeHost::new(
            runtime_id.clone(),
            runtime_owner_key,
            identity,
            message_admission,
            development_gateway_host,
            development_git_broker_host,
        )
        .await?,
    );
    let router = create_praxis_router(
        host,
        access_secret,
        [
            "tauri://localhost",
            "http://tauri.localhost",
            "https://tauri.localhost",
        ]
        .into_iter()
        .map(HeaderValue::from_static)
        .collect(),
    );
    let address = SocketAddr::from(([0, 0, 0, 0], praxis_protocol::RUNTIME_SERVICE_PORT));
    let listener = tokio::net::TcpListener::bind(address).await?;
    tracing::info!(%address, runtime_id = %runtime_id.0, "Starting Praxis Runtime");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn disable_process_memory_inspection() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let result = unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
        anyhow::ensure!(
            result == 0,
            "Praxis Runtime could not disable process memory inspection"
        );
    }
    Ok(())
}

fn set_private_file_creation_mask() {
    #[cfg(unix)]
    unsafe {
        libc::umask(0o077);
    }
}

fn workspace_command_id(command: &RuntimeWorkspaceCommand) -> &CommandId {
    match command {
        RuntimeWorkspaceCommand::Ensure(request) => &request.command_id,
        RuntimeWorkspaceCommand::Quiesce(request) => &request.command_id,
        RuntimeWorkspaceCommand::Resume(request) => &request.command_id,
        RuntimeWorkspaceCommand::Delete(request) => &request.command_id,
    }
}

fn validate_workspace_id(workspace_id: &WorkspaceId) -> Result<()> {
    let value = workspace_id.0.as_bytes();
    anyhow::ensure!(
        !value.is_empty()
            && value.len() <= 128
            && value[0].is_ascii_alphanumeric()
            && value
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "Runtime Workspace ID is not a safe path component"
    );
    Ok(())
}

fn validate_workspace_policy(revision: &str, policy: &RuntimeWorkspacePolicy) -> Result<()> {
    anyhow::ensure!(
        !revision.trim().is_empty() && revision.len() <= 256,
        "Runtime Workspace policy revision is invalid"
    );
    anyhow::ensure!(
        policy.workspace_disk_bytes > 0,
        "Runtime Workspace requires a positive disk budget"
    );
    match &policy.execution {
        RuntimeExecutionRoute::ExternalAgent(route) => {
            anyhow::ensure!(
                !route.provider.trim().is_empty()
                    && route.provider.len() <= 128
                    && route
                        .model
                        .as_deref()
                        .is_none_or(|model| !model.trim().is_empty() && model.len() <= 256),
                "Runtime Workspace external Agent route is incomplete"
            );
        }
        RuntimeExecutionRoute::NativeModel(route) => {
            anyhow::ensure!(
                !route.gateway_origin.trim().is_empty()
                    && !route.route_key.trim().is_empty()
                    && !route.route_revision.trim().is_empty(),
                "Runtime Workspace native Model route is incomplete"
            );
        }
    }
    Ok(())
}

async fn validate_workspace_route(
    policy: &RuntimeWorkspacePolicy,
    workspace_id: &WorkspaceId,
    workspace_path: &Path,
    principal: Arc<crate::runtime_gateway::RuntimeIdentityPrincipal>,
    development_gateway_host: Option<&str>,
) -> Result<ValidatedWorkspaceRoute> {
    match &policy.execution {
        RuntimeExecutionRoute::ExternalAgent(route) => {
            let provider_name = route.provider.trim().to_string();
            let entry = crate::providers::get_from_registry(&provider_name).await?;
            anyhow::ensure!(
                entry.session_bound()
                    && entry.execution_route() == ProviderExecutionRoute::ExternalAgent,
                "Praxis Runtime provider is not a session-bound external Coding Agent Provider"
            );
            let managed = entry.managed_runtime().ok_or_else(|| {
                anyhow::anyhow!(
                    "Praxis Runtime does not package the requested Coding Agent Provider"
                )
            })?;
            managed.validate()?;
            ensure_locked_coding_agent_binary(managed.executable)?;
            if let Some(prepare) = managed.prepare {
                prepare(workspace_path)?;
            }
            let model = oi_kit_providers::model::ModelConfig::new(
                route.model.as_deref().unwrap_or("current").trim(),
            );
            Ok(ValidatedWorkspaceRoute {
                provider: crate::acp::server::RuntimeApplicationProvider::ExternalAgent(
                    provider_name,
                ),
                model: entry.normalize_model_config(model)?,
                mode: coding_agent_mode(route.mode),
            })
        }
        RuntimeExecutionRoute::NativeModel(route) => {
            let gateway_principal = principal.exchange("praxis-llm-gateway").await?;
            let (provider, model) = crate::runtime_gateway::create_provider(
                Arc::clone(&principal),
                gateway_principal,
                route,
                development_gateway_host,
                &workspace_id.0,
            )?;
            Ok(ValidatedWorkspaceRoute {
                provider: crate::acp::server::RuntimeApplicationProvider::NativeModel(provider),
                model,
                mode: coding_agent_mode(route.mode),
            })
        }
    }
}

fn coding_agent_mode(mode: CodingAgentMode) -> GooseMode {
    match mode {
        CodingAgentMode::Auto => GooseMode::Auto,
        CodingAgentMode::Approve => GooseMode::Approve,
        CodingAgentMode::SmartApprove => GooseMode::SmartApprove,
    }
}

fn ensure_workspace_directory(root: &Path, workspace_id: &WorkspaceId) -> Result<PathBuf> {
    let path = root.join(&workspace_id.0);
    if path.exists() {
        let metadata = std::fs::symlink_metadata(&path)?;
        anyhow::ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Runtime Workspace path must be a real directory"
        );
    } else {
        std::fs::create_dir(&path)?;
    }
    secure_directory(&path)?;
    let canonical = path.canonicalize()?;
    anyhow::ensure!(
        canonical.parent() == Some(root),
        "Runtime Workspace path escapes the Runtime volume"
    );
    Ok(canonical)
}

fn secure_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn directory_size(root: &Path) -> Result<u64> {
    let mut size = 0u64;
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let metadata = std::fs::symlink_metadata(entry.path())?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                pending.push(entry.path());
            } else {
                size = size.saturating_add(metadata.len());
            }
        }
    }
    Ok(size)
}

fn stage_workspace_deletion(
    root: &Path,
    private_root: &Path,
    workspace_id: &WorkspaceId,
    tombstone: &Path,
) -> Result<PathBuf> {
    let source = root.join(&workspace_id.0);
    let source_exists = source.exists();
    let tombstone_exists = tombstone.exists();
    anyhow::ensure!(
        !(source_exists && tombstone_exists),
        "Runtime Workspace delete has conflicting source and tombstone directories"
    );
    if tombstone_exists {
        let metadata = std::fs::symlink_metadata(tombstone)?;
        anyhow::ensure!(
            metadata.is_dir()
                && !metadata.file_type().is_symlink()
                && tombstone.starts_with(private_root),
            "Runtime Workspace deletion tombstone is unsafe"
        );
        return Ok(tombstone.to_path_buf());
    }
    if !source_exists {
        return Ok(tombstone.to_path_buf());
    }
    let metadata = std::fs::symlink_metadata(&source)?;
    anyhow::ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink() && source.parent() == Some(root),
        "Runtime Workspace delete target is unsafe"
    );
    let trash = tombstone
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Runtime Workspace tombstone has no parent"))?;
    anyhow::ensure!(
        trash.starts_with(private_root),
        "Runtime trash path is unsafe"
    );
    std::fs::create_dir_all(trash)?;
    secure_directory(trash)?;
    std::fs::rename(&source, tombstone)?;
    Ok(tombstone.to_path_buf())
}

fn restore_staged_workspace(source: &Path, tombstone: &Path) -> Result<()> {
    if !tombstone.exists() {
        return Ok(());
    }
    anyhow::ensure!(
        !source.exists(),
        "Runtime Workspace delete rollback target already exists"
    );
    std::fs::rename(tombstone, source)?;
    Ok(())
}

async fn remove_deletion_tombstone(tombstone: &Path) -> Result<()> {
    if !tombstone.exists() {
        return Ok(());
    }
    let metadata = tokio::fs::symlink_metadata(tombstone).await?;
    anyhow::ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Runtime Workspace deletion tombstone is unsafe"
    );
    tokio::fs::remove_dir_all(tombstone).await?;
    Ok(())
}

async fn cleanup_runtime_trash(private_root: &Path) -> Result<()> {
    let trash = private_root.join("trash");
    if !trash.exists() {
        return Ok(());
    }
    let metadata = tokio::fs::symlink_metadata(&trash).await?;
    anyhow::ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Runtime trash path is unsafe"
    );
    let mut entries = tokio::fs::read_dir(&trash).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let metadata = tokio::fs::symlink_metadata(&path).await?;
        anyhow::ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Runtime trash contains an unsafe entry"
        );
        tokio::fs::remove_dir_all(path).await?;
    }
    Ok(())
}

fn aggregate_checkpoint(
    runtime_id: &str,
    runtime_owner_key: &str,
    checkpoints: &[(String, SafeCheckpoint)],
) -> SafeCheckpoint {
    let mut digest = Sha256::new();
    digest.update(b"praxis-runtime-checkpoint-v1\0");
    digest.update(runtime_id.as_bytes());
    digest.update([0]);
    digest.update(runtime_owner_key.as_bytes());
    for (workspace_id, checkpoint) in checkpoints {
        digest.update([0]);
        digest.update(workspace_id.as_bytes());
        digest.update([0]);
        digest.update(checkpoint.checkpoint_id.as_bytes());
    }
    SafeCheckpoint {
        checkpoint_id: digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        created_at: now_unix_millis(),
    }
}

fn now_unix_millis() -> UnixMillis {
    UnixMillis(chrono::Utc::now().timestamp_millis())
}

#[derive(serde::Serialize)]
struct RuntimeIdentityExchangeRequest<'a> {
    bootstrap_id: &'a str,
    bootstrap_secret: &'a str,
    public_key: &'a str,
    nonce: &'a str,
    signature: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeIdentityExchangeResponse {
    access_token: String,
    token_type: String,
    expires_at: chrono::DateTime<chrono::Utc>,
    tenant_id: String,
    user_id: String,
    runtime_id: String,
    execution_profile: String,
    audience: String,
    fencing_revision: String,
    authorization_revision: String,
    public_key_thumbprint: String,
    capability_grants: Vec<RuntimeCapabilityGrant>,
    #[serde(default)]
    org_id: String,
    #[serde(default)]
    org_scope_ids: Vec<String>,
    #[serde(default)]
    support_org_id: String,
    #[serde(default)]
    support_org_scope_ids: Vec<String>,
    #[serde(default)]
    reporting_scope_user_ids: Vec<String>,
    assurance: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeCapabilityGrant {
    capability: String,
    data_scopes: Vec<String>,
}

fn validate_runtime_identity_bootstrap(identity: &RuntimeIdentityBootstrap) -> Result<()> {
    let endpoint = reqwest::Url::parse(identity.identity_endpoint.trim())?;
    let local_docker_endpoint =
        endpoint.scheme() == "http" && endpoint.host_str() == Some("praxis-identity");
    anyhow::ensure!(
        (endpoint.scheme() == "https" || local_docker_endpoint)
            && endpoint.username().is_empty()
            && endpoint.password().is_none()
            && endpoint.query().is_none()
            && endpoint.fragment().is_none()
            && endpoint.path() == "/praxis/public/runtime-principals/exchange"
            && !identity.bootstrap_id.trim().is_empty()
            && !identity.bootstrap_secret.trim().is_empty()
            && !identity.audience.trim().is_empty()
            && !identity.execution_profile.trim().is_empty()
            && identity.expires_at.0 > chrono::Utc::now().timestamp_millis(),
        "Praxis Runtime Identity bootstrap is invalid or expired"
    );
    Ok(())
}

async fn exchange_runtime_identity(
    expected_runtime_id: praxis_protocol::RuntimeId,
    identity: RuntimeIdentityBootstrap,
) -> Result<RuntimePrincipal> {
    validate_runtime_identity_bootstrap(&identity)?;
    let bootstrap_exchange_endpoint = identity.identity_endpoint.trim().to_string();
    let random = SystemRandom::new();
    let private_key = Ed25519KeyPair::generate_pkcs8(&random)
        .map_err(|_| anyhow::anyhow!("Failed to create Runtime principal key"))?;
    let signing_key = Ed25519KeyPair::from_pkcs8(private_key.as_ref())
        .map_err(|_| anyhow::anyhow!("Failed to load Runtime principal key"))?;
    let public_key =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signing_key.public_key().as_ref());
    let expected_thumbprint = {
        let canonical = format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{public_key}"}}"#);
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(canonical.as_bytes()))
    };
    let mut nonce_bytes = [0u8; 32];
    random
        .fill(&mut nonce_bytes)
        .map_err(|_| anyhow::anyhow!("Failed to create Runtime identity nonce"))?;
    let nonce = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce_bytes);
    let proof = format!(
        "praxis-runtime-bootstrap-proof-v1\n{}\n{}\n{}",
        identity.bootstrap_id.trim(),
        public_key,
        nonce
    );
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(signing_key.sign(proof.as_bytes()).as_ref());
    let bootstrap_secret = Zeroizing::new(identity.bootstrap_secret);
    let endpoint = reqwest::Url::parse(identity.identity_endpoint.trim())?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15));
    let client = if endpoint.scheme() == "http" {
        client.no_proxy()
    } else {
        client
    }
    .build()?;
    let response = client
        .post(identity.identity_endpoint.trim())
        .header(reqwest::header::CACHE_CONTROL, "no-store")
        .json(&RuntimeIdentityExchangeRequest {
            bootstrap_id: identity.bootstrap_id.trim(),
            bootstrap_secret: bootstrap_secret.as_str(),
            public_key: &public_key,
            nonce: &nonce,
            signature: &signature,
        })
        .send()
        .await?;
    anyhow::ensure!(
        response.status().is_success(),
        "Praxis Runtime Identity exchange was rejected"
    );
    if let Some(length) = response.content_length() {
        anyhow::ensure!(
            length <= 64 * 1024,
            "Praxis Runtime Identity response is too large"
        );
    }
    let response_body = response.bytes().await?;
    anyhow::ensure!(
        response_body.len() <= 64 * 1024,
        "Praxis Runtime Identity response is too large"
    );
    let exchanged: RuntimeIdentityExchangeResponse = serde_json::from_slice(&response_body)?;
    anyhow::ensure!(
        exchanged.token_type.eq_ignore_ascii_case("dpop")
            && exchanged.runtime_id == expected_runtime_id.0
            && exchanged.execution_profile == identity.execution_profile
            && exchanged.audience == identity.audience
            && !exchanged.fencing_revision.trim().is_empty()
            && !exchanged.access_token.trim().is_empty()
            && !exchanged.tenant_id.trim().is_empty()
            && !exchanged.user_id.trim().is_empty()
            && !exchanged.authorization_revision.trim().is_empty()
            && exchanged.public_key_thumbprint == expected_thumbprint
            && exchanged.assurance == "urn:praxis:assurance:runtime-key-possession"
            && exchanged.capability_grants.len() == 1
            && exchanged.capability_grants[0].capability == "code.runtime.execute"
            && exchanged.capability_grants[0].data_scopes == ["owner"]
            && exchanged.org_id.len() <= 128
            && exchanged.org_scope_ids.len() <= 128
            && exchanged.support_org_id.len() <= 128
            && exchanged.support_org_scope_ids.len() <= 128
            && exchanged.reporting_scope_user_ids.len() <= 128
            && exchanged.expires_at.timestamp_millis() > chrono::Utc::now().timestamp_millis(),
        "Praxis Runtime Identity response does not match the bootstrap binding"
    );
    let access = RuntimePrincipalAccess {
        dpop_access_token: exchanged.access_token,
        expires_at: UnixMillis(exchanged.expires_at.timestamp_millis()),
        tenant_id: exchanged.tenant_id,
        user_id: exchanged.user_id,
        runtime_id: expected_runtime_id,
        execution_profile: exchanged.execution_profile,
        audience: exchanged.audience,
        fencing_revision: exchanged.fencing_revision,
        authorization_revision: exchanged.authorization_revision,
        public_key_thumbprint: exchanged.public_key_thumbprint,
    };
    let identity = Arc::new(crate::runtime_gateway::RuntimeIdentityPrincipal::new(
        access,
        signing_key,
        &bootstrap_exchange_endpoint,
    )?);
    identity.start_renewal();
    Ok(RuntimePrincipal { identity })
}

fn validate_runtime_environment(
    environment: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<()> {
    anyhow::ensure!(
        environment.into_iter().all(|(key, value)| {
            allowed_runtime_egress_environment(&key, &value)
                || !forbidden_runtime_environment_key(&key)
        }),
        "Praxis Runtime refuses inherited credential or control-plane environment"
    );
    Ok(())
}

fn allowed_runtime_egress_environment(key: &OsStr, value: &OsStr) -> bool {
    matches!(
        (key.to_str(), value.to_str()),
        (
            Some("HTTPS_PROXY" | "https_proxy"),
            Some("http://praxis-egress:32100")
        ) | (Some("NO_PROXY" | "no_proxy"), Some("127.0.0.1,localhost"))
    )
}

fn forbidden_runtime_environment_key(key: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    matches!(
        key.as_str(),
        "AWS_ACCESS_KEY_ID"
            | "AWS_CONTAINER_AUTHORIZATION_TOKEN"
            | "AWS_CONTAINER_CREDENTIALS_FULL_URI"
            | "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI"
            | "AWS_EC2_METADATA_SERVICE_ENDPOINT"
            | "AWS_SECRET_ACCESS_KEY"
            | "AWS_SESSION_TOKEN"
            | "AWS_WEB_IDENTITY_TOKEN_FILE"
            | "AZURE_CLIENT_SECRET"
            | "AZURE_FEDERATED_TOKEN_FILE"
            | "AZURE_PASSWORD"
            | "DOCKER_CONFIG"
            | "DOCKER_HOST"
            | "GIT_ASKPASS"
            | "GOOGLE_APPLICATION_CREDENTIALS"
            | "GOOSE_SERVER__SECRET_KEY"
            | "IDENTITY_ENDPOINT"
            | "IDENTITY_HEADER"
            | "IMDS_ENDPOINT"
            | "KUBECONFIG"
            | "MSI_ENDPOINT"
            | "MSI_SECRET"
            | "SSH_ASKPASS"
            | "SSH_AUTH_SOCK"
    ) || key.ends_with("_API_KEY")
        || key.ends_with("_ACCESS_KEY")
        || key.ends_with("_AUTH_TOKEN")
        || key.ends_with("_CREDENTIAL")
        || key.ends_with("_CREDENTIALS")
        || key.ends_with("_DATABASE_URL")
        || key.ends_with("_DSN")
        || key.ends_with("_PASSWORD")
        || key.ends_with("_PRIVATE_KEY")
        || key.ends_with("_SECRET")
        || key.ends_with("_SECRET_KEY")
        || key.ends_with("_TOKEN")
        || matches!(
            key.as_str(),
            "ALL_PROXY" | "DATABASE_URL" | "HTTP_PROXY" | "HTTPS_PROXY" | "NO_PROXY"
        )
}

fn validate_runtime_credential_mounts() -> Result<()> {
    anyhow::ensure!(
        FORBIDDEN_RUNTIME_CREDENTIAL_MOUNTS
            .iter()
            .all(|path| !Path::new(path).exists()),
        "Praxis Runtime refuses mounted host or workload credentials"
    );
    Ok(())
}

fn ensure_locked_coding_agent_binary(binary: &str) -> Result<()> {
    let package_root = Path::new("/opt/praxis-coding-agents/node_modules").canonicalize()?;
    let binary_path = package_root.join(".bin").join(binary);
    let resolved_binary = binary_path.canonicalize()?;
    anyhow::ensure!(
        resolved_binary.starts_with(&package_root),
        "Praxis Runtime Coding Agent binary {} escapes the version-locked package root",
        binary_path.display()
    );
    #[cfg(unix)]
    anyhow::ensure!(
        resolved_binary.metadata()?.permissions().mode() & 0o111 != 0,
        "Praxis Runtime Coding Agent binary {} is not executable",
        binary_path.display()
    );
    Ok(())
}

async fn prepare_repository(
    workspace_path: &std::path::Path,
    workspace_id: &WorkspaceId,
    repository: Option<&RuntimeRepositoryRoute>,
    principal: Arc<crate::runtime_gateway::RuntimeIdentityPrincipal>,
    development_git_broker_host: Option<&str>,
) -> Result<Option<crate::runtime_git::RuntimeGitProxy>> {
    let Some(repository) = repository else {
        return Ok(None);
    };
    let proxy = crate::runtime_git::RuntimeGitProxy::start(
        repository,
        workspace_id,
        principal,
        development_git_broker_host,
    )
    .await?;
    let clone_url = proxy.origin();
    if workspace_path.join(".git").is_dir() {
        let output = repository_git_command(workspace_path)
            .args(["remote", "get-url", "origin"])
            .output()
            .await?;
        let previous_origin = String::from_utf8_lossy(&output.stdout).trim().to_string();
        anyhow::ensure!(
            output.status.success()
                && crate::runtime_git::is_runtime_git_proxy_origin(&previous_origin),
            "Workspace repository origin is not a Runtime-owned Git proxy"
        );
        let update = repository_git_command(workspace_path)
            .args(["remote", "set-url", "origin", clone_url])
            .output()
            .await?;
        anyhow::ensure!(
            update.status.success(),
            "Workspace repository proxy origin could not be refreshed"
        );
        ensure_runtime_git_exclude(workspace_path)?;
        return Ok(Some(proxy));
    }
    let clone_directory = create_repository_clone_directory(workspace_path)?;
    let mut command = tokio::process::Command::new("git");
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS");
    command.arg("clone");
    if let Some(revision) = repository
        .checkout_revision
        .as_deref()
        .map(str::trim)
        .filter(|revision| !revision.is_empty())
    {
        command.args(["--branch", revision, "--single-branch"]);
    }
    let output = command
        .arg("--")
        .arg(clone_url)
        .arg(clone_directory.path())
        .output()
        .await?;
    anyhow::ensure!(
        output.status.success(),
        "Workspace repository clone failed with status {}",
        output.status
    );
    publish_cloned_repository(workspace_path, clone_directory.path())?;
    ensure_runtime_git_exclude(workspace_path)?;
    Ok(Some(proxy))
}

fn create_repository_clone_directory(workspace_path: &Path) -> Result<tempfile::TempDir> {
    let runtime_directory = workspace_path.join(".praxis");
    let mut entries = std::fs::read_dir(workspace_path)?;
    while let Some(entry) = entries.next().transpose()? {
        anyhow::ensure!(
            entry.file_name() == ".praxis" && entry.file_type()?.is_dir(),
            "Workspace Volume is not empty and does not contain the bound Git repository"
        );
    }
    std::fs::create_dir_all(&runtime_directory)?;
    tempfile::Builder::new()
        .prefix("repository-clone-")
        .tempdir_in(runtime_directory)
        .map_err(Into::into)
}

fn publish_cloned_repository(workspace_path: &Path, clone_path: &Path) -> Result<()> {
    anyhow::ensure!(
        !clone_path.join(".praxis").exists(),
        "Workspace repository contains the reserved .praxis path"
    );
    let entries = std::fs::read_dir(clone_path)?
        .map(|entry| entry.map(|entry| (entry.path(), entry.file_name())))
        .collect::<std::io::Result<Vec<_>>>()?;
    for (source, name) in entries {
        let destination = workspace_path.join(name);
        anyhow::ensure!(
            !destination.exists(),
            "Workspace Volume changed while publishing the bound Git repository"
        );
        std::fs::rename(source, destination)?;
    }
    Ok(())
}

fn ensure_runtime_git_exclude(workspace_path: &std::path::Path) -> Result<()> {
    let exclude_path = workspace_path.join(".git/info/exclude");
    let existing = std::fs::read_to_string(&exclude_path).unwrap_or_default();
    if existing.lines().any(|line| line.trim() == ".praxis/") {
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
    writeln!(exclude, ".praxis/")?;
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

#[cfg(test)]
mod tests {
    use super::{
        create_repository_clone_directory, publish_cloned_repository, validate_runtime_environment,
        validate_workspace_policy,
    };
    use crate::providers::amp_acp::AmpAcpProvider;
    use crate::providers::base::{
        ExternalAgentAuthentication, ManagedRuntimeProvider, ProviderDef, ProviderExecutionRoute,
    };
    use crate::providers::claude_acp::ClaudeAcpProvider;
    use crate::providers::codex_acp::CodexAcpProvider;
    use crate::providers::copilot_acp::CopilotAcpProvider;
    use crate::providers::openai_def::OpenAiProviderDef;
    use crate::providers::pi_acp::PiAcpProvider;
    use praxis_protocol::{
        CodingAgentMode, RuntimeCodingAgentRoute, RuntimeExecutionRoute, RuntimeWorkspacePolicy,
    };
    use std::ffi::OsString;

    #[test]
    fn packaged_external_agents_declare_runtime_authentication_capabilities() {
        assert_eq!(
            OpenAiProviderDef::EXECUTION_ROUTE,
            ProviderExecutionRoute::NativeModel
        );
        let profiles = [
            (
                "codex-acp",
                CodexAcpProvider::MANAGED_RUNTIME,
                CodexAcpProvider::EXECUTION_ROUTE,
                ExternalAgentAuthentication::BrowserLoopback,
                true,
            ),
            (
                "claude-agent-acp",
                ClaudeAcpProvider::MANAGED_RUNTIME,
                ClaudeAcpProvider::EXECUTION_ROUTE,
                ExternalAgentAuthentication::AgentManaged,
                false,
            ),
            (
                "copilot",
                CopilotAcpProvider::MANAGED_RUNTIME,
                CopilotAcpProvider::EXECUTION_ROUTE,
                ExternalAgentAuthentication::AgentManaged,
                false,
            ),
            (
                "amp-acp",
                AmpAcpProvider::MANAGED_RUNTIME,
                AmpAcpProvider::EXECUTION_ROUTE,
                ExternalAgentAuthentication::AgentManaged,
                false,
            ),
            (
                "pi-acp",
                PiAcpProvider::MANAGED_RUNTIME,
                PiAcpProvider::EXECUTION_ROUTE,
                ExternalAgentAuthentication::AgentManaged,
                false,
            ),
        ];

        for (executable, profile, execution_route, authentication, has_prepare) in profiles {
            assert_eq!(execution_route, ProviderExecutionRoute::ExternalAgent);
            let ManagedRuntimeProvider {
                executable: actual_executable,
                authentication: actual_authentication,
                prepare,
            } = profile.unwrap();
            assert_eq!(actual_executable, executable);
            assert_eq!(actual_authentication, authentication);
            assert_eq!(prepare.is_some(), has_prepare);
        }
    }

    #[test]
    fn managed_provider_capability_rejects_incomplete_authentication_setup() {
        let missing_executable =
            ManagedRuntimeProvider::new("", ExternalAgentAuthentication::AgentManaged)
                .validate()
                .unwrap_err();
        assert_eq!(
            missing_executable.to_string(),
            "Managed Runtime Provider requires a packaged executable"
        );

        let missing_browser_setup = ManagedRuntimeProvider::new(
            "external-agent",
            ExternalAgentAuthentication::BrowserLoopback,
        )
        .validate()
        .unwrap_err();
        assert_eq!(
            missing_browser_setup.to_string(),
            "Browser-loopback authentication requires Runtime preparation"
        );
    }

    #[test]
    fn runtime_rejects_inherited_credentials_without_formatting_values() {
        let credential = "cloud-credential-must-not-enter-runtime";
        let error = validate_runtime_environment([(
            OsString::from("AWS_SECRET_ACCESS_KEY"),
            OsString::from(credential),
        )])
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "Workspace Runtime refuses inherited credential or control-plane environment"
        );
        assert!(!error.to_string().contains(credential));
    }

    #[test]
    fn runtime_allows_only_non_credential_process_metadata() {
        validate_runtime_environment([
            (OsString::from("PATH"), OsString::from("/usr/bin:/bin")),
            (OsString::from("HOME"), OsString::from("/home/praxis")),
            (
                OsString::from("PRAXIS_CODE_VERSION"),
                OsString::from("test"),
            ),
            (
                OsString::from("HTTPS_PROXY"),
                OsString::from("http://praxis-egress:32100"),
            ),
            (
                OsString::from("https_proxy"),
                OsString::from("http://praxis-egress:32100"),
            ),
            (
                OsString::from("NO_PROXY"),
                OsString::from("127.0.0.1,localhost"),
            ),
            (
                OsString::from("no_proxy"),
                OsString::from("127.0.0.1,localhost"),
            ),
        ])
        .unwrap();
    }

    #[test]
    fn runtime_rejects_proxy_bypass_and_embedded_credentials() {
        for (key, value) in [
            ("HTTP_PROXY", "http://praxis-egress:32100"),
            ("HTTPS_PROXY", "http://runtime:secret@praxis-egress:32100"),
            ("HTTPS_PROXY", "http://host.docker.internal:32100"),
            ("HTTPS_PROXY", "http://praxis-egress:32101"),
            ("NO_PROXY", "127.0.0.1,localhost,169.254.169.254"),
            ("ALL_PROXY", "socks5://praxis-egress:32100"),
            ("Https_Proxy", "http://praxis-egress:32100"),
        ] {
            assert!(
                validate_runtime_environment([(OsString::from(key), OsString::from(value),)])
                    .is_err(),
                "accepted {key}={value}"
            );
        }
    }

    #[test]
    fn external_agent_route_has_no_native_gateway_dependency() {
        validate_workspace_policy(
            "policy-1",
            &RuntimeWorkspacePolicy {
                execution: RuntimeExecutionRoute::ExternalAgent(RuntimeCodingAgentRoute {
                    provider: "codex-acp".to_string(),
                    mode: CodingAgentMode::Auto,
                    model: None,
                }),
                repository: None,
                workspace_disk_bytes: 1024,
            },
        )
        .unwrap();
    }

    #[test]
    fn repository_clone_directory_preserves_runtime_data() {
        let workspace = tempfile::tempdir().unwrap();
        let runtime_directory = workspace.path().join(".praxis");
        std::fs::create_dir(&runtime_directory).unwrap();
        std::fs::write(runtime_directory.join("runtime-state"), b"state").unwrap();

        let clone_directory = create_repository_clone_directory(workspace.path()).unwrap();

        assert!(clone_directory.path().starts_with(&runtime_directory));
        assert_eq!(
            std::fs::read(runtime_directory.join("runtime-state")).unwrap(),
            b"state"
        );
    }

    #[test]
    fn repository_clone_directory_rejects_workspace_content() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("existing-file"), b"content").unwrap();

        let error = create_repository_clone_directory(workspace.path()).unwrap_err();

        assert_eq!(
            error.to_string(),
            "Workspace Volume is not empty and does not contain the bound Git repository"
        );
    }

    #[test]
    fn cloned_repository_is_published_without_replacing_runtime_data() {
        let workspace = tempfile::tempdir().unwrap();
        let runtime_directory = workspace.path().join(".praxis");
        std::fs::create_dir(&runtime_directory).unwrap();
        std::fs::write(runtime_directory.join("runtime-state"), b"state").unwrap();
        let clone_directory = create_repository_clone_directory(workspace.path()).unwrap();
        std::fs::create_dir(clone_directory.path().join(".git")).unwrap();
        std::fs::write(clone_directory.path().join("README.md"), b"repository").unwrap();

        publish_cloned_repository(workspace.path(), clone_directory.path()).unwrap();

        assert!(workspace.path().join(".git").is_dir());
        assert_eq!(
            std::fs::read(workspace.path().join("README.md")).unwrap(),
            b"repository"
        );
        assert_eq!(
            std::fs::read(runtime_directory.join("runtime-state")).unwrap(),
            b"state"
        );
    }

    #[test]
    fn cloned_repository_rejects_reserved_runtime_path() {
        let workspace = tempfile::tempdir().unwrap();
        let clone_directory = create_repository_clone_directory(workspace.path()).unwrap();
        std::fs::create_dir(clone_directory.path().join(".praxis")).unwrap();

        let error =
            publish_cloned_repository(workspace.path(), clone_directory.path()).unwrap_err();

        assert_eq!(
            error.to_string(),
            "Workspace repository contains the reserved .praxis path"
        );
    }
}
