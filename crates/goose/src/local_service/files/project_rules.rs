//! Exercise the same authenticated filesystem routes used by the Deck editor.
use crate::local_service::*;
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use tower::ServiceExt;

fn state(dir: &std::path::Path) -> LocalServiceState {
    LocalServiceState::new(
        LocalServiceConfig {
            port: 0,
            bearer_token: "rules-test".into(),
            data_dir: dir.to_owned(),
            initial_grant: Some(LocalDeviceGrant {
                tenant_id: "test".into(),
                user_id: "owner".into(),
                device_id: "test-device".into(),
                grant_id: None,
                control_url: None,
                control_bearer_token: None,
                authorized_model_routes: vec![],
                approved_plugins: vec![],
                require_tool_approval: true,
                expires_at_unix: now_unix_secs() + 300,
                revoked: false,
            }),
        },
        Arc::new(Notify::new()),
    )
}

fn device(dir: &std::path::Path) -> Router {
    build_router(state(dir))
}

async fn request(app: &Router, route: &str, body: Value) -> Value {
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/v1/local/projects/{route}"))
                .header("authorization", "Bearer rules-test")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

const MARKER: &str = "deck-project-rule-7f92a";
async fn saved_rules(dir: &std::path::Path) -> PathBuf {
    let app = device(dir);
    let root = request(&app, "default", json!({})).await;
    let project = PathBuf::from(root["authorizedDir"].as_str().unwrap());
    let operation = |action, content| json!({"action":action,"projectDir":project,"path":"AGENTS.md","content":content});
    request(
        &app,
        "files",
        operation("createFile", Some("obsolete-marker")),
    )
    .await;
    request(&app, "files", operation("writeFile", Some(MARKER))).await;
    assert_eq!(
        std::fs::read_to_string(project.join("AGENTS.md")).unwrap(),
        MARKER
    );
    drop(app);
    let reopened = device(dir);
    assert_eq!(request(&reopened, "default", json!({})).await, root);
    assert_eq!(
        request(&reopened, "files", operation("readFile", None)).await,
        MARKER
    );
    project
}

#[tokio::test]
async fn project_rules_survive_service_reopen() {
    let dir = tempfile::tempdir().unwrap();
    saved_rules(dir.path()).await;
}

// Run in a subprocess so HOME and CODEX_HOME are private even under parallel cargo test.
fn verify_review(
    binary: &std::path::Path,
    root: &std::path::Path,
    data: &std::path::Path,
    grant: &LocalDeviceGrant,
    claude: bool,
) {
    let prompt = personal_rules::review_prompt(data, grant, "review-test-marker").unwrap();
    if !claude {
        // exec ignores user config. Select the loopback provider explicitly for this fixture.
        let port = std::env::var("PRAXIS_TEST_REVIEW_PORT")
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let mut args =
            codex_runner::build_codex_exec_args(root, &prompt, Some("gpt-5.4"), "read-only");
        args.splice(1..1,[
            "-c".into(),r#"model_provider="test""#.into(),
            "-c".into(),format!(r#"model_providers.test={{name="test",base_url="http://127.0.0.1:{port}/v1",wire_api="responses"}}"#)
        ]);
        let result = std::process::Command::new(binary)
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("review-verified"));
        return;
    }
    let (events, _, _) = run_native_codex_exec_tracked(
        binary,
        root,
        &prompt,
        None,
        None,
        None,
        None,
        &[],
        None,
        None,
        claude,
        false,
        &mcp::Config::default(),
        &cli_models::Options {
            review: true,
            read_only: true,

            ..Default::default()
        },
        |_| {},
        |_| {},
    )
    .unwrap();
    assert!(events.iter().any(|line| line.contains("review-verified")));
}

#[tokio::test]
#[ignore = "requires PRAXIS_TEST_CODEX pointing at an installed Codex binary"]
async fn installed_codex_reads_project_rules() {
    let binary = std::fs::canonicalize(std::env::var_os("PRAXIS_TEST_CODEX").unwrap()).unwrap();
    if std::env::var_os("PRAXIS_RULES_CHILD").is_some() {
        let data = tempfile::tempdir().unwrap();
        let home = data.path();
        let root = saved_rules(home).await;
        let prompt = saved_user_prompt(home, "Verify the project context.").await;
        let sibling = home.join("other-project");
        std::fs::create_dir(&sibling).unwrap();
        std::fs::write(sibling.join("AGENTS.md"), "unrelated-project-marker").unwrap();
        let (events, _, _) = codex_session::run(
            &binary,
            &root,
            &prompt,
            &home.join("session"),
            (home.join("fork"), None),
            &cli_models::Options {
                review: false,
                roles: test_roles(),
                claude_permissions: None,
                approval_mode: Some("ask".into()),
                model: Some("gpt-5.4".into()),
                effort: None,
                images: vec![],
                read_only: false,
            },
            &mcp::Config::default(),
            None,
            &[],
            |_| {},
            |_| {},
            |_, _| false,
        )
        .unwrap();
        assert!(events.iter().any(|line| line.contains("rules-verified")));
        let grant = state(data.path()).inner.lock().await.grant.clone().unwrap();
        verify_review(&binary, &root, data.path(), &grant, false);
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        format!(
            r#"model_provider="test"
cli_auth_credentials_store="ephemeral"
[model_providers.test]
name="test"
base_url="http://{}/v1"
wire_api="responses"
"#,
            listener.local_addr().unwrap()
        ),
    )
    .unwrap();
    async fn respond(Json(body): Json<Value>) -> impl axum::response::IntoResponse {
        let input = body["input"].to_string();
        let review = input.contains("review-test-marker");
        let valid = if review {
            input.contains("Read-only code review")
                && input.contains("personal-marker")
                && input.contains(MARKER)
                && !body.to_string().contains("deck-agent-check")
        } else {
            body["tools"].to_string().contains("deck-agent-check")
                && input.contains("personal-marker")
                && input.contains("unique-instruction")
                && input.contains(MARKER)
                && !input.contains("obsolete-marker")
                && !input.contains("unrelated-project-marker")
        };
        eprintln!("Codex request includes only updated project rules: {valid}");
        let mut message = json!({
            "type": "message", "id": "msg_test", "role": "assistant", "content": []
        });
        let added = json!({
            "type": "response.output_item.added", "output_index": 0, "item": message
        });
        let text = if valid && review {
            "review-verified"
        } else if valid {
            "rules-verified"
        } else {
            "missing"
        };
        message["content"] = json!([{"type": "output_text", "text": text}]);
        let frames = [
            json!({"type":"response.created","response":{"id":"resp_test","status":"in_progress"}}),
            added,
            json!({"type":"response.output_item.done","output_index":0,"item":message}),
            json!({"type":"response.completed","response":{
                "id":"resp_test","status":"completed","output":[message]
            }}),
        ];
        let stream = frames
            .iter()
            .map(|frame| format!("data: {frame}\n\n"))
            .collect::<String>();
        ([("content-type", "text/event-stream")], stream)
    }
    let address = listener.local_addr().unwrap();
    let app = Router::new().route("/v1/responses", post(respond));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut status = tokio::process::Command::new(std::env::current_exe().unwrap());
    status
        .args([
            "--ignored",
            "--nocapture",
            "installed_codex_reads_project_rules",
        ])
        .current_dir(dir.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir.path())
        .env("CODEX_HOME", dir.path())
        .env("PRAXIS_TEST_REVIEW_PORT", address.port().to_string())
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("NO_PROXY", "127.0.0.1")
        .env("PRAXIS_TEST_CODEX", binary)
        .env("PRAXIS_RULES_CHILD", "1")
        .kill_on_drop(true);
    let result = tokio::time::timeout(std::time::Duration::from_secs(40), status.status())
        .await
        .unwrap()
        .unwrap();
    server.abort();
    assert!(result.success());
}

#[test]
fn claude_rules_reject_aliases_and_oversized_input() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("AGENTS.md");
    let read = || claude_session::project_rules(tmp.path());
    assert_eq!(read().unwrap(), None);
    std::fs::write(&path, "  ").unwrap();
    assert_eq!(read().unwrap(), None);
    std::fs::write(&path, vec![b'x'; 32769]).unwrap();
    assert!(read().is_err());
    #[cfg(unix)]
    {
        let target = tmp.path().join("unrelated");
        std::fs::write(&target, "private").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(read().is_err());
        std::fs::remove_file(&path).unwrap();
        std::fs::hard_link(target, path).unwrap();
        assert!(read().is_err());
    }
}

#[tokio::test]
#[ignore = "requires PRAXIS_TEST_CLAUDE pointing at an installed Claude Code binary"]
async fn installed_claude_reads_project_rules() {
    let binary = PathBuf::from(std::env::var_os("PRAXIS_TEST_CLAUDE").unwrap());
    if std::env::var_os("PRAXIS_CLAUDE_RULES_CHILD").is_some() {
        let data = tempfile::tempdir().unwrap();
        let root = saved_rules(data.path()).await;
        std::fs::write(root.join("CLAUDE.md"), "native-rule-marker").unwrap();
        let session = data.path().join("session");
        let grant = state(data.path()).inner.lock().await.grant.clone().unwrap();
        save_policy(
            data.path(),
            json!({"permissions":{"allow":["Bash(git status)"],"deny":["Bash"]}}),
        )
        .await;
        let run = |prompt: &str, images: Vec<String>| {
            let (events, _, _) = run_native_codex_exec_tracked(
                &binary,
                &root,
                prompt,
                None,
                None,
                None,
                None,
                &[],
                Some(&session),
                Some((data.path().join("fork"), None)),
                true,
                false,
                &mcp::Config::default(),
                &cli_models::Options {
                    roles: test_roles(),
                    images,
                    claude_permissions: personal_rules::task_permissions(
                        data.path(),
                        &grant,
                        false,
                    )
                    .unwrap(),
                    ..Default::default()
                },
                |_| {},
                |_| {},
            )
            .unwrap();
            assert!(events.iter().any(|line| line.contains("rules-verified")));
        };
        run(
            &saved_user_prompt(data.path(), "question-marker").await,
            vec![],
        );
        let first = std::fs::read_to_string(&session).unwrap();
        verify_review(&binary, &root, data.path(), &grant, true);
        save_policy(data.path(), json!({"permissions":{"allow":[],"deny":[]}})).await;
        assert!(data.path().join("fork").is_file());
        std::fs::write(root.join("AGENTS.md"), "updated-rule-marker").unwrap();
        use base64::{engine::general_purpose::STANDARD, Engine};
        let mut image = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(16, 16)
            .write_to(&mut image, image::ImageFormat::Png)
            .unwrap();
        run(
            "follow-up-marker",
            vec![STANDARD.encode(image.into_inner())],
        );
        assert_eq!(first, std::fs::read_to_string(&session).unwrap());
        assert_eq!(
            std::fs::read_to_string(root.join("CLAUDE.md")).unwrap(),
            "native-rule-marker"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = dir.path().join(".claude");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(
        config.join("settings.json"),
        json!({"env":{
            "ANTHROPIC_BASE_URL":format!("http://{}",listener.local_addr().unwrap()),
            "ANTHROPIC_API_KEY":"local-fixture-only"
        }})
        .to_string(),
    )
    .unwrap();
    async fn respond(Json(body): Json<Value>) -> impl axum::response::IntoResponse {
        let messages = body["messages"].to_string();
        let latest = body["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .to_string();
        let follow_up = latest.contains("follow-up-marker");
        let context_ok = if follow_up {
            latest.contains("updated-rule-marker")
                && !latest.contains(MARKER)
                && latest.contains("image/png")
                && messages.contains("rules-verified")
        } else {
            latest.contains(MARKER)
        };
        let bash = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "Bash");
        eprintln!("Claude Bash visible={bash}, follow-up={follow_up}");
        let review = latest.contains("review-test-marker");
        let ok = if review {
            !bash
                && latest.contains("Read-only code review")
                && latest.contains("personal-marker")
                && latest.contains(MARKER)
                && !messages.contains("question-marker")
                && !body.to_string().contains("deck-agent-check")
        } else {
            body.to_string().contains("deck-agent-check")
                && bash == follow_up
                && messages.contains("personal-marker")
                && messages.contains("unique-instruction")
                && context_ok
                && messages.contains("native-rule-marker")
                && messages.contains("question-marker")
                && messages.matches(MARKER).count() == 1
                && !messages.contains("obsolete-marker")
                && !body["system"].to_string().contains(MARKER)
        };
        eprintln!("Claude request (follow_up={follow_up}) has native and current Deck rules in user context: {ok}");
        let text = if ok && review {
            "review-verified"
        } else if ok {
            "rules-verified"
        } else {
            "missing"
        };
        let events = [
            json!({"type":"message_start","message":{"id":"msg_test","type":"message","role":"assistant",
                "content":[],"model":"claude-sonnet-4-6","stop_reason":null,"usage":{"input_tokens":5,"output_tokens":0}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":1}}),
            json!({"type":"message_stop"}),
        ];
        let stream = events
            .iter()
            .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
            .collect::<String>();
        ([("content-type", "text/event-stream")], stream)
    }
    let app = Router::new().route("/v1/messages", post(respond));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--ignored",
            "--nocapture",
            "installed_claude_reads_project_rules",
        ])
        .current_dir(dir.path())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", dir.path())
        .env("CLAUDE_CONFIG_DIR", &config)
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("NO_PROXY", "127.0.0.1")
        .env("PRAXIS_TEST_CLAUDE", binary)
        .env("PRAXIS_CLAUDE_RULES_CHILD", "1")
        .kill_on_drop(true);
    let result = tokio::time::timeout(std::time::Duration::from_secs(40), child.status())
        .await
        .unwrap()
        .unwrap();
    server.abort();
    assert!(result.success());
}

async fn saved_user_prompt(dir: &std::path::Path, prompt: &str) -> String {
    let canonical = dir.canonicalize().unwrap();
    let app = device(&canonical);
    let call = |body: Value| {
        app.clone().oneshot(
            Request::post("/v1/local/personal-rules")
                .header("authorization", "Bearer rules-test")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };
    let mut body = json!({"tenantId":"test","userId":"owner"});
    let res = call(body.clone()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let initial: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    body["content"] = json!("personal-marker");
    body["revision"] = initial["revision"].clone();
    assert_eq!(call(body.clone()).await.unwrap().status(), StatusCode::OK);
    assert_eq!(
        call(body.clone()).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    body["content"] = json!("ghp_blocked");
    assert_eq!(
        call(body.clone()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    body["userId"] = json!("other");
    body["content"] = Value::Null;
    assert_eq!(call(body).await.unwrap().status(), StatusCode::FORBIDDEN);
    let mut grant = state(dir).inner.lock().await.grant.clone().unwrap();
    let dir = dir.canonicalize().unwrap();
    let installed=app.clone().oneshot(Request::post("/v1/local/skill-packages")
        .header("authorization","Bearer rules-test")
        .header("content-type","application/json")
        .body(Body::from(json!({"action":"import","tenantId":"test","userId":"owner","archive":package("bundle/helper.txt")}).to_string())).unwrap()).await.unwrap();
    assert_eq!(installed.status(), StatusCode::OK);
    let rev = deck_skills::revision(&deck_skills::root(&dir, &grant), "deck-unit-8012").unwrap();
    let expanded = deck_skills::expand(
        &dir,
        &grant,
        &format!("[[deck-skill:deck-unit-8012:{rev}]]\n{prompt}"),
    )
    .unwrap();
    let combined = personal_rules::task_prompt(&dir, &grant, &expanded).unwrap();
    grant.user_id = "other".into();
    assert_eq!(
        personal_rules::task_prompt(&dir, &grant, prompt).unwrap(),
        prompt
    );
    combined
}

#[tokio::test]
async fn personal_rules_are_scoped_and_versioned() {
    let data = tempfile::tempdir().unwrap();
    let prompt = saved_user_prompt(data.path(), "actual prompt").await;
    assert!(prompt.contains("personal-marker") && prompt.ends_with("actual prompt"));
}

async fn save_policy(dir: &std::path::Path, policy: Value) {
    let app = device(dir);
    let call = |body: Value| {
        app.clone().oneshot(
            Request::post("/v1/local/claude-permissions")
                .header("authorization", "Bearer rules-test")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };
    let mut body = json!({"tenantId":"test","userId":"owner"});
    let res = call(body.clone()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let initial: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    body["revision"] = initial["revision"].clone();
    for invalid in [
        json!({"permissions":{"allow":[],"deny":[]},"hooks":{}}),
        json!({"permissions":{"allow":["Bash("],"deny":[]}}),
    ] {
        body["content"] = json!(invalid.to_string());
        assert_eq!(
            call(body.clone()).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    body["content"] = json!(policy.to_string());
    assert_eq!(call(body.clone()).await.unwrap().status(), StatusCode::OK);
    assert_eq!(
        call(body.clone()).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    body["userId"] = json!("other");
    assert_eq!(call(body).await.unwrap().status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn claude_permissions_are_scoped_and_read_only_cannot_gain_allow_rules() {
    let data = tempfile::tempdir().unwrap();
    let mut grant = state(data.path()).inner.lock().await.grant.clone().unwrap();
    let rules =
        json!({"permissions":{"allow":["Bash(git status)"],"deny":["Edit","Read(./.env)"]}});
    save_policy(data.path(), rules.clone()).await;
    for read_only in [false, true] {
        let file = personal_rules::task_permissions(data.path(), &grant, read_only)
            .unwrap()
            .unwrap();
        let path = file.path().to_owned();
        let value: Value = serde_json::from_reader(std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(value["permissions"]["deny"], rules["permissions"]["deny"]);
        assert_eq!(
            value["permissions"]["allow"],
            if read_only {
                json!([])
            } else {
                rules["permissions"]["allow"].clone()
            }
        );
        drop(file);
        assert!(!path.exists());
    }
    grant.user_id = "other".into();
    assert!(personal_rules::task_permissions(data.path(), &grant, false)
        .unwrap()
        .is_none());
    assert!(serde_json::from_value::<cli_models::Options>(
        json!({"claudePermissions":"/tmp/arbitrary"})
    )
    .is_err());
}

#[tokio::test]
async fn deck_skill_preview_requires_the_granted_root_and_current_agent() {
    let temp = tempfile::tempdir().unwrap();
    let app = device(temp.path());
    let result = request(&app, "default", json!({})).await;
    let project = PathBuf::from(result["authorizedDir"].as_str().unwrap());
    let name = format!("deck-test-{}", uuid::Uuid::new_v4().to_string());
    for folder in [".agents", ".claude"] {
        let skill = project.join(folder).join("skills").join(&name);
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            format!("---\ndescription: preview\n---\n{folder} body"),
        )
        .unwrap();
    }
    let call = |root: &std::path::Path, agent: &str, detail: &str| {
        app.clone().oneshot(
            Request::post("/v1/local/skills")
                .header("authorization", "Bearer rules-test")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"agent":agent,"projectDir":root,"detail":detail}).to_string(),
                ))
                .unwrap(),
        )
    };
    assert_eq!(
        call(temp.path(), "claude", &name).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    for (agent, scope, folder) in [
        ("codex", "project", ".agents"),
        ("claude", "claude-project", ".claude"),
    ] {
        let response = call(&project, agent, &name).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let payload: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(payload["skills"].as_array().unwrap().len(), 1);
        let entry = &payload["skills"][0];
        assert_eq!(entry["scope"], scope);
        assert_eq!(entry["name"], name);
        assert!(entry["markdown"]
            .as_str()
            .unwrap()
            .ends_with(&format!("{folder} body")));
    }
}

fn test_roles() -> Vec<subagents::Role> {
    subagents::parse(&json!([{"id":Uuid::new_v4().to_string(),"name":"agent-check","description":"Check changes","prompt":"Use only given information.","color":"blue","disabled":false}]).to_string()).unwrap()
}

fn package(asset: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::io::{Cursor, Write};
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (path, text) in [
        (
            "bundle/SKILL.md",
            "---\nname: deck-unit-8012\ndescription: inspect\n---\nunique-instruction",
        ),
        (asset, "asset"),
    ] {
        zip.start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    STANDARD.encode(zip.finish().unwrap().into_inner())
}

#[tokio::test]
async fn deck_skill_import_delete_is_identity_and_revision_scoped() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().canonicalize().unwrap();
    let app = device(&data);
    let call = |route: &str, body: Value| {
        app.clone().oneshot(
            Request::post(format!("/v1/local/{route}"))
                .header("authorization", "Bearer rules-test")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };
    let change = |body| call("skill-packages", body);
    let import = |user: &str, path: &str| json!({"action":"import","tenantId":"test","userId":user,"archive":package(path)});
    let asset = "bundle/references/example.txt";
    assert_eq!(
        change(import("other", asset)).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    for path in [
        "bundle/../escape",
        "bundle/./bad",
        "bundle/C:/bad",
        "outside/file",
        "bundle/.deck-id",
    ] {
        assert_eq!(
            change(import("owner", path)).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    let install = || change(import("owner", asset));
    assert_eq!(install().await.unwrap().status(), StatusCode::OK);
    assert_eq!(install().await.unwrap().status(), StatusCode::BAD_REQUEST);
    let mut grant = state(&data).inner.lock().await.grant.clone().unwrap();
    let dir = deck_skills::root(&data, &grant);
    let name = "deck-unit-8012";
    let rev = deck_skills::revision(&dir, name).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join(name).join("references/example.txt")).unwrap(),
        "asset"
    );
    for agent in ["claude", "codex"] {
        let res = call("skills", json!({"agent":agent,"detail":name}))
            .await
            .unwrap();
        let result: Value =
            serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(result["skills"][0]["scope"], "deck");
        assert_eq!(result["skills"][0]["revision"], rev);
    }
    let prompt = format!("[[deck-skill:{name}:{rev}]]");
    assert!(deck_skills::expand(&data, &grant, &prompt)
        .unwrap()
        .contains("unique-instruction"));
    grant.user_id = "other".into();
    assert!(deck_skills::expand(&data, &grant, &prompt).is_err());
    grant.user_id = "owner".into();
    let delete = || {
        change(
            json!({"action":"delete","tenantId":"test","userId":"owner","name":name,"revision":rev}),
        )
    };
    assert_eq!(delete().await.unwrap().status(), StatusCode::OK);
    assert_eq!(install().await.unwrap().status(), StatusCode::OK);
    assert_eq!(delete().await.unwrap().status(), StatusCode::BAD_REQUEST);
    assert!(deck_skills::expand(&data, &grant, &prompt).is_err());
}

#[tokio::test]
async fn subagents_follow_device_identity_and_disable_state() {
    let data = tempfile::tempdir().unwrap();
    let dir = data.path();
    let app = device(dir);
    let call = |body: Value| {
        app.clone().oneshot(
            Request::post("/v1/local/subagents")
                .header("authorization", "Bearer rules-test")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };
    let mut body = json!({"tenantId":"test","userId":"owner"});
    let response = call(body.clone()).await.unwrap();
    let initial: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    let id = Uuid::new_v4().to_string();
    let mut role = json!({"id":id,"name":"Check","description":"check","prompt":"test","disabled":false,"color":"blue"});
    body["revision"] = initial["revision"].clone();
    body["content"] = json!(json!([role, role]).to_string());
    assert_eq!(
        call(body.clone()).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    body["content"] = json!(json!([role]).to_string());
    let res = call(body.clone()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let saved: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(
        call(body.clone()).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let mut grant = state(dir).inner.lock().await.grant.clone().unwrap();
    let token = format!("[[deck-agent:{id}]]");
    let roles = personal_rules::task_roles(dir, &grant).unwrap();
    assert!(subagents::resolve(&roles, &token)
        .unwrap()
        .contains("deck-check"));
    grant.user_id = "other".into();
    assert!(personal_rules::task_roles(dir, &grant).unwrap().is_empty());
    grant.user_id = "owner".into();
    role["disabled"] = json!(true);
    body["revision"] = saved["revision"].clone();
    body["content"] = json!(json!([role]).to_string());
    assert_eq!(call(body).await.unwrap().status(), StatusCode::OK);
    assert!(subagents::resolve(&personal_rules::task_roles(dir, &grant).unwrap(), &token).is_err());
}

#[tokio::test]
async fn review_rules_apply_only_to_read_only_review_for_same_identity() {
    let data = tempfile::tempdir().unwrap();
    let dir = data.path();
    let app = device(dir);
    let call = |body: Value| {
        app.clone().oneshot(
            Request::post("/v1/local/review-rules")
                .header("authorization", "Bearer rules-test")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };
    let mut body = json!({"tenantId":"test","userId":"owner"});
    let res = call(body.clone()).await.unwrap();
    let initial: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    body["revision"] = initial["revision"].clone();
    body["content"] = json!("check rule marker");
    assert_eq!(call(body.clone()).await.unwrap().status(), StatusCode::OK);
    assert_eq!(call(body).await.unwrap().status(), StatusCode::CONFLICT);
    let mut grant = state(dir).inner.lock().await.grant.clone().unwrap();
    assert!(personal_rules::review_prompt(dir, &grant, "inspect")
        .unwrap()
        .contains("check rule marker"));
    assert_eq!(
        personal_rules::task_prompt(dir, &grant, "inspect").unwrap(),
        "inspect"
    );
    grant.user_id = "other".into();
    assert!(!personal_rules::review_prompt(dir, &grant, "inspect")
        .unwrap()
        .contains("check rule marker"));
    let mut options = cli_models::Options {
        review: true,
        ..Default::default()
    };
    assert!(!options.validate());
    options.read_only = true;
    assert!(options.validate());
    options.approval_mode = Some("full".into());
    assert!(!options.validate());
}
