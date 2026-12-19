//! Loopback-only enterprise Deck integration. The fixture replaces workspace
//! provisioning, not the scoped token middleware, SQLite sessions or CLI I/O.
use super::auth;
use crate::acp::server::{
    acp_services_config, AcpBuiltinSelection, RuntimeApplication, RuntimeApplicationConfig,
    RuntimeApplicationProvider,
};
use crate::agents::{GoosePlatform, StateMachineServices};
use crate::config::GooseMode;
use crate::local_service::cli_models::managed_codex::{Action, WorkspaceCodex};
use crate::session::SessionManager;
use anyhow::{ensure, Result};
use axum::{routing::get, Json, Router};
use praxis_protocol::{
    issue_runtime_access, CreateConversationSessionRequest, UnixMillis, WorkspaceId,
};
use serde_json::json;
use std::{process::Stdio, sync::Arc};
use tokio::{io::AsyncWriteExt, process::Command};

#[tokio::test]
#[ignore = "run the enterprise Deck Relay integration script"]
async fn deck_member_wire() -> Result<()> {
    let sdk = std::env::var("PRAXIS_SDK_TEST")?;
    let container = std::env::var("PRAXIS_TEST_CODEX_CONTAINER")?;
    ensure!(
        container.starts_with("praxis-runtime-")
            && container
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    );
    let root = tempfile::tempdir()?;
    let workspace_id = WorkspaceId("workspace-a".into());
    let manager = Arc::new(SessionManager::new_for_workspace(
        root.path().into(),
        workspace_id.clone(),
    ));
    let storage = manager.storage().clone();
    let services = StateMachineServices::with_config(acp_services_config(
        manager,
        root.path().into(),
        true,
        GoosePlatform::PraxisRuntime,
    ));
    let codex = Arc::new(WorkspaceCodex::default());
    let app = Arc::new(RuntimeApplication::new(
        services,
        AcpBuiltinSelection::default(),
        root.path().into(),
        RuntimeApplicationConfig {
            codex: codex.clone(),
            workspace_id,
            provider: RuntimeApplicationProvider::ExternalAgent("codex-acp".into()),
            model_config: oi_kit_providers::model::ModelConfig::new("current"),
            mode: GooseMode::Auto,
        },
        None,
    ));
    let session = app
        .create_praxis_session(CreateConversationSessionRequest {
            title: Some("Restart check".into()),
            tags: [
                ("praxis.nativeCli".into(), "codex".into()),
                ("praxis.model".into(), "fixture-model".into()),
                ("praxis.effort".into(), "high".into()),
            ]
            .into(),
        })
        .await
        .unwrap();
    let list = app.clone();
    let models = codex.clone();
    let secret = uuid::Uuid::new_v4().to_string();
    let parent = issue_runtime_access(
        &secret,
        UnixMillis(chrono::Utc::now().timestamp_millis() + 60_000),
    )
    .unwrap();
    let project = root.path().join("project");
    {
        let repo = git2::Repository::init(project.join("工程"))?;
        let author = git2::Signature::now("Deck", "deck@example.invalid")?;
        let mut index = repo.index()?;
        let initial = std::path::Path::new("初始 & 文件.txt");
        std::fs::write(repo.workdir().unwrap().join(initial), "initial line\n")?;
        index.add_path(initial)?;
        index.write()?;
        let tree = repo.find_tree(index.write_tree()?)?;
        repo.commit(
            Some("HEAD"),
            &author,
            &author,
            "Initial snapshot",
            &tree,
            &[],
        )?;
        let file = repo.workdir().unwrap().join("a & b.txt");
        std::fs::write(&file, "staged line")?;
        let mut index = repo.index()?;
        index.add_path(std::path::Path::new("a & b.txt"))?;
        index.write()?;
        std::fs::write(&file, "worktree line")?;
    }
    let files = project.clone();
    let history = app.clone();
    let assignments = app.clone();
    let assigned = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // Finish only after the browser has seen and opened the delegated task.
    // The single-event SSE is then closed, so progress requires replay.
    let opened = Arc::new(tokio::sync::Notify::new());
    let signal = opened.clone();
    let scheduler = storage.clone();
    let completion = tokio::spawn(async move {
        use praxis_protocol::RunStatus;
        opened.notified().await;
        let run = praxis_protocol::RunId("delegated-run".into());
        scheduler
            .transition_run(&run, RunStatus::Queued, RunStatus::Running, None)
            .await?;
        scheduler
            .finish_run(&run, RunStatus::Completed, None)
            .await?;
        anyhow::Ok(())
    });
    let original = session.session_id.0.clone();
    let router = Router::new()
        .route(
            "/praxis/v1/workspaces/workspace-a/events",
            get(
                async move |axum::extract::Query(query): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| {
                    let after = query["afterSequence"].parse().unwrap();
                    Json(
                        history
                            .list_workspace_events(Some(praxis_protocol::EventSequence(after)), 500)
                            .await
                            .unwrap(),
                    )
                },
            ),
        )
        .route(
            "/praxis/v1/workspaces/workspace-a/events/stream",
            get(async move || {
                // Simulate the scheduler after the initial list, using the real
                // SQLite run and event hub. Close after one SSE for Playwright.
                let mut receiver = assignments.subscribe_workspace_events();
                let mut frames = Vec::new();
                if !assigned.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let task = assignments
                        .create_praxis_session(CreateConversationSessionRequest {
                            title: Some("Delegated task".into()),
                            tags: [("praxis.nativeCli".into(), "codex".into())].into(),
                        })
                        .await
                        .unwrap();
                    storage
                        .create_run(
                            &task.workspace_id,
                            &task.session_id,
                            &praxis_protocol::RunId("delegated-run".into()),
                        )
                        .await
                        .unwrap();
                    let event = receiver.recv().await.unwrap();
                    frames.push(Ok::<_, std::convert::Infallible>(super::praxis::sse_event(
                        &event,
                    )));
                }
                axum::response::Sse::new(futures::stream::iter(frames))
            }),
        )
        .route(
            "/praxis/v1/workspaces/workspace-a/files",
            get(
                move |axum::extract::Query(query): axum::extract::Query<
                    super::praxis::ListingQuery,
                >| super::praxis::project_files_query(files.clone(), query),
            ),
        )
        .route(
            "/praxis/v1/workspaces/workspace-a/git",
            get(
                move |axum::extract::Query(query): axum::extract::Query<
                    super::praxis::GitQuery,
                >| super::praxis::project_git_query(project.clone(), query),
            ),
        )
        .route(
            "/praxis/v1/workspaces/workspace-a/sessions",
            get(async move || Json(list.list_praxis_sessions().await.unwrap())),
        )
        .route(
            "/praxis/v1/workspaces/workspace-a/sessions/{session}",
            get(
                async move |axum::extract::Path(id): axum::extract::Path<String>,
                            axum::extract::Query(query): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| {
                    if query.get("native").is_some_and(|value| value == "true") {
                        let binding = app.native_binding(&id).await.unwrap();
                        if id != original {
                            signal.notify_one();
                        }
                        return Json(binding);
                    }
                    Json(json!(app.get_praxis_session(&id).await.unwrap()))
                },
            ),
        )
        .route(
            "/praxis/v1/workspaces/workspace-a/coding-agent/models",
            get(async move || {
                let mut cmd = Command::new("docker");
                cmd.args([
                    "exec",
                    "-i",
                    "-w",
                    "/",
                    &container,
                    "env",
                    "-i",
                    "HOME=/home/praxis",
                    "PATH=/usr/bin:/bin",
                    "CODEX_HOME=/run/praxis-runtime/state/codex",
                    "/opt/praxis-coding-agents/node_modules/.bin/codex",
                ]);
                let rows = models.models(cmd).await.unwrap();
                Json(json!({"agent":"codex","models":rows}))
            }),
        )
        .route(
            "/praxis/v1/workspaces/workspace-a/coding-agent/authentication",
            get(async move || {
                Json(
                    codex
                        .auth(Command::new("unused"), Action::Status)
                        .await
                        .unwrap(),
                )
            }),
        )
        .layer(axum::middleware::from_fn_with_state(
            auth::PraxisRuntimeSecret::from(secret),
            auth::check_praxis_token,
        ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut child = Command::new(sdk)
        .args(["-test.run", "^TestMemberRelayWire$", "-test.v"])
        .env("PRAXIS_WIRE_GOOSE", "1")
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let input = json!({"endpoint":endpoint,"parent":parent,"session":session.session_id});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&input)?)
        .await?;
    let status = child.wait().await?;
    server.abort();
    ensure!(status.success(), "Deck member relay failed");
    completion.await??;
    Ok(())
}
