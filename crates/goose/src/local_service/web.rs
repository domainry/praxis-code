//! Same-machine Deck preview. The browser cannot bind a project, install a
//! policy or choose the authority that verifies its Control access token.
use super::*;
use axum::{
    extract::Request,
    middleware::{self, Next},
    response::Response,
};

pub(super) fn routes(state: LocalServiceState) -> Router<LocalServiceState> {
    Router::new()
        .route("/agents", get(handle_list_agents))
        .route("/agents/{agent}/models", get(cli_models::list))
        .route("/personal-rules", post(personal_rules::handle))
        .route("/claude-permissions", post(personal_rules::permissions))
        .route("/subagents", post(personal_rules::agents))
        .route("/review-rules", post(personal_rules::review))
        .route(
            "/history",
            post(history::handle).layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/projects/default", post(handle_default_project))
        .route("/projects/picked", get(picked::list))
        .route(
            "/projects/files",
            post(files::handle).layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/skills", post(handle_list_skills))
        .route("/skill-packages", post(deck_skills::handle))
        .route(
            "/tasks",
            post(handle_submit_task).layer(axum::extract::DefaultBodyLimit::max(15 * 1024 * 1024)),
        )
        .route("/tasks/{task_id}", get(handle_get_task))
        .route(
            "/tasks/{task_id}/events/{after_seq}",
            get(handle_list_task_events),
        )
        .route("/tasks/{task_id}/approval", post(mcp::decide))
        .route("/tasks/{task_id}/cancel", post(handle_cancel_task))
        .route_layer(middleware::from_fn_with_state(state, authorize))
}

async fn authorize(
    State(state): State<LocalServiceState>,
    mut request: Request,
    next: Next,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let deny = || {
        (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"请使用与已授权本机工作台相同的企业账号登录"})),
        )
    };
    let grant = {
        let guard = state.inner.lock().await;
        check_bearer(request.headers(), &guard.bearer_token)?;
        guard.grant.clone().ok_or_else(deny)?
    };
    grant.validate_active(now_unix_secs()).map_err(|_| deny())?;
    let token = request
        .headers_mut()
        .remove("x-praxis-control")
        .ok_or_else(deny)?;
    let bearer = token
        .to_str()
        .ok()
        .and_then(|h| h.strip_prefix("Bearer "))
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(deny)?;
    let url = grant.control_url.as_deref().ok_or_else(deny)?;
    if url != "http://127.0.0.1:31800" {
        return Err(deny());
    }
    verify_remote_control_admission(
        url,
        Some(bearer),
        grant.grant_id.as_deref().ok_or_else(deny)?,
        &grant.device_id,
        "",
        None,
    )
    .await
    .map_err(|_| deny())?;
    // Don't let an account switch replace the authorized roots between validation and dispatch.
    let _read = state.policy_access.read().await;
    if state.inner.lock().await.grant.as_ref() != Some(&grant) {
        return Err(deny());
    }
    Ok(next.run(request).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;
    #[tokio::test]
    async fn preview_cannot_bootstrap_or_replace_device_policy() {
        let dir = tempfile::tempdir().unwrap();
        let service = build_router(LocalServiceState::new(
            LocalServiceConfig {
                port: 0,
                bearer_token: "local".into(),
                data_dir: dir.path().into(),
                initial_grant: None,
            },
            Arc::new(Notify::new()),
        ));
        for (path, auth, status) in [
            ("agents", "wrong", 401),
            ("agents", "local", 403),
            ("policy", "local", 404),
            ("projects/authorize", "local", 404),
            ("shutdown", "local", 404),
            ("mcp", "local", 404),
        ] {
            let req = axum::http::Request::builder()
                .uri(format!("/v1/web/{path}"))
                .header("authorization", format!("Bearer {auth}"))
                .body(Body::empty())
                .unwrap();
            assert_eq!(service.clone().oneshot(req).await.unwrap().status(), status);
        }
    }
}
