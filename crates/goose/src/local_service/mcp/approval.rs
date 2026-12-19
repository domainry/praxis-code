//! Codex exec has no interactive approval channel. Only expose the task's
//! personal tools through a short-lived, loopback-only MCP endpoint.
use super::*;
use axum::response::{IntoResponse, Response};
use tokio::sync::{oneshot, OnceCell};
type Owner = (String, String, String, Option<String>);

struct Target {
    task: String,
    owner: Owner,
    name: String,
    server: Server,
    client: OnceCell<Client>,
}
struct Pending {
    claim: Option<(String, std::time::Instant)>,
    owner: Owner,
    task: String,
    server: String,
    native: bool,
    args: Value,
    send: oneshot::Sender<bool>,
}
pub(in crate::local_service) struct Approvals {
    port: u16,
    targets: BTreeMap<String, Arc<Target>>,
    requests: BTreeMap<String, Pending>,
}
impl Target {
    fn authorized(&self, grant: Option<&LocalDeviceGrant>) -> bool {
        authorized(&self.owner, grant)
    }
}
fn authorized(owner: &Owner, grant: Option<&LocalDeviceGrant>) -> bool {
    grant.is_some_and(|g| {
        g.validate_active(now_unix_secs()).is_ok()
            && (&g.tenant_id, &g.user_id, &g.device_id, &g.grant_id)
                == (&owner.0, &owner.1, &owner.2, &owner.3)
    })
}
impl Approvals {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            targets: BTreeMap::new(),
            requests: BTreeMap::new(),
        }
    }
    pub fn attach(&mut self, task: &str, owner: Owner, config: &mut Config) {
        for (name, server) in &config.mcp_servers {
            let key = Uuid::new_v4().to_string();
            self.targets.insert(
                key.clone(),
                Arc::new(Target {
                    task: task.into(),
                    owner: owner.clone(),
                    name: name.clone(),
                    server: server.clone(),
                    client: OnceCell::new(),
                }),
            );
            config.relays.insert(
                name.clone(),
                format!("http://127.0.0.1:{}/mcp/{key}", self.port),
            );
        }
    }
    pub fn remove(&mut self, task: &str) {
        self.targets.retain(|_, v| v.task != task);
        self.requests.retain(|_, v| v.task != task);
    }
    pub fn clear(&mut self) {
        self.targets.clear();
        self.requests.clear();
    }
    pub fn pending(&self, task: &str, grant: Option<&LocalDeviceGrant>) -> Option<Value> {
        self.requests.iter().find(|(_,p)|p.task==task && !p.send.is_closed() && authorized(&p.owner,grant))
            .map(|(id,p)|json!({"id":id,"server":p.server,"native":p.native,"tool":p.args["name"],"arguments":p.args["arguments"]}))
    }
}
#[derive(Deserialize)]
pub(in crate::local_service) struct Decision {
    id: String,
    window: String,
    allow: Option<bool>,
}
pub(in crate::local_service) async fn decide(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    AxumPath(task): AxumPath<String>,
    Json(req): Json<Decision>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut g = state.inner.lock().await;
    check_bearer(&headers, &g.bearer_token)?;
    let stale = || {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"工具确认已失效"})),
        )
    };
    if g.mcp_calls
        .pending(&task, g.grant.as_ref())
        .is_none_or(|p| p["id"] != req.id)
    {
        return Err(stale());
    }
    let pending = g.mcp_calls.requests.get_mut(&req.id).ok_or_else(stale)?;
    let now = std::time::Instant::now();
    if req.window.is_empty() || req.window.len() > 64 {
        return Err(stale());
    }
    let holder = pending
        .claim
        .as_ref()
        .filter(|(_, until)| *until > now)
        .map(|(id, _)| id);
    let Some(allow) = req.allow else {
        let claimed = holder.is_none_or(|id| id == &req.window);
        if claimed {
            pending.claim = Some((req.window, now + Duration::from_secs(12)));
        }
        return Ok(Json(json!({"claimed":claimed})));
    };
    if holder != Some(&req.window) {
        return Err(stale());
    }
    let call = g.mcp_calls.requests.remove(&req.id).ok_or_else(stale)?;
    call.send.send(allow).map_err(|_| stale())?;
    push_audit(
        &mut g,
        if call.native {
            "codex.approval"
        } else {
            "mcp.call"
        },
        if allow { "allow" } else { "deny" },
        None,
        format!("{} {} {}", task, call.server, call.args["name"]),
    );
    Ok(Json(json!({"accepted":true})))
}
pub(in crate::local_service) fn request_native(
    state: &Arc<Mutex<LocalServiceInner>>,
    task: &str,
    owner: &Owner,
    tool: &str,
    arguments: &Value,
) -> bool {
    let active = |g: &LocalServiceInner| {
        authorized(owner, g.grant.as_ref())
            && g.tasks.get(task).is_some_and(|rec| {
                rec.status == LocalTaskStatus::Running
                    && g.projects.verify_authorized_root(&rec.project_dir).is_ok()
            })
    };
    if arguments.to_string().len() > 32768 {
        return false;
    }
    let (send, wait) = oneshot::channel();
    let id = Uuid::new_v4().to_string();
    {
        let mut g = state.blocking_lock();
        if !active(&g) {
            return false;
        }
        g.mcp_calls.requests.insert(
            id.clone(),
            Pending {
                claim: None,
                owner: owner.clone(),
                task: task.to_owned(),
                server: "Codex".into(),
                native: true,
                args: json!({"name":tool,"arguments":arguments}),
                send,
            },
        );
    }
    let allowed = tokio::runtime::Handle::current().block_on(async {
        matches!(
            tokio::time::timeout(Duration::from_secs(90), wait).await,
            Ok(Ok(true))
        )
    });
    let mut g = state.blocking_lock();
    g.mcp_calls.requests.remove(&id);
    allowed && active(&g)
}

fn active(g: &LocalServiceInner, key: &str) -> Option<Arc<Target>> {
    let t = g.mcp_calls.targets.get(key)?;
    let rec = g.tasks.get(&t.task)?;
    (rec.status == LocalTaskStatus::Running
        && t.authorized(g.grant.as_ref())
        && g.projects.verify_authorized_root(&rec.project_dir).is_ok())
    .then(|| t.clone())
}
async fn call(
    state: &LocalServiceState,
    key: &str,
    t: &Arc<Target>,
    params: &Value,
) -> Result<Value> {
    let name = params["name"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("missing tool"))?;
    let mut request = rmcp::model::CallToolRequestParams::new(name.to_owned());
    request.arguments = params
        .get("arguments")
        .map(|a| serde_json::from_value(a.clone()))
        .transpose()?;
    let args = json!({"name":name,"arguments":request.arguments});
    ensure!(args.to_string().len() <= 8192, "tool arguments too long");
    let id = Uuid::new_v4().to_string();
    let (send, wait) = oneshot::channel();
    {
        let mut g = state.inner.lock().await;
        ensure!(active(&g, key).is_some(), "expired");
        g.mcp_calls.requests.retain(|_, p| !p.send.is_closed());
        g.mcp_calls.requests.insert(
            id.clone(),
            Pending {
                claim: None,
                task: t.task.clone(),
                owner: t.owner.clone(),
                server: t.name.clone(),
                native: false,
                args,
                send,
            },
        );
    }
    let allowed = matches!(
        tokio::time::timeout(Duration::from_secs(90), wait).await,
        Ok(Ok(true))
    );
    {
        let mut g = state.inner.lock().await;
        g.mcp_calls.requests.remove(&id);
        if !allowed || active(&g, key).is_none() {
            return Ok(
                json!({"isError":true,"content":[{"type":"text","text":"Tool permission denied or expired. Do not retry."}]}),
            );
        }
    }
    let client = t
        .client
        .get()
        .ok_or_else(|| anyhow::anyhow!("not initialized"))?;
    Ok(json!(
        tokio::time::timeout(Duration::from_secs(75), client.call_tool(request)).await??
    ))
}
pub(in crate::local_service) async fn relay(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    AxumPath(key): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    if headers.contains_key("origin") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let target = {
        let g = state.inner.lock().await;
        let Some(target) = active(&g, &key) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        target
    };
    let Some(id) = body.get("id") else {
        return StatusCode::ACCEPTED.into_response();
    };
    let params = &body["params"];
    let result:Result<Value>=async{
        Ok(match body["method"].as_str(){
            Some("initialize")=>json!({"protocolVersion":params["protocolVersion"],"capabilities":{"tools":{}},"serverInfo":{"name":target.name,"version":"1.0"}}),
            Some("ping")=>json!({}),
            Some("tools/list")=>{
                let tools=tokio::time::timeout(Duration::from_secs(15),async{
                    let client=target.client.get_or_try_init(||connect(&target.server)).await?;
                    client.list_all_tools().await.map_err(anyhow::Error::from)
                }).await??;
                json!({"tools":tools})
            }
            Some("tools/call")=>call(&state,&key,&target,params).await?,
            _=>anyhow::bail!("unsupported"),
        })
    }.await;
    Json(match result {
        Ok(v) => json!({"jsonrpc":"2.0","id":id,"result":v}),
        Err(_) => {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"MCP request failed"}})
        }
    })
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn only_owner_can_decide_once_and_cancellation_drops_waiters() {
        let dir = tempfile::tempdir().unwrap();
        let grant = LocalDeviceGrant {
            tenant_id: "tenant".into(),
            user_id: "user".into(),
            device_id: "device".into(),
            grant_id: None,
            control_url: None,
            control_bearer_token: None,
            authorized_model_routes: vec![],
            approved_plugins: vec![],
            require_tool_approval: true,
            expires_at_unix: now_unix_secs() + 60,
            revoked: false,
        };
        let state = LocalServiceState::new(
            LocalServiceConfig {
                port: 1234,
                bearer_token: "test".into(),
                data_dir: dir.path().to_owned(),
                initial_grant: Some(grant.clone()),
            },
            Arc::new(Notify::new()),
        );
        let mut config: Config =
            serde_json::from_value(json!({"mcpServers":{"demo":{"command":"unused"}}})).unwrap();
        let (send, wait) = oneshot::channel();
        {
            let mut g = state.inner.lock().await;
            g.mcp_calls.attach(
                "task",
                ("tenant".into(), "user".into(), "device".into(), None),
                &mut config,
            );
            let target = g.mcp_calls.targets.values().next().unwrap().clone();
            g.mcp_calls.requests.insert(
                "once".into(),
                Pending {
                    claim: None,
                    task: target.task.clone(),
                    owner: target.owner.clone(),
                    server: target.name.clone(),
                    native: false,
                    args: json!({"name":"write"}),
                    send,
                },
            );
            let mut other = grant.clone();
            other.user_id = "other".into();
            assert!(g.mcp_calls.pending("task", Some(&other)).is_none());
            assert!(g.mcp_calls.pending("unrelated", Some(&grant)).is_none());
            let mut args = vec!["exec".into()];
            config.add_args(&mut args, false);
            assert!(!args[2].contains("unused"));
            assert!(args[2].contains("http://127.0.0.1:1234/mcp/"));
        }
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer test".parse().unwrap());
        let respond = |headers| {
            decide(
                State(state.clone()),
                headers,
                AxumPath("task".into()),
                Json(Decision {
                    id: "once".into(),
                    window: "first".into(),
                    allow: Some(false),
                }),
            )
        };
        assert!(respond(HeaderMap::new()).await.is_err());
        assert!(respond(headers.clone()).await.is_err());
        let claim = |window: &str, allow| {
            decide(
                State(state.clone()),
                headers.clone(),
                AxumPath("task".into()),
                Json(Decision {
                    id: "once".into(),
                    window: window.into(),
                    allow,
                }),
            )
        };
        assert_eq!(claim("first", None).await.unwrap().0["claimed"], true);
        assert_eq!(claim("second", None).await.unwrap().0["claimed"], false);
        assert!(claim("second", Some(true)).await.is_err());
        state
            .inner
            .lock()
            .await
            .mcp_calls
            .requests
            .get_mut("once")
            .unwrap()
            .claim = Some(("first".into(), std::time::Instant::now()));
        assert_eq!(claim("second", None).await.unwrap().0["claimed"], true);
        assert!(respond(headers.clone()).await.is_err());
        assert!(claim("second", Some(false)).await.is_ok());
        assert!(!wait.await.unwrap());
        assert!(respond(headers).await.is_err());
        let (send, wait) = oneshot::channel();
        let mut g = state.inner.lock().await;
        let target = g.mcp_calls.targets.values().next().unwrap().clone();
        g.mcp_calls.requests.insert(
            "cancel".into(),
            Pending {
                claim: None,
                task: target.task.clone(),
                owner: target.owner.clone(),
                server: target.name.clone(),
                native: false,
                args: json!({"name":"write"}),
                send,
            },
        );
        g.mcp_calls.remove("task");
        assert!(wait.await.is_err());
        assert!(g.mcp_calls.targets.is_empty());
    }
}
