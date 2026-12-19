pub mod checkpoint;
mod files;
#[cfg(feature = "acp-http")]
pub(crate) use files::search;
mod claude_session;
pub mod cli_discovery;
mod cli_images;
pub(crate) mod cli_models;
mod cli_skills;
pub mod codex_runner;
mod codex_session;
mod deck_skills;
mod history;
mod mcp;
mod personal_rules;
mod picked;
pub mod project_inspector;
mod subagents;
mod web;

use axum::{
    extract::{Path as AxumPath, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use cli_discovery::{discover_agents, is_inside_any_project, LocalAgentStatus};
use codex_runner::{
    kill_process_tree, load_authorized_skills, now_unix_secs, run_native_codex_exec_tracked,
    LocalDeviceGrant, LocalProjectRegistry, LocalTaskRecord, LocalTaskStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf, sync::Arc};
use tokio::{
    net::TcpListener,
    sync::{Mutex, Notify},
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct LocalServiceConfig {
    pub port: u16,
    pub bearer_token: String,
    pub data_dir: PathBuf,
    pub initial_grant: Option<LocalDeviceGrant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAuditEntry {
    pub timestamp_unix: u64,
    pub action: String,
    pub decision: String,
    pub tenant_id: Option<String>,
    pub user_id: Option<String>,
    pub device_id: Option<String>,
    pub project_dir: Option<String>,
    pub detail: String,
}

struct LocalServiceInner {
    mcp_calls: mcp::Approvals,
    bearer_token: String,
    data_dir: PathBuf,
    grant: Option<LocalDeviceGrant>,
    projects: LocalProjectRegistry,
    picked: std::collections::BTreeSet<PathBuf>,
    confirmed_mcp_servers: BTreeMap<PathBuf, Vec<String>>,
    project_locks: BTreeMap<PathBuf, Arc<Mutex<()>>>,
    background_worker_enabled: bool,
    background_worker_task: Option<tokio::task::JoinHandle<()>>,
    custom_cli_paths: BTreeMap<String, PathBuf>,
    selected_cli_paths: BTreeMap<String, PathBuf>,
    tasks: BTreeMap<String, LocalTaskRecord>,
    idempotency_index: BTreeMap<String, String>,
    audit_log: Vec<LocalAuditEntry>,
    shutdown: Arc<Notify>,
}

#[derive(Clone)]
pub struct LocalServiceState {
    policy_access: Arc<tokio::sync::RwLock<()>>,
    inner: Arc<Mutex<LocalServiceInner>>,
    running_pids: Arc<std::sync::Mutex<BTreeMap<String, u32>>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedAgentSelection {
    custom_cli_paths: BTreeMap<String, PathBuf>,
    selected_cli_paths: BTreeMap<String, PathBuf>,
}

fn load_persisted_agent_selection(data_dir: &std::path::Path) -> PersistedAgentSelection {
    std::fs::read_to_string(data_dir.join("selected-agents.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_persisted_agent_selection(
    data_dir: &std::path::Path,
    custom: &BTreeMap<String, PathBuf>,
    selected: &BTreeMap<String, PathBuf>,
) {
    let _ = std::fs::create_dir_all(data_dir);
    let payload = PersistedAgentSelection {
        custom_cli_paths: custom.clone(),
        selected_cli_paths: selected.clone(),
    };
    if let Ok(raw) = serde_json::to_vec_pretty(&payload) {
        let _ = std::fs::write(data_dir.join("selected-agents.json"), raw);
    }
}

impl LocalServiceState {
    pub fn new(cfg: LocalServiceConfig, shutdown: Arc<Notify>) -> Self {
        let persisted = load_persisted_agent_selection(&cfg.data_dir);
        Self {
            policy_access: Default::default(),
            inner: Arc::new(Mutex::new(LocalServiceInner {
                mcp_calls: mcp::Approvals::new(cfg.port),
                bearer_token: cfg.bearer_token,
                data_dir: cfg.data_dir,
                grant: cfg.initial_grant,
                projects: LocalProjectRegistry::default(),
                picked: Default::default(),
                confirmed_mcp_servers: BTreeMap::new(),
                project_locks: BTreeMap::new(),
                background_worker_enabled: false,
                background_worker_task: None,
                custom_cli_paths: persisted.custom_cli_paths,
                selected_cli_paths: persisted.selected_cli_paths,
                tasks: BTreeMap::new(),
                idempotency_index: BTreeMap::new(),
                audit_log: Vec::new(),
                shutdown,
            })),
            running_pids: Arc::new(std::sync::Mutex::new(BTreeMap::new())),
        }
    }
}

fn push_audit(
    inner: &mut LocalServiceInner,
    action: &str,
    decision: &str,
    project_dir: Option<&str>,
    detail: impl Into<String>,
) {
    let (tenant_id, user_id, device_id) = match &inner.grant {
        Some(g) => (
            Some(g.tenant_id.clone()),
            Some(g.user_id.clone()),
            Some(g.device_id.clone()),
        ),
        None => (None, None, None),
    };
    inner.audit_log.push(LocalAuditEntry {
        timestamp_unix: now_unix_secs(),
        action: action.into(),
        decision: decision.into(),
        tenant_id,
        user_id,
        device_id,
        project_dir: project_dir.map(ToOwned::to_owned),
        detail: detail.into(),
    });
    if inner.audit_log.len() > 200 {
        let drop_n = inner.audit_log.len() - 200;
        inner.audit_log.drain(0..drop_n);
    }
}

fn check_bearer(headers: &HeaderMap, expected: &str) -> Result<(), (StatusCode, Json<Value>)> {
    let auth = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let presented = auth.strip_prefix("Bearer ").unwrap_or("");
    if expected.is_empty() || presented != expected {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "仅允许本机已授权调用方访问 Praxis Code 服务" })),
        ));
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: String,
    pub service: String,
    pub version: String,
    pub pid: u32,
    pub os: String,
    pub arch: String,
    pub capabilities: Vec<String>,
    pub bound_tenant_id: Option<String>,
    pub bound_user_id: Option<String>,
    pub bound_device_id: Option<String>,
}

async fn handle_health(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
) -> Result<Json<HealthResponse>, (StatusCode, Json<Value>)> {
    let guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let (tenant, user, device) = match &guard.grant {
        Some(g) if !g.revoked => (
            Some(g.tenant_id.clone()),
            Some(g.user_id.clone()),
            Some(g.device_id.clone()),
        ),
        _ => (None, None, None),
    };
    Ok(Json(HealthResponse {
        status: "ok".into(),
        service: "praxis-code-local".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        pid: std::process::id(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        capabilities: vec![
            "local-native".into(),
            "codex-exec".into(),
            "project-boundary".into(),
            "account-skill-isolation".into(),
        ],
        bound_tenant_id: tenant,
        bound_user_id: user,
        bound_device_id: device,
    }))
}

async fn handle_list_agents(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
) -> Result<Json<Vec<LocalAgentStatus>>, (StatusCode, Json<Value>)> {
    let guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let authorized = guard
        .grant
        .as_ref()
        .is_some_and(|g| g.validate_active(now_unix_secs()).is_ok());
    let agents = discover_agents(
        &guard.custom_cli_paths,
        &guard.selected_cli_paths,
        &guard.projects.list(),
        &[],
        authorized,
        true,
    );
    Ok(Json(agents))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectAgentRequest {
    agent_id: String,
    executable_path: String,
    #[serde(default)]
    is_custom: bool,
}

async fn handle_select_agent(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<SelectAgentRequest>,
) -> Result<Json<Vec<LocalAgentStatus>>, (StatusCode, Json<Value>)> {
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let path = PathBuf::from(req.executable_path.trim());
    if is_inside_any_project(&path, &guard.projects.list()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "禁止选择项目目录内的同名可执行文件" })),
        ));
    }
    let (exec, _) = cli_discovery::is_executable_file(&path);
    if !exec {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "指定的 CLI 路径不存在或不可执行" })),
        ));
    }
    let resolved = std::fs::canonicalize(&path).unwrap_or(path);
    if req.is_custom {
        guard
            .custom_cli_paths
            .insert(req.agent_id.clone(), resolved.clone());
    }
    guard.selected_cli_paths.insert(req.agent_id, resolved);
    save_persisted_agent_selection(
        &guard.data_dir,
        &guard.custom_cli_paths,
        &guard.selected_cli_paths,
    );
    let authorized = guard
        .grant
        .as_ref()
        .is_some_and(|g| g.validate_active(now_unix_secs()).is_ok());
    let agents = discover_agents(
        &guard.custom_cli_paths,
        &guard.selected_cli_paths,
        &guard.projects.list(),
        &[],
        authorized,
        true,
    );
    Ok(Json(agents))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthorizeProjectRequest {
    project_dir: String,
}

async fn handle_default_project(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let grant = guard
        .grant
        .as_ref()
        .filter(|g| g.validate_active(now_unix_secs()).is_ok())
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error":"本机授权已失效"})),
            )
        })?;
    let scope = json!([grant.tenant_id, grant.user_id]).to_string();
    let dir = guard.data_dir.join(format!(
        "workspace-{}",
        blake3::hash(scope.as_bytes()).to_hex()
    ));
    let fail = || {
        (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"无法安全打开默认工作区"})),
        )
    };
    if !dir.exists() {
        std::fs::create_dir(&dir).map_err(|_| fail())?;
    }
    if dir
        .symlink_metadata()
        .map_err(|_| fail())?
        .file_type()
        .is_symlink()
    {
        return Err(fail());
    }
    let project = guard.projects.authorize(&dir).map_err(|_| fail())?;
    Ok(Json(json!({"authorizedDir": project})))
}

async fn handle_authorize_project(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<AuthorizeProjectRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let canonical = guard
        .projects
        .authorize(&PathBuf::from(req.project_dir.trim()))
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let skills = guard.grant.as_ref().map(|g| {
        json!({
            "personalSkillsDir": g.personal_skills_dir(&guard.data_dir),
            "projectSkillsDir": canonical.join(".agents").join("skills"),
        })
    });
    Ok(Json(json!({
        "authorizedDir": canonical,
        "projects": guard.projects.list(),
        "skills": skills,
    })))
}

async fn handle_list_projects(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    Ok(Json(json!({ "projects": guard.projects.list() })))
}

async fn handle_revoke_project(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<AuthorizeProjectRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let removed = guard
        .projects
        .revoke(&PathBuf::from(req.project_dir.trim()));
    Ok(Json(json!({
        "revoked": removed,
        "projects": guard.projects.list(),
    })))
}

async fn handle_inspect_project(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<AuthorizeProjectRequest>,
) -> Result<Json<project_inspector::ProjectInspectionReport>, (StatusCode, Json<Value>)> {
    let guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let canonical = guard
        .projects
        .verify_authorized_root(&PathBuf::from(req.project_dir.trim()))
        .map_err(|e| (StatusCode::FORBIDDEN, Json(json!({ "error": e }))))?;
    Ok(Json(project_inspector::inspect_project(&canonical)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloneProjectRequest {
    repo_url: String,
    dest_dir: String,
    #[serde(default)]
    git_bearer_token: Option<String>,
}

async fn handle_clone_project(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<CloneProjectRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    {
        let guard = state.inner.lock().await;
        check_bearer(&headers, &guard.bearer_token)?;
    }
    let url = req.repo_url.clone();
    let dest = PathBuf::from(req.dest_dir.trim());
    let bearer = req.git_bearer_token.clone();
    let cloned = tokio::task::spawn_blocking(move || {
        project_inspector::safe_clone_repository_with_auth(&url, &dest, bearer.as_deref())
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("克隆线程异常：{e}") })),
        )
    })?
    .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;

    let mut guard = state.inner.lock().await;
    let canonical = guard
        .projects
        .authorize(&cloned)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    Ok(Json(json!({
        "authorizedDir": canonical,
        "projects": guard.projects.list(),
    })))
}

async fn handle_update_grant(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(grant): Json<LocalDeviceGrant>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let _write = state.policy_access.write().await;
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    // Switching account or revoking clears in-memory tasks AND authorized project roots
    // so sessions, projects, and Skills never mix across accounts (B09c).
    let switched = guard
        .grant
        .as_ref()
        .is_some_and(|old| old.tenant_id != grant.tenant_id || old.user_id != grant.user_id);
    if switched || grant.revoked {
        guard.tasks.clear();
        guard.idempotency_index.clear();
        guard.projects = LocalProjectRegistry::default();
        guard.picked.clear();
        guard.confirmed_mcp_servers.clear();
        guard.project_locks.clear();
        guard.background_worker_enabled = false;
        if let Some(handle) = guard.background_worker_task.take() {
            handle.abort();
        }
    }
    let personal_skills = grant.personal_skills_dir(&guard.data_dir);
    let detail = if grant.revoked {
        "device grant revoked"
    } else if switched {
        "switched enterprise account; cleared previous projects and tasks"
    } else {
        "updated device grant"
    };
    guard.grant = Some(grant);
    push_audit(&mut guard, "policy.update", "allow", None, detail);
    Ok(Json(json!({
        "updated": true,
        "switchedAccount": switched,
        "personalSkillsDir": personal_skills,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifyPathRequest {
    project_dir: String,
    target_path: String,
}

async fn handle_verify_project_path(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<VerifyPathRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    match guard.projects.resolve_contained(
        &PathBuf::from(req.project_dir.trim()),
        &PathBuf::from(req.target_path.trim()),
    ) {
        Ok(resolved) => Ok(Json(json!({
            "allowed": true,
            "resolvedPath": resolved,
        }))),
        Err(err) => {
            push_audit(
                &mut guard,
                "project.verify_path",
                "deny",
                Some(req.project_dir.trim()),
                format!("blocked path `{}`: {err}", req.target_path.trim()),
            );
            Err((StatusCode::FORBIDDEN, Json(json!({ "error": err }))))
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListSkillsRequest {
    detail: Option<String>,
    agent: Option<cli_skills::Agent>,
    #[serde(default)]
    project_dir: Option<String>,
}

async fn handle_list_skills(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<ListSkillsRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let grant = guard.grant.as_ref().ok_or_else(|| {
        (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "缺少企业设备授权，无法加载 Skill 与插件权限" })),
        )
    })?;
    let auth_project = match req
        .project_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(dir) => Some(
            guard
                .projects
                .verify_authorized_root(&PathBuf::from(dir))
                .map_err(|e| (StatusCode::FORBIDDEN, Json(json!({ "error": e }))))?,
        ),
        None => None,
    };
    if let Some(agent) = req.agent {
        grant
            .validate_active(now_unix_secs())
            .map_err(|e| (StatusCode::FORBIDDEN, Json(json!({ "error": e }))))?;
        let approved = grant.approved_plugins.clone();
        let packages = deck_skills::root(&guard.data_dir, grant);
        drop(guard);
        let skills = tokio::task::spawn_blocking(move || {
            cli_skills::catalog_with_packages(
                agent,
                auth_project.as_deref(),
                &approved,
                req.detail.as_deref(),
                &packages,
            )
        })
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"无法读取本机 Skill"})),
            )
        })?;
        return Ok(Json(json!({"skills": skills})));
    }
    let skills = load_authorized_skills(&guard.data_dir, grant, auth_project.as_deref())
        .map_err(|e| (StatusCode::FORBIDDEN, Json(json!({ "error": e }))))?;
    Ok(Json(json!({
        "personalSkillsDir": grant.personal_skills_dir(&guard.data_dir),
        "authorizedModelRoutes": grant.authorized_model_routes,
        "approvedPlugins": grant.approved_plugins,
        "skills": skills,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmMcpServersRequest {
    project_dir: String,
    server_names: Vec<String>,
}

async fn handle_confirm_mcp_servers(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<ConfirmMcpServersRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let canonical = guard
        .projects
        .verify_authorized_root(&PathBuf::from(req.project_dir.trim()))
        .map_err(|e| (StatusCode::FORBIDDEN, Json(json!({ "error": e }))))?;
    let cleaned: Vec<String> = req
        .server_names
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    guard
        .confirmed_mcp_servers
        .insert(canonical.clone(), cleaned.clone());
    push_audit(
        &mut guard,
        "mcp.confirm",
        "allow",
        Some(&canonical.to_string_lossy()),
        format!("confirmed {} MCP server(s)", cleaned.len()),
    );
    Ok(Json(json!({
        "projectDir": canonical,
        "confirmedServers": cleaned,
    })))
}

async fn handle_list_task_events(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    AxumPath((task_id, after_seq)): AxumPath<(String, usize)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let rec = guard.tasks.get(&task_id).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "任务不存在" })),
        )
    })?;
    let events: Vec<Value> = rec
        .events
        .iter()
        .enumerate()
        .skip(after_seq)
        .map(|(idx, line)| json!({ "seq": idx + 1, "line": line }))
        .collect();
    Ok(Json(json!({
        "taskId": rec.task_id,
        "status": rec.status,
        "stopReason": rec.stop_reason,
        "events": events,
        "approval": guard.mcp_calls.pending(&task_id, guard.grant.as_ref()),
    })))
}

async fn handle_list_audit(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    Ok(Json(json!({ "entries": guard.audit_log })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubmitTaskRequest {
    fork_task_id: Option<String>,
    #[serde(default)]
    cli_options: cli_models::Options,
    commit_message_repo: Option<std::path::PathBuf>,
    #[serde(default)]
    stream: bool,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
    agent_id: String,
    project_dir: String,
    prompt: String,
    #[serde(default)]
    model_route: Option<String>,
    #[serde(default)]
    reject_dirty_worktree: bool,
    #[serde(default)]
    target_paths: Vec<String>,
    #[serde(default)]
    requires_tool_approval: bool,
    #[serde(default)]
    approval_id: Option<String>,
}

async fn verify_remote_control_admission(
    control_url: &str,
    bearer: Option<&str>,
    grant_id: &str,
    device_id: &str,
    project_path: &str,
    model_route: Option<&str>,
) -> Result<(), (bool, String)> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|e| (false, format!("无法初始化 Control 准入客户端：{e}")))?;
    let url = format!(
        "{}/api/code/v1/personal-devices/grants/verify",
        control_url.trim_end_matches('/')
    );
    let mut builder = client.post(&url).json(&json!({
        "grantId": grant_id,
        "deviceId": device_id,
        "projectPath": project_path,
        "modelRoute": model_route.unwrap_or(""),
    }));
    if let Some(tok) = bearer.filter(|s| !s.trim().is_empty()) {
        builder = builder.header("authorization", format!("Bearer {}", tok.trim()));
    }
    let resp = builder
        .send()
        .await
        .map_err(|e| (false, format!("Control 准入校验不可达：{e}")))?;
    if resp.status().is_success() {
        if resp
            .json::<Value>()
            .await
            .is_ok_and(|v| v["authorized"] == true)
        {
            return Ok(());
        }
        return Err((false, "Control 未确认设备授权".into()));
    }
    let body = resp.text().await.unwrap_or_default();
    let revoked = body.contains("device_grant_revoked") || body.contains("device_grant_expired");
    Err((revoked, format!("Control 拒绝本次任务准入：{body}")))
}

fn prompt_contains_blocked_secret(prompt: &str) -> Option<&'static str> {
    let checks: &[(&str, &str)] = &[
        ("-----BEGIN ", "检测到私钥明文，Guard 已拦截本次消息"),
        ("AKIA", "检测到疑似云访问密钥（AKIA），Guard 已拦截本次消息"),
        ("ghp_", "检测到疑似 GitHub 访问令牌，Guard 已拦截本次消息"),
        ("sk-ant-", "检测到疑似模型私钥明文，Guard 已拦截本次消息"),
    ];
    for (needle, reason) in checks {
        if prompt.contains(needle) {
            return Some(reason);
        }
    }
    None
}

async fn handle_submit_task(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(mut req): Json<SubmitTaskRequest>,
) -> Result<Json<LocalTaskRecord>, (StatusCode, Json<Value>)> {
    let (
        codex_path,
        canonical_project,
        project_lock,
        route,
        task_id,
        session_id,
        remote_check,
        task_prompt,
        owner,
    ) = {
        let mut guard = state.inner.lock().await;
        check_bearer(&headers, &guard.bearer_token)?;

        // 1. Idempotency: reconnect with same key returns existing task without re-executing (B07d).
        if let Some(key) = req
            .idempotency_key
            .as_deref()
            .filter(|k| !k.trim().is_empty())
        {
            if let Some(existing_id) = guard.idempotency_index.get(key) {
                if let Some(existing) = guard.tasks.get(existing_id) {
                    return Ok(Json(existing.clone()));
                }
            }
        }

        if let Some(guard_err) = prompt_contains_blocked_secret(&req.prompt) {
            push_audit(
                &mut guard,
                "task.guard_admission",
                "deny",
                Some(req.project_dir.trim()),
                guard_err,
            );
            return Err((StatusCode::FORBIDDEN, Json(json!({ "error": guard_err }))));
        }

        // 2. Enterprise authorization, route, and tool approval check (B09a/B09b).
        let grant = guard.grant.clone().ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "缺少企业本机设备授权，无法执行任务" })),
            )
        })?;
        if let Err(e) = grant.validate_active(now_unix_secs()) {
            push_audit(
                &mut guard,
                "task.submit",
                "deny",
                Some(req.project_dir.trim()),
                &e,
            );
            return Err((StatusCode::FORBIDDEN, Json(json!({ "error": e }))));
        }
        if req.fork_task_id.is_some()
            && ((req.agent_id == "codex" && req.cli_options.approval_mode.is_none())
                || req.commit_message_repo.is_some())
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"此客户端不支持从指定消息复制任务"})),
            ));
        }
        if req.cli_options.images.len() > 10
            || (req.commit_message_repo.is_some() && !req.cli_options.images.is_empty())
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"图片数量过多或任务不支持图片"})),
            ));
        }
        if (req.cli_options.review
            && (req.fork_task_id.is_some() || req.commit_message_repo.is_some()))
            || (req.cli_options.approval_mode.is_some() && req.agent_id != "codex")
            || !req.cli_options.validate()
            || (req.cli_options.model.is_some() && req.model_route.is_some())
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"无效的 CLI 模型选择"})),
            ));
        }
        let route = match req
            .model_route
            .as_deref()
            .map(|r| grant.validate_route(Some(r)))
            .transpose()
            .map(Option::flatten)
        {
            Ok(r) => r,
            Err(e) => {
                push_audit(
                    &mut guard,
                    "task.submit",
                    "deny",
                    Some(req.project_dir.trim()),
                    &e,
                );
                return Err((StatusCode::FORBIDDEN, Json(json!({ "error": e }))));
            }
        };
        if grant.require_tool_approval
            && req.requires_tool_approval
            && req
                .approval_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            let msg = "当前企业策略要求高风险工具操作必须先获得审批（缺少 approvalId）";
            push_audit(
                &mut guard,
                "task.submit",
                "deny",
                Some(req.project_dir.trim()),
                msg,
            );
            return Err((StatusCode::FORBIDDEN, Json(json!({ "error": msg }))));
        }

        // 3. Project boundary & target-path symlink escape check (B08) + serial write lock (J06).
        let canonical_project = match guard
            .projects
            .verify_authorized_root(&PathBuf::from(req.project_dir.trim()))
        {
            Ok(p) => p,
            Err(e) => {
                push_audit(
                    &mut guard,
                    "task.submit",
                    "deny",
                    Some(req.project_dir.trim()),
                    &e,
                );
                return Err((StatusCode::FORBIDDEN, Json(json!({ "error": e }))));
            }
        };
        for target in &req.target_paths {
            if let Err(e) = guard
                .projects
                .resolve_contained(&canonical_project, &PathBuf::from(target.trim()))
            {
                push_audit(
                    &mut guard,
                    "task.submit",
                    "deny",
                    Some(req.project_dir.trim()),
                    format!("target `{target}` blocked: {e}"),
                );
                return Err((StatusCode::FORBIDDEN, Json(json!({ "error": e }))));
            }
        }
        let project_lock = guard
            .project_locks
            .entry(canonical_project.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone();

        // 4. Resolve verified native CLI path (B07a/B07c).
        if !matches!(req.agent_id.as_str(), "codex" | "claude") {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("暂不支持 {}", req.agent_id) })),
            ));
        }
        let agents = discover_agents(
            &guard.custom_cli_paths,
            &guard.selected_cli_paths,
            &guard.projects.list(),
            &[],
            true,
            false,
        );
        let codex = agents
            .into_iter()
            .find(|a| a.id == req.agent_id)
            .and_then(|a| a.selected_path)
            .ok_or_else(|| {
                (
                    StatusCode::PRECONDITION_FAILED,
                    Json(json!({ "error": "本机未找到所选客户端，请先安装" })),
                )
            })?;

        let remote_check = match (grant.control_url.clone(), grant.grant_id.clone()) {
            (Some(url), Some(gid)) if !url.trim().is_empty() && !gid.trim().is_empty() => Some((
                url,
                grant.control_bearer_token.clone(),
                gid,
                grant.device_id.clone(),
            )),
            _ => None,
        };

        let task_id = format!("task-{}", Uuid::new_v4());
        let session_id = req
            .session_id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("sess-{}", Uuid::new_v4()));
        if req.agent_id == "claude" && req.commit_message_repo.is_none() {
            req.cli_options.claude_permissions = personal_rules::task_permissions(
                &guard.data_dir,
                &grant,
                req.cli_options.read_only,
            )?;
        }
        if req.commit_message_repo.is_none()
            && !req.cli_options.read_only
            && (req.agent_id == "claude" || req.cli_options.approval_mode.is_some())
        {
            req.cli_options.roles = personal_rules::task_roles(&guard.data_dir, &grant)?;
        }
        let task_prompt = if req.commit_message_repo.is_some() {
            req.prompt.clone()
        } else if req.cli_options.review {
            personal_rules::review_prompt(&guard.data_dir, &grant, &req.prompt)?
        } else {
            let prompt = subagents::resolve(&req.cli_options.roles, &req.prompt)
                .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({"error":e}))))?;
            let prompt = deck_skills::expand(&guard.data_dir, &grant, &prompt)?;
            personal_rules::task_prompt(&guard.data_dir, &grant, &prompt)?
        };
        let rec = LocalTaskRecord {
            task_id: task_id.clone(),
            session_id: session_id.clone(),
            idempotency_key: req.idempotency_key.clone(),
            agent_id: req.agent_id.clone(),
            project_dir: canonical_project.clone(),
            prompt: req.prompt.clone(),
            status: LocalTaskStatus::Running,
            events: vec![],
            diff: String::new(),
            checkpoint: Default::default(),
            stop_reason: "running".into(),
            error: None,
            started_at_unix: now_unix_secs(),
            finished_at_unix: None,
        };
        if let Some(key) = &req.idempotency_key {
            if !key.trim().is_empty() {
                guard.idempotency_index.insert(key.clone(), task_id.clone());
            }
        }
        guard.tasks.insert(task_id.clone(), rec);
        push_audit(
            &mut guard,
            "task.submit",
            "allow",
            Some(&canonical_project.to_string_lossy()),
            format!("task {task_id} admitted"),
        );
        (
            codex,
            canonical_project,
            project_lock,
            route,
            task_id,
            session_id,
            remote_check,
            task_prompt,
            (
                grant.tenant_id,
                grant.user_id,
                grant.device_id,
                grant.grant_id,
            ),
        )
    };

    // B09b: Live Control admission verification before execution when bound to Control.
    if let Some((control_url, control_bearer, grant_id, device_id)) = remote_check {
        if let Err((is_revoked, msg)) = verify_remote_control_admission(
            &control_url,
            control_bearer.as_deref(),
            &grant_id,
            &device_id,
            &canonical_project.to_string_lossy(),
            route.as_deref(),
        )
        .await
        {
            let mut guard = state.inner.lock().await;
            if is_revoked {
                if let Some(g) = guard.grant.as_mut() {
                    g.revoked = true;
                }
            }
            if let Some(rec) = guard.tasks.get_mut(&task_id) {
                rec.status = LocalTaskStatus::Failed;
                rec.stop_reason = "control_admission_denied".into();
                rec.error = Some(msg.clone());
                rec.finished_at_unix = Some(now_unix_secs());
            }
            push_audit(
                &mut guard,
                "task.control_verify",
                "deny",
                Some(&canonical_project.to_string_lossy()),
                &msg,
            );
            return Err((StatusCode::FORBIDDEN, Json(json!({ "error": msg }))));
        }
    }

    let initial = state
        .inner
        .lock()
        .await
        .tasks
        .get(&task_id)
        .cloned()
        .ok_or_else(|| (StatusCode::FORBIDDEN, Json(json!({"error":"会话已失效"}))))?;
    let stream = req.stream;
    let state_for_stream = state.clone();
    let execute = async move {
        // J06: Serialize writes per project directory and verify pre-execution Git baseline.
        let _write_guard = project_lock.lock().await;
        if req.reject_dirty_worktree {
            let baseline = codex_runner::capture_git_baseline(&canonical_project);
            if !baseline.dirty_files.is_empty() {
                let mut guard = state.inner.lock().await;
                if let Some(rec) = guard.tasks.get_mut(&task_id) {
                    rec.status = LocalTaskStatus::Failed;
                    rec.stop_reason = "dirty_worktree_conflict".into();
                    rec.error = Some("项目存在未提交变更，已阻止后台任务自动覆盖用户改动".into());
                    rec.finished_at_unix = Some(now_unix_secs());
                }
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "项目存在未提交变更，已阻止后台任务自动覆盖用户改动" })),
                ));
            }
        }

        // Execute native Codex CLI outside the state lock with live PID tracking for real process-kill cancellation (B07d/J07/B09c).
        let (personal_skills_dir, approved_plugins, session_file, fork_points, mcp_config) = {
            let guard = state.inner.lock().await;
            let Some(g) = &guard.grant else {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({"error":"设备授权已失效"})),
                ));
            };
            if !guard
                .tasks
                .get(&task_id)
                .is_some_and(|r| r.status == LocalTaskStatus::Running)
                || (&g.tenant_id, &g.user_id, &g.device_id, &g.grant_id)
                    != (&owner.0, &owner.1, &owner.2, &owner.3)
                || g.validate_active(now_unix_secs()).is_err()
                || guard
                    .projects
                    .verify_authorized_root(&canonical_project)
                    .is_err()
            {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({"error":"任务已取消或授权已失效"})),
                ));
            }
            let dir = guard.data_dir.join(if req.agent_id == "claude" {
                "claude-threads"
            } else {
                "local-threads"
            });
            let fork_path = |id: &str| {
                let key =
                    json!([g.tenant_id, g.user_id, g.device_id, canonical_project, id]).to_string();
                dir.join(format!("fork-{}", blake3::hash(key.as_bytes())))
            };
            let scope = json!([
                g.tenant_id,
                g.user_id,
                g.device_id,
                canonical_project,
                session_id
            ])
            .to_string();
            std::fs::create_dir_all(&dir).map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":e.to_string()})),
                )
            })?;
            (
                Some(g.personal_skills_dir(&guard.data_dir)),
                g.approved_plugins.clone(),
                dir.join(blake3::hash(scope.as_bytes()).to_hex().as_str()),
                (
                    fork_path(&task_id),
                    req.fork_task_id.as_deref().map(fork_path),
                ),
                if req.commit_message_repo.is_none() && !req.cli_options.read_only {
                    mcp::Config::for_task(&guard.data_dir, g).map_err(|e| {
                        (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error":e.to_string()})),
                        )
                    })?
                } else {
                    mcp::Config::default()
                },
            )
        };
        let mut mcp_config = mcp_config;
        if req.agent_id == "codex" {
            state
                .inner
                .lock()
                .await
                .mcp_calls
                .attach(&task_id, owner.clone(), &mut mcp_config);
        }
        let prompt_clone = task_prompt;

        let pids_for_spawn = state.running_pids.clone();
        let task_state = state.inner.clone();
        let task_id_for_spawn = task_id.clone();
        let task_id_for_events = task_id.clone();
        let worker = tokio::task::spawn_blocking(move || {
            let summary = req.commit_message_repo.is_some();
            let before = (!summary).then(|| checkpoint::Snapshot::capture(&canonical_project));
            let prompt_clone = match req.commit_message_repo {
                Some(path) => match files::message_prompt(&canonical_project, &path) {
                    Ok(prompt) => prompt,
                    Err(error) => return (Err(error.to_string()), Default::default()),
                },
                None => prompt_clone,
            };
            let running = || {
                task_state
                    .blocking_lock()
                    .tasks
                    .get(&task_id_for_spawn)
                    .is_some_and(|rec| rec.status == LocalTaskStatus::Running)
            };
            if !running() {
                return (Err("任务已取消".to_owned()), Default::default());
            }
            let on_spawn = |pid| {
                // Serialize registration with cancellation, including the
                // narrow interval between starting the CLI and receiving its PID.
                let guard = task_state.blocking_lock();
                if guard
                    .tasks
                    .get(&task_id_for_spawn)
                    .is_some_and(|rec| rec.status == LocalTaskStatus::Running)
                {
                    if let Ok(mut map) = pids_for_spawn.lock() {
                        map.insert(task_id_for_spawn.clone(), pid);
                        return;
                    }
                }
                let _ = kill_process_tree(pid);
            };
            let on_event = |line: &str| {
                if let Some(rec) = task_state
                    .blocking_lock()
                    .tasks
                    .get_mut(&task_id_for_events)
                {
                    if rec.status == LocalTaskStatus::Running {
                        rec.events.push(line.to_owned());
                    }
                }
            };
            let res = if !summary && req.cli_options.approval_mode.is_some() {
                codex_session::run(
                    &codex_path,
                    &canonical_project,
                    &prompt_clone,
                    &session_file,
                    fork_points,
                    &req.cli_options,
                    &mcp_config,
                    personal_skills_dir.as_deref(),
                    &approved_plugins,
                    on_spawn,
                    on_event,
                    |tool, args| {
                        mcp::request_native(&task_state, &task_id_for_events, &owner, tool, args)
                    },
                )
                .map_err(|e| e.to_string())
            } else {
                run_native_codex_exec_tracked(
                    &codex_path,
                    &canonical_project,
                    &prompt_clone,
                    None,
                    None,
                    None,
                    personal_skills_dir.as_deref(),
                    &approved_plugins,
                    (!summary && !req.cli_options.review).then_some(session_file.as_path()),
                    (!summary && !req.cli_options.review && req.agent_id == "claude")
                        .then_some(fork_points),
                    req.agent_id == "claude",
                    summary,
                    &mcp_config,
                    &req.cli_options,
                    on_spawn,
                    on_event,
                )
            };
            if let Ok(mut map) = pids_for_spawn.lock() {
                map.remove(&task_id_for_spawn);
            }
            (
                res,
                before
                    .map(|s| s.finish(&canonical_project))
                    .unwrap_or_default(),
            )
        })
        .await;
        state.inner.lock().await.mcp_calls.remove(&task_id);
        let (run_res, checkpoint) = worker.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("任务执行线程异常：{e}") })),
            )
        })?;

        let mut guard = state.inner.lock().await;
        let rec = guard.tasks.get_mut(&task_id).ok_or_else(|| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "任务记录丢失" })),
            )
        })?;
        rec.session_id = session_id;
        rec.checkpoint = checkpoint;
        // J07/B07d: Never overwrite an explicit Cancelled status after killing the child process.
        if rec.status != LocalTaskStatus::Cancelled {
            rec.finished_at_unix = Some(now_unix_secs());
            match run_res {
                Ok((events, diff, stop_reason)) => {
                    rec.status = LocalTaskStatus::Completed;
                    rec.events = events;
                    rec.diff = diff;
                    rec.stop_reason = stop_reason;
                }
                Err(err) => {
                    rec.status = LocalTaskStatus::Failed;
                    rec.stop_reason = "error".into();
                    rec.error = Some(err);
                }
            }
        }
        Ok(Json(rec.clone()))
    };
    if !stream {
        return execute.await;
    }
    let worker_state = state_for_stream;
    let id = initial.task_id.clone();
    tokio::spawn(async move {
        if let Err((_, Json(err))) = execute.await {
            let mut guard = worker_state.inner.lock().await;
            if let Some(rec) = guard.tasks.get_mut(&id) {
                if rec.status == LocalTaskStatus::Running {
                    rec.status = LocalTaskStatus::Failed;
                    rec.error = err["error"].as_str().map(String::from);
                    rec.finished_at_unix = Some(now_unix_secs());
                }
            }
        }
    });
    Ok(Json(initial))
}

async fn handle_get_task(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    AxumPath(task_id): AxumPath<String>,
) -> Result<Json<LocalTaskRecord>, (StatusCode, Json<Value>)> {
    let guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    guard.tasks.get(&task_id).cloned().map(Json).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "任务不存在" })),
        )
    })
}

async fn handle_cancel_task(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    AxumPath(task_id): AxumPath<String>,
) -> Result<Json<LocalTaskRecord>, (StatusCode, Json<Value>)> {
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    guard.mcp_calls.remove(&task_id);
    let rec = guard.tasks.get_mut(&task_id).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "任务不存在" })),
        )
    })?;
    if rec.status == LocalTaskStatus::Running {
        if let Ok(mut map) = state.running_pids.lock() {
            if let Some(pid) = map.remove(&task_id) {
                let _ = kill_process_tree(pid);
            }
        }
        rec.status = LocalTaskStatus::Cancelled;
        rec.stop_reason = "cancelled_by_user".into();
        rec.finished_at_unix = Some(now_unix_secs());
    }
    Ok(Json(rec.clone()))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackgroundWorkerConfigRequest {
    enabled: bool,
    #[serde(default)]
    control_url: Option<String>,
    #[serde(default)]
    control_bearer_token: Option<String>,
    #[serde(default)]
    executor_id: Option<String>,
}

async fn handle_background_worker(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<BackgroundWorkerConfigRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    if !req.enabled {
        guard.background_worker_enabled = false;
        if let Some(handle) = guard.background_worker_task.take() {
            handle.abort();
        }
        return Ok(Json(json!({
            "backgroundWorkerEnabled": false,
            "authorizedProjects": guard.projects.list(),
        })));
    }
    let active = guard
        .grant
        .as_ref()
        .is_some_and(|g| g.validate_active(now_unix_secs()).is_ok());
    if !active {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "未获得有效的企业设备授权，无法开启后台委托接单" })),
        ));
    }
    guard.background_worker_enabled = true;
    if let Some(old) = guard.background_worker_task.take() {
        old.abort();
    }
    if let (Some(control_url), Some(control_bearer)) = (
        req.control_url
            .map(|s| s.trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty()),
        req.control_bearer_token.filter(|s| !s.trim().is_empty()),
    ) {
        let executor_id = req
            .executor_id
            .filter(|s| !s.trim().is_empty())
            .or_else(|| guard.grant.as_ref().map(|g| g.device_id.clone()))
            .unwrap_or_else(|| "local-code".into());
        let bg_state = state.clone();
        guard.background_worker_task = Some(tokio::spawn(async move {
            run_outbound_long_poll_worker(bg_state, control_url, control_bearer, executor_id).await;
        }));
    }
    Ok(Json(json!({
        "backgroundWorkerEnabled": guard.background_worker_enabled,
        "authorizedProjects": guard.projects.list(),
    })))
}

/// J05: Outbound HTTPS Long-Poll worker loop for local Praxis Code.
/// Actively polls Control for delegated coding jobs matching authorized local projects,
/// executes serially with Git baseline protection, and writes back with leaseRevision.
async fn run_outbound_long_poll_worker(
    state: LocalServiceState,
    control_url: String,
    control_bearer: String,
    executor_id: String,
) {
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(35))
        .build()
    {
        Ok(c) => c,
        Err(_) => return,
    };
    loop {
        let (enabled, project_dirs, renew_info) = {
            let guard = state.inner.lock().await;
            let now = now_unix_secs();
            let active = guard
                .grant
                .as_ref()
                .is_some_and(|g| g.validate_active(now).is_ok());
            let renew_info = guard.grant.as_ref().and_then(|g| {
                let gid = g.grant_id.as_deref().filter(|s| !s.trim().is_empty())?;
                if g.expires_at_unix > 0 && g.expires_at_unix.saturating_sub(now) <= 600 {
                    Some((gid.to_string(), g.device_id.clone()))
                } else {
                    None
                }
            });
            (
                guard.background_worker_enabled && active,
                guard.projects.list(),
                renew_info,
            )
        };
        if !enabled {
            break;
        }
        // J05: Automatically renew short-lived personal-device grant before expiry; stop immediately if revoked.
        if let Some((gid, dev_id)) = renew_info {
            let renew_resp = client
                .post(format!(
                    "{control_url}/api/code/v1/personal-devices/grants/renew"
                ))
                .header("authorization", format!("Bearer {control_bearer}"))
                .json(&json!({ "grantId": gid, "deviceId": dev_id, "ttlSeconds": 14400 }))
                .send()
                .await;
            match renew_resp {
                Ok(r) if r.status().is_success() => {
                    let mut guard = state.inner.lock().await;
                    if let Some(g) = guard.grant.as_mut() {
                        g.expires_at_unix = now_unix_secs() + 14400;
                    }
                    push_audit(
                        &mut guard,
                        "grant.auto_renew",
                        "allow",
                        None,
                        "renewed background device grant",
                    );
                }
                Ok(r) if r.status() == reqwest::StatusCode::FORBIDDEN => {
                    let mut guard = state.inner.lock().await;
                    if let Some(g) = guard.grant.as_mut() {
                        g.revoked = true;
                    }
                    guard.background_worker_enabled = false;
                    push_audit(
                        &mut guard,
                        "grant.auto_renew",
                        "deny",
                        None,
                        "background grant revoked; stopped worker",
                    );
                    break;
                }
                _ => {}
            }
        }
        let project_ids: Vec<String> = project_dirs
            .iter()
            .filter_map(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(ToOwned::to_owned)
            })
            .collect();
        let poll_resp = client
            .post(format!("{control_url}/api/code/v1/delegated-jobs/poll"))
            .header("authorization", format!("Bearer {control_bearer}"))
            .json(&json!({
                "executorId": executor_id,
                "authorizedProjects": project_ids,
                "waitSeconds": 20
            }))
            .send()
            .await;

        let Ok(resp) = poll_resp else {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            continue;
        };
        if resp.status() == reqwest::StatusCode::NO_CONTENT {
            continue;
        }
        if !resp.status().is_success() {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            continue;
        }
        let Ok(job) = resp.json::<Value>().await else {
            continue;
        };
        let Some(job_id) = job.get("jobId").and_then(Value::as_str) else {
            continue;
        };
        let lease_rev = job
            .get("leaseRevision")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let project_id = job.get("projectId").and_then(Value::as_str).unwrap_or("");
        let prompt = job.get("prompt").and_then(Value::as_str).unwrap_or("");

        let target_dir = project_dirs
            .iter()
            .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(project_id))
            .cloned();
        let Some(project_dir) = target_dir else {
            continue;
        };

        let (codex_path, project_lock) = {
            let mut guard = state.inner.lock().await;
            let lock = guard
                .project_locks
                .entry(project_dir.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone();
            let agents = discover_agents(
                &guard.custom_cli_paths,
                &guard.selected_cli_paths,
                &guard.projects.list(),
                &[],
                true,
                false,
            );
            let codex = agents
                .into_iter()
                .find(|a| a.id == "codex")
                .and_then(|a| a.selected_path);
            (codex, lock)
        };
        let Some(codex_bin) = codex_path else {
            continue;
        };

        let _write_guard = project_lock.lock().await;
        let baseline = codex_runner::capture_git_baseline(&project_dir);
        if !baseline.dirty_files.is_empty() {
            // J06/J08: Explicitly report dirty worktree conflict back to Control with lease fencing.
            let _ = client
                .post(format!("{control_url}/api/code/v1/delegated-jobs/{job_id}/fail"))
                .header("authorization", format!("Bearer {control_bearer}"))
                .json(&json!({
                    "executorId": executor_id,
                    "leaseRevision": lease_rev,
                    "reason": format!("dirty_worktree_conflict ({} uncommitted files)", baseline.dirty_files.len())
                }))
                .send()
                .await;
            continue;
        }
        let (personal_skills_dir, approved_plugins) = {
            let guard = state.inner.lock().await;
            match &guard.grant {
                Some(g) => (
                    Some(g.personal_skills_dir(&guard.data_dir)),
                    g.approved_plugins.clone(),
                ),
                None => (None, Vec::new()),
            }
        };
        let prompt_owned = prompt.to_string();
        let dir_owned = project_dir.clone();
        let res = tokio::task::spawn_blocking(move || {
            run_native_codex_exec_tracked(
                &codex_bin,
                &dir_owned,
                &prompt_owned,
                None,
                None,
                None,
                personal_skills_dir.as_deref(),
                &approved_plugins,
                None,
                None,
                false,
                false,
                &mcp::Config::default(),
                &cli_models::Options::default(),
                |_| {},
                |_| {},
            )
        })
        .await;
        match res {
            Ok(Ok((_events, diff, _stop))) => {
                let summary = if diff.is_empty() {
                    "completed with no file diff".to_string()
                } else {
                    format!("completed ({} diff bytes)", diff.len())
                };
                let artifacts = if diff.is_empty() {
                    vec![]
                } else {
                    vec![json!({
                        "artifactId": format!("diff-{job_id}"),
                        "kind": "git_diff",
                        "redactedSummary": summary,
                        "content": diff,
                        "allowedReaders": []
                    })]
                };
                let _ = client
                    .post(format!(
                        "{control_url}/api/code/v1/delegated-jobs/{job_id}/complete"
                    ))
                    .header("authorization", format!("Bearer {control_bearer}"))
                    .json(&json!({
                        "executorId": executor_id,
                        "leaseRevision": lease_rev,
                        "redactedSummary": summary,
                        "artifacts": artifacts
                    }))
                    .send()
                    .await;
            }
            Ok(Err(err)) => {
                let _ = client
                    .post(format!(
                        "{control_url}/api/code/v1/delegated-jobs/{job_id}/fail"
                    ))
                    .header("authorization", format!("Bearer {control_bearer}"))
                    .json(&json!({
                        "executorId": executor_id,
                        "leaseRevision": lease_rev,
                        "reason": err
                    }))
                    .send()
                    .await;
            }
            Err(join_err) => {
                let _ = client
                    .post(format!(
                        "{control_url}/api/code/v1/delegated-jobs/{job_id}/fail"
                    ))
                    .header("authorization", format!("Bearer {control_bearer}"))
                    .json(&json!({
                        "executorId": executor_id,
                        "leaseRevision": lease_rev,
                        "reason": format!("worker_join_error: {join_err}")
                    }))
                    .send()
                    .await;
            }
        }
    }
}

async fn handle_shutdown(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    guard.background_worker_enabled = false;
    if let Some(handle) = guard.background_worker_task.take() {
        handle.abort();
    }
    guard.mcp_calls.clear();
    guard.shutdown.notify_waiters();
    Ok(Json(json!({ "shuttingDown": true })))
}

pub fn build_router(state: LocalServiceState) -> Router {
    Router::new()
        .nest("/v1/web", web::routes(state.clone()))
        .route("/health", get(handle_health))
        .route("/v1/local/agents/{agent}/models", get(cli_models::list))
        .route("/mcp/{capability}", post(mcp::relay))
        .route("/v1/local/tasks/{task_id}/approval", post(mcp::decide))
        .route("/v1/local/agents", get(handle_list_agents))
        .route("/v1/local/agents/select", post(handle_select_agent))
        .route(
            "/v1/local/projects/picked",
            get(picked::list).put(picked::add).post(picked::forget),
        )
        .route("/v1/local/projects", get(handle_list_projects))
        .route(
            "/v1/local/projects/files",
            post(files::handle).layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/v1/local/personal-rules", post(personal_rules::handle))
        .route(
            "/v1/local/claude-permissions",
            post(personal_rules::permissions),
        )
        .route("/v1/local/subagents", post(personal_rules::agents))
        .route("/v1/local/review-rules", post(personal_rules::review))
        .route(
            "/v1/local/history",
            post(history::handle).layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/v1/local/projects/default", post(handle_default_project))
        .route(
            "/v1/local/projects/authorize",
            post(handle_authorize_project),
        )
        .route("/v1/local/projects/revoke", post(handle_revoke_project))
        .route("/v1/local/projects/inspect", post(handle_inspect_project))
        .route("/v1/local/projects/clone", post(handle_clone_project))
        .route(
            "/v1/local/projects/verify-path",
            post(handle_verify_project_path),
        )
        .route(
            "/v1/local/projects/mcp/confirm",
            post(handle_confirm_mcp_servers),
        )
        .route("/v1/local/mcp", post(mcp::handle))
        .route("/v1/local/skills", post(handle_list_skills))
        .route("/v1/local/skill-packages", post(deck_skills::handle))
        .route("/v1/local/audit", get(handle_list_audit))
        .route("/v1/local/policy", post(handle_update_grant))
        .route(
            "/v1/local/background-worker",
            post(handle_background_worker),
        )
        .route(
            "/v1/local/tasks",
            post(handle_submit_task).layer(axum::extract::DefaultBodyLimit::max(15 * 1024 * 1024)),
        )
        .route("/v1/local/tasks/{task_id}", get(handle_get_task))
        .route(
            "/v1/local/tasks/{task_id}/events/{after_seq}",
            get(handle_list_task_events),
        )
        .route("/v1/local/tasks/{task_id}/cancel", post(handle_cancel_task))
        .route("/v1/local/shutdown", post(handle_shutdown))
        .with_state(state)
}

/// Start the native loopback-only Praxis Code local HTTP server (B00/J05).
/// Publishes `<data_dir>/local-service.lock.json` for cross-process single-instance discovery
/// and removes it on graceful shutdown.
pub async fn serve(cfg: LocalServiceConfig) -> anyhow::Result<SocketAddr> {
    let addr = SocketAddr::from(([127, 0, 0, 1], cfg.port));
    let listener = TcpListener::bind(addr).await?;
    let bound_addr = listener.local_addr()?;
    let lock_file = cfg.data_dir.join("local-service.lock.json");
    let _ = std::fs::create_dir_all(&cfg.data_dir);
    let lock_payload = json!({
        "pid": std::process::id(),
        "port": bound_addr.port(),
        "endpoint": format!("http://127.0.0.1:{}", bound_addr.port()),
        "startedAtUnix": now_unix_secs(),
    });
    if let Ok(raw) = serde_json::to_vec_pretty(&lock_payload) {
        let _ = std::fs::write(&lock_file, raw);
    }
    let shutdown = Arc::new(Notify::new());
    let state = LocalServiceState::new(
        LocalServiceConfig {
            port: bound_addr.port(),
            ..cfg
        },
        shutdown.clone(),
    );
    let app = build_router(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown.notified().await;
        })
        .await?;
    let _ = std::fs::remove_file(&lock_file);
    Ok(bound_addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn local_service_enforces_bearer_auth_project_boundary_and_native_codex_exec() {
        let dir = std::env::temp_dir().join(format!("praxis-local-code-{}", Uuid::new_v4()));
        let project = dir.join("demo-repo");
        let bin_dir = dir.join("bin");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        // Fake native `codex` binary verifying `exec --json --cd <project> --ignore-user-config`
        let fake_codex = bin_dir.join("codex");
        std::fs::write(
            &fake_codex,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"codex-cli 0.146.0\"; exit 0; fi\nif [ \"$1\" = \"exec\" ] && [ \"$2\" = \"--help\" ]; then echo \"Usage: codex exec --json --cd <DIR>\"; exit 0; fi\necho '{\"type\":\"message\",\"text\":\"codex native ok\"}'\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_codex, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        // Trojan binary inside project directory must be rejected.
        let trojan = project.join("codex");
        std::fs::write(&trojan, "#!/bin/sh\necho pwned\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&trojan, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let token = "local-secret-token-test";
        let state = LocalServiceState::new(
            LocalServiceConfig {
                port: 0,
                bearer_token: token.into(),
                data_dir: dir.join("data"),
                initial_grant: Some(LocalDeviceGrant {
                    tenant_id: "tenant-a".into(),
                    user_id: "alice".into(),
                    device_id: "mac-01".into(),
                    grant_id: None,
                    control_url: None,
                    control_bearer_token: None,
                    authorized_model_routes: vec!["gpt-5".into()],
                    approved_plugins: vec![],
                    require_tool_approval: true,
                    expires_at_unix: now_unix_secs() + 3600,
                    revoked: false,
                }),
            },
            Arc::new(Notify::new()),
        );
        let app = build_router(state);

        // 1. Unauthenticated /health is rejected (401).
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // 2. Authenticated /health returns ok + bound device.
        let ok_health = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_health.status(), StatusCode::OK);

        // 3. Authorize project directory.
        let auth_proj = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/projects/authorize")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({ "projectDir": project })).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(auth_proj.status(), StatusCode::OK);

        // 4. Selecting trojan binary inside project directory is rejected (400).
        let bad_select = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/agents/select")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({
                            "agentId": "codex",
                            "executablePath": trojan,
                            "isCustom": true
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_select.status(), StatusCode::BAD_REQUEST);

        // 5. Select real fake_codex binary and submit idempotent task.
        let good_select = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/agents/select")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({
                            "agentId": "codex",
                            "executablePath": fake_codex,
                            "isCustom": true
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(good_select.status(), StatusCode::OK);

        let task_body = serde_json::to_string(&json!({
            "idempotencyKey": "req-1",
            "agentId": "codex",
            "projectDir": project,
            "prompt": "say hello",
            "modelRoute": "gpt-5"
        }))
        .unwrap();
        let task_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/tasks")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(task_body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(task_resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(task_resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let rec: LocalTaskRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(rec.status, LocalTaskStatus::Completed);
        assert!(rec.events.iter().any(|e| e.contains("codex native ok")));

        // 6. Duplicate submit with same idempotencyKey returns same taskId without re-running.
        let dup_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/tasks")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(task_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        let dup_bytes = axum::body::to_bytes(dup_resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let dup: LocalTaskRecord = serde_json::from_slice(&dup_bytes).unwrap();
        assert_eq!(dup.task_id, rec.task_id);

        // 7. Unauthorized model route is rejected (403).
        let unauth_route = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/tasks")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({
                            "agentId": "codex",
                            "projectDir": project,
                            "prompt": "hi",
                            "modelRoute": "unauthorized-model"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth_route.status(), StatusCode::FORBIDDEN);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn local_service_enforces_symlink_boundary_control_admission_and_skill_isolation() {
        let dir = std::env::temp_dir().join(format!("praxis-local-sec-{}", Uuid::new_v4()));
        let project = dir.join("proj-a");
        let outside = dir.join("outside-secret.txt");
        let data_dir = dir.join("data");
        std::fs::create_dir_all(project.join(".agents").join("skills")).unwrap();
        std::fs::write(&outside, "top-secret").unwrap();
        std::fs::write(project.join("ok.txt"), "inside").unwrap();
        std::fs::write(project.join(".agents/skills/code-review.md"), "# review").unwrap();
        std::fs::write(project.join(".agents/skills/plugin-approved.md"), "# ok").unwrap();
        std::fs::write(
            project.join(".agents/skills/plugin-unapproved.md"),
            "# blocked",
        )
        .unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, project.join("escape-link")).unwrap();

        let alice_skills = data_dir.join("accounts/tenant-a/alice/skills");
        std::fs::create_dir_all(&alice_skills).unwrap();
        std::fs::write(alice_skills.join("alice-private.md"), "# alice").unwrap();

        // Start a mock Control server that returns 403 device_grant_revoked for grant-revoked.
        let mock_control = Router::new().route(
            "/api/code/v1/personal-devices/grants/verify",
            post(|Json(body): Json<Value>| async move {
                if body.get("grantId").and_then(Value::as_str) == Some("grant-revoked") {
                    (
                        StatusCode::FORBIDDEN,
                        Json(json!({ "error": "device_grant_revoked" })),
                    )
                } else {
                    (StatusCode::OK, Json(json!({ "authorized": true })))
                }
            }),
        );
        let ctrl_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let ctrl_addr = ctrl_listener.local_addr().unwrap();
        let ctrl_handle = tokio::spawn(async move {
            let _ = axum::serve(ctrl_listener, mock_control).await;
        });

        let token = "sec-token";
        let state = LocalServiceState::new(
            LocalServiceConfig {
                port: 0,
                bearer_token: token.into(),
                data_dir: data_dir.clone(),
                initial_grant: Some(LocalDeviceGrant {
                    tenant_id: "tenant-a".into(),
                    user_id: "alice".into(),
                    device_id: "mac-01".into(),
                    grant_id: Some("grant-revoked".into()),
                    control_url: Some(format!("http://{ctrl_addr}")),
                    control_bearer_token: Some("ctrl-tok".into()),
                    authorized_model_routes: vec!["gpt-5".into()],
                    approved_plugins: vec!["approved.md".into()],
                    require_tool_approval: true,
                    expires_at_unix: now_unix_secs() + 3600,
                    revoked: false,
                }),
            },
            Arc::new(Notify::new()),
        );
        let app = build_router(state);

        // Authorize project
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/projects/authorize")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({ "projectDir": project })).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        // B08: inside file allowed, outside symlink rejected (403)
        let ok_path = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/projects/verify-path")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(
                            &json!({ "projectDir": project, "targetPath": "ok.txt" }),
                        )
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_path.status(), StatusCode::OK);

        #[cfg(unix)]
        {
            let bad_link = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/local/projects/verify-path")
                        .header("authorization", format!("Bearer {token}"))
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::to_string(
                                &json!({ "projectDir": project, "targetPath": "escape-link" }),
                            )
                            .unwrap(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad_link.status(), StatusCode::FORBIDDEN);
        }

        // B09c: Skills endpoint returns alice's personal skill + filters unapproved plugin skill
        let skills_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/skills")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({ "projectDir": project })).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(skills_resp.status(), StatusCode::OK);
        let skills_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(skills_resp.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        let skills_arr = skills_json["skills"].as_array().unwrap();
        assert!(skills_arr
            .iter()
            .any(|s| s["name"] == "alice-private.md" && s["authorized"] == true));
        assert!(skills_arr
            .iter()
            .any(|s| s["name"] == "plugin-approved.md" && s["authorized"] == true));
        assert!(skills_arr
            .iter()
            .any(|s| s["name"] == "plugin-unapproved.md" && s["authorized"] == false));

        // B09b: Tool approval required blocks task without approvalId (403)
        let need_approval = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/tasks")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({
                            "agentId": "codex",
                            "projectDir": project,
                            "prompt": "run destructive tool",
                            "modelRoute": "gpt-5",
                            "requiresToolApproval": true
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(need_approval.status(), StatusCode::FORBIDDEN);

        // B09b: Live Control revocation rejects task AND marks local grant revoked
        let bin_dir = dir.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let fake_codex = bin_dir.join("codex");
        std::fs::write(&fake_codex, "#!/bin/sh\necho ok\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_codex, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let _ = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/agents/select")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({
                            "agentId": "codex",
                            "executablePath": fake_codex,
                            "isCustom": true
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let revoked_task = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/tasks")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({
                            "agentId": "codex",
                            "projectDir": project,
                            "prompt": "should be rejected by live control",
                            "modelRoute": "gpt-5"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoked_task.status(), StatusCode::FORBIDDEN);

        // B09c: After revocation, /v1/local/skills also rejects (403)
        let skills_after_revoke = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/skills")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(skills_after_revoke.status(), StatusCode::FORBIDDEN);

        // B09c: Switching to bob clears alice's projects and does NOT expose alice-private.md
        let switch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/policy")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&json!({
                            "tenantId": "tenant-a",
                            "userId": "bob",
                            "deviceId": "mac-02",
                            "authorizedModelRoutes": ["gpt-5"],
                            "approvedPlugins": [],
                            "requireToolApproval": true,
                            "expiresAtUnix": now_unix_secs() + 3600,
                            "revoked": false
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(switch_resp.status(), StatusCode::OK);

        let bob_skills = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/local/skills")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bob_skills.status(), StatusCode::OK);
        let bob_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(bob_skills.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(bob_json["skills"].as_array().unwrap().is_empty());

        ctrl_handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
