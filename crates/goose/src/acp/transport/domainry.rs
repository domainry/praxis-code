use super::auth;
use crate::acp::domainry_workspace::{
    collect_workspace_git_status, collect_workspace_pull_request_status,
};
use crate::acp::server_factory::AcpServer;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use domainry_code_protocol::{
    ApprovalId, ApprovalStatus, CreateConversationSessionRequest, DeliveryEvidence,
    DeliveryEvidenceCheck, DeliveryEvidencePullRequest, DeliveryEvidencePullRequestStatus,
    DeliveryEvidenceRepository, DeliveryEvidenceRunStatus, DeliveryEvidenceVerificationStatus,
    EventSequence, ResolveApprovalCommand, ResolveApprovalResult,
    ResolveCodingAgentAuthenticationRequest, SteerConversationRunRequest,
    StopConversationRunRequest, SubmitConversationPromptRequest, UnixMillis, WorkspaceActivity,
    WorkspaceDiff, WorkspaceDirectoryListing, WorkspaceEvent, WorkspaceEventBatch,
    WorkspaceFileContent, WorkspaceFileEncoding, WorkspaceFileEntry, WorkspaceFileKind,
    WorkspaceGitStatus, WorkspaceId, WorkspacePullRequestStatus, WorkspaceServiceLog,
    WorkspaceTerminalCommand, WorkspaceTerminalResult,
};
use futures::Stream;
use goose_acp_types::custom_requests as acp_types;
use serde::Deserialize;
use std::convert::Infallible;
use std::path::{Component, Path as StdPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::process::Command;

const DEFAULT_EVENT_LIMIT: u32 = 200;
const MAX_EVENT_LIMIT: u32 = 1000;
const MAX_DIRECTORY_ENTRIES: usize = 2000;
const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_TERMINAL_TIMEOUT_SECONDS: u32 = 120;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventQuery {
    after_sequence: Option<u64>,
    limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct WorkspacePathQuery {
    path: Option<String>,
}

pub(super) fn routes(server: Arc<AcpServer>, secret_key: Option<String>) -> Router {
    let mut router = Router::new()
        .route(
            "/domainry/v1/workspaces/{workspace_id}/sessions",
            get(list_sessions).post(create_session),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/sessions/{session_id}",
            get(get_session),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/sessions/{session_id}/runs",
            post(start_run),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/sessions/{session_id}/runs/{run_id}",
            get(get_run),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/sessions/{session_id}/runs/{run_id}/delivery-evidence",
            get(get_delivery_evidence),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/sessions/{session_id}/runs/{run_id}/steer",
            post(steer_run),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/sessions/{session_id}/runs/{run_id}/stop",
            post(stop_run),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/events",
            get(list_events),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/events/stream",
            get(stream_events),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/files",
            get(list_files),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/file",
            get(read_file),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/diff",
            get(workspace_diff),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/git",
            get(workspace_git_status),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/pull-request",
            get(workspace_pull_request),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/terminal",
            post(run_terminal_command),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/logs",
            get(workspace_service_log),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/coding-agent/authentication",
            get(coding_agent_authentication).post(resolve_coding_agent_authentication),
        )
        .with_state(Arc::clone(&server));
    let mut approval_router = Router::new()
        .route(
            "/domainry/v1/approvals/{approval_id}/resolve",
            post(resolve_approval),
        )
        .with_state(Arc::clone(&server));
    let mut activity_router = Router::new()
        .route(
            "/domainry/v1/workspaces/{workspace_id}/activity",
            get(workspace_activity),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/activity/quiesce",
            post(quiesce_workspace),
        )
        .route(
            "/domainry/v1/workspaces/{workspace_id}/activity/resume",
            post(resume_workspace),
        )
        .with_state(server);
    if let Some(secret_key) = secret_key {
        router = router.route_layer(axum::middleware::from_fn_with_state(
            secret_key.clone(),
            auth::check_domainry_token,
        ));
        approval_router = approval_router.route_layer(axum::middleware::from_fn_with_state(
            secret_key.clone(),
            auth::check_approval_token,
        ));
        activity_router = activity_router.route_layer(axum::middleware::from_fn_with_state(
            secret_key,
            auth::check_activity_token,
        ));
    }
    router.merge(approval_router).merge(activity_router)
}

async fn coding_agent_authentication(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<domainry_code_protocol::CodingAgentAuthentication>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let manager = crate::acp::runtime_authentication_manager().ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            "Workspace Coding Agent does not use interactive login".to_string(),
        )
    })?;
    Ok(Json(manager.status()))
}

async fn resolve_coding_agent_authentication(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
    Json(request): Json<ResolveCodingAgentAuthenticationRequest>,
) -> Result<Json<domainry_code_protocol::CodingAgentAuthentication>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let manager = crate::acp::runtime_authentication_manager().ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            "Workspace Coding Agent does not use interactive login".to_string(),
        )
    })?;
    manager
        .resolve(&request.challenge_id, request.decision)
        .map(Json)
        .map_err(|error| (StatusCode::CONFLICT, error.to_string()))
}

async fn create_session(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
    Json(request): Json<CreateConversationSessionRequest>,
) -> Result<
    (
        StatusCode,
        Json<domainry_code_protocol::ConversationSession>,
    ),
    (StatusCode, String),
> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let session = server
        .domainry_engine()
        .await
        .map_err(internal_error)?
        .create_domainry_session(request)
        .await
        .map_err(domainry_error)?;
    Ok((StatusCode::CREATED, Json(session)))
}

async fn list_sessions(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<domainry_code_protocol::ConversationSessionList>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    server
        .domainry_engine()
        .await
        .map_err(internal_error)?
        .list_domainry_sessions()
        .await
        .map(Json)
        .map_err(domainry_error)
}

async fn get_session(
    State(server): State<Arc<AcpServer>>,
    Path((workspace_id, session_id)): Path<(String, String)>,
) -> Result<Json<domainry_code_protocol::ConversationSession>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    server
        .domainry_engine()
        .await
        .map_err(internal_error)?
        .get_domainry_session(&session_id)
        .await
        .map(Json)
        .map_err(domainry_error)
}

async fn start_run(
    State(server): State<Arc<AcpServer>>,
    Path((workspace_id, session_id)): Path<(String, String)>,
    Json(request): Json<SubmitConversationPromptRequest>,
) -> Result<
    (
        StatusCode,
        Json<domainry_code_protocol::ConversationRunAccepted>,
    ),
    (StatusCode, String),
> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let accepted = server
        .domainry_engine()
        .await
        .map_err(internal_error)?
        .start_domainry_prompt(session_id, request)
        .await
        .map_err(domainry_error)?;
    Ok((StatusCode::ACCEPTED, Json(accepted)))
}

async fn get_run(
    State(server): State<Arc<AcpServer>>,
    Path((workspace_id, session_id, run_id)): Path<(String, String, String)>,
) -> Result<Json<domainry_code_protocol::Run>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    server
        .domainry_engine()
        .await
        .map_err(internal_error)?
        .get_domainry_run(&session_id, &run_id)
        .await
        .map(Json)
        .map_err(domainry_error)
}

async fn get_delivery_evidence(
    State(server): State<Arc<AcpServer>>,
    Path((workspace_id, session_id, run_id)): Path<(String, String, String)>,
) -> Result<Json<DeliveryEvidence>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let evidence = server
        .domainry_engine()
        .await
        .map_err(internal_error)?
        .on_get_delivery_evidence(acp_types::GetDeliveryEvidenceRequest {
            session_id,
            expected_run_id: run_id,
        })
        .await
        .map_err(domainry_error)?;
    Ok(Json(DeliveryEvidence {
        contract_version: evidence.contract_version,
        workspace_id: WorkspaceId(evidence.workspace_id),
        session_id: domainry_code_protocol::SessionId(evidence.session_id),
        run_id: domainry_code_protocol::RunId(evidence.run_id),
        run_status: match evidence.run_status {
            acp_types::DeliveryEvidenceRunStatus::Completed => DeliveryEvidenceRunStatus::Completed,
            acp_types::DeliveryEvidenceRunStatus::Failed => DeliveryEvidenceRunStatus::Failed,
            acp_types::DeliveryEvidenceRunStatus::Cancelled => DeliveryEvidenceRunStatus::Cancelled,
        },
        observed_at: UnixMillis(evidence.observed_at),
        repository: DeliveryEvidenceRepository {
            branch: evidence.repository.branch,
            head: evidence.repository.head,
            clean: evidence.repository.clean,
            observed_change_count: evidence.repository.observed_change_count,
        },
        pull_request: DeliveryEvidencePullRequestStatus {
            verification_status: match evidence.pull_request.verification_status {
                acp_types::DeliveryEvidenceVerificationStatus::Verified => {
                    DeliveryEvidenceVerificationStatus::Verified
                }
                acp_types::DeliveryEvidenceVerificationStatus::NotVerified => {
                    DeliveryEvidenceVerificationStatus::NotVerified
                }
            },
            provider: evidence.pull_request.provider,
            pull_request: evidence.pull_request.pull_request.map(|pull_request| {
                DeliveryEvidencePullRequest {
                    number: pull_request.number,
                    title: pull_request.title,
                    state: pull_request.state,
                    url: pull_request.url,
                    is_draft: pull_request.is_draft,
                    head_ref_name: pull_request.head_ref_name,
                    base_ref_name: pull_request.base_ref_name,
                }
            }),
        },
        tests: DeliveryEvidenceCheck {
            verification_status: delivery_verification_status(evidence.tests.verification_status),
        },
        deployment: DeliveryEvidenceCheck {
            verification_status: delivery_verification_status(
                evidence.deployment.verification_status,
            ),
        },
        release: DeliveryEvidenceCheck {
            verification_status: delivery_verification_status(evidence.release.verification_status),
        },
    }))
}

fn delivery_verification_status(
    status: acp_types::DeliveryEvidenceVerificationStatus,
) -> DeliveryEvidenceVerificationStatus {
    match status {
        acp_types::DeliveryEvidenceVerificationStatus::Verified => {
            DeliveryEvidenceVerificationStatus::Verified
        }
        acp_types::DeliveryEvidenceVerificationStatus::NotVerified => {
            DeliveryEvidenceVerificationStatus::NotVerified
        }
    }
}

async fn steer_run(
    State(server): State<Arc<AcpServer>>,
    Path((workspace_id, session_id, run_id)): Path<(String, String, String)>,
    Json(request): Json<SteerConversationRunRequest>,
) -> Result<
    (
        StatusCode,
        Json<domainry_code_protocol::ConversationRunAccepted>,
    ),
    (StatusCode, String),
> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let accepted = server
        .domainry_engine()
        .await
        .map_err(internal_error)?
        .steer_domainry_run(&session_id, &run_id, request)
        .await
        .map_err(domainry_error)?;
    Ok((StatusCode::ACCEPTED, Json(accepted)))
}

async fn stop_run(
    State(server): State<Arc<AcpServer>>,
    Path((workspace_id, session_id, run_id)): Path<(String, String, String)>,
    Json(request): Json<StopConversationRunRequest>,
) -> Result<Json<domainry_code_protocol::Run>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    if request.reason.trim().is_empty() {
        return Err(bad_request("stop reason is required"));
    }
    server
        .domainry_engine()
        .await
        .map_err(internal_error)?
        .stop_domainry_run(&session_id, &run_id)
        .await
        .map(Json)
        .map_err(domainry_error)
}

async fn resolve_approval(
    approval_trust: Option<axum::Extension<auth::ApprovalTrust>>,
    State(server): State<Arc<AcpServer>>,
    Path(approval_id): Path<String>,
    Json(command): Json<ResolveApprovalCommand>,
) -> Result<Json<ResolveApprovalResult>, (StatusCode, String)> {
    if command.approval_id != ApprovalId(approval_id) {
        return Err((
            StatusCode::BAD_REQUEST,
            "path approval id does not match command".to_string(),
        ));
    }
    let services = server.services().await.map_err(internal_error)?;
    let storage = services.session_manager.storage().clone();
    let Some(target) = storage
        .get_approval_target(&command.approval_id)
        .await
        .map_err(internal_error)?
    else {
        return Ok(Json(ResolveApprovalResult::NotFound));
    };
    ensure_current_workspace(storage.workspace_id(), &target.workspace_id)?;

    let result = storage
        .resolve_approval(
            &command,
            approval_trust.is_some_and(|axum::Extension(trust)| trust.0),
        )
        .await
        .map_err(internal_error)?;
    let permission = match &result {
        ResolveApprovalResult::Accepted(resolution) => match resolution.status {
            ApprovalStatus::Approved => Some(crate::permission::Permission::AllowOnce),
            ApprovalStatus::Denied => Some(crate::permission::Permission::DenyOnce),
            _ => None,
        },
        ResolveApprovalResult::Expired(_) => Some(crate::permission::Permission::DenyOnce),
        _ => None,
    };
    if let Some(permission) = permission {
        if services
            .submit_tool_confirmation(&target.session_id.0, &target.action_id, permission)
            .await
            .is_err()
        {
            services.runtime.runs.cancel_agent_run(&target.session_id.0);
            let error = domainry_code_protocol::RunError {
                code: "approval_delivery_failed".to_string(),
                message: "Tool approval could not be delivered to the external Coding Agent"
                    .to_string(),
                retryable: false,
            };
            storage
                .finish_run(
                    &target.run_id,
                    domainry_code_protocol::RunStatus::Failed,
                    Some(&error),
                )
                .await
                .map_err(internal_error)?;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "tool approval delivery failed and the Run was cancelled".to_string(),
            ));
        }
    }
    Ok(Json(result))
}

async fn list_files(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<WorkspacePathQuery>,
) -> Result<Json<WorkspaceDirectoryListing>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let (directory, relative_path) =
        resolve_workspace_path(query.path.as_deref().unwrap_or("")).await?;
    let metadata = tokio::fs::metadata(&directory).await.map_err(io_error)?;
    if !metadata.is_dir() {
        return Err(bad_request("requested path is not a directory"));
    }

    let mut reader = tokio::fs::read_dir(&directory).await.map_err(io_error)?;
    let mut entries = Vec::new();
    while let Some(entry) = reader.next_entry().await.map_err(io_error)? {
        if entries.len() == MAX_DIRECTORY_ENTRIES {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("directory contains more than {MAX_DIRECTORY_ENTRIES} entries"),
            ));
        }
        let metadata = entry.metadata().await.map_err(io_error)?;
        let file_type = metadata.file_type();
        let kind = if file_type.is_symlink() {
            WorkspaceFileKind::Symlink
        } else if file_type.is_dir() {
            WorkspaceFileKind::Directory
        } else {
            WorkspaceFileKind::File
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = if relative_path.is_empty() {
            name.clone()
        } else {
            format!("{relative_path}/{name}")
        };
        entries.push(WorkspaceFileEntry {
            path,
            name,
            kind,
            size_bytes: metadata.len(),
            modified_at: metadata.modified().ok().map(system_time_millis),
        });
    }
    entries.sort_by(|left, right| {
        file_kind_order(left.kind)
            .cmp(&file_kind_order(right.kind))
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Ok(Json(WorkspaceDirectoryListing {
        path: relative_path,
        entries,
    }))
}

async fn read_file(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<WorkspacePathQuery>,
) -> Result<Json<WorkspaceFileContent>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let requested = query
        .path
        .as_deref()
        .filter(|path| !path.is_empty())
        .ok_or_else(|| bad_request("file path is required"))?;
    let (path, relative_path) = resolve_workspace_path(requested).await?;
    let metadata = tokio::fs::metadata(&path).await.map_err(io_error)?;
    if !metadata.is_file() {
        return Err(bad_request("requested path is not a file"));
    }
    let mut bytes = Vec::with_capacity(metadata.len().min(MAX_FILE_BYTES as u64) as usize);
    tokio::fs::File::open(path)
        .await
        .map_err(io_error)?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(io_error)?;
    let truncated = bytes.len() > MAX_FILE_BYTES;
    bytes.truncate(MAX_FILE_BYTES);
    let (encoding, content) = match String::from_utf8(bytes.clone()) {
        Ok(content) => (WorkspaceFileEncoding::Utf8, content),
        Err(_) => (
            WorkspaceFileEncoding::Base64,
            base64::engine::general_purpose::STANDARD.encode(bytes),
        ),
    };
    Ok(Json(WorkspaceFileContent {
        path: relative_path,
        encoding,
        content,
        size_bytes: metadata.len(),
        truncated,
    }))
}

async fn workspace_diff(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspaceDiff>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let repository = git(&["rev-parse", "--is-inside-work-tree"]).await?;
    if !repository.status.success() {
        return Err(git_error(&repository.stderr));
    }
    let base = if optional_git_value(&["rev-parse", "--verify", "HEAD"])
        .await?
        .is_some()
    {
        "HEAD"
    } else {
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    };
    let tracked = git(&["diff", "--no-ext-diff", "--binary", base, "--", "."]).await?;
    if !tracked.status.success() {
        return Err(git_error(&tracked.stderr));
    }
    let mut bytes = tracked.stdout;
    let untracked = git(&["ls-files", "--others", "--exclude-standard", "-z"]).await?;
    if !untracked.status.success() {
        return Err(git_error(&untracked.stderr));
    }
    for path in untracked.stdout.split(|byte| *byte == 0).take(200) {
        if path.is_empty() || bytes.len() > MAX_OUTPUT_BYTES {
            break;
        }
        let path = String::from_utf8_lossy(path);
        let output = git(&["diff", "--no-index", "--binary", "--", "/dev/null", &path]).await?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err(git_error(&output.stderr));
        }
        bytes.extend_from_slice(&output.stdout);
    }
    let (patch, truncated) = bounded_output(&bytes);
    Ok(Json(WorkspaceDiff { patch, truncated }))
}

async fn workspace_git_status(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspaceGitStatus>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    collect_workspace_git_status()
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn workspace_pull_request(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspacePullRequestStatus>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    collect_workspace_pull_request_status()
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn run_terminal_command(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
    Json(command): Json<WorkspaceTerminalCommand>,
) -> Result<Json<WorkspaceTerminalResult>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    if command.command.trim().is_empty() {
        return Err(bad_request("terminal command is empty"));
    }
    if !(1..=MAX_TERMINAL_TIMEOUT_SECONDS).contains(&command.timeout_seconds) {
        return Err(bad_request(format!(
            "timeoutSeconds must be between 1 and {MAX_TERMINAL_TIMEOUT_SECONDS}"
        )));
    }
    let (cwd, _) = resolve_workspace_path(command.cwd.as_deref().unwrap_or("")).await?;
    if !tokio::fs::metadata(&cwd).await.map_err(io_error)?.is_dir() {
        return Err(bad_request("terminal cwd is not a directory"));
    }
    let mut process = Command::new("sh");
    process
        .arg("-lc")
        .arg(command.command)
        .current_dir(cwd)
        .kill_on_drop(true);
    let output = tokio::time::timeout(
        Duration::from_secs(command.timeout_seconds.into()),
        process.output(),
    )
    .await
    .map_err(|_| {
        (
            StatusCode::REQUEST_TIMEOUT,
            "terminal command timed out".to_string(),
        )
    })?
    .map_err(io_error)?;
    let (stdout, stdout_truncated) = bounded_output(&output.stdout);
    let (stderr, stderr_truncated) = bounded_output(&output.stderr);
    Ok(Json(WorkspaceTerminalResult {
        exit_code: output.status.code(),
        stdout,
        stderr,
        truncated: stdout_truncated || stderr_truncated,
    }))
}

async fn workspace_service_log(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspaceServiceLog>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let log_root = crate::config::paths::Paths::state_dir()
        .join("logs")
        .join("cli");
    let log_path = tokio::task::spawn_blocking(move || latest_log_file(&log_root))
        .await
        .map_err(internal_error)?
        .map_err(io_error)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "Runtime has no service log yet".to_string(),
            )
        })?;
    let metadata = tokio::fs::metadata(&log_path).await.map_err(io_error)?;
    let read_bytes = metadata.len().min(MAX_OUTPUT_BYTES as u64);
    let mut file = tokio::fs::File::open(&log_path).await.map_err(io_error)?;
    if metadata.len() > read_bytes {
        file.seek(std::io::SeekFrom::End(-(read_bytes as i64)))
            .await
            .map_err(io_error)?;
    }
    let mut bytes = Vec::with_capacity(read_bytes as usize);
    file.read_to_end(&mut bytes).await.map_err(io_error)?;
    let path = log_path
        .strip_prefix(domainry_code_protocol::RUNTIME_WORKSPACE_PATH)
        .unwrap_or(&log_path)
        .to_string_lossy()
        .trim_start_matches('/')
        .to_string();
    Ok(Json(WorkspaceServiceLog {
        path,
        content: String::from_utf8_lossy(&bytes).into_owned(),
        size_bytes: metadata.len(),
        truncated: metadata.len() > read_bytes,
    }))
}

async fn workspace_activity(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspaceActivity>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let active_runs = server
        .services()
        .await
        .map_err(internal_error)?
        .session_manager
        .storage()
        .list_incomplete_runs()
        .await
        .map_err(internal_error)?;
    Ok(Json(WorkspaceActivity {
        active_runs: u32::try_from(active_runs.len()).unwrap_or(u32::MAX),
        safe_checkpoint: None,
    }))
}

async fn quiesce_workspace(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspaceActivity>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let storage = server
        .services()
        .await
        .map_err(internal_error)?
        .session_manager
        .storage()
        .clone();
    let checkpoint = storage
        .begin_quiesce()
        .await
        .map_err(|error| bad_request(error.to_string()))?;
    Ok(Json(WorkspaceActivity {
        active_runs: 0,
        safe_checkpoint: Some(checkpoint),
    }))
}

async fn resume_workspace(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspaceActivity>, (StatusCode, String)> {
    ensure_runtime_workspace(&server, &workspace_id).await?;
    let storage = server
        .services()
        .await
        .map_err(internal_error)?
        .session_manager
        .storage()
        .clone();
    storage.end_quiesce();
    let active_runs = storage
        .list_incomplete_runs()
        .await
        .map_err(internal_error)?;
    Ok(Json(WorkspaceActivity {
        active_runs: u32::try_from(active_runs.len()).unwrap_or(u32::MAX),
        safe_checkpoint: None,
    }))
}

async fn list_events(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<EventQuery>,
) -> Result<Json<WorkspaceEventBatch>, (StatusCode, String)> {
    let workspace_id = WorkspaceId(workspace_id);
    let limit = event_limit(query.limit)?;
    let storage = server
        .services()
        .await
        .map_err(internal_error)?
        .session_manager
        .storage()
        .clone();
    ensure_current_workspace(storage.workspace_id(), &workspace_id)?;
    let mut events = storage
        .get_workspace_events(
            &workspace_id,
            query.after_sequence.map(EventSequence),
            limit + 1,
        )
        .await
        .map_err(internal_error)?;
    let has_more = events.len() > limit as usize;
    events.truncate(limit as usize);
    let last_sequence = events
        .last()
        .map(|event| event.sequence)
        .or(query.after_sequence.map(EventSequence))
        .unwrap_or(EventSequence(0));
    Ok(Json(WorkspaceEventBatch {
        workspace_id,
        has_more,
        events,
        last_sequence,
    }))
}

async fn stream_events(
    State(server): State<Arc<AcpServer>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<EventQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, (StatusCode, String)> {
    let workspace_id = WorkspaceId(workspace_id);
    let storage = server
        .services()
        .await
        .map_err(internal_error)?
        .session_manager
        .storage()
        .clone();
    ensure_current_workspace(storage.workspace_id(), &workspace_id)?;
    let mut receiver = storage.event_hub().subscribe();
    let mut last_sequence = EventSequence(query.after_sequence.unwrap_or(0));

    let stream = async_stream::stream! {
        loop {
            match storage
                .get_workspace_events(&workspace_id, Some(last_sequence), MAX_EVENT_LIMIT)
                .await
            {
                Ok(events) if events.is_empty() => break,
                Ok(events) => {
                    for event in events {
                        last_sequence = event.sequence;
                        yield Ok(sse_event(&event));
                    }
                }
                Err(_) => {
                    yield Ok(Event::default().event("error").data("event_replay_failed"));
                    return;
                }
            }
        }

        loop {
            match receiver.recv().await {
                Ok(event)
                    if event.workspace_id == workspace_id && event.sequence > last_sequence =>
                {
                    last_sequence = event.sequence;
                    yield Ok(sse_event(&event));
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    loop {
                        match storage
                            .get_workspace_events(&workspace_id, Some(last_sequence), MAX_EVENT_LIMIT)
                            .await
                        {
                            Ok(events) if events.is_empty() => break,
                            Ok(events) => {
                                for event in events {
                                    last_sequence = event.sequence;
                                    yield Ok(sse_event(&event));
                                }
                            }
                            Err(_) => {
                                yield Ok(Event::default().event("error").data("event_replay_failed"));
                                return;
                            }
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    };

    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    ))
}

fn sse_event(event: &WorkspaceEvent) -> Event {
    Event::default()
        .id(event.sequence.0.to_string())
        .event("workspace_event")
        .json_data(event)
        .expect("workspace event is serializable")
}

fn event_limit(limit: Option<u32>) -> Result<u32, (StatusCode, String)> {
    let limit = limit.unwrap_or(DEFAULT_EVENT_LIMIT);
    if (1..=MAX_EVENT_LIMIT).contains(&limit) {
        Ok(limit)
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            format!("limit must be between 1 and {MAX_EVENT_LIMIT}"),
        ))
    }
}

async fn ensure_runtime_workspace(
    server: &AcpServer,
    requested_workspace_id: &str,
) -> Result<(), (StatusCode, String)> {
    let storage = server
        .services()
        .await
        .map_err(internal_error)?
        .session_manager
        .storage()
        .clone();
    ensure_current_workspace(
        storage.workspace_id(),
        &WorkspaceId(requested_workspace_id.to_string()),
    )
}

async fn resolve_workspace_path(
    requested: &str,
) -> Result<(PathBuf, String), (StatusCode, String)> {
    let requested_path = StdPath::new(requested);
    let mut normalized = PathBuf::new();
    for component in requested_path.components() {
        match component {
            Component::Normal(component) => normalized.push(component),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(bad_request("path must stay inside /workspace"));
            }
        }
    }
    let workspace = tokio::fs::canonicalize(domainry_code_protocol::RUNTIME_WORKSPACE_PATH)
        .await
        .map_err(io_error)?;
    let resolved = tokio::fs::canonicalize(workspace.join(&normalized))
        .await
        .map_err(io_error)?;
    if !resolved.starts_with(&workspace) {
        return Err(bad_request("path resolves outside /workspace"));
    }
    Ok((
        resolved,
        normalized
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/"),
    ))
}

async fn git(arguments: &[&str]) -> Result<std::process::Output, (StatusCode, String)> {
    Command::new("git")
        .arg("-C")
        .arg(domainry_code_protocol::RUNTIME_WORKSPACE_PATH)
        .args(arguments)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(io_error)
}

async fn optional_git_value(arguments: &[&str]) -> Result<Option<String>, (StatusCode, String)> {
    let output = git(arguments).await?;
    if !output.status.success() {
        return Ok(None);
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok((!value.is_empty()).then_some(value))
}

fn git_error(stderr: &[u8]) -> (StatusCode, String) {
    let message = String::from_utf8_lossy(stderr).trim().to_string();
    bad_request(if message.is_empty() {
        "workspace is not a Git repository".to_string()
    } else {
        message
    })
}

fn bounded_output(bytes: &[u8]) -> (String, bool) {
    let truncated = bytes.len() > MAX_OUTPUT_BYTES;
    let end = bytes.len().min(MAX_OUTPUT_BYTES);
    (
        String::from_utf8_lossy(&bytes[..end]).into_owned(),
        truncated,
    )
}

fn system_time_millis(time: std::time::SystemTime) -> UnixMillis {
    UnixMillis(
        time.duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64,
    )
}

fn file_kind_order(kind: WorkspaceFileKind) -> u8 {
    match kind {
        WorkspaceFileKind::Directory => 0,
        WorkspaceFileKind::File => 1,
        WorkspaceFileKind::Symlink => 2,
    }
}

fn latest_log_file(root: &StdPath) -> std::io::Result<Option<PathBuf>> {
    if !root.is_dir() {
        return Ok(None);
    }
    let mut directories = vec![root.to_path_buf()];
    let mut latest: Option<(std::time::SystemTime, PathBuf)> = None;
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                directories.push(entry.path());
            } else if metadata.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "log")
            {
                let modified = metadata.modified().unwrap_or(std::time::UNIX_EPOCH);
                if latest
                    .as_ref()
                    .is_none_or(|(latest_modified, _)| modified > *latest_modified)
                {
                    latest = Some((modified, entry.path()));
                }
            }
        }
    }
    Ok(latest.map(|(_, path)| path))
}

fn bad_request(message: impl Into<String>) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, message.into())
}

fn io_error(error: std::io::Error) -> (StatusCode, String) {
    let status = match error.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
        std::io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let message = match status {
        StatusCode::NOT_FOUND => "requested Workspace resource was not found",
        StatusCode::FORBIDDEN => "Workspace resource access was denied",
        _ => "Workspace I/O request failed",
    };
    (status, message.to_string())
}

fn internal_error(_error: impl std::fmt::Display) -> (StatusCode, String) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Runtime request failed".to_string(),
    )
}

fn domainry_error(error: agent_client_protocol::Error) -> (StatusCode, String) {
    use agent_client_protocol::ErrorCode;

    let domainry_code = error
        .data
        .as_ref()
        .and_then(|data| data.get("code"))
        .and_then(serde_json::Value::as_str);
    let status = if domainry_code == Some("guard_unavailable") {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        match error.code {
            ErrorCode::InvalidParams | ErrorCode::InvalidRequest => StatusCode::BAD_REQUEST,
            ErrorCode::ResourceNotFound => StatusCode::NOT_FOUND,
            ErrorCode::AuthRequired => StatusCode::UNAUTHORIZED,
            ErrorCode::RequestCancelled => StatusCode::CONFLICT,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        }
    };
    let detail = if status == StatusCode::INTERNAL_SERVER_ERROR {
        "Runtime request failed".to_string()
    } else {
        error
            .data
            .as_ref()
            .and_then(|data| {
                data.as_str()
                    .or_else(|| data.get("message").and_then(serde_json::Value::as_str))
            })
            .unwrap_or(&error.message)
            .to_string()
    };
    (status, detail)
}

fn ensure_current_workspace(
    current: &WorkspaceId,
    requested: &WorkspaceId,
) -> Result<(), (StatusCode, String)> {
    if current == requested {
        Ok(())
    } else {
        Err((StatusCode::NOT_FOUND, "workspace not found".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_infrastructure_failure_is_retryable_service_unavailable() {
        let error = agent_client_protocol::Error::internal_error().data(serde_json::json!({
            "code": "guard_unavailable",
            "message": "Conversation Guard is unavailable; retry with the same message ID"
        }));

        let (status, detail) = domainry_error(error);

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            detail,
            "Conversation Guard is unavailable; retry with the same message ID"
        );
    }
}
