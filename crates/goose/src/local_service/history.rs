//! Shared Deck history. A running turn stores the initial message and an
//! idempotency key. Recover by reading the existing task, never by resubmitting.
use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request {
    tenant_id: String,
    user_id: String,
    project_dir: PathBuf,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum Action {
    List,
    Read {
        id: String,
    },
    Save {
        id: String,
        revision: i64,
        session: Value,
        client: String,
    },
    Delete {
        id: String,
        revision: i64,
    },
}

type Failure = (StatusCode, Json<Value>);
fn failure(code: StatusCode, error: &str) -> Failure {
    (code, Json(json!({"error":error})))
}
fn storage(_: impl std::fmt::Display) -> Failure {
    failure(StatusCode::INTERNAL_SERVER_ERROR, "无法读写本机任务记录")
}

pub(super) async fn handle(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<Request>,
) -> Result<Json<Value>, Failure> {
    let deny = || failure(StatusCode::FORBIDDEN, "当前账号或项目未授权");
    let (data, scope) = {
        let guard = state.inner.lock().await;
        check_bearer(&headers, &guard.bearer_token)?;
        let grant = guard.grant.as_ref().ok_or_else(deny)?;
        grant.validate_active(now_unix_secs()).map_err(|_| deny())?;
        if grant.tenant_id != req.tenant_id || grant.user_id != req.user_id {
            return Err(deny());
        }
        let root = guard
            .projects
            .verify_authorized_root(&req.project_dir)
            .map_err(|_| deny())?;
        let account = json!([grant.tenant_id, grant.user_id]).to_string();
        let default = guard.data_dir.join(format!(
            "workspace-{}",
            blake3::hash(account.as_bytes()).to_hex()
        ));
        if root != req.project_dir
            || (!guard.picked.contains(&root)
                && (default.is_symlink() || default.canonicalize().ok().as_ref() != Some(&root)))
        {
            return Err(deny());
        }
        (
            guard.data_dir.clone(),
            json!([grant.control_url, grant.tenant_id, grant.user_id, root]).to_string(),
        )
    };
    // SQLite otherwise creates the database with the process umask (often 0644).
    // Create it privately before opening WAL so sidecars inherit the same mode.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(data.join("deck-history.sqlite3"))
        {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(storage(e)),
        }
    }
    let db = crate::database::open(&data, "deck-history")
        .await
        .map_err(storage)?;
    let mut result = dispatch(&db, &scope, req.action).await?;
    if result["session"]["status"] == "running" {
        let guard = state.inner.lock().await;
        let session = &mut result["session"];
        if let Some(task) = session["runKey"]
            .as_str()
            .and_then(|key| guard.idempotency_index.get(key))
            .and_then(|id| guard.tasks.get(id))
            .filter(|task| task.project_dir == req.project_dir && session["id"] == task.session_id)
        {
            session["progress"] = json!({"taskId":task.task_id,"cursor":0,"tools":[]});
        }
    }
    Ok(Json(result))
}

async fn dispatch(
    db: &crate::database::Database,
    scope: &str,
    action: Action,
) -> Result<Value, Failure> {
    let conflict = || failure(StatusCode::CONFLICT, "任务已在其他窗口更新，请刷新后重试");
    let invalid = || failure(StatusCode::BAD_REQUEST, "无效的任务记录");
    sqlx::query("CREATE TABLE IF NOT EXISTS deck_sessions(scope TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,client TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(scope,id))").execute(&db.writer).await.map_err(storage)?;
    let changed = match action {
        Action::List => {
            let rows = sqlx::query_as::<_, (String, i64, String)>(
                "SELECT id,revision,client FROM deck_sessions WHERE scope=?",
            ).bind(scope).fetch_all(&db.readers).await.map_err(storage)?;
            return Ok(Value::Array(rows.into_iter().map(|(id,revision,client)|
                json!({"id":id,"revision":revision,"client":client})).collect()));
        }
        Action::Read { id } => {
            let (revision, body) = sqlx::query_as::<_, (i64, String)>(
                "SELECT revision,body FROM deck_sessions WHERE scope=? AND id=?",
            ).bind(scope).bind(id).fetch_optional(&db.readers).await.map_err(storage)?.ok_or_else(conflict)?;
            let session: Value = serde_json::from_str(&body).map_err(storage)?;
            return Ok(json!({"revision":revision,"session":session}));
        }
        Action::Save { id, revision, session, client } => {
            let running = session["status"] == "running";
            let key = session["runKey"].as_str();
            if !matches!(client.as_str(),"Codex"|"Claude Code")
                || !id.starts_with("sess-") || id.len()!=41 || session["id"]!=id
                || (!running && session["status"]!="completed")
                || (running && key.is_none_or(|k|Uuid::parse_str(k).is_err()))
                || !session["progress"].is_null() || !session["turns"].is_array()
                || !session["name"].is_string() || !session["seq"].is_u64() {
                return Err(invalid());
            }
            let body = session.to_string();
            if revision == 0 {
                sqlx::query("INSERT OR IGNORE INTO deck_sessions VALUES(?,?,1,?,?)")
                    .bind(scope).bind(id).bind(client).bind(body).execute(&db.writer).await
            } else {
                // A running turn can only transition to its own completion.
                sqlx::query("UPDATE deck_sessions SET revision=revision+1,client=?,body=?
                    WHERE scope=? AND id=? AND revision=? AND
                    (json_extract(body,'$.status')!='running' OR
                    (?=0 AND json_extract(body,'$.runKey')=?))")
                    .bind(client).bind(body).bind(scope).bind(id).bind(revision)
                    .bind(running).bind(key).execute(&db.writer).await
            }
        }
        Action::Delete { id, revision } => sqlx::query(
            "DELETE FROM deck_sessions WHERE scope=? AND id=? AND revision=? AND json_extract(body,'$.status')!='running'",
        ).bind(scope).bind(id).bind(revision).execute(&db.writer).await,
    }.map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(conflict());
    }
    Ok(json!({"ok":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn history_requires_active_identity_and_an_open_project() {
        let dir = tempfile::tempdir().unwrap();
        let state = LocalServiceState::new(
            LocalServiceConfig {
                port: 0,
                bearer_token: "local".into(),
                data_dir: dir.path().into(),
                initial_grant: Some(LocalDeviceGrant {
                    tenant_id: "enterprise".into(),
                    user_id: "alice".into(),
                    device_id: "device".into(),
                    grant_id: None,
                    control_url: None,
                    control_bearer_token: None,
                    authorized_model_routes: vec![],
                    approved_plugins: vec![],
                    require_tool_approval: true,
                    expires_at_unix: 0,
                    revoked: false,
                }),
            },
            Arc::new(Notify::new()),
        );
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer local".parse().unwrap());
        let Json(home) = handle_default_project(State(state.clone()), headers.clone())
            .await
            .unwrap();
        let root = home["authorizedDir"].as_str().unwrap();
        let check = |tenant: &str, user: &str, path: &str| {
            handle(
                State(state.clone()),
                headers.clone(),
                Json(Request {
                    tenant_id: tenant.into(),
                    user_id: user.into(),
                    project_dir: path.into(),
                    action: Action::List,
                }),
            )
        };
        assert!(check("enterprise", "alice", root).await.is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = dir.path().join("deck-history.sqlite3");
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
        assert!(check("other", "alice", root).await.is_err());
        assert!(check("enterprise", "bob", root).await.is_err());
        assert!(check("enterprise", "alice", dir.path().to_str().unwrap())
            .await
            .is_err());
        state.inner.lock().await.grant.as_mut().unwrap().revoked = true;
        assert!(check("enterprise", "alice", root).await.is_err());
    }

    #[tokio::test]
    async fn scoped_history_survives_reopen_and_rejects_stale_writes() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::database::open(dir.path(), "deck-history")
            .await
            .unwrap();
        let id = "sess-00000000-1111-2222-3333-444444444444".to_string();
        let save = |revision, status: &str| Action::Save {
            id: id.clone(),
            revision,
            client: "Codex".into(),
            session: json!({"id":id,"status":status,"name":"test","seq":2,"turns":[{"text":"reply"}]}),
        };
        assert!(dispatch(&db, "alice", save(0, "running")).await.is_err());
        dispatch(&db, "alice", save(0, "completed")).await.unwrap();
        drop(db);
        let db = crate::database::open(dir.path(), "deck-history")
            .await
            .unwrap();
        assert_eq!(dispatch(&db, "bob", Action::List).await.unwrap(), json!([]));
        let read = || Action::Read { id: id.clone() };
        assert!(dispatch(&db, "bob", read()).await.is_err());
        assert_eq!(
            dispatch(&db, "alice", read()).await.unwrap()["session"]["turns"][0]["text"],
            "reply"
        );
        dispatch(&db, "alice", save(1, "completed")).await.unwrap();
        assert!(dispatch(&db, "alice", save(1, "completed")).await.is_err());
        let delete = |revision| Action::Delete {
            id: id.clone(),
            revision,
        };
        assert!(dispatch(&db, "alice", delete(1)).await.is_err());
        dispatch(&db, "alice", delete(2)).await.unwrap();
        assert!(dispatch(&db, "alice", save(2, "completed")).await.is_err());
        assert!(dispatch(&db, "alice", read()).await.is_err());
        let run = |revision, status: &str, key: &str| {
            let mut action = save(revision, status);
            if let Action::Save { session, .. } = &mut action {
                session["runKey"] = json!(key);
            }
            action
        };
        let key = Uuid::new_v4().to_string();
        let other = Uuid::new_v4().to_string();
        dispatch(&db, "alice", run(0, "running", &key))
            .await
            .unwrap();
        assert!(dispatch(&db, "alice", run(0, "running", &other))
            .await
            .is_err());
        assert!(dispatch(&db, "alice", run(1, "running", &other))
            .await
            .is_err());
        assert!(dispatch(&db, "alice", run(1, "completed", &other))
            .await
            .is_err());
        assert!(dispatch(&db, "alice", delete(1)).await.is_err());
        dispatch(&db, "alice", run(1, "completed", &key))
            .await
            .unwrap();
        assert!(dispatch(&db, "alice", run(1, "completed", &key))
            .await
            .is_err());
    }
}
