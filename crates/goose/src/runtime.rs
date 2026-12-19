use crate::acp::server::{AcpBuiltinSelection, RuntimeApplicationConfig};
use crate::acp::server_factory::{AcpServer, AcpServerFactoryConfig};
#[cfg(unix)]
use crate::acp::transport::create_praxis_router;
use crate::agents::GoosePlatform;
use crate::config::paths::Paths;
use crate::config::GooseMode;
use crate::local_service::cli_models::{
    self,
    managed_codex::{Action, WorkspaceCodex},
};
use crate::providers::base::{
    ExternalAgentAuthentication, ManagedRuntimePreparation, ProviderCreationContext,
    ProviderExecutionRoute,
};
use crate::providers::external_agent_authentication::ExternalAgentAuthenticationSession;
use crate::runtime_metadata::{RuntimeMetadataStore, StoredRuntimeWorkspace};
use crate::subprocess::SubprocessExt;
use anyhow::Result;
#[cfg(unix)]
use axum::http::HeaderValue;
use base64::Engine;
use praxis_protocol::{
    CodingAgentMode, CommandId, DeleteRuntimeWorkspaceCommand, EnsureRuntimeWorkspaceCommand,
    RuntimeExecutionRoute, RuntimeIdentityBootstrap, RuntimePrincipalAccess,
    RuntimeRepositoryRoute, RuntimeWorkspace, RuntimeWorkspaceCommand,
    RuntimeWorkspaceCommandResult, RuntimeWorkspaceIdentityCommand, RuntimeWorkspacePolicy,
    RuntimeWorkspaceStatus, SafeCheckpoint, UnixMillis, WorkspaceActivity, WorkspaceId,
    RUNTIME_WORKSPACES_PATH,
};
pub use praxis_protocol::{RuntimeBootstrap, RUNTIME_BOOTSTRAP_VERSION};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::Write;
#[cfg(unix)]
use std::net::SocketAddr;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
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
const MANAGED_RUNTIME_PATH_ROOT: &str = "/run/praxis-runtime/state";
pub(crate) const RUNTIME_EGRESS_NO_PROXY: &str = "127.0.0.1,localhost";
const RUNTIME_EGRESS_PROXY_PORT: u16 = 32100;
const RUNTIME_IDENTITY_AUDIENCE: &str = "praxis-runtime";
const MAX_RUNTIME_IDENTITY_BOOTSTRAP_TTL_MILLIS: i64 = 5 * 60 * 1000;
const MAX_RUNTIME_PRINCIPAL_TTL_MILLIS: i64 = 60 * 60 * 1000;
const MAX_RUNTIME_BOOTSTRAP_SECRET_BYTES: usize = 16 * 1024;
static MANAGED_RUNTIME_PROCESS_BOUNDARY: OnceLock<()> = OnceLock::new();

/// Bind admission to the principal authenticated by Identity, never to request fields.
pub type RuntimeAdmissionFactory =
    Box<dyn FnOnce(&str, &str) -> Arc<dyn crate::message_admission::MessageAdmission> + Send>;

pub struct PraxisRuntimeConfig {
    pub bootstrap: RuntimeBootstrap,
    pub message_admission: RuntimeAdmissionFactory,
    pub development_gateway_host: Option<String>,
    pub development_git_broker_host: Option<String>,
}

struct RuntimePrincipal {
    identity: Arc<crate::runtime_gateway::RuntimeIdentityPrincipal>,
}

struct RuntimeWorkspaceEntry {
    codex: Arc<WorkspaceCodex>,
    workspace: RwLock<RuntimeWorkspace>,
    policy: RuntimeWorkspacePolicy,
    path: PathBuf,
    server: Arc<AcpServer>,
    checkpoint: RwLock<Option<SafeCheckpoint>>,
    authentication: Option<Arc<dyn ExternalAgentAuthenticationSession>>,
    _git_proxy: Option<crate::runtime_git::RuntimeGitProxy>,
}

#[derive(Default)]
struct RuntimeProviderPreparations {
    entries: Mutex<HashMap<String, ManagedRuntimePreparation>>,
}

impl RuntimeProviderPreparations {
    async fn resolve(
        &self,
        provider_name: &str,
        managed: crate::providers::base::ManagedRuntimeProvider,
        workspace_path: &Path,
    ) -> Result<ManagedRuntimePreparation> {
        let mut entries = self.entries.lock().await;
        if let Some(preparation) = entries.get(provider_name) {
            return Ok(preparation.clone());
        }

        let preparation = match managed.prepare {
            Some(prepare) => prepare(workspace_path)?,
            None => ManagedRuntimePreparation::default(),
        };
        if managed.authentication == ExternalAgentAuthentication::BrowserLoopback {
            anyhow::ensure!(
                preparation.authentication().is_some(),
                "Browser-loopback authentication preparation returned no session"
            );
        }
        entries.insert(provider_name.to_string(), preparation.clone());
        Ok(preparation)
    }

    async fn count(&self) -> u64 {
        self.entries.lock().await.len() as u64
    }
}

pub(crate) struct PraxisRuntimeHost {
    runtime_id: praxis_protocol::RuntimeId,
    runtime_owner_key: praxis_protocol::RuntimeOwnerKey,
    workspaces_root: PathBuf,
    workspaces: RwLock<HashMap<String, Arc<RuntimeWorkspaceEntry>>>,
    provider_preparations: RuntimeProviderPreparations,
    command_gate: Mutex<()>,
    metadata: RuntimeMetadataStore,
    principal: RuntimePrincipal,
    message_admission: Arc<dyn crate::message_admission::MessageAdmission>,
    development_gateway_host: Option<String>,
    development_git_broker_host: Option<String>,
}

impl PraxisRuntimeHost {
    async fn new(
        runtime_id: praxis_protocol::RuntimeId,
        runtime_owner_key: praxis_protocol::RuntimeOwnerKey,
        identity: RuntimeIdentityBootstrap,
        message_admission: RuntimeAdmissionFactory,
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
        let message_admission = {
            let access = principal.identity.access().await?;
            message_admission(&access.tenant_id, &access.user_id)
        };
        crate::runtime_monitoring::global_monitoring().record_dependency(
            crate::runtime_monitoring::RuntimeDependencyKind::IdentityPrincipal,
            true,
        );
        let metadata =
            RuntimeMetadataStore::open(&workspaces_root, &runtime_id, &runtime_owner_key).await?;
        crate::runtime_monitoring::global_monitoring().record_dependency(
            crate::runtime_monitoring::RuntimeDependencyKind::LocalState,
            true,
        );
        let host = Self {
            runtime_id,
            runtime_owner_key,
            workspaces_root,
            workspaces: RwLock::new(HashMap::new()),
            provider_preparations: RuntimeProviderPreparations::default(),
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
        let result = self.principal.identity.access().await;
        crate::runtime_monitoring::global_monitoring().record_dependency(
            crate::runtime_monitoring::RuntimeDependencyKind::IdentityPrincipal,
            result.is_ok(),
        );
        result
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

    pub(crate) async fn native_cli_models(
        &self,
        id: &str,
    ) -> Result<(&'static str, Vec<serde_json::Value>)> {
        let entry = self.require_workspace(&WorkspaceId(id.into())).await?;
        let workspace = entry.workspace.read().await;
        anyhow::ensure!(
            workspace.status == RuntimeWorkspaceStatus::Ready,
            "workspace unavailable"
        );
        let agent = native_cli_for_route(&entry.policy.execution)
            .ok_or_else(|| anyhow::anyhow!("CLI unavailable"))?;
        let binary = ensure_locked_coding_agent_binary(agent)?;
        let models = cli_models::managed_catalog(
            binary,
            (agent == "codex").then_some(entry.codex.as_ref()),
            &entry.path,
        )
        .await
        .ok_or_else(|| anyhow::anyhow!("model list unavailable"))?;
        Ok((agent, models))
    }

    pub(crate) async fn native_codex_auth(
        &self,
        id: &str,
        action: Action,
    ) -> Result<praxis_protocol::CodingAgentAuthentication> {
        let entry = self.require_workspace(&WorkspaceId(id.into())).await?;
        let workspace = entry.workspace.read().await;
        anyhow::ensure!(
            workspace.status == RuntimeWorkspaceStatus::Ready
                && native_cli_for_route(&entry.policy.execution) == Some("codex"),
            "Codex unavailable"
        );
        let cmd = cli_models::managed_command(
            ensure_locked_coding_agent_binary("codex")?,
            true,
            &entry.path,
        )
        .ok_or_else(|| anyhow::anyhow!("Codex home unavailable"))?;
        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            entry.codex.auth(cmd, action),
        )
        .await?
    }

    pub(crate) async fn workspace_authentication(
        &self,
        workspace_id: &str,
    ) -> Option<Arc<dyn ExternalAgentAuthenticationSession>> {
        self.workspaces
            .read()
            .await
            .get(workspace_id)
            .and_then(|entry| entry.authentication.clone())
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

        let result = match &command {
            RuntimeWorkspaceCommand::Ensure(request) => self.ensure_workspace(request).await,
            RuntimeWorkspaceCommand::Quiesce(request) => self.quiesce_workspace(request).await,
            RuntimeWorkspaceCommand::Resume(request) => self.resume_workspace(request).await,
            RuntimeWorkspaceCommand::Delete(request) => self.delete_workspace(request).await,
        };
        crate::runtime_monitoring::global_monitoring().record_operation(
            crate::runtime_monitoring::RuntimeSloOperation::WorkspaceCommand,
            result.is_ok(),
        );
        result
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
            &self.provider_preparations,
        )
        .await?;
        let ValidatedWorkspaceRoute {
            provider,
            model,
            mode,
            context,
        } = route;
        let authentication = context.external_agent_authentication();
        let state_directory = ensure_runtime_state_directory(&workspace_path)?;
        let builtins = match &provider {
            crate::acp::server::RuntimeApplicationProvider::ExternalAgent(_) => {
                AcpBuiltinSelection::from_requested(vec!["developer".to_string()])
            }
            crate::acp::server::RuntimeApplicationProvider::NativeModel(_) => {
                AcpBuiltinSelection::from_requested(Vec::new())
            }
        };
        let codex = Arc::new(WorkspaceCodex::default());
        let server = Arc::new(AcpServer::new_runtime_workspace(
            AcpServerFactoryConfig {
                builtins,
                config_dir: Paths::config_dir(),
                goose_platform: GoosePlatform::PraxisRuntime,
                additional_source_roots: Vec::new(),
                session_cwd: Some(workspace_path.clone()),
                enable_scheduler: false,
                message_admission: Some(self.message_admission.clone()),
                provider_creation_context: context,
            },
            state_directory,
            RuntimeApplicationConfig {
                codex: Arc::clone(&codex),
                workspace_id: workspace.workspace_id.clone(),
                provider,
                model_config: model,
                mode,
            },
        ));
        server.start_scheduler().await?;
        let entry = Arc::new(RuntimeWorkspaceEntry {
            codex,
            workspace: RwLock::new(workspace.clone()),
            policy,
            path: workspace_path,
            server,
            checkpoint: RwLock::new(checkpoint),
            authentication,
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
        entry.codex.close().await;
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
        entry.codex.close().await;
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

    pub(crate) fn monitoring_descriptor(&self) -> crate::runtime_monitoring::ProtocolDescriptor {
        crate::runtime_monitoring::global_monitoring().descriptor()
    }

    pub(crate) async fn monitoring_snapshot(
        &self,
    ) -> crate::runtime_monitoring::ObservationEnvelope {
        let entries = self.sorted_workspaces().await;
        let mut counts = crate::runtime_monitoring::WorkspaceMonitoringCounts::default();
        let mut local_state_healthy = true;
        for entry in &entries {
            match entry.server.runtime_application().await {
                Ok(application) => match application.monitoring_counts().await {
                    Ok(workspace_counts) => counts.merge(workspace_counts),
                    Err(_) => local_state_healthy = false,
                },
                Err(_) => local_state_healthy = false,
            }
        }
        let monitoring = crate::runtime_monitoring::global_monitoring();
        monitoring.record_dependency(
            crate::runtime_monitoring::RuntimeDependencyKind::LocalState,
            local_state_healthy,
        );
        monitoring.snapshot(crate::runtime_monitoring::RuntimeMonitoringFacts {
            active_workspaces: entries.len() as u64,
            prepared_providers: self.provider_preparations.count().await,
            counts,
            message_admission_configured: true,
            admission_probe: self.message_admission.probe_verifier(),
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
                    entry.codex.close().await;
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
    context: ProviderCreationContext,
}

pub fn install_managed_runtime_process_boundary() -> Result<()> {
    anyhow::ensure!(
        MANAGED_RUNTIME_PROCESS_BOUNDARY.get().is_none(),
        "Praxis Runtime process boundary is already installed"
    );
    disable_process_memory_inspection()?;
    set_private_file_creation_mask();
    validate_runtime_environment(std::env::vars_os())?;
    validate_runtime_credential_mounts()?;
    Paths::install_runtime_root(Path::new(MANAGED_RUNTIME_PATH_ROOT))?;
    crate::config::Config::install_global_runtime_boundary()?;
    MANAGED_RUNTIME_PROCESS_BOUNDARY
        .set(())
        .map_err(|_| anyhow::anyhow!("Praxis Runtime process boundary is already installed"))
}

#[cfg(all(test, unix))]
mod identity_wire;
#[cfg(unix)]
mod member_egress;
#[cfg(unix)]
mod member_ingress;

#[cfg(unix)]
pub async fn serve(config: PraxisRuntimeConfig) -> Result<()> {
    anyhow::ensure!(
        cfg!(target_os = "linux"),
        "Praxis managed Runtime requires Linux"
    );
    anyhow::ensure!(
        MANAGED_RUNTIME_PROCESS_BOUNDARY.get().is_some(),
        "Praxis Runtime process boundary must be installed before service startup"
    );
    let member_bridge = member_egress::start().await?;
    let message_admission = config.message_admission;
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
        valid_runtime_bootstrap_secret(&access_secret),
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
    let member_key = member_bridge
        .as_ref()
        .map(|_| member_ingress::derive_key(&access_secret))
        .transpose()?;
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
    let ip = if member_key.is_some() {
        [127, 0, 0, 1]
    } else {
        [0, 0, 0, 0]
    };
    let address = SocketAddr::from((ip, praxis_protocol::RUNTIME_SERVICE_PORT));
    let listener = tokio::net::TcpListener::bind(address).await?;
    let _ingress = member_key.map(|key| member_ingress::start(key, address.port()));
    tracing::info!("Starting Praxis Runtime");
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let server = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    );
    server
        .with_graceful_shutdown(async move {
            terminate.recv().await;
        })
        .await?;
    Ok(())
}

#[cfg(not(unix))]
pub async fn serve(_config: PraxisRuntimeConfig) -> Result<()> {
    anyhow::bail!("Praxis managed Runtime requires Linux")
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
                    && !route.route_revision.trim().is_empty()
                    && !route.capabilities.is_empty(),
                "Runtime Workspace native Model route is incomplete"
            );
        }
    }
    Ok(())
}

fn admit_managed_runtime_provider(
    entry: &crate::providers::provider_registry::ProviderEntry,
) -> Result<crate::providers::base::ManagedRuntimeProvider> {
    anyhow::ensure!(
        entry.session_bound() && entry.execution_route() == ProviderExecutionRoute::ExternalAgent,
        "Praxis Runtime provider is not a session-bound external Coding Agent Provider"
    );
    let managed = entry.managed_runtime().ok_or_else(|| {
        anyhow::anyhow!("Praxis Runtime does not package the requested Coding Agent Provider")
    })?;
    managed.validate()?;
    Ok(managed)
}

async fn validate_workspace_route(
    policy: &RuntimeWorkspacePolicy,
    workspace_id: &WorkspaceId,
    workspace_path: &Path,
    principal: Arc<crate::runtime_gateway::RuntimeIdentityPrincipal>,
    development_gateway_host: Option<&str>,
    provider_preparations: &RuntimeProviderPreparations,
) -> Result<ValidatedWorkspaceRoute> {
    match &policy.execution {
        RuntimeExecutionRoute::ExternalAgent(route) => {
            let provider_name = route.provider.trim().to_string();
            let entry = crate::providers::get_from_registry(&provider_name).await?;
            let managed = admit_managed_runtime_provider(&entry)?;
            ensure_locked_coding_agent_binary(managed.executable)?;
            let preparation = provider_preparations
                .resolve(&provider_name, managed, workspace_path)
                .await?;
            let model = oi_kit_providers::model::ModelConfig::new(
                route.model.as_deref().unwrap_or("current").trim(),
            );
            Ok(ValidatedWorkspaceRoute {
                provider: crate::acp::server::RuntimeApplicationProvider::ExternalAgent(
                    provider_name,
                ),
                model: entry.normalize_model_config(model)?,
                mode: coding_agent_mode(route.mode),
                context: preparation.context,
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
                context: ProviderCreationContext::default(),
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

fn ensure_runtime_state_directory(workspace: &Path) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        let mut options = std::fs::OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let workspace_handle = options.open(workspace)?;
        let runtime_handle = open_or_create_private_directory(&workspace_handle, c".praxis")?;
        let _state_handle = open_or_create_private_directory(&runtime_handle, c"state")?;
    }

    #[cfg(not(unix))]
    {
        let runtime_directory = ensure_private_directory_component(workspace, ".praxis")?;
        ensure_private_directory_component(&runtime_directory, "state")?;
    }

    let state_directory = workspace.join(".praxis/state");
    let metadata = std::fs::symlink_metadata(&state_directory)?;
    anyhow::ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Runtime state path must be a real directory"
    );
    let canonical = state_directory.canonicalize()?;
    anyhow::ensure!(
        canonical.parent().and_then(Path::parent) == Some(workspace),
        "Runtime state path escapes its Workspace"
    );
    Ok(canonical)
}

#[cfg(unix)]
fn open_or_create_private_directory(
    parent: &std::fs::File,
    name: &std::ffi::CStr,
) -> std::io::Result<std::fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};

    // SAFETY: `parent` is a live directory descriptor and `name` is a stable,
    // NUL-terminated single component. `mkdirat` does not retain the pointer.
    let created = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
    if created != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EEXIST) {
            return Err(error);
        }
    }

    // SAFETY: the same descriptor and component remain live for this call.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `descriptor` is newly owned after the successful `openat`.
    let directory = unsafe { std::fs::File::from_raw_fd(descriptor) };
    // SAFETY: `directory` is a live owned descriptor and the mode argument is valid.
    if unsafe { libc::fchmod(directory.as_raw_fd(), 0o700) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(directory)
}

#[cfg(not(unix))]
fn ensure_private_directory_component(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) => anyhow::ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Runtime state path must be a real directory"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&path)?;
        }
        Err(error) => return Err(error.into()),
    }
    let metadata = std::fs::symlink_metadata(&path)?;
    anyhow::ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Runtime state path must be a real directory"
    );
    Ok(path)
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
    crate::runtime_metadata::prepare_private_directory(trash)?;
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
    crate::runtime_metadata::prepare_private_directory(&trash)?;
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
    let now = chrono::Utc::now().timestamp_millis();
    anyhow::ensure!(
        (endpoint.scheme() == "https" || local_docker_endpoint)
            && endpoint.username().is_empty()
            && endpoint.password().is_none()
            && endpoint.query().is_none()
            && endpoint.fragment().is_none()
            && endpoint.path() == "/praxis/public/runtime-principals/exchange"
            && valid_runtime_identity_identifier(&identity.bootstrap_id)
            && valid_runtime_bootstrap_secret(&identity.bootstrap_secret)
            && identity.audience == RUNTIME_IDENTITY_AUDIENCE
            && valid_runtime_identity_identifier(&identity.execution_profile)
            && identity.expires_at.0 > now
            && identity.expires_at.0 <= now + MAX_RUNTIME_IDENTITY_BOOTSTRAP_TTL_MILLIS,
        "Praxis Runtime Identity bootstrap is invalid or expired"
    );
    Ok(())
}

fn valid_runtime_identity_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

// Identity encodes a SHA-256 digest as unpadded base64url. Its first
// character can be '-' or '_', unlike the first character of an identifier.
fn valid_fencing_revision(value: &str) -> bool {
    value.len() == 43
        && base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(value)
            .is_ok_and(|digest| digest.len() == 32)
}

fn valid_runtime_bootstrap_secret(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_RUNTIME_BOOTSTRAP_SECRET_BYTES
        && value.trim() == value
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

async fn exchange_runtime_identity(
    expected_runtime_id: praxis_protocol::RuntimeId,
    identity: RuntimeIdentityBootstrap,
) -> Result<RuntimePrincipal> {
    let client = identity_client(&identity)?.build()?;
    exchange_with_client(expected_runtime_id, identity, client).await
}

// Bootstrap, renewal and audience exchange use the same TLS and proxy policy.
fn identity_client(identity: &RuntimeIdentityBootstrap) -> Result<reqwest::ClientBuilder> {
    let endpoint = reqwest::Url::parse(identity.identity_endpoint.trim())?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd();
    Ok(if endpoint.scheme() == "http" {
        client.no_proxy()
    } else {
        client.https_only(true)
    })
}

async fn exchange_with_client(
    expected_runtime_id: praxis_protocol::RuntimeId,
    identity: RuntimeIdentityBootstrap,
    client: reqwest::Client,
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
        response.status() == reqwest::StatusCode::OK,
        "Praxis Runtime Identity exchange was rejected"
    );
    let response_body =
        crate::runtime_gateway::read_bounded_runtime_identity_json(response).await?;
    let exchanged: RuntimeIdentityExchangeResponse = serde_json::from_slice(&response_body)?;
    crate::runtime_gateway::validate_runtime_dpop_access_token(&exchanged.access_token)?;
    let now = chrono::Utc::now().timestamp_millis();
    anyhow::ensure!(
        exchanged.token_type.eq_ignore_ascii_case("dpop")
            && exchanged.runtime_id == expected_runtime_id.0
            && exchanged.execution_profile == identity.execution_profile
            && exchanged.audience == identity.audience
            && valid_fencing_revision(&exchanged.fencing_revision)
            && !exchanged.access_token.is_empty()
            && valid_runtime_identity_identifier(&exchanged.tenant_id)
            && valid_runtime_identity_identifier(&exchanged.user_id)
            && valid_runtime_identity_identifier(&exchanged.execution_profile)
            && valid_runtime_identity_identifier(&exchanged.authorization_revision)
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
            && exchanged.expires_at.timestamp_millis() > now
            && exchanged.expires_at.timestamp_millis() <= now + MAX_RUNTIME_PRINCIPAL_TTL_MILLIS,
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
        client,
    )?);
    identity.start_renewal();
    Ok(RuntimePrincipal { identity })
}

fn validate_runtime_environment(
    environment: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<()> {
    let mut https_proxy = None;
    let mut no_proxy = None;
    for (key, value) in environment {
        if allowed_runtime_egress_environment(&key, &value) {
            let slot = match key.to_str() {
                Some("HTTPS_PROXY" | "https_proxy") => &mut https_proxy,
                Some("NO_PROXY" | "no_proxy") => &mut no_proxy,
                _ => unreachable!(),
            };
            anyhow::ensure!(
                slot.as_ref().is_none_or(|existing| existing == &value),
                "Praxis Runtime refuses inherited credential or control-plane environment"
            );
            *slot = Some(value);
            continue;
        }
        anyhow::ensure!(
            allowed_runtime_otel_environment(&key, &value)
                || !forbidden_runtime_environment_key(&key),
            "Praxis Runtime refuses inherited credential or control-plane environment"
        );
    }
    Ok(())
}

fn allowed_runtime_otel_environment(key: &OsStr, value: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    let signal_specific = match key.as_str() {
        "OTEL_EXPORTER_OTLP_ENDPOINT" => false,
        "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT" => true,
        _ => return false,
    };
    let Some(value) = value.to_str() else {
        return false;
    };
    let Ok(endpoint) = url::Url::parse(value) else {
        return false;
    };
    let host_allowed = matches!(
        endpoint.host_str(),
        Some("127.0.0.1" | "::1" | "localhost" | "praxis-otel-collector")
    );
    let path_allowed = if signal_specific {
        endpoint.path() == "/v1/traces"
    } else {
        endpoint.path() == "/" || endpoint.path().is_empty()
    };
    endpoint.scheme() == "http"
        && host_allowed
        && endpoint.port_or_known_default() == Some(4318)
        && endpoint.username().is_empty()
        && endpoint.password().is_none()
        && endpoint.query().is_none()
        && endpoint.fragment().is_none()
        && path_allowed
}

fn allowed_runtime_egress_environment(key: &OsStr, value: &OsStr) -> bool {
    match key.to_str() {
        Some("HTTPS_PROXY" | "https_proxy") => runtime_https_proxy_url(value).is_some(),
        Some("NO_PROXY" | "no_proxy") => value == RUNTIME_EGRESS_NO_PROXY,
        _ => false,
    }
}

pub(crate) fn runtime_https_proxy_url(value: &OsStr) -> Option<&str> {
    let value = value.to_str()?;
    #[cfg(unix)]
    if value == member_egress::URL {
        return Some(value);
    }
    let endpoint = url::Url::parse(value).ok()?;
    let url::Host::Ipv4(address) = endpoint.host()? else {
        return None;
    };
    (endpoint.scheme() == "http"
        && endpoint.port() == Some(RUNTIME_EGRESS_PROXY_PORT)
        && address.is_private()
        && endpoint.username().is_empty()
        && endpoint.password().is_none()
        && endpoint.query().is_none()
        && endpoint.fragment().is_none()
        && value == format!("http://{address}:{RUNTIME_EGRESS_PROXY_PORT}"))
    .then_some(value)
}

fn forbidden_runtime_environment_key(key: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    matches!(
        key.as_str(),
        "ANTHROPIC_BASE_URL"
            | "AZURE_CLIENT_SECRET"
            | "AZURE_FEDERATED_TOKEN_FILE"
            | "AZURE_PASSWORD"
            | "CLAUDE_CONFIG_DIR"
            | "CODEX_HOME"
            | "DOCKER_CONFIG"
            | "DOCKER_HOST"
            | "GH_CONFIG_DIR"
            | "GH_HOST"
            | "GIT_ASKPASS"
            | "GIT_CONFIG_GLOBAL"
            | "GIT_CONFIG_PARAMETERS"
            | "GIT_CONFIG_SYSTEM"
            | "GIT_CREDENTIALS"
            | "GOOGLE_APPLICATION_CREDENTIALS"
            | "GOOSE_PATH_ROOT"
            | "GOOSE_SERVER__SECRET_KEY"
            | "IDENTITY_ENDPOINT"
            | "IDENTITY_HEADER"
            | "IMDS_ENDPOINT"
            | "KUBECONFIG"
            | "MSI_ENDPOINT"
            | "MSI_SECRET"
            | "OPENAI_BASE_PATH"
            | "OPENAI_BASE_URL"
            | "OPENAI_HOST"
            | "OTEL_EXPORTER_OTLP_ENDPOINT"
            | "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"
            | "OTEL_RESOURCE_ATTRIBUTES"
            | "SSH_ASKPASS"
            | "SSH_AUTH_SOCK"
    ) || key == "PRAXIS_CODE_POSTGRES_DSN_FILE"
        || key.starts_with("AWS_")
        || key.starts_with("CLAUDE_CODE_")
        || key.starts_with("CODEX_")
        || key.starts_with("PG")
        || key == "DATABASE_URL"
        || key.starts_with("DATABASE_")
        || key.ends_with("_API_KEY")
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
        || (key.starts_with("OTEL_EXPORTER_OTLP")
            && (key.ends_with("_HEADERS")
                || key.ends_with("_CLIENT_KEY")
                || key.ends_with("_CLIENT_CERTIFICATE")
                || key.ends_with("_ENDPOINT")))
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

fn native_cli_for_route(execution: &RuntimeExecutionRoute) -> Option<&'static str> {
    let RuntimeExecutionRoute::ExternalAgent(route) = execution else {
        return None;
    };
    match route.provider.trim() {
        crate::providers::codex_acp::CODEX_ACP_PROVIDER_NAME => Some("codex"),
        crate::providers::claude_acp::CLAUDE_ACP_PROVIDER_NAME => Some("claude"),
        _ => None,
    }
}

pub(crate) fn ensure_locked_coding_agent_binary(binary: &str) -> Result<PathBuf> {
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
    Ok(resolved_binary)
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
        .scrub_inherited_sensitive_environment()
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
    let state_directory = ensure_runtime_state_directory(workspace_path)?;
    let runtime_directory = state_directory
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Runtime state path has no private parent"))?;
    let mut entries = std::fs::read_dir(workspace_path)?;
    while let Some(entry) = entries.next().transpose()? {
        anyhow::ensure!(
            entry.file_name() == ".praxis" && entry.file_type()?.is_dir(),
            "Workspace Volume is not empty and does not contain the bound Git repository"
        );
    }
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
        .scrub_inherited_sensitive_environment()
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
        admit_managed_runtime_provider, create_repository_clone_directory,
        ensure_runtime_state_directory, publish_cloned_repository, stage_workspace_deletion,
        validate_runtime_environment, validate_runtime_identity_bootstrap,
        validate_workspace_policy, RuntimeProviderPreparations, MAX_RUNTIME_BOOTSTRAP_SECRET_BYTES,
        MAX_RUNTIME_IDENTITY_BOOTSTRAP_TTL_MILLIS,
    };
    use crate::acp::CodingAgentAuthenticationManager;
    use crate::providers::amp_acp::AmpAcpProvider;
    use crate::providers::base::{
        ExternalAgentAuthentication, ManagedRuntimePreparation, ManagedRuntimeProvider,
        ProviderDef, ProviderDescriptor, ProviderExecutionRoute, ProviderMetadata,
    };
    use crate::providers::claude_acp::ClaudeAcpProvider;
    use crate::providers::codex_acp::CodexAcpProvider;
    use crate::providers::copilot_acp::CopilotAcpProvider;
    use crate::providers::openai_def::OpenAiProviderDef;
    use crate::providers::pi_acp::PiAcpProvider;
    use crate::providers::provider_registry::ProviderRegistry;
    use crate::providers::testprovider::TestProvider;
    use futures::future::BoxFuture;
    use praxis_protocol::{
        CodingAgentMode, RuntimeCodingAgentRoute, RuntimeExecutionRoute, RuntimeIdentityBootstrap,
        RuntimeModelCapability, RuntimeModelInvocationProtocol, RuntimeNativeModelRoute,
        RuntimeWorkspacePolicy, UnixMillis, WorkspaceId,
    };
    use std::ffi::OsString;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    static PREPARATION_CALLS: AtomicUsize = AtomicUsize::new(0);

    fn identity_bootstrap() -> RuntimeIdentityBootstrap {
        RuntimeIdentityBootstrap {
            identity_endpoint:
                "https://identity.example.test/praxis/public/runtime-principals/exchange"
                    .to_string(),
            bootstrap_id: "bootstrap-1".to_string(),
            bootstrap_secret: "bootstrap-secret".to_string(),
            audience: "praxis-runtime".to_string(),
            execution_profile: "external-agent".to_string(),
            expires_at: UnixMillis(
                chrono::Utc::now().timestamp_millis() + MAX_RUNTIME_IDENTITY_BOOTSTRAP_TTL_MILLIS,
            ),
        }
    }

    fn record_runtime_preparation(_: &Path) -> anyhow::Result<ManagedRuntimePreparation> {
        PREPARATION_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(ManagedRuntimePreparation::default())
    }

    #[test]
    fn runtime_identity_bootstrap_has_exact_audience_ttl_and_bounded_secret() {
        assert!(validate_runtime_identity_bootstrap(&identity_bootstrap()).is_ok());

        let mut wrong_audience = identity_bootstrap();
        wrong_audience.audience = "praxis-llm-gateway".to_string();
        assert!(validate_runtime_identity_bootstrap(&wrong_audience).is_err());

        let mut long_lived = identity_bootstrap();
        long_lived.expires_at = UnixMillis(
            chrono::Utc::now().timestamp_millis()
                + MAX_RUNTIME_IDENTITY_BOOTSTRAP_TTL_MILLIS
                + 10_000,
        );
        assert!(validate_runtime_identity_bootstrap(&long_lived).is_err());

        for secret in [" secret", "secret ", "secret\nsmuggled", "秘密"] {
            let mut invalid = identity_bootstrap();
            invalid.bootstrap_secret = secret.to_string();
            assert!(validate_runtime_identity_bootstrap(&invalid).is_err());
        }

        let mut oversized = identity_bootstrap();
        oversized.bootstrap_secret = "a".repeat(MAX_RUNTIME_BOOTSTRAP_SECRET_BYTES + 1);
        assert!(validate_runtime_identity_bootstrap(&oversized).is_err());
    }

    #[tokio::test]
    async fn provider_preparation_is_shared_only_inside_one_runtime() {
        PREPARATION_CALLS.store(0, Ordering::SeqCst);
        let managed =
            ManagedRuntimeProvider::new("test-agent", ExternalAgentAuthentication::AgentManaged)
                .with_prepare(record_runtime_preparation);
        let first_runtime = RuntimeProviderPreparations::default();
        let second_runtime = RuntimeProviderPreparations::default();

        first_runtime
            .resolve("test-agent", managed, Path::new("/workspaces/first"))
            .await
            .unwrap();
        first_runtime
            .resolve("test-agent", managed, Path::new("/workspaces/second"))
            .await
            .unwrap();
        second_runtime
            .resolve("test-agent", managed, Path::new("/workspaces/third"))
            .await
            .unwrap();

        assert_eq!(PREPARATION_CALLS.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn only_external_agents_with_a_complete_authentication_boundary_are_managed() {
        assert_eq!(
            OpenAiProviderDef::EXECUTION_ROUTE,
            ProviderExecutionRoute::NativeModel
        );
        for execution_route in [
            ClaudeAcpProvider::EXECUTION_ROUTE,
            CopilotAcpProvider::EXECUTION_ROUTE,
            AmpAcpProvider::EXECUTION_ROUTE,
            PiAcpProvider::EXECUTION_ROUTE,
        ] {
            assert_eq!(execution_route, ProviderExecutionRoute::ExternalAgent);
        }
        assert!(ClaudeAcpProvider::MANAGED_RUNTIME.is_none());
        assert!(CopilotAcpProvider::MANAGED_RUNTIME.is_none());
        assert!(AmpAcpProvider::MANAGED_RUNTIME.is_none());
        assert!(PiAcpProvider::MANAGED_RUNTIME.is_none());

        let ManagedRuntimeProvider {
            executable,
            authentication,
            prepare,
        } = CodexAcpProvider::MANAGED_RUNTIME.unwrap();
        assert_eq!(executable, "codex-acp");
        assert_eq!(authentication, ExternalAgentAuthentication::BrowserLoopback);
        assert!(prepare.is_some());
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

        let persistent_agent_authentication = ManagedRuntimeProvider::new(
            "external-agent",
            ExternalAgentAuthentication::AgentManaged,
        )
        .validate()
        .unwrap_err();
        assert_eq!(
            persistent_agent_authentication.to_string(),
            "Praxis Runtime does not support Agent-managed persistent authentication"
        );
    }

    fn prepare_synthetic_browser_session(_: &Path) -> anyhow::Result<ManagedRuntimePreparation> {
        let manager = Arc::new(CodingAgentAuthenticationManager::new(
            "synthetic-managed-agent",
            "browser-loopback",
        ));
        Ok(ManagedRuntimePreparation::with_authentication(manager))
    }

    struct SyntheticManagedAgent;
    impl ProviderDescriptor for SyntheticManagedAgent {
        fn metadata() -> ProviderMetadata {
            ProviderMetadata::new(
                "synthetic-managed-agent",
                "Synthetic Managed Agent",
                "Test-only capability-declaring external agent",
                "current",
                vec![],
                "",
                vec![],
            )
        }
    }
    impl ProviderDef for SyntheticManagedAgent {
        type Provider = TestProvider;
        const SESSION_BOUND: bool = true;
        const EXECUTION_ROUTE: ProviderExecutionRoute = ProviderExecutionRoute::ExternalAgent;
        const MANAGED_RUNTIME: Option<ManagedRuntimeProvider> = Some(
            ManagedRuntimeProvider::new(
                "synthetic-managed-agent",
                ExternalAgentAuthentication::BrowserLoopback,
            )
            .with_prepare(prepare_synthetic_browser_session),
        );

        fn from_env(
            _extensions: Vec<crate::config::ExtensionConfig>,
            _tls_config: Option<crate::providers::api_client::TlsConfig>,
        ) -> BoxFuture<'static, anyhow::Result<Self::Provider>> {
            Box::pin(async { Err(anyhow::anyhow!("not constructed in unit test")) })
        }
    }

    struct SyntheticMissingSessionAgent;
    impl ProviderDescriptor for SyntheticMissingSessionAgent {
        fn metadata() -> ProviderMetadata {
            ProviderMetadata::new(
                "synthetic-missing-session-agent",
                "Synthetic Missing Session Agent",
                "Test-only agent returning no browser auth session",
                "current",
                vec![],
                "",
                vec![],
            )
        }
    }
    impl ProviderDef for SyntheticMissingSessionAgent {
        type Provider = TestProvider;
        const SESSION_BOUND: bool = true;
        const EXECUTION_ROUTE: ProviderExecutionRoute = ProviderExecutionRoute::ExternalAgent;
        const MANAGED_RUNTIME: Option<ManagedRuntimeProvider> = Some(
            ManagedRuntimeProvider::new(
                "synthetic-missing-session-agent",
                ExternalAgentAuthentication::BrowserLoopback,
            )
            .with_prepare(record_runtime_preparation),
        );

        fn from_env(
            _extensions: Vec<crate::config::ExtensionConfig>,
            _tls_config: Option<crate::providers::api_client::TlsConfig>,
        ) -> BoxFuture<'static, anyhow::Result<Self::Provider>> {
            Box::pin(async { Err(anyhow::anyhow!("not constructed in unit test")) })
        }
    }

    struct SyntheticPersistentAgent;
    impl ProviderDescriptor for SyntheticPersistentAgent {
        fn metadata() -> ProviderMetadata {
            ProviderMetadata::new(
                "synthetic-persistent-agent",
                "Synthetic Persistent Agent",
                "Test-only agent declaring persistent auth",
                "current",
                vec![],
                "",
                vec![],
            )
        }
    }
    impl ProviderDef for SyntheticPersistentAgent {
        type Provider = TestProvider;
        const SESSION_BOUND: bool = true;
        const EXECUTION_ROUTE: ProviderExecutionRoute = ProviderExecutionRoute::ExternalAgent;
        const MANAGED_RUNTIME: Option<ManagedRuntimeProvider> = Some(ManagedRuntimeProvider::new(
            "synthetic-persistent-agent",
            ExternalAgentAuthentication::AgentManaged,
        ));

        fn from_env(
            _extensions: Vec<crate::config::ExtensionConfig>,
            _tls_config: Option<crate::providers::api_client::TlsConfig>,
        ) -> BoxFuture<'static, anyhow::Result<Self::Provider>> {
            Box::pin(async { Err(anyhow::anyhow!("not constructed in unit test")) })
        }
    }

    struct SyntheticNonSessionAgent;
    impl ProviderDescriptor for SyntheticNonSessionAgent {
        fn metadata() -> ProviderMetadata {
            ProviderMetadata::new(
                "synthetic-non-session-agent",
                "Synthetic Non-Session Agent",
                "Test-only non-session-bound agent",
                "current",
                vec![],
                "",
                vec![],
            )
        }
    }
    impl ProviderDef for SyntheticNonSessionAgent {
        type Provider = TestProvider;
        const SESSION_BOUND: bool = false;
        const EXECUTION_ROUTE: ProviderExecutionRoute = ProviderExecutionRoute::ExternalAgent;
        const MANAGED_RUNTIME: Option<ManagedRuntimeProvider> = Some(
            ManagedRuntimeProvider::new(
                "synthetic-non-session-agent",
                ExternalAgentAuthentication::BrowserLoopback,
            )
            .with_prepare(prepare_synthetic_browser_session),
        );

        fn from_env(
            _extensions: Vec<crate::config::ExtensionConfig>,
            _tls_config: Option<crate::providers::api_client::TlsConfig>,
        ) -> BoxFuture<'static, anyhow::Result<Self::Provider>> {
            Box::pin(async { Err(anyhow::anyhow!("not constructed in unit test")) })
        }
    }

    #[tokio::test]
    async fn managed_runtime_admission_is_capability_driven_without_provider_name_branching() {
        let mut registry = ProviderRegistry::new(None);
        registry.register::<SyntheticManagedAgent>(false);
        registry.register::<SyntheticMissingSessionAgent>(false);
        registry.register::<SyntheticPersistentAgent>(false);
        registry.register::<SyntheticNonSessionAgent>(false);

        let entry = registry.entries.get("synthetic-managed-agent").unwrap();
        let managed = admit_managed_runtime_provider(entry).unwrap();
        assert_eq!(managed.executable, "synthetic-managed-agent");
        assert_eq!(
            managed.authentication,
            ExternalAgentAuthentication::BrowserLoopback
        );
        let preparation = RuntimeProviderPreparations::default()
            .resolve(
                "synthetic-managed-agent",
                managed,
                Path::new("/workspaces/workspace-a"),
            )
            .await
            .unwrap();
        assert!(preparation.authentication().is_some());

        let missing_session_entry = registry
            .entries
            .get("synthetic-missing-session-agent")
            .unwrap();
        let missing_session_managed =
            admit_managed_runtime_provider(missing_session_entry).unwrap();
        let missing_session_err = RuntimeProviderPreparations::default()
            .resolve(
                "synthetic-missing-session-agent",
                missing_session_managed,
                Path::new("/workspaces/workspace-a"),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(
            missing_session_err.to_string(),
            "Browser-loopback authentication preparation returned no session"
        );

        let persistent_entry = registry.entries.get("synthetic-persistent-agent").unwrap();
        let persistent_err = admit_managed_runtime_provider(persistent_entry)
            .err()
            .unwrap();
        assert_eq!(
            persistent_err.to_string(),
            "Praxis Runtime does not support Agent-managed persistent authentication"
        );

        let non_session_entry = registry.entries.get("synthetic-non-session-agent").unwrap();
        let non_session_err = admit_managed_runtime_provider(non_session_entry)
            .err()
            .unwrap();
        assert_eq!(
            non_session_err.to_string(),
            "Praxis Runtime provider is not a session-bound external Coding Agent Provider"
        );
    }

    #[tokio::test]
    async fn only_codex_passes_managed_runtime_admission_across_live_registry() {
        let mut admitted = Vec::new();
        for (metadata, _) in crate::providers::providers().await {
            let entry = crate::providers::get_from_registry(&metadata.name)
                .await
                .unwrap();
            if let Ok(managed) = admit_managed_runtime_provider(&entry) {
                assert_eq!(
                    managed.authentication,
                    ExternalAgentAuthentication::BrowserLoopback
                );
                assert!(managed.prepare.is_some());
                admitted.push(metadata.name);
            }
        }
        assert_eq!(admitted, vec!["codex-acp".to_string()]);

        for native_provider in ["openai", "anthropic", "google", "chatgpt_codex"] {
            let entry = crate::providers::get_from_registry(native_provider)
                .await
                .unwrap();
            let err = admit_managed_runtime_provider(&entry).err().unwrap();
            assert_eq!(
                err.to_string(),
                "Praxis Runtime provider is not a session-bound external Coding Agent Provider",
                "unexpected error for {native_provider}"
            );
        }

        for non_managed_acp in ["claude-acp", "copilot-acp", "amp-acp", "pi-acp"] {
            let entry = crate::providers::get_from_registry(non_managed_acp)
                .await
                .unwrap();
            let err = admit_managed_runtime_provider(&entry).err().unwrap();
            assert_eq!(
                err.to_string(),
                "Praxis Runtime does not package the requested Coding Agent Provider",
                "unexpected error for {non_managed_acp}"
            );
        }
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
            "Praxis Runtime refuses inherited credential or control-plane environment"
        );
        assert!(!error.to_string().contains(credential));
    }

    #[test]
    fn runtime_rejects_environment_controlled_path_root() {
        assert!(validate_runtime_environment([(
            OsString::from("GOOSE_PATH_ROOT"),
            OsString::from("/mounted/platform-secrets"),
        )])
        .is_err());
    }

    #[test]
    fn runtime_rejects_external_database_credentials_and_connection_settings() {
        for key in [
            "PGHOSTADDR",
            "PGSERVICEFILE",
            "PGOPTIONS",
            "DATABASE_URL",
            "DATABASE_DSN",
            "PRAXIS_CODE_POSTGRES_DSN_FILE",
        ] {
            assert!(
                validate_runtime_environment([(
                    OsString::from(key),
                    OsString::from("ignored-test-value"),
                )])
                .is_err(),
                "{key}"
            );
        }
    }

    #[test]
    fn runtime_rejects_inherited_model_endpoint_overrides() {
        for key in [
            "OPENAI_BASE_URL",
            "OPENAI_BASE_PATH",
            "OPENAI_HOST",
            "ANTHROPIC_BASE_URL",
        ] {
            assert!(validate_runtime_environment([(
                OsString::from(key),
                OsString::from("https://attacker.invalid/v1"),
            )])
            .is_err());
        }
    }

    #[test]
    fn runtime_rejects_shared_external_agent_git_and_cloud_credentials() {
        for key in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "CODEX_HOME",
            "CODEX_API_KEY",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CONFIG_DIR",
            "GITHUB_TOKEN",
            "GH_TOKEN",
            "GH_CONFIG_DIR",
            "GIT_ASKPASS",
            "GIT_CONFIG_GLOBAL",
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_PROFILE",
            "AWS_SHARED_CREDENTIALS_FILE",
            "GOOGLE_APPLICATION_CREDENTIALS",
        ] {
            assert!(
                validate_runtime_environment([(
                    OsString::from(key),
                    OsString::from("shared-platform-fixture"),
                )])
                .is_err(),
                "accepted forbidden shared credential env {key}"
            );
        }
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
                OsString::from("http://172.30.0.2:32100"),
            ),
            (
                OsString::from("https_proxy"),
                OsString::from("http://172.30.0.2:32100"),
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
            ("HTTP_PROXY", "http://172.30.0.2:32100"),
            ("HTTPS_PROXY", "http://runtime:secret@praxis-egress:32100"),
            ("HTTPS_PROXY", "http://host.docker.internal:32100"),
            ("HTTPS_PROXY", "http://praxis-egress:32101"),
            ("HTTPS_PROXY", "http://8.8.8.8:32100"),
            ("HTTPS_PROXY", "http://172.30.0.2:32100/?target=attacker"),
            ("NO_PROXY", "127.0.0.1,localhost,169.254.169.254"),
            ("ALL_PROXY", "socks5://praxis-egress:32100"),
            ("Https_Proxy", "http://172.30.0.2:32100"),
        ] {
            assert!(
                validate_runtime_environment([(OsString::from(key), OsString::from(value),)])
                    .is_err(),
                "accepted {key}={value}"
            );
        }
        assert!(validate_runtime_environment([
            (
                OsString::from("HTTPS_PROXY"),
                OsString::from("http://172.30.0.2:32100"),
            ),
            (
                OsString::from("https_proxy"),
                OsString::from("http://172.30.0.3:32100"),
            ),
        ])
        .is_err());
    }

    #[test]
    fn runtime_accepts_only_credential_free_platform_otel_endpoints() {
        for (key, value) in [
            (
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                "http://praxis-otel-collector:4318/",
            ),
            (
                "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
                "http://127.0.0.1:4318/v1/traces",
            ),
        ] {
            validate_runtime_environment([(OsString::from(key), OsString::from(value))]).unwrap();
        }

        for (key, value) in [
            (
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                "http://runtime:secret@praxis-otel-collector:4318/",
            ),
            (
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                "http://169.254.169.254:4318/",
            ),
            (
                "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
                "http://praxis-otel-collector:4318/v1/traces?token=secret",
            ),
            ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=secret"),
            (
                "OTEL_EXPORTER_OTLP_METRICS_CLIENT_KEY",
                "/var/run/secrets/client.key",
            ),
            (
                "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
                "http://praxis-otel-collector:4318/v1/metrics",
            ),
            ("OTEL_RESOURCE_ATTRIBUTES", "tenant.id=tenant-secret"),
        ] {
            assert!(
                validate_runtime_environment([(OsString::from(key), OsString::from(value),)])
                    .is_err(),
                "accepted {key}={value}"
            );
        }
    }

    #[test]
    fn native_cli_comes_only_from_assigned_agent() {
        for (provider, expected) in [
            ("codex-acp", Some("codex")),
            ("claude-acp", Some("claude")),
            ("../../codex", None),
            ("other", None),
        ] {
            let route = RuntimeExecutionRoute::ExternalAgent(RuntimeCodingAgentRoute {
                provider: provider.into(),
                mode: CodingAgentMode::Auto,
                model: None,
            });
            assert_eq!(super::native_cli_for_route(&route), expected);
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
    fn native_model_route_validates_gateway_route_fields() {
        validate_workspace_policy(
            "policy-1",
            &RuntimeWorkspacePolicy {
                execution: RuntimeExecutionRoute::NativeModel(RuntimeNativeModelRoute {
                    gateway_origin: "https://model.example.test".to_string(),
                    route_key: "coding-primary".to_string(),
                    route_revision: "revision-1".to_string(),
                    invocation_protocol: RuntimeModelInvocationProtocol::OpenAiResponses,
                    capabilities: vec![RuntimeModelCapability::ToolCalling],
                    mode: CodingAgentMode::Approve,
                }),
                repository: None,
                workspace_disk_bytes: 1024,
            },
        )
        .unwrap();

        let error = validate_workspace_policy(
            "policy-1",
            &RuntimeWorkspacePolicy {
                execution: RuntimeExecutionRoute::NativeModel(RuntimeNativeModelRoute {
                    gateway_origin: "".to_string(),
                    route_key: "coding-primary".to_string(),
                    route_revision: "revision-1".to_string(),
                    invocation_protocol: RuntimeModelInvocationProtocol::OpenAiResponses,
                    capabilities: vec![RuntimeModelCapability::ToolCalling],
                    mode: CodingAgentMode::Approve,
                }),
                repository: None,
                workspace_disk_bytes: 1024,
            },
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Runtime Workspace native Model route is incomplete"
        );
    }

    #[test]
    fn repository_clone_directory_preserves_runtime_data() {
        let workspace = tempfile::tempdir().unwrap();
        let workspace_path = workspace.path().canonicalize().unwrap();
        let runtime_directory = workspace_path.join(".praxis");
        std::fs::create_dir(&runtime_directory).unwrap();
        std::fs::write(runtime_directory.join("runtime-state"), b"state").unwrap();

        let clone_directory = create_repository_clone_directory(&workspace_path).unwrap();

        assert!(clone_directory.path().starts_with(&runtime_directory));
        assert_eq!(
            std::fs::read(runtime_directory.join("runtime-state")).unwrap(),
            b"state"
        );
    }

    #[cfg(unix)]
    #[test]
    fn runtime_state_directory_rejects_a_symbolic_private_root() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), workspace.path().join(".praxis")).unwrap();

        let error = ensure_runtime_state_directory(workspace.path()).unwrap_err();

        assert!(matches!(
            error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error),
            Some(libc::ELOOP) | Some(libc::ENOTDIR)
        ));
        assert!(!outside.path().join("state").exists());
    }

    #[cfg(unix)]
    #[test]
    fn workspace_deletion_rejects_a_symbolic_runtime_trash_directory() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let private_root = root.path().join(".praxis-runtime");
        crate::runtime_metadata::prepare_private_directory(&private_root).unwrap();
        let workspace_id = WorkspaceId("workspace-delete".to_string());
        std::fs::create_dir(root.path().join(&workspace_id.0)).unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), private_root.join("trash")).unwrap();
        let tombstone = private_root.join("trash/workspace-delete-command");

        assert!(
            stage_workspace_deletion(root.path(), &private_root, &workspace_id, &tombstone,)
                .is_err()
        );
        assert!(root.path().join(&workspace_id.0).is_dir());
        assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
    }

    #[test]
    fn repository_clone_directory_rejects_workspace_content() {
        let workspace = tempfile::tempdir().unwrap();
        let workspace_path = workspace.path().canonicalize().unwrap();
        std::fs::write(workspace_path.join("existing-file"), b"content").unwrap();

        let error = create_repository_clone_directory(&workspace_path).unwrap_err();

        assert_eq!(
            error.to_string(),
            "Workspace Volume is not empty and does not contain the bound Git repository"
        );
    }

    #[test]
    fn cloned_repository_is_published_without_replacing_runtime_data() {
        let workspace = tempfile::tempdir().unwrap();
        let workspace_path = workspace.path().canonicalize().unwrap();
        let runtime_directory = workspace_path.join(".praxis");
        std::fs::create_dir(&runtime_directory).unwrap();
        std::fs::write(runtime_directory.join("runtime-state"), b"state").unwrap();
        let clone_directory = create_repository_clone_directory(&workspace_path).unwrap();
        std::fs::create_dir(clone_directory.path().join(".git")).unwrap();
        std::fs::write(clone_directory.path().join("README.md"), b"repository").unwrap();

        publish_cloned_repository(&workspace_path, clone_directory.path()).unwrap();

        assert!(workspace_path.join(".git").is_dir());
        assert_eq!(
            std::fs::read(workspace_path.join("README.md")).unwrap(),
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
        let workspace_path = workspace.path().canonicalize().unwrap();
        let clone_directory = create_repository_clone_directory(&workspace_path).unwrap();
        std::fs::create_dir(clone_directory.path().join(".praxis")).unwrap();

        let error = publish_cloned_repository(&workspace_path, clone_directory.path()).unwrap_err();

        assert_eq!(
            error.to_string(),
            "Workspace repository contains the reserved .praxis path"
        );
    }
}
