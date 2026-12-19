use super::*;

#[derive(Default)]
struct Probe {
    started: tokio::sync::Notify,
    tool: Mutex<Option<Uuid>>,
    text: Mutex<String>,
}

impl TurnSink for Probe {
    async fn thread(&self) -> Result<Option<Uuid>> {
        Ok(None)
    }
    async fn bind(&self, _: Uuid) -> Result<()> {
        Ok(())
    }
    async fn text(&self, text: &str) -> Result<()> {
        self.text.lock().await.push_str(text);
        Ok(())
    }
    async fn tool_started(&self, id: Uuid, kind: &'static str) -> Result<()> {
        ensure!(kind == "execute" && self.tool.lock().await.replace(id).is_none());
        self.started.notify_one();
        Ok(())
    }
    async fn tool_finished(&self, id: Uuid, outcome: ToolOutcome) -> Result<()> {
        ensure!(matches!(outcome, ToolOutcome::Completed));
        ensure!(self.tool.lock().await.take() == Some(id));
        Ok(())
    }
}

#[tokio::test]
#[ignore = "requires a development runtime with native Codex"]
async fn native_cli_steer_during_command() -> Result<()> {
    let name = std::env::var("PRAXIS_TEST_CODEX_CONTAINER")?;
    ensure!(
        name.starts_with("praxis-runtime-")
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    );
    let mut cmd = Command::new("docker");
    cmd.args([
        "exec",
        "-i",
        "-w",
        "/",
        &name,
        "env",
        "-i",
        "PATH=/usr/bin:/bin",
        "node",
        "-e",
        include_str!("fixture.cjs"),
    ]);
    let mut server = Server::spawn(cmd).await?;
    // Exercise real protocol and sandbox without requesting a personal account.
    let r = server
        .call(
            "thread/start",
            json!({"approvalPolicy":"on-request","approvalsReviewer":"user"}),
        )
        .await?;
    ensure!(
        r["modelProvider"] == "fixture"
            && r["activePermissionProfile"]["id"] == "praxis-runtime"
            && r["sandbox"]["networkAccess"] == false
            && r["sandbox"]["type"] == "workspaceWrite"
            && r["cwd"]
                .as_str()
                .is_some_and(|s| s.starts_with("/tmp/praxis-turn-")),
        "unexpected test thread settings"
    );
    let thread = r["thread"]["id"].as_str().context("thread")?.to_owned();
    let input = |text: &str| vec![json!({"type":"text","text":text,"text_elements":[]})];
    let start = server
        .call(
            "turn/start",
            json!({"threadId":thread,"input":input("probe")}),
        )
        .await?;
    let turn = start["turn"]["id"].as_str().context("turn")?.to_owned();
    let (sender, rx) = mpsc::channel(8);
    let active = ActiveTurn {
        session: "s".into(),
        run: "r".into(),
        thread,
        turn,
        sender,
        confirmed: Mutex::default(),
        cancel: CancellationToken::new(),
    };
    let sink = Probe::default();
    let (ok, ()) = timeout(Duration::from_secs(15), async {
        tokio::try_join!(
            server.receive_turn(&active.thread, &active.turn, &sink, rx),
            async {
                sink.started.notified().await;
                active
                    .steer("msg_probe", input("steer-proof"), false)
                    .await?;
                active.steer("msg_probe", input("steer-proof"), true).await
            }
        )
    })
    .await??;
    ensure!(ok && sink.tool.lock().await.is_none() && *sink.text.lock().await == "verified");
    drop(server.input);
    ensure!(timeout(Duration::from_secs(3), server.child.wait())
        .await??
        .success());
    Ok(())
}
