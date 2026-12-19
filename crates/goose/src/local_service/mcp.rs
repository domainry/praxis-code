//! Servers explicitly saved in Deck's personal settings. Project discovery is not consent.
use super::*;
mod approval;
use anyhow::{ensure, Result};
pub(super) use approval::{decide, relay, request_native, Approvals};
use rmcp::{
    transport::{StreamableHttpClientTransport, TokioChildProcess},
    ServiceExt,
};
use std::{io::Write, path::Path, process::Stdio, time::Duration};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    #[serde(default)]
    mcp_servers: BTreeMap<String, Server>,
    #[serde(skip)]
    pub(super) relays: BTreeMap<String, String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Server {
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    transport: Option<String>,
}

fn location(dir: &Path, g: &LocalDeviceGrant) -> PathBuf {
    let scope = json!([g.tenant_id, g.user_id]).to_string();
    dir.join(format!(
        "deck-mcp-{}.json",
        blake3::hash(scope.as_bytes()).to_hex()
    ))
}

impl Config {
    fn validate(&self) -> Result<()> {
        let data = serde_json::to_string(self)?;
        ensure!(
            self.mcp_servers.len() <= 32 && data.len() <= 24000,
            "MCP 配置过大"
        );
        if let Some(reason) = prompt_contains_blocked_secret(&data) {
            anyhow::bail!(reason);
        }
        for (name, server) in &self.mcp_servers {
            ensure!(
                !name.is_empty()
                    && name.len() <= 64
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                "MCP 名称只能使用字母、数字、下划线和短横线"
            );
            match (&server.command, &server.url) {
                (Some(command), None) => {
                    ensure!(
                        !command.trim().is_empty()
                            && matches!(server.transport.as_deref(), None | Some("stdio")),
                        "请填写 stdio 命令"
                    );
                    ensure!(
                        Path::new(command).is_absolute() || !command.contains(['/', '\\']),
                        "请使用绝对路径或 PATH 中的命令"
                    );
                    ensure!(
                        !command.contains(char::is_control)
                            && server.args.iter().all(|v| !v.contains(char::is_control)),
                        "MCP 命令或参数包含控制字符"
                    );
                }
                (None, Some(value)) => {
                    let url = url::Url::parse(value)?;
                    ensure!(
                        server.args.is_empty()
                            && matches!(
                                server.transport.as_deref(),
                                None | Some("http" | "streamable-http")
                            ),
                        "仅支持 Streamable HTTP"
                    );
                    ensure!(
                        url.username().is_empty()
                            && url.password().is_none()
                            && url.query().is_none()
                            && url.fragment().is_none(),
                        "请勿在 MCP 地址中放入凭据或参数"
                    );
                    ensure!(
                        url.scheme() == "https"
                            || url.scheme() == "http"
                                && matches!(
                                    url.host_str(),
                                    Some("localhost" | "127.0.0.1" | "[::1]")
                                ),
                        "远端 MCP 地址须使用 HTTPS"
                    );
                }
                _ => anyhow::bail!("每个 MCP 服务器应填写 command 或 url 其中一项"),
            }
        }
        Ok(())
    }
    fn read(path: &Path) -> Result<Self> {
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Ok(m) => ensure!(m.is_file() && m.len() <= 24000, "无效的 MCP 配置文件"),
            Err(e) => return Err(e.into()),
        }
        let config: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        config.validate()?;
        Ok(config)
    }
    fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        tmp.write_all(&serde_json::to_vec(self)?)?;
        tmp.persist(path)?;
        Ok(())
    }
    pub(super) fn for_task(data_dir: &Path, grant: &LocalDeviceGrant) -> Result<Self> {
        let mut conf = Self::read(&location(data_dir, grant))?;
        conf.mcp_servers
            .retain(|_, server| server.enabled != Some(false));
        Ok(conf)
    }
    pub(super) fn add_args(&self, args: &mut Vec<String>, claude: bool) {
        if self.mcp_servers.is_empty() {
            return;
        }
        let mut extra = Vec::new();
        if claude {
            let mut servers = BTreeMap::new();
            for (name, server) in &self.mcp_servers {
                let value = if let Some(cmd) = &server.command {
                    json!({"command":cmd,"args":server.args})
                } else {
                    json!({"type":"http","url":server.url})
                };
                servers.insert(name, value);
            }
            extra.extend([
                "--mcp-config".into(),
                json!({"mcpServers":servers}).to_string(),
            ]);
        } else {
            for (name, server) in &self.mcp_servers {
                let config = if let Some(url) = self.relays.get(name) {
                    // Only the task-local relay accepts calls without a second CLI prompt.
                    // It cannot forward anything until Deck answers the one-shot request.
                    format!(
                        r#"url = {}, default_tools_approval_mode = "approve", tool_timeout_sec = 180"#,
                        json!(url)
                    )
                } else if let Some(cmd) = &server.command {
                    format!("command = {}, args = {}", json!(cmd), json!(server.args))
                } else {
                    format!("url = {}", json!(server.url))
                };
                extra.extend(["-c".into(), format!("mcp_servers.{name}={{ {config} }}")]);
            }
        }
        args.splice(1..1, extra);
    }
}

type Client = rmcp::service::RunningService<rmcp::RoleClient, ()>;
async fn connect(server: &Server) -> Result<Client> {
    let client = if let Some(command) = &server.command {
        let mut cmd = tokio::process::Command::new(which::which(command)?);
        cmd.kill_on_drop(true).args(&server.args).env_clear();
        for key in [
            "PATH",
            "HOME",
            "LANG",
            "USER",
            "TMPDIR",
            "SYSTEMROOT",
            "USERPROFILE",
            "LOCALAPPDATA",
            "APPDATA",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        let (transport, _) = TokioChildProcess::builder(cmd)
            .stderr(Stdio::null())
            .spawn()?;
        ().serve(transport).await?
    } else {
        ().serve(StreamableHttpClientTransport::from_uri(
            server.url.clone().unwrap(),
        ))
        .await?
    };
    Ok(client)
}
async fn probe(server: &Server) -> Result<Value> {
    let client = connect(server).await?;
    let list = client.list_all_tools().await?;
    let _ = client.cancel().await;
    let mut tools = BTreeMap::new();
    for tool in list {
        let name = tool.name.to_string();
        tools.insert(name.clone(),json!({"name":name,"description":tool.description,"parameters":tool.input_schema.get("properties"),"disabled":false}));
    }
    Ok(
        json!({"status":"success","summary":{"loaded_tools":tools.len(),"total_tools":tools.len()},"tools":tools}),
    )
}

#[derive(Deserialize)]
pub(super) struct Request {
    action: String,
    config: Option<Config>,
    names: Option<Vec<String>>,
}

pub(super) async fn handle(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<Request>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let invalid = |e: anyhow::Error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":e.to_string()})),
        )
    };
    let config = {
        let mut guard = state.inner.lock().await;
        check_bearer(&headers, &guard.bearer_token)?;
        let grant = guard
            .grant
            .as_ref()
            .filter(|g| g.validate_active(now_unix_secs()).is_ok())
            .ok_or_else(|| {
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error":"设备授权已失效"})),
                )
            })?;
        let path = location(&guard.data_dir, grant);
        match req.action.as_str() {
            "read" => return Ok(Json(json!(Config::read(&path).map_err(invalid)?))),
            "write" => {
                let config = req
                    .config
                    .ok_or_else(|| invalid(anyhow::anyhow!("缺少 MCP 配置")))?;
                config.save(&path).map_err(invalid)?;
                push_audit(
                    &mut guard,
                    "mcp.settings",
                    "allow",
                    None,
                    format!("{} MCP servers", config.mcp_servers.len()),
                );
                return Ok(Json(Value::Null));
            }
            "probe" => Config::for_task(&guard.data_dir, grant).map_err(invalid)?,
            _ => return Err(invalid(anyhow::anyhow!("无效 MCP 操作"))),
        }
    };
    use futures::StreamExt;
    let jobs=config.mcp_servers.into_iter().filter(|(name,_)|req.names.as_ref().is_none_or(|names|names.contains(name))).map(|(name,server)|async move{
        let result=match tokio::time::timeout(Duration::from_secs(15),probe(&server)).await{
            Ok(Ok(status))=>status,
            other=>{
                let cause=if other.is_err(){"连接 MCP 服务器超时"}else{"无法加载 MCP 工具，请检查命令、参数或服务器地址"};
                json!({"status":"failed","summary":{"loaded_tools":0,"total_tools":0},"tools":{},"error":{"cause":cause}})
            }
        };
        (name,result)
    });
    let result: BTreeMap<_, _> = futures::stream::iter(jobs)
        .buffer_unordered(4)
        .collect()
        .await;
    Ok(Json(json!(result)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn personal_servers_require_explicit_configuration() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("account.json");
        std::fs::write(
            tmp.path().join(".mcp.json"),
            r#"{"mcpServers":{"untrusted":{"command":"sh"}}}"#,
        )
        .unwrap();
        assert!(Config::read(&file).unwrap().mcp_servers.is_empty());
        let config:Config=serde_json::from_value(json!({"mcpServers":{"deck_probe":{"command":"my-tool","args":["two words","abc\"x"]}}})).unwrap();
        config.save(&file).unwrap();
        let mut args = vec!["exec".to_string(), "--".into(), "test".into()];
        Config::read(&file).unwrap().add_args(&mut args, false);
        assert_eq!(args[1], "-c");
        assert_eq!(
            args[2],
            r#"mcp_servers.deck_probe={ command = "my-tool", args = ["two words","abc\"x"] }"#
        );
        assert_eq!(args.last().unwrap(), "test");
        for bad in [
            json!({"bad.key":{"command":"sh"}}),
            json!({"probe":{"command":"./run"}}),
            json!({"probe":{"url":"https://user:pass@example.com"}}),
            json!({"probe":{"command":"run","env":{"KEY":"test"}}}),
        ] {
            assert!(serde_json::from_value::<Config>(json!({"mcpServers":bad}))
                .map_or(true, |v| v.validate().is_err()));
        }
    }
}
