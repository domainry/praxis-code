use super::auth;
use crate::acp::praxis_workspace::{
    collect_workspace_git_status, collect_workspace_pull_request_status,
};
use crate::acp::server_factory::AcpServer;
use crate::runtime::PraxisRuntimeHost;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::Html;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use futures::Stream;
use goose_acp_types::custom_requests as acp_types;
use praxis_protocol::{
    ApprovalId, CreateConversationSessionRequest, EventSequence, ResolveApprovalCommand,
    ResolveApprovalResult, ResolveCodingAgentAuthenticationRequest, RuntimeErrorCode,
    RuntimeErrorResponse, RuntimeWorkspaceCommand, RuntimeWorkspaceCommandResult,
    SteerConversationRunRequest, StopConversationRunRequest, SubmitConversationPromptRequest,
    UnixMillis, WorkspaceActivity, WorkspaceDiff, WorkspaceDirectoryListing, WorkspaceEvent,
    WorkspaceEventBatch, WorkspaceFileContent, WorkspaceFileEncoding, WorkspaceFileEntry,
    WorkspaceFileKind, WorkspaceGitStatus, WorkspaceId, WorkspacePullRequestStatus,
    WorkspaceTerminalCommand, WorkspaceTerminalResult,
};
use serde::Deserialize;
use std::convert::Infallible;
use std::path::{Component, Path as StdPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

const DEFAULT_EVENT_LIMIT: u32 = 200;
const MAX_EVENT_LIMIT: u32 = 1000;
const MAX_DIRECTORY_ENTRIES: usize = 2000;
const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_TERMINAL_COMMAND_BYTES: usize = 64 * 1024;
const MAX_TERMINAL_TIMEOUT_SECONDS: u32 = 120;
const MAX_WORKSPACE_PATH_BYTES: usize = 4096;
const OAUTH_CALLBACK_COMPLETE_HTML: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Authentication complete</title></head><body><main><h1>Authentication complete</h1><p>You may close this window.</p></main></body></html>";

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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodingAgentOAuthCallback {
    raw_query: String,
}

pub(super) fn routes(runtime: Arc<PraxisRuntimeHost>, secret_key: Option<String>) -> Router {
    let mut router = Router::new()
        .route("/praxis/v1/runtime/identity", get(runtime_identity))
        .route(
            "/praxis/v1/workspaces/{workspace_id}/sessions",
            get(list_sessions).post(create_session),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/sessions/{session_id}",
            get(get_session),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/sessions/{session_id}/revision",
            get(get_conversation_revision),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/sessions/{session_id}/runs",
            post(start_run),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/sessions/{session_id}/runs/{run_id}",
            get(get_run),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/sessions/{session_id}/runs/{run_id}/execution-evidence",
            get(get_execution_evidence),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/sessions/{session_id}/runs/{run_id}/steer",
            post(steer_run),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/sessions/{session_id}/runs/{run_id}/stop",
            post(stop_run),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/events",
            get(list_events),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/events/stream",
            get(stream_events),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/files",
            get(list_files),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/file",
            get(read_file),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/diff",
            get(workspace_diff),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/git",
            get(workspace_git_status),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/pull-request",
            get(workspace_pull_request),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/terminal",
            post(run_terminal_command),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/coding-agent/authentication",
            get(coding_agent_authentication).post(resolve_coding_agent_authentication),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/coding-agent/authentication/callback",
            post(coding_agent_authentication_callback),
        )
        .with_state(Arc::clone(&runtime));
    let mut control_router = Router::new()
        .route(
            "/praxis/v1/runtime/workspaces/command",
            post(execute_workspace_command),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/approvals/{approval_id}/resolve",
            post(resolve_approval),
        )
        .with_state(Arc::clone(&runtime));
    let mut activity_router = Router::new()
        .route("/praxis/v1/activity", get(runtime_activity))
        .route("/praxis/v1/activity/quiesce", post(quiesce_runtime))
        .route("/praxis/v1/activity/resume", post(resume_runtime))
        .route("/praxis/v1/principal", get(runtime_principal))
        .with_state(runtime);
    if let Some(secret_key) = secret_key {
        router = router.route_layer(axum::middleware::from_fn_with_state(
            secret_key.clone(),
            auth::check_praxis_token,
        ));
        control_router = control_router.route_layer(axum::middleware::from_fn_with_state(
            secret_key.clone(),
            auth::check_control_token,
        ));
        activity_router = activity_router.route_layer(axum::middleware::from_fn_with_state(
            secret_key,
            auth::check_activity_token,
        ));
    }
    router.merge(control_router).merge(activity_router)
}

async fn runtime_identity(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
) -> Json<praxis_protocol::RuntimeInstanceIdentity> {
    Json(runtime.instance_identity())
}

async fn coding_agent_authentication(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<praxis_protocol::CodingAgentAuthentication>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let manager = crate::acp::runtime_authentication_manager(&workspace_path).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            "Workspace Coding Agent does not use interactive login".to_string(),
        )
    })?;
    Ok(Json(manager.status()))
}

async fn resolve_coding_agent_authentication(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Json(request): Json<ResolveCodingAgentAuthenticationRequest>,
) -> Result<Json<praxis_protocol::CodingAgentAuthentication>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let manager = crate::acp::runtime_authentication_manager(&workspace_path).ok_or_else(|| {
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

async fn coding_agent_authentication_callback(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Json(request): Json<CodingAgentOAuthCallback>,
) -> Result<Html<String>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let manager = crate::acp::runtime_authentication_manager(&workspace_path).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            "Workspace Coding Agent does not use interactive login".to_string(),
        )
    })?;
    let raw_query = request.raw_query;
    if raw_query.is_empty() || raw_query.len() > 16 * 1024 || raw_query.contains('#') {
        return Err((
            StatusCode::BAD_REQUEST,
            "Codex browser login callback query is invalid".to_string(),
        ));
    }
    let callback_states = url::form_urlencoded::parse(raw_query.as_bytes())
        .filter_map(|(key, value)| (key == "state").then(|| value.into_owned()))
        .collect::<Vec<_>>();
    let callback_state = match callback_states.as_slice() {
        [state] if !state.is_empty() => state,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                "Codex browser login callback must contain one state".to_string(),
            ));
        }
    };
    manager
        .authorize_browser_callback(callback_state)
        .map_err(|error| (StatusCode::CONFLICT, error.to_string()))?;

    let mut callback_url =
        reqwest::Url::parse("http://127.0.0.1:1455/auth/callback").map_err(internal_error)?;
    callback_url.set_query(Some(&raw_query));
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(internal_error)?;
    let response = client.get(callback_url).send().await.map_err(|_| {
        manager.failed();
        (
            StatusCode::BAD_GATEWAY,
            "Codex browser login callback is unavailable".to_string(),
        )
    })?;
    let status = response.status();
    if !status.is_success() {
        manager.failed();
        return Err((
            StatusCode::BAD_GATEWAY,
            "Codex browser login callback was rejected".to_string(),
        ));
    }
    Ok(Html(OAUTH_CALLBACK_COMPLETE_HTML.to_string()))
}

async fn create_session(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Json(request): Json<CreateConversationSessionRequest>,
) -> Result<(StatusCode, Json<praxis_protocol::ConversationSession>), (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let session = server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .create_praxis_session(request)
        .await
        .map_err(praxis_error)?;
    Ok((StatusCode::CREATED, Json(session)))
}

async fn list_sessions(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<praxis_protocol::ConversationSessionList>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .list_praxis_sessions()
        .await
        .map(Json)
        .map_err(praxis_error)
}

async fn get_session(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path((workspace_id, session_id)): Path<(String, String)>,
) -> Result<Json<praxis_protocol::ConversationSession>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .get_praxis_session(&session_id)
        .await
        .map(Json)
        .map_err(praxis_error)
}

async fn get_conversation_revision(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path((workspace_id, session_id)): Path<(String, String)>,
) -> Result<Json<praxis_protocol::ConversationRevision>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .get_praxis_conversation_revision(&session_id)
        .await
        .map(Json)
        .map_err(praxis_error)
}

async fn start_run(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path((workspace_id, session_id)): Path<(String, String)>,
    Json(request): Json<SubmitConversationPromptRequest>,
) -> Result<
    (StatusCode, Json<praxis_protocol::ConversationRunAccepted>),
    (StatusCode, Json<RuntimeErrorResponse>),
> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id)
        .await
        .map_err(conversation_transport_error)?;
    let accepted = server
        .runtime_application()
        .await
        .map_err(|_| conversation_internal_error())?
        .start_praxis_prompt(session_id, request)
        .await
        .map_err(conversation_praxis_error)?;
    Ok((StatusCode::ACCEPTED, Json(accepted)))
}

async fn get_run(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path((workspace_id, session_id, run_id)): Path<(String, String, String)>,
) -> Result<Json<praxis_protocol::Run>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .get_praxis_run(&session_id, &run_id)
        .await
        .map(Json)
        .map_err(praxis_error)
}

async fn get_execution_evidence(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path((workspace_id, session_id, run_id)): Path<(String, String, String)>,
) -> Result<Json<acp_types::GetExecutionEvidenceResponse>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let evidence = server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .on_get_execution_evidence(acp_types::GetExecutionEvidenceRequest {
            workspace_id,
            session_id,
            expected_run_id: run_id,
        })
        .await
        .map_err(praxis_error)?;
    Ok(Json(evidence))
}

async fn steer_run(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path((workspace_id, session_id, run_id)): Path<(String, String, String)>,
    Json(request): Json<SteerConversationRunRequest>,
) -> Result<
    (StatusCode, Json<praxis_protocol::ConversationRunAccepted>),
    (StatusCode, Json<RuntimeErrorResponse>),
> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id)
        .await
        .map_err(conversation_transport_error)?;
    let accepted = server
        .runtime_application()
        .await
        .map_err(|_| conversation_internal_error())?
        .steer_praxis_run(&session_id, &run_id, request)
        .await
        .map_err(conversation_praxis_error)?;
    Ok((StatusCode::ACCEPTED, Json(accepted)))
}

async fn stop_run(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path((workspace_id, session_id, run_id)): Path<(String, String, String)>,
    Json(request): Json<StopConversationRunRequest>,
) -> Result<Json<praxis_protocol::Run>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let reason = request.reason.trim();
    if reason.is_empty() || reason.len() > 1024 {
        return Err(bad_request("stop reason must be 1-1024 bytes"));
    }
    server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .stop_praxis_run(&request.command_id, &session_id, &run_id, reason)
        .await
        .map(Json)
        .map_err(praxis_error)
}

async fn resolve_approval(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path((workspace_id, approval_id)): Path<(String, String)>,
    Json(command): Json<ResolveApprovalCommand>,
) -> Result<Json<ResolveApprovalResult>, (StatusCode, String)> {
    if command.approval_id != ApprovalId(approval_id) {
        return Err((
            StatusCode::BAD_REQUEST,
            "path approval id does not match command".to_string(),
        ));
    }
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .resolve_approval(&command)
        .await
        .map(Json)
        .map_err(praxis_error)
}

async fn list_files(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<WorkspacePathQuery>,
) -> Result<Json<WorkspaceDirectoryListing>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let (directory, relative_path) =
        resolve_workspace_path(&workspace_path, query.path.as_deref().unwrap_or("")).await?;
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
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<WorkspacePathQuery>,
) -> Result<Json<WorkspaceFileContent>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let requested = query
        .path
        .as_deref()
        .filter(|path| !path.is_empty())
        .ok_or_else(|| bad_request("file path is required"))?;
    let (path, relative_path) = resolve_workspace_path(&workspace_path, requested).await?;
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
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspaceDiff>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let repository = git(&workspace_path, &["rev-parse", "--is-inside-work-tree"]).await?;
    if !repository.status.success() {
        return Err(git_error(&repository.stderr));
    }
    let base = if optional_git_value(&workspace_path, &["rev-parse", "--verify", "HEAD"])
        .await?
        .is_some()
    {
        "HEAD"
    } else {
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    };
    let tracked = git(
        &workspace_path,
        &["diff", "--no-ext-diff", "--binary", base, "--", "."],
    )
    .await?;
    if !tracked.status.success() {
        return Err(git_error(&tracked.stderr));
    }
    let mut bytes = tracked.stdout;
    let untracked = git(
        &workspace_path,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )
    .await?;
    if !untracked.status.success() {
        return Err(git_error(&untracked.stderr));
    }
    for path in untracked.stdout.split(|byte| *byte == 0).take(200) {
        if path.is_empty() || bytes.len() > MAX_OUTPUT_BYTES {
            break;
        }
        let path = String::from_utf8_lossy(path);
        let output = git(
            &workspace_path,
            &["diff", "--no-index", "--binary", "--", "/dev/null", &path],
        )
        .await?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err(git_error(&output.stderr));
        }
        bytes.extend_from_slice(&output.stdout);
    }
    let (patch, truncated) = bounded_output(&bytes);
    Ok(Json(WorkspaceDiff { patch, truncated }))
}

async fn workspace_git_status(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspaceGitStatus>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    collect_workspace_git_status(&workspace_path)
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn workspace_pull_request(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspacePullRequestStatus>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    collect_workspace_pull_request_status(&workspace_path)
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn run_terminal_command(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Json(command): Json<WorkspaceTerminalCommand>,
) -> Result<Json<WorkspaceTerminalResult>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    if command.command.trim().is_empty() {
        return Err(bad_request("terminal command is empty"));
    }
    if command.command.len() > MAX_TERMINAL_COMMAND_BYTES {
        return Err(bad_request("terminal command exceeds the size limit"));
    }
    if !(1..=MAX_TERMINAL_TIMEOUT_SECONDS).contains(&command.timeout_seconds) {
        return Err(bad_request(format!(
            "timeoutSeconds must be between 1 and {MAX_TERMINAL_TIMEOUT_SECONDS}"
        )));
    }
    let (cwd, _) =
        resolve_workspace_path(&workspace_path, command.cwd.as_deref().unwrap_or("")).await?;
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

async fn execute_workspace_command(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Json(command): Json<RuntimeWorkspaceCommand>,
) -> Result<Json<RuntimeWorkspaceCommandResult>, (StatusCode, String)> {
    runtime
        .execute_workspace_command(command)
        .await
        .map(Json)
        .map_err(runtime_command_error)
}

async fn runtime_activity(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
) -> Result<Json<WorkspaceActivity>, (StatusCode, String)> {
    runtime
        .aggregate_activity()
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn quiesce_runtime(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
) -> Result<Json<WorkspaceActivity>, (StatusCode, String)> {
    runtime
        .quiesce_runtime()
        .await
        .map(Json)
        .map_err(runtime_command_error)
}

async fn resume_runtime(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
) -> Result<Json<WorkspaceActivity>, (StatusCode, String)> {
    runtime
        .resume_runtime()
        .await
        .map(Json)
        .map_err(runtime_command_error)
}

async fn runtime_principal(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
) -> Result<Json<praxis_protocol::RuntimePrincipalAccess>, (StatusCode, String)> {
    runtime
        .principal_access()
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn list_events(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<EventQuery>,
) -> Result<Json<WorkspaceEventBatch>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let workspace_id = WorkspaceId(workspace_id);
    let limit = event_limit(query.limit)?;
    let application = server.runtime_application().await.map_err(internal_error)?;
    application
        .ensure_workspace(&workspace_id)
        .map_err(praxis_error)?;
    application
        .list_workspace_events(query.after_sequence.map(EventSequence), limit)
        .await
        .map(Json)
        .map_err(praxis_error)
}

async fn stream_events(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<EventQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let workspace_id = WorkspaceId(workspace_id);
    let application = server.runtime_application().await.map_err(internal_error)?;
    application
        .ensure_workspace(&workspace_id)
        .map_err(praxis_error)?;
    let mut receiver = application.subscribe_workspace_events();
    let mut last_sequence = EventSequence(query.after_sequence.unwrap_or(0));

    let stream = async_stream::stream! {
        loop {
            match application
                .list_workspace_events(Some(last_sequence), MAX_EVENT_LIMIT)
                .await
            {
                Ok(batch) if batch.events.is_empty() => break,
                Ok(batch) => {
                    for event in batch.events {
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
                    if last_sequence.0.checked_add(1) == Some(event.sequence.0) {
                        last_sequence = event.sequence;
                        yield Ok(sse_event(&event));
                    } else {
                        loop {
                            match application
                                .list_workspace_events(Some(last_sequence), MAX_EVENT_LIMIT)
                                .await
                            {
                                Ok(batch) if batch.events.is_empty() => break,
                                Ok(batch) => {
                                    for event in batch.events {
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
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    loop {
                        match application
                            .list_workspace_events(Some(last_sequence), MAX_EVENT_LIMIT)
                            .await
                        {
                            Ok(batch) if batch.events.is_empty() => break,
                            Ok(batch) => {
                                for event in batch.events {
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

async fn runtime_workspace_context(
    runtime: &PraxisRuntimeHost,
    requested_workspace_id: &str,
) -> Result<(Arc<AcpServer>, PathBuf), (StatusCode, String)> {
    let context = runtime
        .workspace_context(requested_workspace_id)
        .await
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "Runtime Workspace was not found".to_string(),
            )
        })?;
    context
        .0
        .runtime_application()
        .await
        .map_err(internal_error)?
        .ensure_workspace(&WorkspaceId(requested_workspace_id.to_string()))
        .map_err(praxis_error)?;
    runtime.record_activity().await.map_err(internal_error)?;
    Ok(context)
}

async fn resolve_workspace_path(
    workspace: &StdPath,
    requested: &str,
) -> Result<(PathBuf, String), (StatusCode, String)> {
    if requested.len() > MAX_WORKSPACE_PATH_BYTES {
        return Err(bad_request("path exceeds the size limit"));
    }
    let requested_path = StdPath::new(requested);
    let mut normalized = PathBuf::new();
    for component in requested_path.components() {
        match component {
            Component::Normal(component) => normalized.push(component),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(bad_request("path must stay inside its Workspace"));
            }
        }
    }
    let workspace = tokio::fs::canonicalize(workspace).await.map_err(io_error)?;
    let resolved = tokio::fs::canonicalize(workspace.join(&normalized))
        .await
        .map_err(io_error)?;
    if !resolved.starts_with(&workspace) {
        return Err(bad_request("path resolves outside its Workspace"));
    }
    Ok((
        resolved,
        normalized
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/"),
    ))
}

async fn git(
    workspace: &StdPath,
    arguments: &[&str],
) -> Result<std::process::Output, (StatusCode, String)> {
    Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(arguments)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(io_error)
}

async fn optional_git_value(
    workspace: &StdPath,
    arguments: &[&str],
) -> Result<Option<String>, (StatusCode, String)> {
    let output = git(workspace, arguments).await?;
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

fn runtime_command_error(error: anyhow::Error) -> (StatusCode, String) {
    let detail = error.to_string();
    let status = if detail == "Runtime Workspace was not found" {
        StatusCode::NOT_FOUND
    } else if detail.contains("only while the Workspace is quiesced")
        || detail.contains("while Runs are active")
        || detail.contains("command ID was reused")
    {
        StatusCode::CONFLICT
    } else if detail.starts_with("Runtime Workspace")
        || detail.starts_with("Praxis Runtime provider")
        || detail.starts_with("Praxis Runtime does not package")
    {
        StatusCode::BAD_REQUEST
    } else {
        return internal_error(error);
    };
    (status, detail)
}

fn conversation_transport_error(
    (status, _): (StatusCode, String),
) -> (StatusCode, Json<RuntimeErrorResponse>) {
    match status {
        StatusCode::BAD_REQUEST => conversation_error(
            status,
            RuntimeErrorCode::InvalidRequest,
            "Runtime rejected the conversation request",
            false,
        ),
        StatusCode::UNAUTHORIZED => conversation_error(
            status,
            RuntimeErrorCode::Unauthorized,
            "Runtime authentication is required",
            false,
        ),
        StatusCode::FORBIDDEN => conversation_error(
            status,
            RuntimeErrorCode::Forbidden,
            "Runtime access was denied",
            false,
        ),
        StatusCode::NOT_FOUND => conversation_error(
            status,
            RuntimeErrorCode::NotFound,
            "Runtime conversation resource was not found",
            false,
        ),
        StatusCode::CONFLICT => conversation_error(
            status,
            RuntimeErrorCode::Conflict,
            "Runtime conversation command conflicted with current state",
            false,
        ),
        _ => conversation_internal_error(),
    }
}

fn conversation_praxis_error(
    error: agent_client_protocol::Error,
) -> (StatusCode, Json<RuntimeErrorResponse>) {
    use agent_client_protocol::ErrorCode;

    let internal_code = error
        .data
        .as_ref()
        .and_then(|data| data.get("code"))
        .and_then(serde_json::Value::as_str);
    if internal_code == Some("conversation_revision_conflict") {
        return conversation_error(
            StatusCode::CONFLICT,
            RuntimeErrorCode::ConversationRevisionConflict,
            "Conversation changed after admission; retry with the same message ID",
            true,
        );
    }
    if matches!(
        internal_code,
        Some("admission_unavailable" | "admission_internal_error")
    ) {
        return conversation_error(
            StatusCode::SERVICE_UNAVAILABLE,
            RuntimeErrorCode::AdmissionUnavailable,
            "Message admission is unavailable; retry with the same message ID",
            true,
        );
    }
    match error.code {
        ErrorCode::InvalidParams | ErrorCode::InvalidRequest => conversation_error(
            StatusCode::BAD_REQUEST,
            RuntimeErrorCode::InvalidRequest,
            "Runtime rejected the conversation command",
            false,
        ),
        ErrorCode::ResourceNotFound => conversation_error(
            StatusCode::NOT_FOUND,
            RuntimeErrorCode::NotFound,
            "Runtime conversation resource was not found",
            false,
        ),
        ErrorCode::AuthRequired => conversation_error(
            StatusCode::UNAUTHORIZED,
            RuntimeErrorCode::Unauthorized,
            "Runtime authentication is required",
            false,
        ),
        ErrorCode::RequestCancelled => conversation_error(
            StatusCode::CONFLICT,
            RuntimeErrorCode::Conflict,
            "Runtime conversation command conflicted with current state",
            false,
        ),
        _ => conversation_internal_error(),
    }
}

fn conversation_internal_error() -> (StatusCode, Json<RuntimeErrorResponse>) {
    conversation_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        RuntimeErrorCode::Internal,
        "Runtime request failed",
        false,
    )
}

fn conversation_error(
    status: StatusCode,
    code: RuntimeErrorCode,
    message: &str,
    retryable: bool,
) -> (StatusCode, Json<RuntimeErrorResponse>) {
    (
        status,
        Json(RuntimeErrorResponse {
            code,
            message: message.to_owned(),
            retryable,
        }),
    )
}

fn praxis_error(error: agent_client_protocol::Error) -> (StatusCode, String) {
    use agent_client_protocol::ErrorCode;

    let praxis_code = error
        .data
        .as_ref()
        .and_then(|data| data.get("code"))
        .and_then(serde_json::Value::as_str);
    let status = if praxis_code == Some("guard_unavailable") {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_revision_conflict_is_a_stable_redacted_json_error() {
        let error = agent_client_protocol::Error::invalid_params().data(serde_json::json!({
            "code": "conversation_revision_conflict",
            "message": "upstream detail that must not cross the Runtime boundary"
        }));

        let (status, Json(response)) = conversation_praxis_error(error);

        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            response.code,
            RuntimeErrorCode::ConversationRevisionConflict
        );
        assert!(response.retryable);
        assert!(!response.message.contains("upstream detail"));
    }

    #[test]
    fn runtime_transport_does_not_drive_core_or_storage() {
        let production_source = include_str!("praxis.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();

        assert!(production_source.contains("runtime_application()"));
        assert!(!production_source.contains("praxis_engine"));
        assert!(!production_source.contains("StateMachineServices"));
        assert!(!production_source.contains(".services()"));
        assert!(!production_source.contains("submit_tool_confirmation"));
        assert!(!production_source.contains("session_manager.storage"));
        assert!(production_source.contains("/praxis/v1/runtime/identity"));
        assert!(production_source.contains("runtime.instance_identity()"));
        assert!(production_source.contains("get_praxis_conversation_revision"));
    }

    #[test]
    fn guard_infrastructure_failure_is_retryable_service_unavailable() {
        let error = agent_client_protocol::Error::internal_error().data(serde_json::json!({
            "code": "guard_unavailable",
            "message": "Conversation Guard is unavailable; retry with the same message ID"
        }));

        let (status, detail) = praxis_error(error);

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            detail,
            "Conversation Guard is unavailable; retry with the same message ID"
        );
    }
}
