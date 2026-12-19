//! Local stdio only. The app-server owns the user's Codex login and thread.
use super::*;
use anyhow::{ensure, Context, Result};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
};

// A resumed thread can include notifications from previous turns. Never
// attribute those to a new task or offer to approve them in the active window.
fn current_turn(params: &Value, thread: &str, turn: Option<&str>) -> bool {
    !thread.is_empty()
        && params["threadId"] == thread
        && turn.is_some_and(|id| !id.is_empty() && params["turnId"] == id)
}

fn decision(
    method: &str,
    params: &Value,
    approve: &mut impl FnMut(&str, &Value) -> bool,
) -> Option<Value> {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            let tool = if method.contains("commandExecution") {
                "command"
            } else {
                "fileChange"
            };
            let allow = approve(tool, params);
            Some(json!({"decision":if allow {"accept"}else{"decline"}}))
        }
        "item/permissions/requestApproval" => {
            let mut granted = json!({});
            if approve("permissions", params) {
                for key in ["network", "fileSystem"] {
                    if !params["permissions"][key].is_null() {
                        granted[key] = params["permissions"][key].clone();
                    }
                }
            }
            Some(json!({"permissions":granted,"scope":"turn"}))
        }
        "mcpServer/elicitation/request" => Some(json!({"action":"decline","content":null})),
        _ => None,
    }
}

fn verify_fork(thread: &Value, source: &str, last_turn: &str) -> Result<()> {
    ensure!(thread["id"] != source, "Codex 未创建独立会话");
    ensure!(
        thread["turns"]
            .as_array()
            .and_then(|turns| turns.last())
            .is_some_and(|turn| turn["id"] == last_turn),
        "Codex 复制的历史范围与所选消息不一致"
    );
    Ok(())
}

fn text_delta(params: &Value) -> Option<Value> {
    let id = params["itemId"].as_str().filter(|id| !id.is_empty())?;
    let text = params["delta"].as_str().filter(|text| !text.is_empty())?;
    Some(json!({"type":"item.delta","item":{"type":"agent_message","id":id,"text":text}}))
}

fn item_event(method: &str, mut item: Value) -> Option<Value> {
    let kind = match item["type"].as_str()? {
        "agentMessage" => "agent_message",
        "commandExecution" => {
            item["aggregated_output"] = item["aggregatedOutput"].take();
            item["exit_code"] = item["exitCode"].take();
            "command_execution"
        }
        "fileChange" => {
            for change in item["changes"].as_array_mut()? {
                if change["kind"].is_object() {
                    change["kind"] = change["kind"]["type"].take();
                }
            }
            "file_change"
        }
        "mcpToolCall" => "mcp_tool_call",
        "webSearch" => "web_search",
        _ => return None,
    };
    item["type"] = json!(kind);
    Some(
        json!({"type":if method=="item/started" {"item.started"} else {"item.completed"},"item":item}),
    )
}

fn task_config(config: &Value, mcp: &mcp::Config) -> Result<Value> {
    // Disable inherited servers and plugins. Only Deck's per-task approval relays are exposed.
    let mut servers = json!({});
    if let Some(rows) = config["mcp_servers"].as_object() {
        for name in rows.keys() {
            ensure!(
                !mcp.relays.contains_key(name),
                "本机 Codex 已配置同名 MCP 服务，请更改 Deck 服务名称"
            );
            servers[name] = json!({"enabled":false});
        }
    }
    for (name, url) in &mcp.relays {
        servers[name] =
            json!({"url":url,"default_tools_approval_mode":"approve","tool_timeout_sec":180});
    }
    let mut plugins = json!({});
    if let Some(rows) = config["plugins"].as_object() {
        for name in rows.keys() {
            plugins[name] = json!({"enabled":false});
        }
    }
    Ok(json!({"mcp_servers":servers,"plugins":plugins,"notify":[],
        "features":{"hooks":false,"apps":false},"sandbox_workspace_write":{"network_access":false,"writable_roots":[]}}))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    path: &Path,
    root: &Path,
    prompt: &str,
    session: &Path,
    fork_points: (std::path::PathBuf, Option<std::path::PathBuf>),
    opts: &cli_models::Options,
    mcp: &mcp::Config,
    skills: Option<&Path>,
    plugins: &[String],
    on_spawn: impl FnOnce(u32),
    mut emit: impl FnMut(&str),
    mut approve: impl FnMut(&str, &Value) -> bool,
) -> Result<(Vec<String>, String, String)> {
    let mode = opts.approval_mode.as_deref().context("请选择审批方式")?;
    let full = mode == "full";
    if full {
        ensure!(
            approve("fullAccess", &json!({"cwd":root})),
            "本次完全访问未获授权"
        );
    }
    let reviewer = if mode == "auto" {
        "auto_review"
    } else {
        "user"
    };
    let policy = if full { "never" } else { "on-request" };
    let sandbox = if full {
        "danger-full-access"
    } else {
        "workspace-write"
    };
    let saved = if session.exists() {
        Some(Uuid::parse_str(std::fs::read_to_string(session)?.trim())?)
    } else {
        None
    };
    // Only resolve a task marker created for this owner, device and project.
    // Never accept a native thread id supplied by the renderer.
    let fork = fork_points
        .1
        .map(|file| -> Result<(String, String)> {
            ensure!(saved.is_none(), "目标任务已有 Codex 会话");
            let marker = std::fs::read(file).context("找不到源任务的 Codex 复制点")?;
            Ok(serde_json::from_slice(&marker)?)
        })
        .transpose()?;
    let (images, _) = cli_images::prepare(
        &opts.images,
        false,
        prompt,
        &mut vec!["--".into(), prompt.into()],
    )
    .map_err(anyhow::Error::msg)?;
    let mut input = vec![json!({"type":"text","text":prompt,"text_elements":[]})];
    input.extend(
        images
            .iter()
            .map(|file| json!({"type":"localImage","path":file.path()})),
    );
    #[cfg(target_os = "macos")]
    let path = codex_runner::signed_codex(path).context("交互审批需要已签名的 Codex CLI")?;
    let mut cmd = Command::new(path);
    cmd.args([
        "app-server",
        "--listen",
        "stdio://",
        "-c",
        "features.hooks=false",
        "-c",
        "notify=[]",
    ])
    .current_dir(std::env::temp_dir())
    .env_clear()
    .envs(codex_runner::sanitized_codex_env(None, None))
    .env("PRAXIS_APPROVED_PLUGINS", plugins.join(","))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    if let Some(dir) = skills {
        cmd.env("PRAXIS_AUTHORIZED_SKILLS_DIR", dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn()?;
    on_spawn(child.id());
    let result = (|| -> Result<_> {
        let mut stdin = child.stdin.take().context("Codex stdin")?;
        let mut send = |msg: Value| writeln!(stdin, "{msg}");
        send(
            json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"verdent","version":"1.0"}}}),
        )?;
        let mut role_files = Vec::new();
        let mut thread = String::new();
        let mut events = Vec::new();
        let mut turn = None;
        for line in BufReader::new(child.stdout.take().context("Codex stdout")?).lines() {
            let msg: Value = serde_json::from_str(&line?)?;
            let params = &msg["params"];
            let method = msg["method"].as_str().unwrap_or("");
            if !method.is_empty() && msg.get("id").is_some() {
                let response = if current_turn(params, &thread, turn.as_deref()) {
                    decision(method, params, &mut approve)
                } else {
                    None
                };
                send(match response {
                    Some(result) => json!({"id":msg["id"],"result":result}),
                    None => {
                        json!({"id":msg["id"],"error":{"code":-32601,"message":"Unsupported request"}})
                    }
                })?;
                continue;
            }
            if let Some(id) = msg["id"].as_u64() {
                ensure!(
                    msg["error"].is_null(),
                    "Codex 请求失败：{}",
                    msg["error"]["message"].as_str().unwrap_or("未知错误")
                );
                let r = &msg["result"];
                match id {
                    1 => {
                        send(json!({"method":"initialized"}))?;
                        send(json!({"id":2,"method":"config/read","params":{"cwd":root}}))?;
                    }
                    2 => {
                        let mut p = json!({"cwd":root,"model":opts.model,"approvalPolicy":policy,"approvalsReviewer":reviewer,
                            "sandbox":sandbox,"config":task_config(&r["config"],mcp)?});
                        role_files.extend(super::subagents::codex(
                            &opts.roles,
                            &r["config"]["agents"],
                            &mut p["config"],
                        )?);
                        let method = if let Some((source, last_turn)) = &fork {
                            p["threadId"] = json!(source);
                            p["lastTurnId"] = json!(last_turn);
                            "thread/fork"
                        } else if let Some(id) = saved {
                            p["threadId"] = json!(id.to_string());
                            "thread/resume"
                        } else {
                            "thread/start"
                        };
                        send(json!({"id":3,"method":method,"params":p}))?;
                    }
                    3 => {
                        ensure!(
                            r["approvalPolicy"] == policy
                                && r["approvalsReviewer"] == reviewer
                                && r["sandbox"]["type"]
                                    == if full {
                                        "dangerFullAccess"
                                    } else {
                                        "workspaceWrite"
                                    }
                                && (full || r["sandbox"]["networkAccess"] == false),
                            "Codex 未应用所选审批策略"
                        );
                        let actual = Uuid::parse_str(
                            r["thread"]["id"].as_str().context("Codex 未返回会话")?,
                        )?;
                        ensure!(
                            saved.is_none_or(|id| id == actual),
                            "Codex 恢复了不同的会话"
                        );
                        if let Some((source, last_turn)) = &fork {
                            verify_fork(&r["thread"], source, last_turn)?;
                        }
                        thread = actual.to_string();
                        if let Some(model) = &opts.model {
                            ensure!(r["model"] == model.as_str(), "Codex 未应用所选模型");
                        }
                        send(
                            json!({"id":4,"method":"turn/start","params":{"threadId":thread,"input":input,
                            "model":opts.model,"effort":opts.effort,"approvalPolicy":policy,"approvalsReviewer":reviewer}}),
                        )?;
                    }
                    4 => {
                        turn = Some(
                            r["turn"]["id"]
                                .as_str()
                                .context("Codex 未返回任务")?
                                .to_owned(),
                        )
                    }
                    _ => {}
                }
                continue;
            }
            if thread.is_empty() || params["threadId"] != thread {
                continue;
            }
            match method {
                "item/started" | "item/completed" | "item/agentMessage/delta"
                    if current_turn(params, &thread, turn.as_deref()) =>
                {
                    let event = if method == "item/agentMessage/delta" {
                        text_delta(params)
                    } else {
                        item_event(method, params["item"].clone())
                    };
                    if let Some(event) = event {
                        let line = event.to_string();
                        emit(&line);
                        events.push(line);
                    }
                }
                "turn/completed"
                    if turn.is_some() && params["turn"]["id"].as_str() == turn.as_deref() =>
                {
                    ensure!(
                        params["turn"]["status"] == "completed",
                        "{}",
                        params["turn"]["error"]["message"]
                            .as_str()
                            .unwrap_or("Codex 任务未完成")
                    );
                    let marker = serde_json::to_vec(&(&thread, &params["turn"]["id"]))?;
                    std::fs::write(&fork_points.0, marker)?;
                    std::fs::write(session, &thread)?;
                    let diff = codex_runner::task_diff(root, &events);
                    return Ok((events, diff, "completed".to_owned()));
                }
                _ => {}
            }
        }
        anyhow::bail!("Codex 会话意外退出，请检查本机 CLI 是否支持 app-server")
    })();
    if child.try_wait()?.is_none() {
        if result.is_err() {
            codex_runner::kill_process_tree(child.id());
        }
        for _ in 0..20 {
            if child.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        if child.try_wait()?.is_none() {
            let _ = child.kill();
        }
    }
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fork_requires_distinct_thread_and_exact_turn_boundary() {
        let thread = json!({"id":"new","turns":[{"id":"one"},{"id":"two"}]});
        assert!(verify_fork(&thread, "old", "two").is_ok());
        assert!(verify_fork(&thread, "new", "two").is_err());
        assert!(verify_fork(&thread, "old", "one").is_err());
        assert!(verify_fork(&json!({"id":"new","turns":[]}), "old", "two").is_err());
    }

    #[test]
    fn assistant_delta_preserves_id_and_whitespace() {
        assert_eq!(
            text_delta(&json!({"itemId":"a","delta":" " })).unwrap(),
            json!({"type":"item.delta","item":{"type":"agent_message","id":"a","text":" "}})
        );
        assert!(text_delta(&json!({"delta":"partial"})).is_none());
        assert!(text_delta(&json!({"itemId":"a","delta":""})).is_none());
    }

    #[test]
    fn approval_and_tool_cards_belong_to_the_active_turn() {
        let params = json!({"threadId":"thread","turnId":"current"});
        assert!(current_turn(&params, "thread", Some("current")));
        assert!(!current_turn(&params, "thread", None));
        assert!(!current_turn(&params, "thread", Some("previous")));
        assert!(!current_turn(&params, "different", Some("current")));
        assert!(!current_turn(
            &json!({"threadId":"thread"}),
            "thread",
            Some("current")
        ));
    }

    #[test]
    fn never_approve_for_session_or_expand_requested_permissions() {
        let params = json!({"permissions":{"network":{"enabled":true},"fileSystem":null}});
        for method in [
            "item/fileChange/requestApproval",
            "item/commandExecution/requestApproval",
        ] {
            assert_eq!(
                decision(method, &params, &mut |_, _| true).unwrap()["decision"],
                "accept"
            );
            assert_eq!(
                decision(method, &params, &mut |_, _| false).unwrap()["decision"],
                "decline"
            );
        }
        assert_eq!(
            decision("item/permissions/requestApproval", &params, &mut |_, _| {
                false
            }),
            Some(json!({"scope":"turn","permissions":{}}))
        );
        assert_eq!(
            decision("item/permissions/requestApproval", &params, &mut |_, _| {
                true
            }),
            Some(json!({"scope":"turn","permissions":{"network":{"enabled":true}}}))
        );
        assert!(decision("unknown", &params, &mut |_, _| panic!()).is_none());
    }
    #[test]
    fn converts_native_items_for_existing_tool_cards() {
        let cmd = item_event(
            "item/completed",
            json!({"type":"commandExecution","id":"x","exitCode":1,"aggregatedOutput":"failed"}),
        )
        .unwrap();
        assert_eq!(cmd["item"]["exit_code"], 1);
        assert_eq!(cmd["item"]["aggregated_output"], "failed");
        let file = item_event(
            "item/completed",
            json!({"type":"fileChange","changes":[{"kind":{"type":"add"},"path":"new"}]}),
        )
        .unwrap();
        assert_eq!(file["item"]["changes"][0]["kind"], "add");
        assert!(item_event("item/completed", json!({"type":"reasoning"})).is_none());
    }
    #[test]
    fn task_uses_deck_relays_only() {
        let mut mcp = mcp::Config::default();
        mcp.relays
            .insert("own".into(), "http://127.0.0.1:1234/example".into());
        let cfg = task_config(
            &json!({"mcp_servers":{"other":{}},"plugins":{"test":{}}}),
            &mcp,
        )
        .unwrap();
        assert_eq!(cfg["mcp_servers"]["other"]["enabled"], false);
        assert_eq!(cfg["plugins"]["test"]["enabled"], false);
        assert_eq!(
            cfg["mcp_servers"]["own"]["url"],
            "http://127.0.0.1:1234/example"
        );
        assert!(task_config(&json!({"mcp_servers":{"own":{}}}), &mcp).is_err());
    }
}
