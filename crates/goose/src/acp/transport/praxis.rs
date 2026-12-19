mod search;
use super::auth;
use crate::acp::praxis_workspace::{
    collect_workspace_diff, collect_workspace_pull_request_status, project_git_status,
};
use crate::acp::server_factory::AcpServer;
use crate::acp::{
    CodingAgentAuthenticationDecision as CoreAuthenticationDecision,
    CodingAgentAuthenticationState as CoreAuthenticationState,
    CodingAgentAuthenticationStatus as CoreAuthenticationStatus,
};
use crate::local_service::cli_models::managed_codex::Action;
use crate::runtime::PraxisRuntimeHost;
use crate::session::session_manager::projects::{ProjectChange, WorkspaceProject};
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
    RuntimeErrorResponse, RuntimeFactBatch, RuntimeWorkspaceCommand, RuntimeWorkspaceCommandResult,
    SteerConversationRunRequest, StopConversationRunRequest, SubmitConversationPromptRequest,
    WorkspaceActivity, WorkspaceDiff, WorkspaceDirectoryListing, WorkspaceEvent,
    WorkspaceFileContent, WorkspaceFileEncoding, WorkspaceFileEntry, WorkspaceFileKind,
    WorkspaceId, WorkspacePullRequestStatus,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::convert::Infallible;
use std::path::{Component, Path as StdPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;

const DEFAULT_EVENT_LIMIT: u32 = 200;
const MAX_EVENT_LIMIT: u32 = 1000;
const MAX_DIRECTORY_ENTRIES: usize = 2000;
const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_WORKSPACE_PATH_BYTES: usize = 4096;
const RUNTIME_PRIVATE_WORKSPACE_DIRECTORY: &str = ".praxis";
const MAX_OAUTH_CALLBACK_QUERY_BYTES: usize = 16 * 1024;
const MAX_OAUTH_CALLBACK_VALUE_BYTES: usize = 8 * 1024;
const MAX_OAUTH_CALLBACK_STATE_BYTES: usize = 2 * 1024;
const CODEX_OAUTH_ISSUER: &str = "https://auth.openai.com";
const OAUTH_CALLBACK_COMPLETE_HTML: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Authentication complete</title></head><body><main><h1>Authentication complete</h1><p>You may close this window.</p></main></body></html>";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventQuery {
    #[serde(default)]
    gzip: bool,
    after_sequence: Option<u64>,
    limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct WorkspacePathQuery {
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CodingAgentOAuthCallback {
    raw_query: String,
}

struct ValidatedCodingAgentOAuthCallback {
    state: String,
    forwarded_query: String,
}

fn has_valid_oauth_percent_encoding(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len()
                || !bytes[index + 1].is_ascii_hexdigit()
                || !bytes[index + 2].is_ascii_hexdigit()
            {
                return false;
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    true
}

fn contains_oauth_control_character(value: &str) -> bool {
    value.chars().any(|character| {
        character.is_control()
            || matches!(
                character,
                '\u{061c}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
    })
}

fn validate_coding_agent_oauth_callback(
    raw_query: &str,
) -> Result<ValidatedCodingAgentOAuthCallback, ()> {
    if raw_query.is_empty()
        || raw_query.len() > MAX_OAUTH_CALLBACK_QUERY_BYTES
        || !raw_query.is_ascii()
        || raw_query.contains('#')
        || contains_oauth_control_character(raw_query)
        || !has_valid_oauth_percent_encoding(raw_query)
        || raw_query
            .split('&')
            .any(|pair| pair.is_empty() || !pair.contains('='))
    {
        return Err(());
    }

    let mut parameters = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(raw_query.as_bytes()) {
        if key.is_empty()
            || !key.is_ascii()
            || key.len() > 64
            || value.len() > MAX_OAUTH_CALLBACK_VALUE_BYTES
            || contains_oauth_control_character(&key)
            || contains_oauth_control_character(&value)
            || parameters
                .insert(key.into_owned(), value.into_owned())
                .is_some()
        {
            return Err(());
        }
    }

    let state = parameters
        .get("state")
        .filter(|state| !state.is_empty() && state.len() <= MAX_OAUTH_CALLBACK_STATE_BYTES)
        .cloned()
        .ok_or(())?;
    let code = parameters.get("code");
    let error = parameters.get("error");
    match (code, error) {
        (Some(code), None) => {
            if code.is_empty()
                || !parameters
                    .keys()
                    .all(|key| matches!(key.as_str(), "code" | "state" | "iss" | "scope"))
                || parameters
                    .get("iss")
                    .is_some_and(|issuer| issuer != CODEX_OAUTH_ISSUER)
            {
                return Err(());
            }
            let mut serializer = url::form_urlencoded::Serializer::new(String::new());
            serializer.append_pair("code", code);
            serializer.append_pair("state", &state);
            if let Some(issuer) = parameters.get("iss") {
                serializer.append_pair("iss", issuer);
            }
            Ok(ValidatedCodingAgentOAuthCallback {
                state,
                forwarded_query: serializer.finish(),
            })
        }
        (None, Some(error)) => {
            let standard_error = matches!(
                error.as_str(),
                "invalid_request"
                    | "unauthorized_client"
                    | "access_denied"
                    | "unsupported_response_type"
                    | "invalid_scope"
                    | "server_error"
                    | "temporarily_unavailable"
            );
            if !standard_error
                || !parameters.keys().all(|key| {
                    matches!(
                        key.as_str(),
                        "error" | "error_description" | "error_uri" | "state"
                    )
                })
                || parameters.get("error_uri").is_some_and(|value| {
                    url::Url::parse(value).map_or(true, |uri| {
                        uri.scheme() != "https"
                            || uri.host_str() != Some("auth.openai.com")
                            || uri.port_or_known_default() != Some(443)
                            || !uri.username().is_empty()
                            || uri.password().is_some()
                            || uri.fragment().is_some()
                    })
                })
            {
                return Err(());
            }
            let mut serializer = url::form_urlencoded::Serializer::new(String::new());
            serializer.append_pair("error", error);
            serializer.append_pair("state", &state);
            Ok(ValidatedCodingAgentOAuthCallback {
                state,
                forwarded_query: serializer.finish(),
            })
        }
        _ => Err(()),
    }
}

pub(super) fn routes(
    runtime: Arc<PraxisRuntimeHost>,
    secret_key: Option<auth::PraxisRuntimeSecret>,
) -> Router {
    let mut router = Router::new()
        .route("/praxis/v1/workspaces/{workspace_id}/projects",post(change_project))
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
            "/praxis/v1/workspaces/{workspace_id}/coding-agent/models",
            get(coding_agent_models),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/sessions/{session_id}/model",
            post(select_agent_model),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/coding-agent/authentication",
            get(coding_agent_authentication).post(resolve_coding_agent_authentication),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/coding-agent/authentication/method",
            post(set_coding_agent_authentication_method),
        )
        .route(
            "/praxis/v1/workspaces/{workspace_id}/coding-agent/authentication/callback",
            post(coding_agent_authentication_callback),
        )
        .with_state(Arc::clone(&runtime));
    let mut control_router = Router::new()
        .route("/praxis/v1/runtime/plugins", post(runtime_plugins))
        .route(
            "/praxis/v1/runtime/workspaces/command",
            post(execute_workspace_command),
        )
        .route(
            "/praxis/v1/runtime/workspaces/{workspace_id}/facts",
            get(list_runtime_facts),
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
        .route(
            crate::runtime_monitoring::DESCRIPTOR_PATH,
            get(runtime_monitoring_descriptor),
        )
        .route(
            crate::runtime_monitoring::SNAPSHOT_PATH,
            get(runtime_monitoring_snapshot),
        )
        .route(
            crate::runtime_monitoring::METRICS_PATH,
            get(runtime_monitoring_metrics),
        )
        .with_state(Arc::clone(&runtime));
    if let Some(secret_key) = secret_key {
        router = router
            .route(
                "/praxis/v1/runtime/session-directory",
                post(session_directory).with_state((Arc::clone(&runtime), secret_key.clone())),
            )
            .route_layer(axum::middleware::from_fn_with_state(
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimePluginRequest {
    workspace: String,
    runtime: String,
    plan: Option<crate::runtime_plugins::Plan>,
}

async fn runtime_plugins(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Json(input): Json<RuntimePluginRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if input.runtime != runtime.instance_identity().runtime_id.0
        || runtime.workspace_context(&input.workspace).await.is_none()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    tokio::task::spawn_blocking(move || crate::runtime_plugins::reconcile(input.plan))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)
}

async fn runtime_identity(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
) -> Json<praxis_protocol::RuntimeInstanceIdentity> {
    Json(runtime.instance_identity())
}

async fn runtime_monitoring_descriptor(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
) -> Json<crate::runtime_monitoring::ProtocolDescriptor> {
    Json(runtime.monitoring_descriptor())
}

async fn runtime_monitoring_snapshot(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
) -> Json<crate::runtime_monitoring::ObservationEnvelope> {
    Json(runtime.monitoring_snapshot().await)
}

async fn runtime_monitoring_metrics(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
) -> impl axum::response::IntoResponse {
    let snapshot = runtime.monitoring_snapshot().await;
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        crate::runtime_monitoring::write_openmetrics(&snapshot),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ModelQuery {
    session_id: Option<String>,
    #[serde(default)]
    native: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ModelSelection {
    model_id: String,
}

async fn coding_agent_models(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<ModelQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if query.native {
        if query.session_id.is_some() {
            return Err((
                StatusCode::BAD_REQUEST,
                "Native catalog is workspace scoped".into(),
            ));
        }
        runtime_workspace_context(&runtime, &workspace_id).await?;
        let (agent, models) = runtime
            .native_cli_models(&workspace_id)
            .await
            .map_err(|_| (StatusCode::BAD_GATEWAY, "CLI catalog unavailable".into()))?;
        return Ok(Json(serde_json::json!({"agent": agent, "models": models})));
    }
    agent_catalog(&runtime, &workspace_id, query.session_id.as_deref(), None).await
}
async fn select_agent_model(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path((workspace_id, id)): Path<(String, String)>,
    Json(body): Json<ModelSelection>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    agent_catalog(&runtime, &workspace_id, Some(&id), Some(&body.model_id)).await
}

async fn agent_catalog(
    runtime: &Arc<PraxisRuntimeHost>,
    workspace_id: &str,
    id: Option<&str>,
    selection: Option<&str>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(runtime, workspace_id).await?;
    if let Some(manager) = runtime.workspace_authentication(workspace_id).await {
        if !matches!(
            manager.status().state,
            CoreAuthenticationState::Authenticated
        ) {
            return Err((StatusCode::CONFLICT, "Agent not connected".into()));
        }
    }
    server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .agent_catalog(id, selection)
        .await
        .map(Json)
        .map_err(praxis_error)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeQuery {
    #[serde(default)]
    native: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AuthenticationAction {
    Native(Action),
    Resolve(ResolveCodingAgentAuthenticationRequest),
}

async fn native_login(
    runtime: &PraxisRuntimeHost,
    workspace: &str,
    action: Action,
) -> Result<Json<praxis_protocol::CodingAgentAuthentication>, (StatusCode, String)> {
    runtime
        .native_codex_auth(workspace, action)
        .await
        .map(Json)
        .map_err(|_| {
            (
                StatusCode::BAD_GATEWAY,
                "Codex authentication unavailable".to_owned(),
            )
        })
}

async fn coding_agent_authentication(
    Query(query): Query<NativeQuery>,
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
) -> Result<Json<praxis_protocol::CodingAgentAuthentication>, (StatusCode, String)> {
    runtime_workspace_context(&runtime, &workspace_id).await?;
    if query.native {
        return native_login(&runtime, &workspace_id, Action::Status).await;
    }
    let manager = runtime
        .workspace_authentication(&workspace_id)
        .await
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "Workspace Coding Agent does not use interactive login".to_string(),
            )
        })?;
    Ok(Json(protocol_authentication_status(manager.status())))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetCodingAgentAuthenticationMethodRequest {
    method: String,
}

async fn set_coding_agent_authentication_method(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Json(request): Json<SetCodingAgentAuthenticationMethodRequest>,
) -> Result<Json<praxis_protocol::CodingAgentAuthentication>, (StatusCode, String)> {
    runtime_workspace_context(&runtime, &workspace_id).await?;
    let manager = runtime
        .workspace_authentication(&workspace_id)
        .await
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "Workspace Coding Agent does not use interactive login".to_string(),
            )
        })?;
    manager
        .set_method(&request.method)
        .map(protocol_authentication_status)
        .map(Json)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

async fn resolve_coding_agent_authentication(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Json(action): Json<AuthenticationAction>,
) -> Result<Json<praxis_protocol::CodingAgentAuthentication>, (StatusCode, String)> {
    runtime_workspace_context(&runtime, &workspace_id).await?;
    let request = match action {
        AuthenticationAction::Native(command) => {
            return native_login(&runtime, &workspace_id, command).await
        }
        AuthenticationAction::Resolve(request) => request,
    };
    let manager = runtime
        .workspace_authentication(&workspace_id)
        .await
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "Workspace Coding Agent does not use interactive login".to_string(),
            )
        })?;
    let decision = match request.decision {
        praxis_protocol::CodingAgentAuthenticationDecision::Accept => {
            CoreAuthenticationDecision::Accept
        }
        praxis_protocol::CodingAgentAuthenticationDecision::Cancel => {
            CoreAuthenticationDecision::Cancel
        }
    };
    manager
        .resolve(&request.challenge_id, decision)
        .map(protocol_authentication_status)
        .map(Json)
        .map_err(|error| (StatusCode::CONFLICT, error.to_string()))
}

fn protocol_authentication_status(
    status: CoreAuthenticationStatus,
) -> praxis_protocol::CodingAgentAuthentication {
    let state = match status.state {
        CoreAuthenticationState::Idle => praxis_protocol::CodingAgentAuthenticationState::Idle,
        CoreAuthenticationState::Authenticating => {
            praxis_protocol::CodingAgentAuthenticationState::Authenticating
        }
        CoreAuthenticationState::AwaitingUser => {
            praxis_protocol::CodingAgentAuthenticationState::AwaitingUser
        }
        CoreAuthenticationState::Authenticated => {
            praxis_protocol::CodingAgentAuthenticationState::Authenticated
        }
        CoreAuthenticationState::Failed => praxis_protocol::CodingAgentAuthenticationState::Failed,
    };
    praxis_protocol::CodingAgentAuthentication {
        provider: status.provider,
        method: status.method,
        state,
        challenge: status.challenge.map(|challenge| {
            praxis_protocol::CodingAgentAuthenticationChallenge {
                challenge_id: challenge.challenge_id,
                url: challenge.url,
                message: challenge.message,
            }
        }),
        error: status.error,
    }
}

async fn coding_agent_authentication_callback(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Json(request): Json<CodingAgentOAuthCallback>,
) -> Result<Html<String>, (StatusCode, String)> {
    runtime_workspace_context(&runtime, &workspace_id).await?;
    let manager = runtime
        .workspace_authentication(&workspace_id)
        .await
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "Workspace Coding Agent does not use interactive login".to_string(),
            )
        })?;
    let callback = validate_coding_agent_oauth_callback(&request.raw_query).map_err(|()| {
        (
            StatusCode::BAD_REQUEST,
            "Codex browser login callback query is invalid".to_string(),
        )
    })?;
    manager
        .authorize_browser_callback(&callback.state)
        .map_err(|error| (StatusCode::CONFLICT, error.to_string()))?;

    let mut callback_url =
        reqwest::Url::parse("http://127.0.0.1:1455/auth/callback").map_err(internal_error)?;
    callback_url.set_query(Some(&callback.forwarded_query));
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
    // The loopback handler also serves HTML for unsuccessful token exchanges.
    // Only the ACP authenticate response establishes a usable login.
    for _ in 0..100 {
        match manager.status().state {
            CoreAuthenticationState::Authenticated => {
                return Ok(Html(OAUTH_CALLBACK_COMPLETE_HTML.to_string()));
            }
            CoreAuthenticationState::Authenticating => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            _ => break,
        }
    }
    Err((
        StatusCode::BAD_GATEWAY,
        "Codex did not confirm authentication".to_string(),
    ))
}

pub(crate) fn project_directory(
    base: &StdPath,
    path: &str,
) -> Result<PathBuf, (StatusCode, String)> {
    let (relative, normalized) = normalize_workspace_path(path)?;
    if path.is_empty()
        || normalized != path
        || path.contains('\\')
        || path
            .split('/')
            .any(|part| matches!(part, ".git" | ".praxis"))
    {
        return Err(bad_request("Invalid project directory"));
    }
    open_workspace_directory_handle(base, &relative).map_err(io_error)?;
    Ok(base.join(relative))
}

async fn change_project(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Json(mut change): Json<ProjectChange>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let (server, base) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let app = server.runtime_application().await.map_err(internal_error)?;
    let manager = app.project_manager();
    if let ProjectChange::Save {
        id, name, roots, ..
    } = &mut change
    {
        *name = name.trim().to_owned();
        if name.is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
            || roots.len() > 32
        {
            return Err(bad_request("Invalid project"));
        }
        if roots.is_empty() {
            if id.is_some()
                || name.starts_with('.')
                || name.contains(['/', '\\'])
                || name.len() > 255
            {
                return Err(bad_request("Choose a directory or a valid folder name"));
            }
            tokio::fs::create_dir(base.join(&*name))
                .await
                .map_err(io_error)?;
            roots.push(name.clone());
        }
        for root in roots.iter() {
            project_directory(&base, root)?;
        }
    } else if let ProjectChange::Move { session, .. } = &change {
        let task = manager
            .get_session(session, false)
            .await
            .map_err(internal_error)?;
        let relative = task
            .working_dir
            .strip_prefix(&base)
            .ok()
            .and_then(StdPath::to_str)
            .ok_or_else(|| bad_request("Invalid task directory"))?;
        project_directory(&base, relative)?;
    }
    let id = manager
        .change_project(change, &base)
        .await
        .map_err(|_| bad_request("Invalid project change"))?;
    let projects = manager.workspace_projects().await.map_err(internal_error)?;
    Ok(Json(serde_json::json!({"id":id,"projects":projects})))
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

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceTasks {
    projects: Vec<WorkspaceProject>,
    workspace_id: WorkspaceId,
    sessions: Vec<crate::session::session_manager::TaskSummary>,
}

async fn session_directory(
    State((runtime, secret)): State<(Arc<PraxisRuntimeHost>, auth::PraxisRuntimeSecret)>,
    Json(accesses): Json<Vec<praxis_protocol::WorkspaceAccess>>,
) -> Result<Json<Vec<WorkspaceTasks>>, (StatusCode, String)> {
    use futures::StreamExt;
    secret
        .verify_directory(
            &accesses,
            praxis_protocol::UnixMillis(chrono::Utc::now().timestamp_millis()),
        )
        .map_err(|status| (status, "Invalid workspace access".to_string()))?;
    runtime.record_activity().await.map_err(internal_error)?;
    let rows = futures::stream::iter(accesses)
        .map(|access| {
            let runtime = Arc::clone(&runtime);
            async move {
                let workspace_id = access.workspace_id;
                let (server, _) = runtime
                    .workspace_context(&workspace_id.0)
                    .await
                    .ok_or_else(|| (StatusCode::NOT_FOUND, "Workspace not found".to_string()))?;
                let app = server.runtime_application().await.map_err(internal_error)?;
                let sessions = app
                    .task_summaries(&workspace_id)
                    .await
                    .map_err(praxis_error)?;
                Ok(WorkspaceTasks {
                    projects: app
                        .project_manager()
                        .workspace_projects()
                        .await
                        .map_err(internal_error)?,
                    workspace_id,
                    sessions,
                })
            }
        })
        .buffered(4)
        .collect::<Vec<Result<_, (StatusCode, String)>>>()
        .await;
    rows.into_iter().collect::<Result<Vec<_>, _>>().map(Json)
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
    Query(query): Query<NativeQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let app = server.runtime_application().await.map_err(internal_error)?;
    if query.native {
        return app
            .native_binding(&session_id)
            .await
            .map(Json)
            .map_err(praxis_error);
    }
    let session = app
        .get_praxis_session(&session_id)
        .await
        .map_err(praxis_error)?;
    Ok(Json(serde_json::json!(session)))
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
    if command.workspace_id != WorkspaceId(workspace_id.clone()) {
        return Err((
            StatusCode::BAD_REQUEST,
            "path workspace id does not match command".to_string(),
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

async fn list_runtime_facts(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<EventQuery>,
) -> Result<Json<RuntimeFactBatch>, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let limit = event_limit(query.limit)?;
    server
        .runtime_application()
        .await
        .map_err(internal_error)?
        .list_runtime_facts(
            &WorkspaceId(workspace_id),
            query.after_sequence.map(EventSequence),
            limit,
        )
        .await
        .map(Json)
        .map_err(praxis_error)
}

#[derive(Deserialize)]
pub(super) struct ListingQuery {
    path: Option<String>,
    search: Option<String>,
}

async fn list_files(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<ListingQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    project_files_query(workspace_path, query).await
}

pub(super) async fn project_files_query(
    workspace_path: PathBuf,
    query: ListingQuery,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if let Some(encoded) = query.search {
        return search::run(
            workspace_path,
            query.path.as_deref().unwrap_or(""),
            &encoded,
        )
        .await;
    }
    let (relative_path, mut entries) =
        list_workspace_directory(&workspace_path, query.path.as_deref().unwrap_or("")).await?;
    entries.sort_by(|left, right| {
        file_kind_order(left.kind)
            .cmp(&file_kind_order(right.kind))
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Ok(Json(serde_json::json!(WorkspaceDirectoryListing {
        path: relative_path,
        entries,
    })))
}

async fn list_workspace_directory(
    workspace: &StdPath,
    requested: &str,
) -> Result<(String, Vec<WorkspaceFileEntry>), (StatusCode, String)> {
    let (relative, relative_text) = normalize_workspace_path(requested)?;
    let workspace = workspace.to_path_buf();
    let parent = relative_text.clone();
    let entries = tokio::task::spawn_blocking(move || {
        let directory = open_workspace_directory_handle(&workspace, &relative)?;
        read_workspace_directory_handle(&directory, &parent)
    })
    .await
    .map_err(|_| internal_error("Workspace directory listing task failed"))?
    .map_err(io_error)?;
    Ok((relative_text, entries))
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
    let (file, relative_path) = open_workspace_file(&workspace_path, requested).await?;
    let metadata = file.metadata().await.map_err(io_error)?;
    let mut bytes = Vec::with_capacity(metadata.len().min(MAX_FILE_BYTES as u64) as usize);
    file.take((MAX_FILE_BYTES + 1) as u64)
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
    Query(query): Query<WorkspacePathQuery>,
    Path(workspace_id): Path<String>,
) -> Result<Json<WorkspaceDiff>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let workspace_path = match query.path {
        Some(path) => project_directory(&workspace_path, &path)?,
        None => workspace_path,
    };
    collect_workspace_diff(&workspace_path)
        .await
        .map(Json)
        .map_err(internal_error)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct GitQuery {
    path: Option<String>,
    branches: Option<BranchScope>,
    repositories: Option<bool>,
    staged: Option<String>,
    unstaged: Option<String>,
    history: Option<String>,
    commit: Option<String>,
    file: Option<String>,
    original: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum BranchScope {
    Local,
    All,
}

fn git_roots(base: &StdPath) -> anyhow::Result<Vec<String>> {
    let mut pending = vec![PathBuf::new()];
    let mut roots = Vec::new();
    let mut remaining = 20_000;
    while let Some(path) = pending.pop() {
        let handle = open_workspace_directory_handle(base, &path)?;
        let dir = cap_std::fs::Dir::from_std_file(handle);
        if dir.symlink_metadata(".git").is_ok() {
            if crate::confined_git::open_confined_repository(&base.join(&path)).is_ok() {
                anyhow::ensure!(roots.len() < 128, "Too many Git repositories");
                roots.push(path.to_string_lossy().into_owned());
            }
            continue;
        }
        if path.components().count() >= 12 {
            continue;
        }
        for entry in dir.entries()? {
            anyhow::ensure!(remaining > 0, "Git repository scan limit exceeded");
            remaining -= 1;
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.')
                || name.contains('\\')
                || name.chars().any(char::is_control)
                || matches!(
                    name.as_str(),
                    "node_modules" | "target" | "dist" | "build" | "__pycache__"
                )
            {
                continue;
            }
            if entry.file_type()?.is_dir() {
                pending.push(path.join(name));
            }
        }
    }
    roots.sort();
    Ok(roots)
}

fn git_file_diff(root: &StdPath, target: &str, staged: bool) -> anyhow::Result<serde_json::Value> {
    let (path, normalized) =
        normalize_workspace_path(target).map_err(|_| anyhow::anyhow!("Invalid Git path"))?;
    anyhow::ensure!(
        !target.is_empty()
            && normalized == target
            && !target.contains('\\')
            && !target
                .split('/')
                .any(|p| matches!(p, ".praxis" | ".git" | ".verdent-trash")),
        "Invalid Git path"
    );
    let repo = crate::confined_git::open_confined_repository(root)?;
    crate::confined_git::file_diff(&repo, &path, staged, MAX_FILE_BYTES, || {
        use std::io::Read;
        let file = match open_workspace_file_handle(root, &path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take((MAX_FILE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

async fn workspace_git_status(
    State(runtime): State<Arc<PraxisRuntimeHost>>,
    Query(query): Query<GitQuery>,
    Path(workspace_id): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let (_, workspace_path) = runtime_workspace_context(&runtime, &workspace_id).await?;
    project_git_query(workspace_path, query).await
}

pub(super) async fn project_git_query(
    workspace_path: PathBuf,
    query: GitQuery,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let workspace_path = match query.path {
        Some(path) => project_directory(&workspace_path, &path)?,
        None => workspace_path,
    };
    let modes = [
        query.repositories == Some(true),
        query.branches.is_some(),
        query.staged.is_some(),
        query.unstaged.is_some(),
        query.history.is_some(),
        query.commit.is_some(),
    ];
    if modes.into_iter().filter(|enabled| *enabled).count() > 1 {
        return Err(bad_request("Ambiguous Git query"));
    }
    if (query.file.is_some() && query.commit.is_none())
        || (query.original.is_some() && query.file.is_none())
    {
        return Err(bad_request("Missing Git commit or file"));
    }
    if query.history.is_some() || query.commit.is_some() {
        return tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            use crate::confined_git::{history, open_confined_repository};
            let repo = open_confined_repository(&workspace_path)?;
            if let Some(page) = query.history {
                let (limit, offset) = serde_json::from_str(&page)?;
                return history::history(&repo, limit, offset);
            }
            let hash = query.commit.as_deref().unwrap_or_default();
            anyhow::ensure!(hash.len() == 40, "Invalid commit");
            let id = git2::Oid::from_str(hash)?;
            let head = repo.head()?.peel_to_commit()?.id();
            anyhow::ensure!(
                head == id || repo.graph_descendant_of(head, id)?,
                "Commit outside HEAD history"
            );
            history::commit_files(
                &repo,
                hash,
                query.file.as_deref().map(StdPath::new),
                query.original.as_deref().map(StdPath::new),
            )
        })
        .await
        .map_err(internal_error)?
        .map(Json)
        .map_err(|_| bad_request("Git history unavailable"));
    }
    let staged = query.staged.is_some();
    if let Some(target) = query.staged.or(query.unstaged) {
        return tokio::task::spawn_blocking(move || {
            git_file_diff(&workspace_path, &target, staged)
        })
        .await
        .map_err(internal_error)?
        .map(Json)
        .map_err(|_| bad_request("Git file diff unavailable"));
    }
    if query.repositories == Some(true) {
        let roots = tokio::task::spawn_blocking(move || git_roots(&workspace_path))
            .await
            .map_err(internal_error)?
            .map_err(internal_error)?;
        return Ok(Json(serde_json::json!({"repositories": roots})));
    }
    if let Some(scope) = query.branches {
        return crate::acp::praxis_workspace::project_git_branches(
            &workspace_path,
            matches!(scope, BranchScope::All),
        )
        .await
        .map(Json)
        .map_err(internal_error);
    }
    project_git_status(&workspace_path)
        .await
        .map(|status| Json(serde_json::json!(status)))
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
) -> Result<axum::response::Response, (StatusCode, String)> {
    let (server, _) = runtime_workspace_context(&runtime, &workspace_id).await?;
    let workspace_id = WorkspaceId(workspace_id);
    let limit = event_limit(query.limit)?;
    let application = server.runtime_application().await.map_err(internal_error)?;
    application
        .ensure_workspace(&workspace_id)
        .map_err(praxis_error)?;
    use axum::response::IntoResponse;
    let batch = application
        .list_workspace_events(query.after_sequence.map(EventSequence), limit)
        .await
        .map_err(praxis_error)?;
    // Relay forwards the media type but drops Content-Encoding.
    if query.gzip && batch.events.len() > 8 {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        serde_json::to_writer(&mut encoder, &batch).map_err(internal_error)?;
        let body = encoder.finish().map_err(internal_error)?;
        return Ok((
            [(axum::http::header::CONTENT_TYPE, "application/gzip")],
            body,
        )
            .into_response());
    }
    Ok(Json(batch).into_response())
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

pub(super) fn sse_event(event: &WorkspaceEvent) -> Event {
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

fn normalize_workspace_path(requested: &str) -> Result<(PathBuf, String), (StatusCode, String)> {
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
    if is_runtime_private_workspace_path(&normalized) {
        return Err(workspace_resource_forbidden());
    }
    Ok((
        normalized.clone(),
        normalized
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/"),
    ))
}

async fn open_workspace_file(
    workspace: &StdPath,
    requested: &str,
) -> Result<(tokio::fs::File, String), (StatusCode, String)> {
    let (relative, relative_text) = normalize_workspace_path(requested)?;
    if relative.as_os_str().is_empty() {
        return Err(bad_request("file path is required"));
    }
    let workspace = workspace.to_path_buf();
    let file =
        tokio::task::spawn_blocking(move || open_workspace_file_handle(&workspace, &relative))
            .await
            .map_err(|_| internal_error("Workspace file open task failed"))?
            .map_err(io_error)?;
    Ok((tokio::fs::File::from_std(file), relative_text))
}

#[cfg(unix)]
fn open_workspace_file_handle(
    workspace: &StdPath,
    relative: &StdPath,
) -> std::io::Result<std::fs::File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let components = relative
        .components()
        .map(|component| match component {
            Component::Normal(value) => Ok(value),
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Workspace file path is invalid",
            )),
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    let (file_name, ancestors) = components.split_last().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Workspace file path is empty",
        )
    })?;

    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let mut directory = options.open(workspace)?;
    for ancestor in ancestors {
        directory = open_workspace_component(
            &directory,
            ancestor,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )?;
    }

    let name = CString::new(file_name.as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Workspace file path contains a NUL byte",
        )
    })?;
    // SAFETY: `directory` is a live directory descriptor and `name` is a NUL-terminated
    // component owned by this scope. `openat` does not retain the pointer.
    let descriptor = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `descriptor` is a newly owned descriptor after the successful `openat`.
    let file = unsafe { std::fs::File::from_raw_fd(descriptor) };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Workspace file is not an isolated regular file",
        ));
    }
    Ok(file)
}

#[cfg(unix)]
fn open_workspace_directory_handle(
    workspace: &StdPath,
    relative: &StdPath,
) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let mut directory = options.open(workspace)?;
    for component in relative.components() {
        let Component::Normal(component) = component else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Workspace directory path is invalid",
            ));
        };
        directory = open_workspace_component(
            &directory,
            component,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )?;
    }
    Ok(directory)
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn read_workspace_directory_handle(
    directory: &std::fs::File,
    parent: &str,
) -> std::io::Result<Vec<WorkspaceFileEntry>> {
    use std::ffi::{CStr, OsString};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStringExt;

    // SAFETY: `directory` is live and `fcntl` only duplicates its descriptor. CLOEXEC
    // prevents the enumeration handle from leaking into a spawned Provider process.
    let duplicate = unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if duplicate < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `duplicate` is an owned directory descriptor. A successful `fdopendir`
    // transfers ownership to the returned DIR stream.
    let stream = unsafe { libc::fdopendir(duplicate) };
    if stream.is_null() {
        // SAFETY: ownership was not transferred when `fdopendir` returned null.
        unsafe { libc::close(duplicate) };
        return Err(std::io::Error::last_os_error());
    }
    struct DirectoryStream(*mut libc::DIR);
    impl Drop for DirectoryStream {
        fn drop(&mut self) {
            // SAFETY: this wrapper exclusively owns the non-null DIR stream.
            unsafe { libc::closedir(self.0) };
        }
    }
    let stream = DirectoryStream(stream);
    let mut entries = Vec::new();
    loop {
        clear_directory_errno();
        // SAFETY: the stream remains live for this loop and is not used concurrently.
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            let error = directory_errno();
            if error == 0 {
                break;
            }
            return Err(std::io::Error::from_raw_os_error(error));
        }
        // SAFETY: a successful `readdir` returns a live dirent whose `d_name` is
        // NUL-terminated until the next call. The bytes are copied before then.
        let name_bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if matches!(name_bytes, b"." | b"..") {
            continue;
        }
        let name = OsString::from_vec(name_bytes.to_vec());
        if !workspace_entry_is_public(parent, &name) {
            continue;
        }
        if entries.len() == MAX_DIRECTORY_ENTRIES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                "Workspace directory entry limit exceeded",
            ));
        }
        // SAFETY: every bit pattern is valid as the initial output buffer for `stat`.
        let mut metadata: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: the directory descriptor and dirent are live, and `metadata` points
        // to writable storage. AT_SYMLINK_NOFOLLOW prevents target traversal.
        let result = unsafe {
            libc::fstatat(
                directory.as_raw_fd(),
                (*entry).d_name.as_ptr(),
                &mut metadata,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let kind = match metadata.st_mode & libc::S_IFMT {
            libc::S_IFDIR => WorkspaceFileKind::Directory,
            libc::S_IFLNK => WorkspaceFileKind::Symlink,
            _ => WorkspaceFileKind::File,
        };
        let name = name.into_string().map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Workspace entry name is not valid UTF-8",
            )
        })?;
        let path = if parent.is_empty() {
            name.clone()
        } else {
            format!("{parent}/{name}")
        };
        entries.push(WorkspaceFileEntry {
            path,
            name,
            kind,
            size_bytes: u64::try_from(metadata.st_size).unwrap_or_default(),
            modified_at: None,
        });
    }
    Ok(entries)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn clear_directory_errno() {
    // SAFETY: libc exposes the calling thread's errno slot through this pointer.
    unsafe { *libc::__errno_location() = 0 };
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn directory_errno() -> libc::c_int {
    // SAFETY: libc exposes the calling thread's errno slot through this pointer.
    unsafe { *libc::__errno_location() }
}

#[cfg(target_vendor = "apple")]
fn clear_directory_errno() {
    // SAFETY: libc exposes the calling thread's errno slot through this pointer.
    unsafe { *libc::__error() = 0 };
}

#[cfg(target_vendor = "apple")]
fn directory_errno() -> libc::c_int {
    // SAFETY: libc exposes the calling thread's errno slot through this pointer.
    unsafe { *libc::__error() }
}

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))
))]
fn read_workspace_directory_handle(
    _directory: &std::fs::File,
    _parent: &str,
) -> std::io::Result<Vec<WorkspaceFileEntry>> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Workspace directory access requires descriptor-relative enumeration",
    ))
}

#[cfg(unix)]
fn open_workspace_component(
    directory: &std::fs::File,
    name: &std::ffi::OsStr,
    flags: libc::c_int,
) -> std::io::Result<std::fs::File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    let name = CString::new(name.as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Workspace file path contains a NUL byte",
        )
    })?;
    // SAFETY: `directory` is live and `name` is a NUL-terminated component owned by
    // this scope. `openat` does not retain the pointer.
    let descriptor = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `descriptor` is newly owned after the successful `openat`.
    Ok(unsafe { std::fs::File::from_raw_fd(descriptor) })
}

#[cfg(not(unix))]
fn open_workspace_file_handle(
    _workspace: &StdPath,
    _relative: &StdPath,
) -> std::io::Result<std::fs::File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Workspace file access requires handle-relative confinement",
    ))
}

#[cfg(not(unix))]
fn open_workspace_directory_handle(
    _workspace: &StdPath,
    _relative: &StdPath,
) -> std::io::Result<std::fs::File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Workspace directory access requires handle-relative confinement",
    ))
}

#[cfg(not(unix))]
fn read_workspace_directory_handle(
    _directory: &std::fs::File,
    _parent: &str,
) -> std::io::Result<Vec<WorkspaceFileEntry>> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Workspace directory access requires handle-relative confinement",
    ))
}

fn is_runtime_private_workspace_path(path: &StdPath) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Normal(component))
            if component == std::ffi::OsStr::new(RUNTIME_PRIVATE_WORKSPACE_DIRECTORY)
    )
}

fn workspace_entry_is_public(parent: &str, name: &std::ffi::OsStr) -> bool {
    !parent.is_empty() || name != std::ffi::OsStr::new(RUNTIME_PRIVATE_WORKSPACE_DIRECTORY)
}

fn workspace_resource_forbidden() -> (StatusCode, String) {
    (
        StatusCode::FORBIDDEN,
        "Workspace resource access was denied".to_string(),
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
    #[cfg(unix)]
    let rejected_path_shape = matches!(
        error.raw_os_error(),
        Some(libc::ELOOP) | Some(libc::ENOTDIR)
    );
    #[cfg(not(unix))]
    let rejected_path_shape = false;
    let status = if rejected_path_shape {
        StatusCode::FORBIDDEN
    } else {
        match error.kind() {
            std::io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
            std::io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
            std::io::ErrorKind::FileTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        }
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

    match error.code {
        ErrorCode::InvalidParams | ErrorCode::InvalidRequest => (
            StatusCode::BAD_REQUEST,
            "Runtime rejected the request".to_owned(),
        ),
        ErrorCode::ResourceNotFound => (
            StatusCode::NOT_FOUND,
            "Runtime resource was not found".to_owned(),
        ),
        ErrorCode::AuthRequired => (
            StatusCode::UNAUTHORIZED,
            "Runtime authentication is required".to_owned(),
        ),
        ErrorCode::RequestCancelled => (
            StatusCode::CONFLICT,
            "Runtime request was cancelled".to_owned(),
        ),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Runtime request failed".to_owned(),
        ),
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn git_file_diff_is_confined_and_distinguishes_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let repo = git2::Repository::init(root).unwrap();
        let file = root.join("test.txt");
        std::fs::write(&file, "index").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("test.txt")).unwrap();
        index.write().unwrap();
        std::fs::write(&file, "worktree").unwrap();
        let diff = |name, staged| super::git_file_diff(root, name, staged);
        let staged = diff("test.txt", true).unwrap();
        assert_eq!(staged["before"], "");
        assert_eq!(staged["after"], "index");
        let current = diff("test.txt", false).unwrap();
        assert_eq!(current["before"], "index");
        assert_eq!(current["after"], "worktree");
        std::os::unix::fs::symlink(&file, root.join("link")).unwrap();
        std::fs::hard_link(&file, root.join("alias")).unwrap();
        for path in [
            "link",
            "alias",
            ".git/config",
            "../x",
            ".praxis/key",
            "dir/.git/config",
            "/etc/passwd",
        ] {
            assert!(diff(path, false).is_err());
        }
        std::fs::remove_file(file).unwrap();
        assert_eq!(diff("test.txt", false).unwrap()["after"], "");
        std::fs::write(root.join("binary"), [0, 1]).unwrap();
        assert_eq!(diff("binary", false).unwrap()["isBinary"], true);
        std::fs::write(root.join("big"), vec![1; super::MAX_FILE_BYTES + 1]).unwrap();
        assert!(diff("big", false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn git_roots_stays_inside_project() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        for dir in [
            "project/子目录/repo",
            "project/子目录/repo/inner",
            "project/.praxis/private",
            "project/build/output",
            "outside",
        ] {
            git2::Repository::init(tmp.path().join(dir)).unwrap();
        }
        std::os::unix::fs::symlink(tmp.path().join("outside"), root.join("linked")).unwrap();
        assert_eq!(super::git_roots(&root).unwrap(), ["子目录/repo"]);
        git2::Repository::init(&root).unwrap();
        assert_eq!(super::git_roots(&root).unwrap(), [""]);
    }

    use super::*;

    #[test]
    fn oauth_callback_accepts_only_canonical_authorization_code_response() {
        let callback = validate_coding_agent_oauth_callback(
            "code=code%2Bvalue&state=state-1&iss=https%3A%2F%2Fauth.openai.com",
        )
        .unwrap();

        assert_eq!(callback.state, "state-1");
        assert_eq!(
            callback.forwarded_query,
            "code=code%2Bvalue&state=state-1&iss=https%3A%2F%2Fauth.openai.com"
        );
    }

    #[test]
    fn oauth_callback_rejects_ambiguous_or_token_bearing_parameters() {
        for query in [
            "code=secret&state=state-1&%73tate=state-2",
            "code=secret&state=state-1&access_token=token",
            "code=secret&error=access_denied&state=state-1",
            "code=secret&state=state-1&iss=https%3A%2F%2Fattacker.example",
            "code=secret&state=state-1&unknown=value",
            "code=secret&state=%0Astate-1",
            "code=secret&state=state-1%",
        ] {
            assert!(
                validate_coding_agent_oauth_callback(query).is_err(),
                "query must be rejected without being reflected"
            );
        }
    }

    #[test]
    fn oauth_callback_redacts_provider_error_detail_before_forwarding() {
        let callback = validate_coding_agent_oauth_callback(
            "error=access_denied&error_description=provider%20detail&state=state-1",
        )
        .unwrap();

        assert_eq!(callback.state, "state-1");
        assert_eq!(
            callback.forwarded_query,
            "error=access_denied&state=state-1"
        );
        assert!(!callback.forwarded_query.contains("provider"));
    }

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
    fn admission_failure_is_retryable_redacted_service_unavailable() {
        let error = agent_client_protocol::Error::internal_error().data(serde_json::json!({
            "code": "admission_unavailable",
            "message": "service-token=must-not-cross-the-runtime-boundary"
        }));

        let (status, Json(response)) = conversation_praxis_error(error);

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.code, RuntimeErrorCode::AdmissionUnavailable);
        assert!(response.retryable);
        assert!(!response.message.contains("service-token"));
    }

    #[test]
    fn non_conversation_error_does_not_reflect_upstream_detail() {
        let error = agent_client_protocol::Error::invalid_params().data(serde_json::json!({
            "message": "service-token=must-not-cross-the-runtime-boundary"
        }));

        let (status, detail) = praxis_error(error);

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(detail, "Runtime rejected the request");
        assert!(!detail.contains("service-token"));
    }

    #[cfg(unix)]
    #[test]
    fn directory_access_project_rechecks_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("工程")).unwrap();
        std::os::unix::fs::symlink(root.join("工程"), root.join("alias")).unwrap();
        assert!(super::project_directory(root, "工程").is_ok());
        for path in ["", "..", "/tmp", "alias", ".praxis", ".git", "工程/.."] {
            assert!(super::project_directory(root, path).is_err());
        }
    }

    #[test]
    fn workspace_paths_reject_runtime_state() {
        let public = normalize_workspace_path("source.rs").unwrap();
        assert_eq!(public.1, "source.rs");

        let direct = normalize_workspace_path(".praxis/state.db").unwrap_err();
        assert_eq!(direct.0, StatusCode::FORBIDDEN);
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[tokio::test]
    async fn workspace_directory_listing_hides_runtime_state_and_does_not_follow_links() {
        let workspace = tempfile::tempdir().unwrap();
        let private = workspace.path().join(RUNTIME_PRIVATE_WORKSPACE_DIRECTORY);
        std::fs::create_dir(&private).unwrap();
        std::fs::write(private.join("state.db"), b"private").unwrap();
        std::fs::write(workspace.path().join("source.rs"), b"public").unwrap();
        std::os::unix::fs::symlink(&private, workspace.path().join("state-alias")).unwrap();

        let (path, entries) = list_workspace_directory(workspace.path(), "")
            .await
            .unwrap();
        assert!(path.is_empty());
        assert!(!entries.iter().any(|entry| entry.name == ".praxis"));
        assert!(entries.iter().any(|entry| {
            entry.name == "state-alias" && entry.kind == WorkspaceFileKind::Symlink
        }));

        let alias = list_workspace_directory(workspace.path(), "state-alias")
            .await
            .unwrap_err();
        assert_eq!(alias.0, StatusCode::FORBIDDEN);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn workspace_file_open_rejects_symbolic_and_hard_link_aliases() {
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace.path().join("source.rs");
        std::fs::write(&source, b"public").unwrap();
        std::os::unix::fs::symlink(&source, workspace.path().join("symbolic.rs")).unwrap();
        std::fs::hard_link(&source, workspace.path().join("hard.rs")).unwrap();

        for path in ["symbolic.rs", "hard.rs"] {
            let error = open_workspace_file(workspace.path(), path)
                .await
                .unwrap_err();
            assert_eq!(error.0, StatusCode::FORBIDDEN);
        }
    }

    #[test]
    fn workspace_root_listing_hides_runtime_state_only() {
        assert!(!workspace_entry_is_public(
            "",
            std::ffi::OsStr::new(".praxis")
        ));
        assert!(workspace_entry_is_public(
            "",
            std::ffi::OsStr::new("source")
        ));
        assert!(workspace_entry_is_public(
            "nested",
            std::ffi::OsStr::new(".praxis")
        ));
    }

    #[test]
    fn runtime_transport_exposes_no_unsandboxed_shell_route() {
        let production_source = include_str!("praxis.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();

        assert!(!production_source.contains("/terminal"));
        assert!(!production_source.contains("Command::new(\"sh\")"));
    }

    #[test]
    fn runtime_monitoring_routes_are_mounted_behind_activity_auth() {
        let production_source = include_str!("praxis.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();

        assert!(production_source.contains("DESCRIPTOR_PATH"));
        assert!(production_source.contains("SNAPSHOT_PATH"));
        assert!(production_source.contains("METRICS_PATH"));
        assert!(production_source.contains("auth::check_activity_token"));
    }
}
