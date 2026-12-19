use super::*;
use crate::local_service::cli_models::managed_codex::turn::{
    ToolOutcome, Turn, TurnSink, PROVIDER,
};
use praxis_protocol::{
    ConversationContentBlock, ConversationRunAccepted, ConversationSession,
    ConversationSessionList, CreateConversationSessionRequest, Run as ProtocolRun,
    SteerConversationRunRequest, SubmitConversationPromptRequest,
};
use serde_json::json;

const PRAXIS_TOOL_APPROVAL_TTL_MILLIS: i64 = 2 * 60 * 1000;

fn praxis_tool_approval_expiry(requested_at: DurableUnixMillis) -> Option<DurableUnixMillis> {
    requested_at
        .0
        .checked_add(PRAXIS_TOOL_APPROVAL_TTL_MILLIS)
        .map(DurableUnixMillis)
}

struct PreparedPraxisRun {
    native: Option<Turn>,
    accepted: ConversationRunAccepted,
    message: Message,
    cancel_token: CancellationToken,
}

enum PreparedPraxisPrompt {
    Accepted(ConversationRunAccepted),
    Execute(Box<PreparedPraxisRun>),
}

enum PraxisRunStart {
    Started,
    AlreadyActive,
}

struct NativeSink<'a> {
    app: &'a RuntimeApplication,
    session: &'a str,
    run: &'a str,
}

impl TurnSink for NativeSink<'_> {
    async fn thread(&self) -> anyhow::Result<Option<Uuid>> {
        let Some((provider, id)) = self
            .app
            .project_manager()
            .storage()
            .external_agent_session_binding(self.session)
            .await?
        else {
            return Ok(None);
        };
        anyhow::ensure!(provider == PROVIDER, "unexpected Codex binding");
        Ok(Some(Uuid::parse_str(&id)?))
    }
    async fn bind(&self, thread: Uuid) -> anyhow::Result<()> {
        self.app
            .project_manager()
            .storage()
            .bind_external_agent_session(self.session, PROVIDER, &thread.to_string(), false)
            .await
    }
    async fn tool_started(&self, id: Uuid, kind: &'static str) -> anyhow::Result<()> {
        let message = Message::assistant()
            .with_tool_request_with_metadata(
                id.to_string(),
                Ok(CallToolRequestParams::new("external_tool")),
                None,
                Some(json!({"goose.acp.kind":kind})),
            )
            .with_generated_id();
        self.app
            .append_agent_message_event(self.session, self.run, &message)
            .await
            .map_err(|_| anyhow::anyhow!("cannot store Codex tool request"))
    }
    async fn tool_finished(&self, id: Uuid, outcome: ToolOutcome) -> anyhow::Result<()> {
        let result = match outcome {
            ToolOutcome::Completed => CallToolResult::success(Vec::new()),
            ToolOutcome::Failed => CallToolResult::error(Vec::new()),
            ToolOutcome::Denied => {
                let mut result = CallToolResult::error(Vec::new());
                result.structured_content = Some(json!({"reason":"workspace_permission_denied"}));
                result
            }
        };
        let message = Message::assistant()
            .with_tool_response(id.to_string(), Ok(result))
            .with_generated_id();
        self.app
            .append_agent_message_event(self.session, self.run, &message)
            .await
            .map_err(|_| anyhow::anyhow!("cannot store Codex tool result"))
    }
    async fn text(&self, text: &str) -> anyhow::Result<()> {
        self.app
            .append_agent_message_event(
                self.session,
                self.run,
                &Message::assistant().with_text(text).with_generated_id(),
            )
            .await
            .map_err(|_| anyhow::anyhow!("cannot store Codex reply"))
    }
}

impl RuntimeApplication {
    fn is_codex_route(&self) -> bool {
        matches!(&self.route.provider,RuntimeApplicationProvider::ExternalAgent(name) if name==crate::providers::codex_acp::CODEX_ACP_PROVIDER_NAME)
    }

    pub(crate) fn project_manager(&self) -> &crate::session::SessionManager {
        &self.services.session_manager
    }
    fn model_lock(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.model_changes.lock().unwrap();
        locks.retain(|_, l| l.strong_count() > 0);
        if let Some(lock) = locks.get(id).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(id.into(), Arc::downgrade(&lock));
        lock
    }

    pub(crate) async fn agent_catalog(
        &self,
        id: Option<&str>,
        selection: Option<&str>,
    ) -> Result<serde_json::Value, agent_client_protocol::Error> {
        use crate::acp::ACP_CURRENT_MODEL;
        let reject = agent_client_protocol::Error::invalid_params;
        let RuntimeApplicationProvider::ExternalAgent(provider) = &self.route.provider else {
            return Err(reject());
        };
        let pinned = &self.route.model_config.model_name;
        let (default, models) = if pinned == ACP_CURRENT_MODEL {
            self.services.providers.agent_models().ok_or_else(reject)?
        } else {
            (pinned.clone(), vec![pinned.clone()])
        };
        let mut current = default;
        if let Some(id) = id {
            let _guard = self.model_lock(id).try_lock_owned().map_err(|_| reject())?;
            let mut config = self
                .services
                .model_config_for_session(id)
                .await
                .map_err(|_| reject())?;
            if let Some(model) = selection {
                if self
                    .project_manager()
                    .get_session(id, false)
                    .await
                    .map_err(|_| reject())?
                    .provider_name
                    .as_deref()
                    == Some(PROVIDER)
                {
                    return Err(reject());
                }
                if pinned != ACP_CURRENT_MODEL
                    || !models.iter().any(|m| m == model)
                    || self.runs().agent_run_id(id).is_some()
                {
                    return Err(reject());
                }
                config.model_name = model.to_owned();
                self.services
                    .switch_provider(id, provider, config.clone())
                    .await
                    .map_err(|_| reject())?;
            }
            if pinned == ACP_CURRENT_MODEL && config.model_name != ACP_CURRENT_MODEL {
                current = config.model_name
            }
        } else if selection.is_some() {
            return Err(reject());
        }
        Ok(
            serde_json::json!({"workspaceId":self.route.workspace_id,"sessionId":id,"provider":provider,"models":models,"currentModelId":current,"canSwitch":pinned==ACP_CURRENT_MODEL && models.len()>1}),
        )
    }

    pub(crate) async fn create_praxis_session(
        &self,
        request: CreateConversationSessionRequest,
    ) -> Result<ConversationSession, agent_client_protocol::Error> {
        let project_id = request.tags.get("praxis.projectId").cloned();
        let cwd = if let Some(id) = &project_id {
            let invalid = || {
                agent_client_protocol::Error::invalid_params().data("Project directory unavailable")
            };
            let projects = self
                .project_manager()
                .workspace_projects()
                .await
                .internal_err_ctx("Failed to load projects")?;
            let root = projects
                .iter()
                .find(|p| !p.deleted && p.id == *id)
                .and_then(|p| p.roots.first())
                .ok_or_else(invalid)?;
            if request.tags.get("praxis.directory") != Some(root) {
                return Err(invalid());
            }
            crate::acp::transport::praxis::project_directory(&self.session_cwd, root)
                .map_err(|_| invalid())?
        } else {
            self.session_cwd.clone()
        };
        validate_absolute_cwd(&cwd)?;
        let title = request
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or("New Chat")
            .to_string();
        if title.len() > 256 {
            return Err(agent_client_protocol::Error::invalid_params()
                .data("Session title exceeds 256 bytes"));
        }
        let tags = validate_praxis_tags(&request.tags)?;

        let native = request.tags.get("praxis.nativeCli");
        let mut model_config = self.route.model_config.clone();
        if let Some(cli) = native {
            if cli != "codex" || !self.is_codex_route() {
                return Err(agent_client_protocol::Error::invalid_params()
                    .data("Native CLI is not assigned to this workspace"));
            }
            if let Some(model) = request.tags.get("praxis.model") {
                if !crate::local_service::cli_models::valid(model)
                    || model == "default"
                    || (model_config.model_name != crate::acp::ACP_CURRENT_MODEL
                        && &model_config.model_name != model)
                {
                    return Err(agent_client_protocol::Error::invalid_params()
                        .data("Model not allowed by workspace"));
                }
                model_config.model_name = model.clone();
            }
            if let Some(effort) = request.tags.get("praxis.effort") {
                if model_config.model_name == crate::acp::ACP_CURRENT_MODEL
                    || !crate::local_service::cli_models::valid(effort)
                {
                    return Err(
                        agent_client_protocol::Error::invalid_params().data("Invalid Codex effort")
                    );
                }
                model_config
                    .request_params
                    .get_or_insert_with(Default::default)
                    .insert("effort".to_owned(), json!(effort));
            }
        }
        let config = Config::global();
        let mode = self.route.mode;
        let session = self
            .services
            .session_manager
            .create_session(cwd, title, SessionType::User, mode)
            .await
            .internal_err_ctx("Failed to create Praxis Session")?;
        let configured = async {
            let provider = if native.is_some() {
                PROVIDER
            } else {
                self.route.provider.name()
            }
            .to_string();
            let extension_data = enabled_extensions_data(
                &session,
                selected_builtin_extensions(config, &self.builtin_selection)?,
            )?;
            self.services
                .session_manager
                .update(&session.id)
                .project_id(project_id)
                .user_provided_name(request.title.unwrap_or_default())
                .provider_name(provider)
                .model_config(model_config)
                .extension_data(extension_data)
                .apply()
                .await
                .internal_err_ctx("Failed to configure Praxis Session")?;
            if !tags.is_empty() {
                self.services
                    .session_manager
                    .set_session_tags(&session.id, &tags)
                    .await
                    .internal_err_ctx("Failed to save Praxis Session tags")?;
            }
            let session = self
                .services
                .session_manager
                .get_session(&session.id, false)
                .await
                .internal_err_ctx("Failed to reload Praxis Session")?;
            // External agents authenticate on first prompt, once a cancellable run exists.
            if let RuntimeApplicationProvider::NativeModel(provider) = &self.route.provider {
                self.services
                    .update_provider(
                        Arc::clone(provider),
                        self.route.model_config.clone(),
                        &session.id,
                    )
                    .await
                    .map_err(|_| {
                        agent_client_protocol::Error::internal_error()
                            .data("Failed to start native Model Gateway Provider")
                    })?;
            }
            Ok::<_, agent_client_protocol::Error>(session)
        }
        .await;

        match configured {
            Ok(session) => self.praxis_session(&session).await,
            Err(error) => {
                let _ = self
                    .services
                    .session_manager
                    .delete_session(&session.id)
                    .await;
                self.services.release_session(&session.id).await;
                Err(error)
            }
        }
    }

    pub(crate) async fn task_summaries(
        &self,
        id: &praxis_protocol::WorkspaceId,
    ) -> Result<Vec<crate::session::session_manager::TaskSummary>, agent_client_protocol::Error>
    {
        self.ensure_workspace(id)?;
        self.services
            .session_manager
            .task_summaries(&self.session_cwd)
            .await
            .internal_err_ctx("Failed to read task directory")
    }

    pub(crate) async fn list_praxis_sessions(
        &self,
    ) -> Result<ConversationSessionList, agent_client_protocol::Error> {
        let sessions = self
            .services
            .session_manager
            .list_sessions_by_types(&[SessionType::User])
            .await
            .internal_err_ctx("Failed to list Praxis Sessions")?;
        let ids = sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>();
        let mut runs = self
            .local_state
            .latest_session_runs(&ids)
            .await
            .internal_err_ctx("Failed to load Praxis Session Runs")?;
        let result = sessions
            .iter()
            .map(|session| {
                let last = runs.remove(&session.id).map(protocol_run);
                Self::session_summary(session, last)
            })
            .collect();
        Ok(ConversationSessionList {
            workspace_id: self.local_state.workspace_id().clone(),
            sessions: result,
        })
    }

    pub(crate) async fn native_binding(
        &self,
        id: &str,
    ) -> Result<serde_json::Value, agent_client_protocol::Error> {
        let session = self
            .project_manager()
            .get_session(id, false)
            .await
            .map_err(|_| agent_client_protocol::Error::resource_not_found(Some(id.into())))?;
        if !self.is_codex_route() || session.provider_name.as_deref() != Some(PROVIDER) {
            return Err(agent_client_protocol::Error::invalid_params()
                .data("Session is not bound to native Codex"));
        }
        let model = session
            .model_config
            .ok_or_else(agent_client_protocol::Error::invalid_params)?;
        Ok(
            json!({"workspaceId":self.workspace_id(),"sessionId":session.id,"nativeCli":"codex",
            "model":(model.model_name!=crate::acp::ACP_CURRENT_MODEL).then_some(model.model_name),
            "effort":model.request_params.as_ref().and_then(|v|v.get("effort"))}),
        )
    }

    pub(crate) async fn get_praxis_session(
        &self,
        session_id: &str,
    ) -> Result<ConversationSession, agent_client_protocol::Error> {
        let session = self
            .services
            .session_manager
            .get_session(session_id, false)
            .await
            .map_err(|_| {
                agent_client_protocol::Error::resource_not_found(Some(session_id.to_string()))
            })?;
        self.praxis_session(&session).await
    }

    pub(crate) async fn get_praxis_conversation_revision(
        &self,
        session_id: &str,
    ) -> Result<praxis_protocol::ConversationRevision, agent_client_protocol::Error> {
        self.services
            .session_manager
            .get_session(session_id, false)
            .await
            .map_err(|_| {
                agent_client_protocol::Error::resource_not_found(Some(session_id.to_string()))
            })?;
        let event_sequence = self
            .local_state
            .conversation_revision(&DurableSessionId(session_id.to_string()))
            .await
            .internal_err_ctx("Failed to read Praxis Conversation Revision")?;
        Ok(praxis_protocol::ConversationRevision {
            workspace_id: self.local_state.workspace_id().clone(),
            session_id: DurableSessionId(session_id.to_string()),
            event_sequence: praxis_protocol::EventSequence(event_sequence),
        })
    }

    pub(crate) async fn get_praxis_run(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<ProtocolRun, agent_client_protocol::Error> {
        let run = self
            .local_state
            .get_run(&DurableRunId(run_id.to_string()))
            .await
            .internal_err_ctx("Failed to load Praxis Run")?
            .ok_or_else(|| {
                agent_client_protocol::Error::resource_not_found(Some(run_id.to_string()))
            })?;
        if run.session_id.0 != session_id {
            return Err(agent_client_protocol::Error::resource_not_found(Some(
                run_id.to_string(),
            )));
        }
        Ok(protocol_run(run))
    }

    async fn praxis_session(
        &self,
        session: &Session,
    ) -> Result<ConversationSession, agent_client_protocol::Error> {
        let last_run = self
            .local_state
            .get_latest_run_for_session(&DurableSessionId(session.id.clone()))
            .await
            .internal_err_ctx("Failed to load Praxis Session Run")?
            .map(protocol_run);
        Ok(Self::session_summary(session, last_run))
    }

    fn session_summary(session: &Session, last_run: Option<ProtocolRun>) -> ConversationSession {
        ConversationSession {
            workspace_id: session.workspace_id.clone(),
            session_id: DurableSessionId(session.id.clone()),
            title: session.name.clone(),
            created_at: DurableUnixMillis(session.created_at.timestamp_millis()),
            updated_at: DurableUnixMillis(session.updated_at.timestamp_millis()),
            last_run,
        }
    }

    pub(crate) async fn start_praxis_prompt(
        self: &Arc<Self>,
        session_id: String,
        request: SubmitConversationPromptRequest,
    ) -> Result<ConversationRunAccepted, agent_client_protocol::Error> {
        let prepared = match self.prepare_praxis_prompt(&session_id, request).await? {
            PreparedPraxisPrompt::Accepted(accepted) => return Ok(accepted),
            PreparedPraxisPrompt::Execute(prepared) => *prepared,
        };
        let accepted = prepared.accepted.clone();
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            if engine.execute_praxis_run(prepared).await.is_err() {
                warn!("Praxis Run task failed");
            }
        });
        Ok(accepted)
    }

    async fn prepare_praxis_prompt(
        &self,
        session_id: &str,
        request: SubmitConversationPromptRequest,
    ) -> Result<PreparedPraxisPrompt, agent_client_protocol::Error> {
        let task = self
            .services
            .session_manager
            .get_session(session_id, false)
            .await
            .map_err(|_| {
                agent_client_protocol::Error::resource_not_found(Some(session_id.to_string()))
            })?;
        if task.working_dir != self.session_cwd {
            let invalid = || {
                agent_client_protocol::Error::invalid_params().data("Task directory unavailable")
            };
            let path = task
                .working_dir
                .strip_prefix(&self.session_cwd)
                .ok()
                .and_then(std::path::Path::to_str)
                .ok_or_else(invalid)?;
            crate::acp::transport::praxis::project_directory(&self.session_cwd, path)
                .map_err(|_| invalid())?;
        }
        validate_praxis_content(&request.content)?;
        let native = if task.provider_name.as_deref() == Some(PROVIDER) {
            let config = task
                .model_config
                .as_ref()
                .ok_or_else(agent_client_protocol::Error::invalid_params)?;
            let pinned = &self.route.model_config.model_name;
            if !self.is_codex_route()
                || (pinned != crate::acp::ACP_CURRENT_MODEL && pinned != &config.model_name)
            {
                return Err(agent_client_protocol::Error::invalid_params()
                    .data("Native Codex configuration no longer allowed"));
            }
            let input = native_input(&request.content)?;
            Some(Turn {
                cwd: task.working_dir.clone(),
                input,
                model: (config.model_name != crate::acp::ACP_CURRENT_MODEL)
                    .then(|| config.model_name.clone()),
                effort: config
                    .request_params
                    .as_ref()
                    .and_then(|p| p.get("effort"))
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
            })
        } else {
            None
        };
        crate::message_admission::validate_message_id(&request.message_id)
            .invalid_params_err_ctx("Invalid Praxis HTTP message ID")?;
        let admission_message =
            crate::message_admission::canonical_praxis_message(&request.content)
                .invalid_params_err_ctx("Message admission rejected Praxis HTTP message")?;
        let content_digest = crate::message_admission::canonical_message_digest(&admission_message)
            .internal_err_ctx("Failed to bind Praxis HTTP message content")?;
        let proposed_run_id = crate::message_admission::stable_run_id(
            &self.local_state.workspace_id().0,
            session_id,
            &request.message_id,
        )
        .internal_err_ctx("Failed to derive Praxis Run ID")?;
        let conversation_revision = self
            .local_state
            .conversation_revision(&DurableSessionId(session_id.to_string()))
            .await
            .internal_err_ctx("Failed to read Praxis Conversation Revision")?;
        if let Some(admission) = &self.message_admission {
            let admission_artifact =
                required_admission_artifact(request.admission_artifact.as_deref())?;
            let admitted = admission
                .admit(crate::message_admission::MessageAdmissionRequest {
                    workspace_id: &self.local_state.workspace_id().0,
                    session_id,
                    conversation_revision,
                    message_id: &request.message_id,
                    admission_artifact,
                    message: admission_message,
                    message_digest: &content_digest,
                    use_kind: crate::message_admission::MessageAdmissionUse::Prompt,
                    proposed_run_id: &proposed_run_id,
                })
                .await;
            crate::runtime_monitoring::global_monitoring().record_dependency(
                crate::runtime_monitoring::RuntimeDependencyKind::MessageAdmission,
                admitted.is_ok(),
            );
            admitted.map_err(message_admission_http_error)?;
        }
        let message_id = request.message_id.as_str();
        let run_id = proposed_run_id;
        let message = praxis_message(&request.content).with_id(request.message_id.clone());
        let accepted = ConversationRunAccepted {
            workspace_id: self.local_state.workspace_id().clone(),
            session_id: DurableSessionId(session_id.to_string()),
            run_id: DurableRunId(run_id.clone()),
            message_id: message_id.to_string(),
        };
        let handoff = self
            .local_state
            .commit_prompt(
                &DurableSessionId(session_id.to_string()),
                &DurableRunId(run_id.clone()),
                message_id,
                &content_digest,
                conversation_revision,
                self.durable_agent_payload(&message)?,
            )
            .await
            .map_err(message_command_http_error)?;
        if handoff.already_committed && handoff.run.status != DurableRunStatus::Queued {
            return Ok(PreparedPraxisPrompt::Accepted(accepted));
        }

        let cancel_token = CancellationToken::new();
        if matches!(
            self.start_praxis_active_run(session_id, &run_id, cancel_token.clone())
                .await?,
            PraxisRunStart::AlreadyActive
        ) {
            return Ok(PreparedPraxisPrompt::Accepted(accepted));
        }
        if let Err(error) = self
            .transition_durable_run(
                &run_id,
                DurableRunStatus::Queued,
                DurableRunStatus::Running,
                None,
            )
            .await
        {
            self.clear_active_run(session_id, &run_id).await;
            return Err(error);
        }
        Ok(PreparedPraxisPrompt::Execute(Box::new(PreparedPraxisRun {
            native,
            accepted,
            message,
            cancel_token,
        })))
    }

    async fn start_praxis_active_run(
        &self,
        session_id: &str,
        run_id: &str,
        cancel_token: CancellationToken,
    ) -> Result<PraxisRunStart, agent_client_protocol::Error> {
        let _guard = self.model_lock(session_id).lock_owned().await;
        self.services
            .start_prompt_run(
                session_id,
                self.attachment_id,
                Attachment {
                    client: client_context(&self.services.goose_platform, None),
                    session_names: None,
                },
                run_id.to_string(),
                cancel_token,
            )
            .await
            .map(|_| PraxisRunStart::Started)
            .or_else(|error| match error {
                StartRunError::AgentRunExists {
                    run_id: active_run_id,
                } if active_run_id == run_id => Ok(PraxisRunStart::AlreadyActive),
                StartRunError::AgentRunExists { run_id } => {
                    drop(run_id);
                    Err(agent_client_protocol::Error::invalid_params()
                        .data("Session already has an active Run"))
                }
                StartRunError::LiveVoiceInteractionExists => {
                    Err(agent_client_protocol::Error::invalid_params()
                        .data("Session has an active Live interaction"))
                }
                StartRunError::LiveVoiceInteractionMissing => unreachable!(),
                StartRunError::Persistence => Err(agent_client_protocol::Error::internal_error()
                    .data("Runtime could not persist the Run")),
            })
    }

    async fn execute_praxis_run(
        &self,
        prepared: PreparedPraxisRun,
    ) -> Result<(), agent_client_protocol::Error> {
        let session_id = prepared.accepted.session_id.0.clone();
        let run_id = prepared.accepted.run_id.0.clone();
        let cancel_token = prepared.cancel_token;
        let _run_guard = ActiveRunDropGuard {
            services: Arc::clone(&self.services),
            session_id: session_id.clone(),
            run_id: run_id.clone(),
            cancel_token: cancel_token.clone(),
        };
        if let Some(turn) = prepared.native {
            let sink = NativeSink {
                app: self,
                session: &session_id,
                run: &run_id,
            };
            let result = self
                .route
                .codex
                .run(&session_id, &run_id, turn, &sink, &cancel_token)
                .await;
            let (status, error) = if cancel_token.is_cancelled() {
                (DurableRunStatus::Cancelled, None)
            } else if result.is_ok() {
                (DurableRunStatus::Completed, None)
            } else {
                (
                    DurableRunStatus::Failed,
                    Some(DurableRunError {
                        code: "native_codex_failed".into(),
                        message: "Codex 未完成任务，请检查云端登录和工作区权限".into(),
                        retryable: false,
                    }),
                )
            };
            let finished = self
                .finish_durable_run(&run_id, status, error.as_ref())
                .await;
            self.clear_active_run(&session_id, &run_id).await;
            return finished;
        }
        if let RuntimeApplicationProvider::NativeModel(provider) = &self.route.provider {
            if let Err(_) = self
                .services
                .update_provider(
                    Arc::clone(provider),
                    self.route.model_config.clone(),
                    &session_id,
                )
                .await
            {
                let durable_error = DurableRunError {
                    code: "provider_bind_failed".to_string(),
                    message: "Native Model Gateway provider could not be bound".to_string(),
                    retryable: false,
                };
                let _ = self
                    .finish_durable_run(&run_id, DurableRunStatus::Failed, Some(&durable_error))
                    .await;
                self.clear_active_run(&session_id, &run_id).await;
                return Err(agent_client_protocol::Error::internal_error()
                    .data("Native Model Gateway provider could not be bound"));
            }
        }
        let reply = self
            .services
            .reply(
                prepared.message,
                SessionConfig {
                    id: session_id.clone(),
                    schedule_id: None,
                    max_turns: None,
                },
                Some(cancel_token.clone()),
            )
            .await;
        let stream = match reply {
            Ok(stream) => stream,
            Err(_) => {
                let message = match &self.route.provider {
                    RuntimeApplicationProvider::ExternalAgent(_) => {
                        "External Coding Agent failed to start the Run"
                    }
                    RuntimeApplicationProvider::NativeModel(_) => {
                        "Model Gateway failed to start the Run"
                    }
                };
                let durable_error = DurableRunError {
                    code: "reply_start_failed".to_string(),
                    message: message.to_string(),
                    retryable: false,
                };
                let _ = self
                    .finish_durable_run(&run_id, DurableRunStatus::Failed, Some(&durable_error))
                    .await;
                self.clear_active_run(&session_id, &run_id).await;
                return Err(agent_client_protocol::Error::internal_error().data(message));
            }
        };
        let result = self
            .forward_praxis_agent_stream(&session_id, &run_id, &cancel_token, stream)
            .await;
        let (status, durable_error) = match &result {
            Ok(outcome) if outcome.was_cancelled => (DurableRunStatus::Cancelled, None),
            Ok(_) => (DurableRunStatus::Completed, None),
            Err(_) => {
                let message = match &self.route.provider {
                    RuntimeApplicationProvider::ExternalAgent(_) => {
                        "External Coding Agent stream failed"
                    }
                    RuntimeApplicationProvider::NativeModel(_) => "Model Gateway stream failed",
                };
                (
                    DurableRunStatus::Failed,
                    Some(DurableRunError {
                        code: "agent_stream_failed".to_string(),
                        message: message.to_string(),
                        retryable: false,
                    }),
                )
            }
        };
        let durable_result = self
            .finish_durable_run(&run_id, status, durable_error.as_ref())
            .await;
        self.clear_active_run(&session_id, &run_id).await;
        durable_result?;
        result.map(|_| ())
    }

    async fn forward_praxis_agent_stream(
        &self,
        session_id: &str,
        run_id: &str,
        cancel_token: &CancellationToken,
        mut stream: BoxStream<'_, Result<crate::agents::AgentEvent>>,
    ) -> Result<AgentStreamOutcome, agent_client_protocol::Error> {
        // The agent can yield a queued delta while its own SQLite write is pending.
        // Keep polling it during persistence so it can release the sole writer.
        // A bounded send here could recreate the same wait cycle during a burst.
        let (tx, rx) = mpsc::unbounded_channel();
        let produce = async move {
            while let Some(event) = stream.next().await {
                tokio::task::coop::consume_budget().await;
                let failed = event.is_err();
                if tx.send(event).is_err() || failed {
                    break;
                }
            }
            Ok::<_, agent_client_protocol::Error>(())
        };
        let persist = self.persist_praxis_agent_events(session_id, run_id, cancel_token, rx);
        let (_, outcome) = tokio::try_join!(produce, persist)?;
        Ok(outcome)
    }

    async fn persist_praxis_agent_events(
        &self,
        session_id: &str,
        run_id: &str,
        cancel_token: &CancellationToken,
        mut stream: mpsc::UnboundedReceiver<Result<crate::agents::AgentEvent>>,
    ) -> Result<AgentStreamOutcome, agent_client_protocol::Error> {
        let mut output_token_limit_reached = false;
        let mut output_limit = OutputTokenLimitTracker::default();
        let mut last_message_was_error = false;
        while let Some(event) = stream.recv().await {
            if cancel_token.is_cancelled() {
                continue;
            }
            match event {
                Ok(crate::agents::AgentEvent::Message(mut message)) => {
                    update_output_token_limit_reached(&mut output_token_limit_reached, &message);
                    let limit = output_limit.observe(&message);
                    populate_output_token_limit_content(&mut message, limit);
                    last_message_was_error = message.error_kind().is_some();
                    self.append_agent_message_event(session_id, run_id, &message)
                        .await?;
                    for content in &message.content {
                        if let MessageContent::ActionRequired(action) = content {
                            match &action.data {
                                ActionRequiredData::ToolConfirmation {
                                    id,
                                    tool_name,
                                    arguments,
                                    prompt,
                                } => {
                                    self.persist_praxis_approval(
                                        session_id,
                                        run_id,
                                        id,
                                        tool_name,
                                        arguments.clone(),
                                        prompt.clone(),
                                    )
                                    .await?;
                                }
                                ActionRequiredData::Elicitation { .. } => {
                                    return Err(agent_client_protocol::Error::internal_error()
                                        .data(
                                            "Praxis HTTP Runtime does not expose form elicitation",
                                        ));
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Ok(crate::agents::AgentEvent::Usage(_))
                | Ok(crate::agents::AgentEvent::HistoryReplaced(_)) => output_limit.reset(),
                Ok(crate::agents::AgentEvent::McpNotification(_))
                | Ok(crate::agents::AgentEvent::MessageUsage { .. }) => {}
                Err(_) => {
                    return Err(agent_client_protocol::Error::internal_error()
                        .data("External Coding Agent stream failed"));
                }
            }
        }

        let was_cancelled = cancel_token.is_cancelled();
        if !was_cancelled && last_message_was_error {
            let session = self
                .services
                .session_manager
                .get_session(session_id, true)
                .await
                .internal_err_ctx("Failed to load completed Session")?;
            if let Some(error) = session
                .conversation
                .as_ref()
                .and_then(Conversation::last)
                .filter(|message| message.error_kind().is_some())
                .and_then(|message| {
                    message
                        .content
                        .iter()
                        .find_map(prompt_error_from_message_content)
                })
            {
                return Err(error);
            }
        }
        Ok(AgentStreamOutcome {
            was_cancelled,
            output_token_limit_reached,
        })
    }

    async fn persist_praxis_approval(
        &self,
        session_id: &str,
        run_id: &str,
        action_id: &str,
        tool_name: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
        _prompt: Option<String>,
    ) -> Result<(), agent_client_protocol::Error> {
        let approval_id = DurableApprovalId(format!("approval_{}", Uuid::now_v7()));
        let requested_at = DurableUnixMillis(chrono::Utc::now().timestamp_millis());
        let expires_at = praxis_tool_approval_expiry(requested_at).ok_or_else(|| {
            agent_client_protocol::Error::internal_error()
                .data("Praxis tool approval expiry overflowed")
        })?;
        let origin = match &self.route.provider {
            RuntimeApplicationProvider::ExternalAgent(_) => {
                praxis_protocol::ToolRequestOrigin::ExternalCodingAgent
            }
            RuntimeApplicationProvider::NativeModel(_) => {
                praxis_protocol::ToolRequestOrigin::RuntimeTool
            }
        };
        let tool_request = crate::session::tool_request_fact::build_tool_request_fact(
            crate::session::tool_request_fact::ToolRequestFactInput {
                workspace_id: self.local_state.workspace_id(),
                session_id: &DurableSessionId(session_id.to_string()),
                run_id: &DurableRunId(run_id.to_string()),
                origin,
                provider: self.route.provider.name(),
                tool_name,
                arguments: &arguments,
                requested_at,
                expires_at,
            },
        )
        .internal_err_ctx("Failed to build Praxis ToolRequestFact")?;
        self.local_state
            .create_approval(
                &DurableApprovalRequest {
                    approval_id,
                    tool_request,
                    version: 0,
                },
                action_id,
            )
            .await
            .internal_err_ctx("Failed to persist Praxis tool approval")
    }

    pub(crate) async fn steer_praxis_run(
        &self,
        session_id: &str,
        run_id: &str,
        request: SteerConversationRunRequest,
    ) -> Result<ConversationRunAccepted, agent_client_protocol::Error> {
        if request.expected_run_id.0 != run_id {
            return Err(agent_client_protocol::Error::invalid_params()
                .data("expectedRunId does not match the Run path"));
        }
        let native = self
            .project_manager()
            .get_session(session_id, false)
            .await
            .map_err(|_| agent_client_protocol::Error::invalid_params())?
            .provider_name
            .as_deref()
            == Some(PROVIDER);
        validate_praxis_content(&request.content)?;
        crate::message_admission::validate_message_id(&request.message_id)
            .invalid_params_err_ctx("Invalid Praxis HTTP steer message ID")?;
        let _guard = self.model_lock(session_id).lock_owned().await;
        let target = if native {
            let active = self
                .route
                .codex
                .active_turn(session_id, run_id)
                .ok_or_else(|| {
                    agent_client_protocol::Error::invalid_params()
                        .data("Native Codex turn is inactive")
                })?;
            Some((active, native_input(&request.content)?))
        } else {
            None
        };
        let active_run_id = self.require_active_run(session_id, run_id).await?;
        let admission_message =
            crate::message_admission::canonical_praxis_message(&request.content)
                .invalid_params_err_ctx("Message admission rejected Praxis HTTP steer")?;
        let content_digest = crate::message_admission::canonical_message_digest(&admission_message)
            .internal_err_ctx("Failed to bind Praxis HTTP steer content")?;
        let conversation_revision = self
            .local_state
            .conversation_revision(&DurableSessionId(session_id.to_string()))
            .await
            .internal_err_ctx("Failed to read Praxis Conversation Revision")?;
        if let Some(admission) = &self.message_admission {
            let admission_artifact =
                required_admission_artifact(request.admission_artifact.as_deref())?;
            let admitted = admission
                .admit(crate::message_admission::MessageAdmissionRequest {
                    workspace_id: &self.local_state.workspace_id().0,
                    session_id,
                    conversation_revision,
                    message_id: &request.message_id,
                    admission_artifact,
                    message: admission_message,
                    message_digest: &content_digest,
                    use_kind: crate::message_admission::MessageAdmissionUse::Steer,
                    proposed_run_id: &active_run_id,
                })
                .await;
            crate::runtime_monitoring::global_monitoring().record_dependency(
                crate::runtime_monitoring::RuntimeDependencyKind::MessageAdmission,
                admitted.is_ok(),
            );
            admitted.map_err(message_admission_http_error)?;
        }
        let message_id = request.message_id.as_str();
        let message = praxis_message(&request.content).with_id(request.message_id.clone());
        let already_committed = self
            .local_state
            .commit_steer(
                &DurableSessionId(session_id.to_string()),
                &DurableRunId(active_run_id.clone()),
                message_id,
                &content_digest,
                conversation_revision,
                self.durable_agent_payload(&message)?,
            )
            .await
            .map_err(message_command_http_error)?;
        if let Some((active, input)) = target {
            active
                .steer(message_id, input, already_committed)
                .await
                .map_err(|_| {
                    agent_client_protocol::Error::internal_error()
                        .data("Native Codex steer unconfirmed")
                })?;
        } else if !already_committed && self.services.steer(session_id, message).await.is_err() {
            if let Some(token) = self.runs().agent_cancel_token(session_id) {
                token.cancel();
            }
            let _ = self
                .finish_durable_run(&active_run_id, DurableRunStatus::Cancelled, None)
                .await;
            return Err(agent_client_protocol::Error::internal_error()
                .data("HTTP Steer could not be queued; the Run was cancelled"));
        }
        Ok(ConversationRunAccepted {
            workspace_id: self.local_state.workspace_id().clone(),
            session_id: DurableSessionId(session_id.to_string()),
            run_id: DurableRunId(active_run_id),
            message_id: message_id.to_string(),
        })
    }

    pub(crate) async fn stop_praxis_run(
        &self,
        command_id: &praxis_protocol::CommandId,
        session_id: &str,
        run_id: &str,
        reason: &str,
    ) -> Result<ProtocolRun, agent_client_protocol::Error> {
        let handoff = self
            .local_state
            .commit_stop(
                command_id,
                &DurableSessionId(session_id.to_string()),
                &DurableRunId(run_id.to_string()),
                reason,
            )
            .await
            .map_err(stop_command_http_error)?;
        if !handoff.already_committed {
            if let Some(token) = self.runs().agent_cancel_token(session_id) {
                token.cancel();
            }
        }
        Ok(protocol_run(handoff.run))
    }

    pub(crate) fn workspace_id(&self) -> &praxis_protocol::WorkspaceId {
        self.local_state.workspace_id()
    }

    pub(crate) fn ensure_workspace(
        &self,
        requested_workspace_id: &praxis_protocol::WorkspaceId,
    ) -> Result<(), agent_client_protocol::Error> {
        if self.workspace_id() != requested_workspace_id {
            return Err(agent_client_protocol::Error::resource_not_found(Some(
                requested_workspace_id.0.clone(),
            )));
        }
        Ok(())
    }

    pub(crate) async fn workspace_activity(
        &self,
    ) -> Result<praxis_protocol::WorkspaceActivity, agent_client_protocol::Error> {
        let active_runs = self
            .local_state
            .list_incomplete_runs()
            .await
            .internal_err_ctx("Failed to load active Runtime Runs")?;
        let last_activity_at = self
            .local_state
            .last_activity_at()
            .await
            .internal_err_ctx("Failed to load Runtime Workspace activity")?
            .unwrap_or(praxis_protocol::UnixMillis(0));
        Ok(praxis_protocol::WorkspaceActivity {
            active_runs: u32::try_from(active_runs.len()).unwrap_or(u32::MAX),
            last_activity_at,
            safe_checkpoint: None,
        })
    }

    pub(crate) async fn monitoring_counts(
        &self,
    ) -> Result<crate::runtime_monitoring::WorkspaceMonitoringCounts, agent_client_protocol::Error>
    {
        self.local_state
            .monitoring_counts()
            .await
            .internal_err_ctx("Failed to load Runtime monitoring counts")
    }

    pub(crate) async fn quiesce_workspace(
        &self,
    ) -> Result<praxis_protocol::WorkspaceActivity, agent_client_protocol::Error> {
        let checkpoint = self.local_state.begin_quiesce().await.map_err(|_| {
            agent_client_protocol::Error::invalid_params()
                .data("Workspace cannot quiesce while Runs are active")
        })?;
        Ok(praxis_protocol::WorkspaceActivity {
            active_runs: 0,
            last_activity_at: self
                .local_state
                .last_activity_at()
                .await
                .internal_err_ctx("Failed to load Runtime Workspace activity")?
                .unwrap_or(praxis_protocol::UnixMillis(0)),
            safe_checkpoint: Some(checkpoint),
        })
    }

    pub(crate) async fn resume_workspace(
        &self,
    ) -> Result<praxis_protocol::WorkspaceActivity, agent_client_protocol::Error> {
        self.local_state.end_quiesce();
        self.workspace_activity().await
    }

    pub(crate) async fn list_workspace_events(
        &self,
        after_sequence: Option<praxis_protocol::EventSequence>,
        limit: u32,
    ) -> Result<praxis_protocol::WorkspaceEventBatch, agent_client_protocol::Error> {
        let workspace_id = self.local_state.workspace_id().clone();
        let mut events = self
            .local_state
            .get_events(after_sequence, limit.saturating_add(1))
            .await
            .internal_err_ctx("Failed to replay Runtime Events")?;
        let has_more = events.len() > limit as usize;
        events.truncate(limit as usize);
        let last_sequence = events
            .last()
            .map(|event| event.sequence)
            .or(after_sequence)
            .unwrap_or(praxis_protocol::EventSequence(0));
        Ok(praxis_protocol::WorkspaceEventBatch {
            workspace_id,
            has_more,
            events,
            last_sequence,
        })
    }

    pub(crate) fn subscribe_workspace_events(
        &self,
    ) -> tokio::sync::broadcast::Receiver<praxis_protocol::WorkspaceEvent> {
        self.local_state.subscribe()
    }

    pub(crate) async fn resolve_approval(
        &self,
        command: &praxis_protocol::ResolveApprovalCommand,
    ) -> Result<praxis_protocol::ResolveApprovalResult, agent_client_protocol::Error> {
        use praxis_protocol::{ApprovalStatus, ResolveApprovalResult};

        let Some(target) = self
            .local_state
            .get_approval_target(&command.approval_id)
            .await
            .internal_err_ctx("Failed to load Runtime Approval")?
        else {
            return Ok(ResolveApprovalResult::NotFound);
        };
        if &target.workspace_id != self.local_state.workspace_id() {
            return Err(agent_client_protocol::Error::resource_not_found(Some(
                command.approval_id.0.clone(),
            )));
        }

        let result = self
            .local_state
            .resolve_approval(command)
            .await
            .internal_err_ctx("Failed to resolve Runtime Approval")?;
        let permission = match &result {
            ResolveApprovalResult::Accepted(resolution) => match resolution.status {
                ApprovalStatus::Approved => Some(crate::permission::Permission::AllowOnce),
                ApprovalStatus::Denied => Some(crate::permission::Permission::DenyOnce),
                _ => None,
            },
            ResolveApprovalResult::Expired(_) => Some(crate::permission::Permission::DenyOnce),
            _ => None,
        };
        if let Some(permission) = permission {
            if self
                .services
                .submit_tool_confirmation(&target.session_id.0, &target.action_id, permission)
                .await
                .is_err()
            {
                self.runs().cancel_agent_run(&target.session_id.0);
                let error = praxis_protocol::RunError {
                    code: "approval_delivery_failed".to_string(),
                    message: "Tool approval could not be delivered to the external Coding Agent"
                        .to_string(),
                    retryable: false,
                };
                self.local_state
                    .finish_run(
                        &target.run_id,
                        praxis_protocol::RunStatus::Failed,
                        Some(&error),
                    )
                    .await
                    .internal_err_ctx("Failed to terminate Run after Approval delivery failure")?;
                return Err(agent_client_protocol::Error::internal_error()
                    .data("Tool approval delivery failed and the Run was cancelled"));
            }
        }
        Ok(result)
    }

    async fn clear_active_run(&self, session_id: &str, run_id: &str) {
        if self.runs().remove_agent_run(session_id, run_id) {
            self.services.discard_pending_steers(session_id);
        }
    }

    async fn transition_durable_run(
        &self,
        run_id: &str,
        expected: DurableRunStatus,
        next: DurableRunStatus,
        error: Option<&DurableRunError>,
    ) -> Result<(), agent_client_protocol::Error> {
        self.local_state
            .transition_run(&DurableRunId(run_id.to_string()), expected, next, error)
            .await
            .map(|_| ())
            .internal_err_ctx("Failed to persist run state")
    }

    async fn finish_durable_run(
        &self,
        run_id: &str,
        next: DurableRunStatus,
        error: Option<&DurableRunError>,
    ) -> Result<(), agent_client_protocol::Error> {
        self.local_state
            .finish_run(&DurableRunId(run_id.to_string()), next, error)
            .await
            .map(|_| ())
            .internal_err_ctx("Failed to persist terminal run state")
    }

    async fn append_agent_message_event(
        &self,
        session_id: &str,
        run_id: &str,
        message: &Message,
    ) -> Result<(), agent_client_protocol::Error> {
        self.local_state
            .append_event(
                Some(DurableSessionId(session_id.to_string())),
                WorkspaceEventData::AgentSessionUpdate(DurableAgentSessionUpdate {
                    run_id: DurableRunId(run_id.to_string()),
                    update: self.durable_agent_payload(message)?,
                }),
            )
            .await
            .map(|_| ())
            .internal_err_ctx("Failed to persist agent event")
    }

    fn durable_agent_payload(
        &self,
        message: &Message,
    ) -> Result<DurableAgentPayload, agent_client_protocol::Error> {
        let message = praxis_event_message(message);
        Ok(DurableAgentPayload {
            media_type: "application/vnd.praxis.goose.message+json".to_string(),
            body: serde_json::to_value(message).internal_err_ctx("Failed to encode agent event")?,
        })
    }

    async fn require_active_run(
        &self,
        session_id: &str,
        expected_run_id: &str,
    ) -> Result<String, agent_client_protocol::Error> {
        if expected_run_id.is_empty() {
            return Err(agent_client_protocol::Error::invalid_params()
                .data("expectedRunId must not be empty"));
        }
        let active_run_id = self.runs().agent_run_id(session_id).ok_or_else(|| {
            agent_client_protocol::Error::invalid_params().data("no active run to steer")
        })?;
        if active_run_id != expected_run_id {
            return Err(
                agent_client_protocol::Error::invalid_params().data(serde_json::json!({
                    "message": format!(
                        "expected active run id `{expected_run_id}` but found `{}`",
                        active_run_id.as_str()
                    ),
                    "expectedRunId": expected_run_id,
                    "actualRunId": active_run_id.as_str(),
                })),
            );
        }
        Ok(active_run_id)
    }
}

fn validate_praxis_content(
    content: &[ConversationContentBlock],
) -> Result<(), agent_client_protocol::Error> {
    if content.is_empty() {
        return Err(
            agent_client_protocol::Error::invalid_params().data("Conversation content is required")
        );
    }
    Ok(())
}

fn message_admission_http_error(
    error: crate::message_admission::MessageAdmissionError,
) -> agent_client_protocol::Error {
    let code = error.code();
    tracing::warn!(code, "Praxis HTTP message admission failed");
    match error {
        crate::message_admission::MessageAdmissionError::Rejected { .. } => {
            agent_client_protocol::Error::invalid_params()
                .data("Conversation message was not admitted")
        }
        crate::message_admission::MessageAdmissionError::Unavailable { .. }
        | crate::message_admission::MessageAdmissionError::Internal { .. } => {
            agent_client_protocol::Error::internal_error().data(serde_json::json!({
                "code": code,
                "message": "Message admission is unavailable; retry with the same message ID"
            }))
        }
    }
}

fn required_admission_artifact(
    admission_artifact: Option<&str>,
) -> Result<&str, agent_client_protocol::Error> {
    let Some(admission_artifact) = admission_artifact else {
        return Err(agent_client_protocol::Error::invalid_params()
            .data("Praxis Runtime admission requires a signed artifact"));
    };
    if admission_artifact.trim().is_empty() {
        return Err(agent_client_protocol::Error::invalid_params()
            .data("Praxis Runtime admission requires a signed artifact"));
    }
    Ok(admission_artifact)
}

fn message_command_http_error(error: anyhow::Error) -> agent_client_protocol::Error {
    if error
        .chain()
        .any(|cause| cause.is::<crate::session::ConversationRevisionConflict>())
    {
        return agent_client_protocol::Error::invalid_params().data(serde_json::json!({
            "code": "conversation_revision_conflict",
            "message": "Conversation changed after admission; retry with the same message ID"
        }));
    }
    if error
        .chain()
        .any(|cause| cause.is::<crate::session::MessageCommandConflict>())
    {
        return agent_client_protocol::Error::invalid_params()
            .data("Message ID is already bound to different command content");
    }
    tracing::error!("Runtime message command persistence failed");
    agent_client_protocol::Error::internal_error()
        .data("Runtime could not persist the message command")
}

fn stop_command_http_error(error: anyhow::Error) -> agent_client_protocol::Error {
    if error
        .chain()
        .any(|cause| cause.is::<crate::session::RunStopCommandConflict>())
    {
        return agent_client_protocol::Error::request_cancelled()
            .data("Run stop command conflicts with the committed command");
    }
    tracing::error!("Runtime Run stop command persistence failed");
    agent_client_protocol::Error::internal_error()
        .data("Runtime could not persist the Run stop command")
}

fn validate_praxis_tags(
    tags: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<(String, String)>, agent_client_protocol::Error> {
    let invalid = |message: String| agent_client_protocol::Error::invalid_params().data(message);
    if tags.len() > MAX_SESSION_TAGS {
        return Err(invalid(format!(
            "tags may have at most {MAX_SESSION_TAGS} entries"
        )));
    }
    tags.iter()
        .map(|(key, value)| {
            if key.is_empty() || key.len() > MAX_SESSION_TAG_KEY_BYTES {
                return Err(invalid(format!(
                    "tag keys must be 1-{MAX_SESSION_TAG_KEY_BYTES} bytes"
                )));
            }
            if value.len() > MAX_SESSION_TAG_VALUE_BYTES {
                return Err(invalid(format!(
                    "tag {key} must be at most {MAX_SESSION_TAG_VALUE_BYTES} bytes"
                )));
            }
            Ok((key.clone(), value.clone()))
        })
        .collect()
}

fn native_input(
    content: &[ConversationContentBlock],
) -> Result<Vec<serde_json::Value>, agent_client_protocol::Error> {
    let mut input = Vec::new();
    for block in content {
        match block {
            ConversationContentBlock::Image { mime_type, data } => {
                input.push(json!({"type":"image","url":format!("data:{mime_type};base64,{data}")}))
            }
            _ => {
                let message = praxis_message(std::slice::from_ref(block));
                let text = message
                    .content
                    .first()
                    .and_then(|c| c.as_text())
                    .ok_or_else(agent_client_protocol::Error::invalid_params)?;
                input.push(json!({"type":"text","text":text,"text_elements":[]}));
            }
        }
    }
    Ok(input)
}

fn praxis_message(content: &[ConversationContentBlock]) -> Message {
    let mut message = Message::user();
    for block in content {
        message = match block {
            ConversationContentBlock::Text { text } => message.with_text(text.clone()),
            ConversationContentBlock::Image { mime_type, data } => message.with_content(
                MessageContent::Image(RmcpImageContent::new(data.clone(), mime_type.clone())),
            ),
            ConversationContentBlock::Resource { resource } => message.with_text(format!(
                "--- Resource: {} ---\n{}\n---\n",
                resource.uri, resource.text
            )),
            ConversationContentBlock::ResourceLink { name, uri } => message.with_text(format!(
                "[Resource link: {}]",
                serde_json::json!({ "name": name, "uri": uri })
            )),
        };
    }
    message
}

fn protocol_run(run: crate::session::DurableRunRecord) -> ProtocolRun {
    ProtocolRun {
        run_id: run.run_id,
        workspace_id: run.workspace_id,
        session_id: run.session_id,
        status: run.status,
        started_at: run.started_at,
        finished_at: run.finished_at,
        error: run.error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn praxis_tool_approval_expiry_is_bounded() {
        let requested_at = DurableUnixMillis(1_796_889_600_000);
        assert_eq!(
            praxis_tool_approval_expiry(requested_at),
            Some(DurableUnixMillis(
                requested_at.0 + PRAXIS_TOOL_APPROVAL_TTL_MILLIS
            ))
        );
        assert_eq!(
            praxis_tool_approval_expiry(DurableUnixMillis(i64::MAX)),
            None
        );
    }
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn runtime_application_config(services: &StateMachineServices) -> RuntimeApplicationConfig {
        RuntimeApplicationConfig {
            codex: Arc::default(),
            workspace_id: services.session_manager.storage().workspace_id().clone(),
            provider: RuntimeApplicationProvider::ExternalAgent("test".to_string()),
            model_config: oi_kit_providers::model::ModelConfig::new("test-model"),
            mode: GooseMode::Auto,
        }
    }

    #[derive(Default)]
    struct RecordingAdmission {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl crate::message_admission::MessageAdmission for RecordingAdmission {
        async fn admit(
            &self,
            _request: crate::message_admission::MessageAdmissionRequest<'_>,
        ) -> std::result::Result<(), crate::message_admission::MessageAdmissionError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn managed_runtime_rejects_the_generic_acp_connection_path() {
        let root = tempfile::tempdir().unwrap();
        let server = crate::acp::server_factory::AcpServer::new(
            crate::acp::server_factory::AcpServerFactoryConfig {
                builtins: AcpBuiltinSelection::default(),
                config_dir: root.path().to_path_buf(),
                goose_platform: GoosePlatform::PraxisRuntime,
                additional_source_roots: Vec::new(),
                session_cwd: Some(root.path().to_path_buf()),
                enable_scheduler: false,
                message_admission: None,
                provider_creation_context: Default::default(),
            },
        );

        let error = match server.create_connection().await {
            Ok(_) => panic!("managed Runtime must not construct a generic ACP connection"),
            Err(error) => error,
        };
        assert!(error
            .to_string()
            .contains("only available through RuntimeApplication"));
    }

    #[test]
    fn durable_transactions_only_publish_to_the_workspace_event_log() {
        let source = include_str!("../../session/durable.rs");

        assert!(source.contains("append_event_in_transaction"));
        for forbidden in [
            "reqwest::",
            "ConversationGuard",
            "CodeEventClient",
            "NotificationClient",
            "UsageClient",
            "MonitoringClient",
            "AuditClient",
            "tokio::spawn",
        ] {
            assert!(
                !source.contains(forbidden),
                "durable Runtime transactions must not depend on {forbidden}"
            );
        }
    }

    #[tokio::test]
    async fn runtime_application_rejects_foreign_workspace_scope() {
        let root = tempfile::tempdir().unwrap();
        let workspace_id = praxis_protocol::WorkspaceId("workspace-owned".to_owned());
        let manager =
            SessionManager::new_for_workspace(root.path().to_path_buf(), workspace_id.clone());
        let services = StateMachineServices::with_config(acp_services_config(
            Arc::new(manager),
            root.path().to_path_buf(),
            true,
            GoosePlatform::PraxisRuntime,
        ));
        let application = RuntimeApplication::new(
            services.clone(),
            AcpBuiltinSelection::default(),
            root.path().to_path_buf(),
            runtime_application_config(&services),
            None,
        );

        application.ensure_workspace(&workspace_id).unwrap();
        let error = application
            .ensure_workspace(&praxis_protocol::WorkspaceId(
                "workspace-foreign".to_owned(),
            ))
            .unwrap_err();
        assert_eq!(
            error.code,
            agent_client_protocol::ErrorCode::ResourceNotFound
        );
    }

    #[tokio::test]
    async fn workspace_model_policy_blocks_selection_and_cold_catalog_does_not_start_an_agent() {
        let root = tempfile::tempdir().unwrap();
        let services = StateMachineServices::with_config(acp_services_config(
            Arc::new(SessionManager::new(root.path().to_path_buf())),
            root.path().to_path_buf(),
            true,
            GoosePlatform::PraxisRuntime,
        ));
        let mut application = RuntimeApplication::new(
            services.clone(),
            AcpBuiltinSelection::default(),
            root.path().to_path_buf(),
            runtime_application_config(&services),
            None,
        );
        let pinned = application.agent_catalog(None, None).await.unwrap();
        assert_eq!(pinned["models"], serde_json::json!(["test-model"]));
        assert_eq!(pinned["canSwitch"], false);
        assert!(application
            .agent_catalog(None, Some("other"))
            .await
            .is_err());
        application.route.model_config.model_name = crate::acp::ACP_CURRENT_MODEL.to_owned();
        assert!(application.agent_catalog(None, None).await.is_err());
        let lock = application.model_lock("one");
        let _held = lock.lock().await;
        assert!(application.model_lock("one").try_lock().is_err());
        assert!(application.model_lock("two").try_lock().is_ok());
    }

    #[tokio::test]
    async fn only_explicit_session_titles_are_protected_from_automatic_naming() {
        let root = tempfile::tempdir().unwrap();
        let services = StateMachineServices::with_config(acp_services_config(
            Arc::new(SessionManager::new(root.path().to_path_buf())),
            root.path().to_path_buf(),
            true,
            GoosePlatform::PraxisRuntime,
        ));
        let application = RuntimeApplication::new(
            services.clone(),
            AcpBuiltinSelection::default(),
            root.path().to_path_buf(),
            runtime_application_config(&services),
            None,
        );
        for (title, expected, protected) in [
            (Some("  验收计划  "), "验收计划", true),
            (Some(" "), "New Chat", false),
            (None, "New Chat", false),
        ] {
            let created = application
                .create_praxis_session(CreateConversationSessionRequest {
                    title: title.map(str::to_owned),
                    tags: Default::default(),
                })
                .await
                .unwrap();
            let stored = services
                .session_manager
                .get_session(&created.session_id.0, false)
                .await
                .unwrap();
            assert_eq!(stored.name, expected);
            assert_eq!(stored.user_set_name, protected);
        }
    }

    #[tokio::test]
    async fn conversation_revision_preflight_reads_the_authoritative_event_sequence() {
        let root = tempfile::tempdir().unwrap();
        let services = StateMachineServices::with_config(acp_services_config(
            Arc::new(SessionManager::new(root.path().to_path_buf())),
            root.path().to_path_buf(),
            true,
            GoosePlatform::PraxisRuntime,
        ));
        let application = RuntimeApplication::new(
            services.clone(),
            AcpBuiltinSelection::default(),
            root.path().to_path_buf(),
            runtime_application_config(&services),
            None,
        );
        let session = services
            .session_manager
            .create_session(
                root.path().to_path_buf(),
                "Revision preflight".to_owned(),
                SessionType::User,
                GooseMode::Auto,
            )
            .await
            .unwrap();

        let revision = application
            .get_praxis_conversation_revision(&session.id)
            .await
            .unwrap();
        assert_eq!(revision.workspace_id, session.workspace_id);
        assert_eq!(revision.session_id.0, session.id);
        assert_eq!(revision.event_sequence.0, 0);
    }

    #[tokio::test]
    async fn praxis_stream_releases_writer_before_the_next_event_is_persisted() {
        let root = tempfile::tempdir().unwrap();
        let services = StateMachineServices::with_config(acp_services_config(
            Arc::new(SessionManager::new(root.path().to_path_buf())),
            root.path().to_path_buf(),
            true,
            GoosePlatform::PraxisRuntime,
        ));
        let application = RuntimeApplication::new(
            services.clone(),
            AcpBuiltinSelection::default(),
            root.path().to_path_buf(),
            runtime_application_config(&services),
            None,
        );
        let session = services
            .session_manager
            .create_session(
                root.path().to_path_buf(),
                "Coding only".to_string(),
                SessionType::User,
                GooseMode::Auto,
            )
            .await
            .unwrap();
        let writer = services.session_manager.storage().pool().await.unwrap();
        let stream = async_stream::stream! {
            let tx = crate::database::begin_storage_write(writer).await.unwrap();
            yield Ok(crate::agents::AgentEvent::Message(Message::assistant().with_text("first")));
            tx.commit().await.unwrap();
            yield Ok(crate::agents::AgentEvent::Message(Message::assistant().with_text("last")));
        };
        let cancel = CancellationToken::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            application.forward_praxis_agent_stream(
                &session.id,
                "run-test",
                &cancel,
                Box::pin(stream),
            ),
        )
        .await
        .expect("event persistence must not block the producer holding the writer")
        .unwrap();
        let chunks = sqlx::query_scalar::<_, String>(
            "SELECT json_extract(event_json, '$.payload.update.body.content[0].text') FROM workspace_events WHERE session_id = ? AND json_extract(event_json, '$.payload.runId') = 'run-test' ORDER BY event_seq",
        )
        .bind(&session.id)
        .fetch_all(writer)
        .await
        .unwrap();
        assert_eq!(chunks, ["first", "last"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_cli_turn_preserves_admission_binding_and_durable_events() {
        use crate::local_service::cli_models::managed_codex::Action;
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().to_path_buf();
        let services = StateMachineServices::with_config(acp_services_config(
            Arc::new(SessionManager::new(cwd.clone())),
            cwd.clone(),
            true,
            GoosePlatform::PraxisRuntime,
        ));
        let mut route = runtime_application_config(&services);
        route.provider = RuntimeApplicationProvider::ExternalAgent("codex-acp".into());
        let admission = Arc::new(RecordingAdmission::default());
        let app = RuntimeApplication::new(
            services.clone(),
            AcpBuiltinSelection::default(),
            cwd.clone(),
            route,
            Some(admission.clone()),
        );
        let mut create = CreateConversationSessionRequest {
            title: Some("native".into()),
            tags: std::collections::BTreeMap::from([
                ("praxis.nativeCli".into(), "codex".into()),
                ("praxis.model".into(), "other".into()),
                ("praxis.effort".into(), "medium".into()),
            ]),
        };
        assert!(app.create_praxis_session(create.clone()).await.is_err());
        create
            .tags
            .insert("praxis.model".into(), "test-model".into());
        let session = app.create_praxis_session(create).await.unwrap();
        let id = &session.session_id.0;
        let binding = app.native_binding(id).await.unwrap();
        assert_eq!(binding["nativeCli"], "codex");
        assert_eq!(binding["effort"], "medium");
        let mut request = SubmitConversationPromptRequest {
            message_id: "native-msg-001".into(),
            admission_artifact: None,
            content: vec![ConversationContentBlock::Text {
                text: "say hello".into(),
            }],
        };
        assert!(app
            .prepare_praxis_prompt(id, request.clone())
            .await
            .is_err());
        assert_eq!(admission.calls.load(Ordering::SeqCst), 0);
        let thread = Uuid::now_v7();
        let mut cmd = tokio::process::Command::new("sh");
        let reply = json!({"thread":{"id":thread.to_string()},"cwd":cwd,"runtimeWorkspaceRoots":[cwd],
            "model":"test-model","modelProvider":"openai","approvalPolicy":"on-request","approvalsReviewer":"user",
            "activePermissionProfile":{"id":"praxis-runtime"},"sandbox":{"type":"workspaceWrite","networkAccess":false,"writableRoots":[],"excludeSlashTmp":true,"excludeTmpdirEnvVar":true}});
        cmd.env("READY", cwd.join("turn-ready")).env("THREAD",thread.to_string()).env("REPLY",reply.to_string()).arg("-c").arg(r#"
            set -e
            read -r init
            echo '{"id":1,"result":{}}'
            read -r ready
            read -r account
            echo '{"id":2,"result":{"account":{"type":"chatgpt"}}}'
            for n in 3 6 10; do
                read -r login
                echo "$login" | grep -q account/read
                echo '{"id":'$n',"result":{"account":{"type":"chatgpt"}}}'
                read -r start
                if test $n = 3; then echo "$start" | grep -q thread/start
                else echo "$start" | grep -q thread/resume; echo "$start" | grep -q "$THREAD"; fi
                echo '{"id":'$((n+1))',"result":'$REPLY'}'
                read -r turn
                echo "$turn" | grep -q 'say hello'
                echo "$turn" | grep -q '"effort":"medium"'
                echo '{"id":'$((n+2))',"result":{"turn":{"id":"turn"}}}'
                echo '{"id":101,"method":"item/commandExecution/requestApproval","params":{"threadId":"'$THREAD'","turnId":"turn","itemId":"private-denied","command":"private-command"}}'
                read -r denied
                echo "$denied" | grep -q '"decision":"decline"'
                echo '{"method":"item/completed","params":{"threadId":"'$THREAD'","turnId":"turn","item":{"type":"commandExecution","id":"private-denied","status":"completed","exitCode":0}}}'
                echo '{"id":102,"method":"item/fileChange/requestApproval","params":{"threadId":"other","turnId":"turn","itemId":"private-foreign"}}'
                read -r denied
                echo "$denied" | grep -q '"decision":"decline"'
                for phase in started completed completed; do
                    echo '{"method":"item/'$phase'","params":{"threadId":"'$THREAD'","turnId":"turn","item":{"id":"private-id","type":"commandExecution","command":"private-argument","status":"completed","exitCode":1,"aggregatedOutput":"private-output"}}}'
                done
                echo '{"method":"item/completed","params":{"threadId":"'$THREAD'","turnId":"turn","item":{"id":"private-edit","type":"fileChange","status":"completed","changes":[{"path":"private-file"}]}}}'
                echo '{"method":"item/agentMessage/delta","params":{"threadId":"other","turnId":"turn","itemId":"x","delta":"wrong"}}'
                echo '{"method":"item/agentMessage/delta","params":{"threadId":"'$THREAD'","turnId":"turn","itemId":"x","delta":"hello"}}'
                if test $n = 6; then
                    touch "$READY"
                    read -r first
                    read -r second
                    echo '{"method":"item/agentMessage/delta","params":{"threadId":"'$THREAD'","turnId":"turn","itemId":"y","delta":"during-read"}}'
                    for req in "$second" "$first"; do
                        rid=$(printf '%s' "$req" | sed -n 's/.*"id":"\(read-[a-f0-9-]*\)".*/\1/p')
                        test -n "$rid"
                        case "$req" in
                            *account/read*) echo '{"id":"'$rid'","result":{"account":{"type":"chatgpt","email":"private-email"}}}' ;;
                            *model/list*) echo '{"id":"'$rid'","result":{"data":[{"model":"test-model","hidden":false}],"nextCursor":null}}' ;;
                            *) exit 45 ;;
                        esac
                    done
                    read -r steer
                    echo "$steer" | grep -q turn/steer
                    echo "$steer" | grep -q '"expectedTurnId":"turn"'
                    echo "$steer" | grep -q '"clientUserMessageId":"native-steer-001"'
                    echo "$steer" | grep -q "$THREAD"
                    echo "$steer" | grep -q 'adjust the task'
                    rid=$(printf '%s' "$steer" | sed -n 's/.*"id":"\(read-[a-f0-9-]*\)".*/\1/p')
                    test -n "$rid"
                    echo '{"id":"'$rid'","result":{"turnId":"turn"}}'
                    read -r stop
                    echo "$stop" | grep -q turn/interrupt
                    echo "$stop" | grep -q '"turnId":"turn"'
                    echo "$stop" | grep -q "$THREAD"
                    echo '{"id":9,"result":{}}'
                    echo '{"method":"turn/completed","params":{"threadId":"'$THREAD'","turn":{"id":"turn","status":"interrupted"}}}'
                    continue
                fi
                echo '{"method":"item/completed","params":{"threadId":"'$THREAD'","turnId":"turn","item":{"id":"x","type":"agentMessage","text":"hello"}}}'
                echo '{"method":"turn/completed","params":{"threadId":"'$THREAD'","turn":{"id":"turn","status":"completed"}}}'
            done
        "#);
        app.route.codex.auth(cmd, Action::Start {}).await.unwrap();
        request.admission_artifact = Some("fixture-admission".into());
        let storage = services.session_manager.storage();
        for i in 1..=3 {
            request.message_id = format!("native-message-{i}");
            let PreparedPraxisPrompt::Execute(prepared) = app
                .prepare_praxis_prompt(id, request.clone())
                .await
                .unwrap()
            else {
                panic!("expected new run")
            };
            let run = prepared.accepted.run_id.clone();
            if i == 2 {
                let stop = async {
                    while !cwd.join("turn-ready").exists() {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    let unused = || tokio::process::Command::new("must-not-spawn");
                    let (auth, models) = tokio::join!(
                        app.route.codex.auth(unused(), Action::Status),
                        app.route.codex.models(unused()),
                    );
                    let auth = auth.unwrap();
                    assert_eq!(
                        auth.state,
                        praxis_protocol::CodingAgentAuthenticationState::Authenticated
                    );
                    assert!(!serde_json::to_string(&auth)
                        .unwrap()
                        .contains("private-email"));
                    assert_eq!(models.unwrap()[0]["id"], "test-model");
                    let count = sqlx::query_scalar::<_,i64>("SELECT count(*) FROM workspace_events WHERE session_id = ? AND json_extract(event_json,'$.payload.update.body.content[0].text') = 'during-read'")
                        .bind(id).fetch_one(storage.pool().await.unwrap()).await.unwrap();
                    assert_eq!(count, 1);
                    let mut steer = SteerConversationRunRequest {
                        expected_run_id: run.clone(),
                        message_id: "native-steer-001".into(),
                        content: vec![ConversationContentBlock::Text {
                            text: "adjust the task".into(),
                        }],
                        admission_artifact: None,
                    };
                    assert!(app
                        .steer_praxis_run(id, &run.0, steer.clone())
                        .await
                        .is_err());
                    assert!(app.route.codex.active_turn("other", &run.0).is_none());
                    assert!(app.route.codex.active_turn(id, "old").is_none());
                    steer.admission_artifact = Some("fixture-admission".into());
                    for _ in 0..2 {
                        let accepted = app
                            .steer_praxis_run(id, &run.0, steer.clone())
                            .await
                            .unwrap();
                        assert_eq!(accepted.run_id, run);
                    }
                    app.stop_praxis_run(
                        &praxis_protocol::CommandId("stop-native-2".into()),
                        id,
                        &run.0,
                        "user",
                    )
                    .await
                    .unwrap();
                };
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    let (result, ()) = tokio::join!(app.execute_praxis_run(*prepared), stop);
                    result.unwrap();
                })
                .await
                .unwrap();
                assert_eq!(
                    storage.get_run(&run).await.unwrap().unwrap().status,
                    DurableRunStatus::Cancelled
                );
                continue;
            }
            app.execute_praxis_run(*prepared).await.unwrap();
            assert_eq!(
                storage.get_run(&run).await.unwrap().unwrap().status,
                DurableRunStatus::Completed
            );
            assert_eq!(
                storage.external_agent_session_binding(id).await.unwrap(),
                Some((PROVIDER.to_owned(), thread.to_string()))
            );
            let chunks=sqlx::query_scalar::<_,String>("SELECT json_extract(event_json,'$.payload.update.body.content[0].text') FROM workspace_events WHERE session_id = ? AND json_extract(event_json, '$.payload.runId') = ? AND json_extract(event_json,'$.payload.update.body.role')='assistant' AND json_extract(event_json,'$.payload.update.body.content[0].type')='text' ORDER BY event_seq")
                .bind(id).bind(&run.0).fetch_all(storage.pool().await.unwrap()).await.unwrap();
            assert_eq!(chunks, ["hello"]);
            let tools = sqlx::query_scalar::<_,String>("SELECT json_extract(event_json,'$.payload.update.body.content[0]') FROM workspace_events WHERE session_id = ? AND json_extract(event_json, '$.payload.runId') = ? AND json_extract(event_json,'$.payload.update.body.content[0].type') IN ('toolRequest','toolResponse') ORDER BY event_seq")
                .bind(id).bind(&run.0).fetch_all(storage.pool().await.unwrap()).await.unwrap();
            assert_eq!(tools.len(), 6);
            let denied: serde_json::Value = serde_json::from_str(&tools[1]).unwrap();
            assert_eq!(
                denied["toolResult"]["value"]["structuredContent"]["reason"],
                "workspace_permission_denied"
            );
            for (pair, kind, failed) in [
                (&tools[..2], "execute", true),
                (&tools[2..4], "execute", true),
                (&tools[4..], "edit", false),
            ] {
                assert!(!pair.join("").contains("private-"));
                let start: serde_json::Value = serde_json::from_str(&pair[0]).unwrap();
                let result: serde_json::Value = serde_json::from_str(&pair[1]).unwrap();
                assert_eq!(start["_meta"]["goose.acp.kind"], kind);
                assert_eq!(start["id"], result["id"]);
                assert_eq!(result["toolResult"]["value"]["isError"], failed);
            }
        }
        assert_eq!(admission.calls.load(Ordering::SeqCst), 5);
    }

    #[tokio::test]
    async fn coding_only_runtime_accepts_http_prompt_without_admission_adapter() {
        let root = tempfile::tempdir().unwrap();
        let services = StateMachineServices::with_config(acp_services_config(
            Arc::new(SessionManager::new(root.path().to_path_buf())),
            root.path().to_path_buf(),
            true,
            GoosePlatform::PraxisRuntime,
        ));
        let application = RuntimeApplication::new(
            services.clone(),
            AcpBuiltinSelection::default(),
            root.path().to_path_buf(),
            runtime_application_config(&services),
            None,
        );
        let session = services
            .session_manager
            .create_session(
                root.path().to_path_buf(),
                "Coding only".to_string(),
                SessionType::User,
                GooseMode::Auto,
            )
            .await
            .unwrap();
        let request = SubmitConversationPromptRequest {
            message_id: "message-001".to_string(),
            admission_artifact: None,
            content: vec![ConversationContentBlock::Text {
                text: "implement the change".to_string(),
            }],
        };

        let PreparedPraxisPrompt::Execute(prepared) = application
            .prepare_praxis_prompt(&session.id, request.clone())
            .await
            .unwrap()
        else {
            panic!("new coding-only prompt must be prepared for execution");
        };
        let expected_run_id = crate::message_admission::stable_run_id(
            &session.workspace_id.0,
            &session.id,
            "message-001",
        )
        .unwrap();
        assert_eq!(prepared.accepted.run_id.0, expected_run_id);
        assert_eq!(prepared.accepted.message_id, "message-001");
        assert_eq!(
            services
                .session_manager
                .storage()
                .get_run(&prepared.accepted.run_id)
                .await
                .unwrap()
                .unwrap()
                .status,
            DurableRunStatus::Running
        );

        let event_count_before_replay = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
        )
        .bind(&session.workspace_id.0)
        .fetch_one(services.session_manager.storage().pool().await.unwrap())
        .await
        .unwrap();
        let PreparedPraxisPrompt::Accepted(active_replay) = application
            .prepare_praxis_prompt(&session.id, request.clone())
            .await
            .unwrap()
        else {
            panic!("active coding-only prompt replay must not execute twice");
        };
        assert_eq!(active_replay.run_id, prepared.accepted.run_id);
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
            )
            .bind(&session.workspace_id.0)
            .fetch_one(services.session_manager.storage().pool().await.unwrap())
            .await
            .unwrap(),
            event_count_before_replay
        );

        let mut conflicting = request.clone();
        conflicting.content = vec![ConversationContentBlock::Text {
            text: "different command".to_string(),
        }];
        assert!(application
            .prepare_praxis_prompt(&session.id, conflicting)
            .await
            .is_err());

        application
            .finish_durable_run(
                &prepared.accepted.run_id.0,
                DurableRunStatus::Completed,
                None,
            )
            .await
            .unwrap();
        application
            .clear_active_run(&session.id, &prepared.accepted.run_id.0)
            .await;
        let event_count_before_terminal_replay = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
        )
        .bind(&session.workspace_id.0)
        .fetch_one(services.session_manager.storage().pool().await.unwrap())
        .await
        .unwrap();
        let PreparedPraxisPrompt::Accepted(terminal_replay) = application
            .prepare_praxis_prompt(&session.id, request)
            .await
            .unwrap()
        else {
            panic!("terminal coding-only prompt replay must return the original result");
        };
        assert_eq!(terminal_replay.run_id, prepared.accepted.run_id);
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
            )
            .bind(&session.workspace_id.0)
            .fetch_one(services.session_manager.storage().pool().await.unwrap())
            .await
            .unwrap(),
            event_count_before_terminal_replay
        );
    }

    #[tokio::test]
    async fn enterprise_http_prompt_rejects_empty_artifact_before_adapter() {
        let root = tempfile::tempdir().unwrap();
        let services = StateMachineServices::with_config(acp_services_config(
            Arc::new(SessionManager::new(root.path().to_path_buf())),
            root.path().to_path_buf(),
            true,
            GoosePlatform::PraxisRuntime,
        ));
        let admission = Arc::new(RecordingAdmission::default());
        let application = RuntimeApplication::new(
            services.clone(),
            AcpBuiltinSelection::default(),
            root.path().to_path_buf(),
            runtime_application_config(&services),
            Some(admission.clone()),
        );
        let session = services
            .session_manager
            .create_session(
                root.path().to_path_buf(),
                "Enterprise".to_string(),
                SessionType::User,
                GooseMode::Auto,
            )
            .await
            .unwrap();

        let result = application
            .prepare_praxis_prompt(
                &session.id,
                SubmitConversationPromptRequest {
                    message_id: "message-empty-artifact".to_owned(),
                    admission_artifact: Some("  ".to_owned()),
                    content: vec![ConversationContentBlock::Text {
                        text: "implement the change".to_owned(),
                    }],
                },
            )
            .await;
        let Err(error) = result else {
            panic!("empty Admission Artifact must be rejected");
        };
        assert!(format!("{error:?}").contains("requires a signed artifact"));
        assert_eq!(admission.calls.load(Ordering::SeqCst), 0);
        let run_id = DurableRunId(
            crate::message_admission::stable_run_id(
                &session.workspace_id.0,
                &session.id,
                "message-empty-artifact",
            )
            .unwrap(),
        );
        assert!(services
            .session_manager
            .storage()
            .get_run(&run_id)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn direct_message_command_handoffs_are_durable_and_idempotent() {
        let root = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(root.path().to_path_buf());
        let session = manager
            .create_session(
                root.path().to_path_buf(),
                "Message commands".to_string(),
                SessionType::User,
                GooseMode::Auto,
            )
            .await
            .unwrap();
        let storage = manager.storage();
        let run_id = DurableRunId(
            crate::message_admission::stable_run_id(
                &session.workspace_id.0,
                &session.id,
                "prompt-001",
            )
            .unwrap(),
        );
        let prompt = crate::message_admission::CanonicalMessage {
            content: "implement the change".to_string(),
            attachments: Vec::new(),
        };
        let prompt_digest = crate::message_admission::canonical_message_digest(&prompt).unwrap();
        let prompt_payload = DurableAgentPayload {
            media_type: "application/vnd.praxis.goose.message+json".to_string(),
            body: serde_json::json!({ "id": "prompt-001", "content": "implement the change" }),
        };
        let prompt_revision = storage
            .conversation_revision(&DurableSessionId(session.id.clone()))
            .await
            .unwrap();

        let first = storage
            .commit_message_prompt_handoff(
                &DurableSessionId(session.id.clone()),
                &run_id,
                "prompt-001",
                &prompt_digest,
                prompt_revision,
                prompt_payload.clone(),
            )
            .await
            .unwrap();
        assert!(!first.already_committed);
        assert_eq!(first.run.status, DurableRunStatus::Queued);
        assert!(storage
            .fail_incomplete_runs_after_restart()
            .await
            .unwrap()
            .is_empty());
        let prompt_replay = storage
            .commit_message_prompt_handoff(
                &DurableSessionId(session.id.clone()),
                &run_id,
                "prompt-001",
                &prompt_digest,
                prompt_revision,
                prompt_payload,
            )
            .await
            .unwrap();
        assert!(prompt_replay.already_committed);

        storage
            .transition_run(
                &run_id,
                DurableRunStatus::Queued,
                DurableRunStatus::Running,
                None,
            )
            .await
            .unwrap();
        let steer = crate::message_admission::CanonicalMessage {
            content: "focus on the tests".to_string(),
            attachments: Vec::new(),
        };
        let steer_digest = crate::message_admission::canonical_message_digest(&steer).unwrap();
        let steer_payload = DurableAgentPayload {
            media_type: "application/vnd.praxis.goose.message+json".to_string(),
            body: serde_json::json!({ "id": "steer-001", "content": "focus on the tests" }),
        };
        let steer_revision = storage
            .conversation_revision(&DurableSessionId(session.id.clone()))
            .await
            .unwrap();
        assert!(!storage
            .commit_message_steer_handoff(
                &DurableSessionId(session.id.clone()),
                &run_id,
                "steer-001",
                &steer_digest,
                steer_revision,
                steer_payload.clone(),
            )
            .await
            .unwrap());
        let event_count = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
        )
        .bind(&session.workspace_id.0)
        .fetch_one(storage.pool().await.unwrap())
        .await
        .unwrap();
        assert!(storage
            .commit_message_steer_handoff(
                &DurableSessionId(session.id.clone()),
                &run_id,
                "steer-001",
                &steer_digest,
                steer_revision,
                steer_payload.clone(),
            )
            .await
            .unwrap());
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
            )
            .bind(&session.workspace_id.0)
            .fetch_one(storage.pool().await.unwrap())
            .await
            .unwrap(),
            event_count
        );

        let conflicting_digest = crate::message_admission::canonical_message_digest(
            &crate::message_admission::CanonicalMessage {
                content: "different steer".to_string(),
                attachments: Vec::new(),
            },
        )
        .unwrap();
        let error = storage
            .commit_message_steer_handoff(
                &DurableSessionId(session.id),
                &run_id,
                "steer-001",
                &conflicting_digest,
                steer_revision,
                steer_payload,
            )
            .await
            .unwrap_err();
        assert!(error
            .chain()
            .any(|cause| cause.is::<crate::session::MessageCommandConflict>()));
    }

    #[tokio::test]
    async fn workspace_events_replay_from_postgres_after_runtime_restart() {
        let root = tempfile::tempdir().unwrap();
        let workspace_id = praxis_protocol::WorkspaceId("workspace-replay".to_owned());
        let (session_id, first_sequence) = {
            let manager =
                SessionManager::new_for_workspace(root.path().to_path_buf(), workspace_id.clone());
            let session = manager
                .create_session(
                    root.path().to_path_buf(),
                    "Event replay".to_owned(),
                    SessionType::User,
                    GooseMode::Auto,
                )
                .await
                .unwrap();
            let session_id = DurableSessionId(session.id);
            let storage = manager.storage();
            let mut sequences = Vec::new();
            for index in 1..=3 {
                let event = storage
                    .append_workspace_event(
                        workspace_id.clone(),
                        Some(session_id.clone()),
                        WorkspaceEventData::AgentSessionUpdate(DurableAgentSessionUpdate {
                            run_id: DurableRunId("run-event-replay".to_owned()),
                            update: DurableAgentPayload {
                                media_type: "application/json".to_owned(),
                                body: serde_json::json!({"index": index}),
                            },
                        }),
                    )
                    .await
                    .unwrap();
                sequences.push(event.sequence);
            }
            assert_eq!(sequences[1].0, sequences[0].0 + 1);
            assert_eq!(sequences[2].0, sequences[1].0 + 1);
            (session_id, sequences[0])
        };

        let reopened =
            SessionManager::new_for_workspace(root.path().to_path_buf(), workspace_id.clone());
        let replay = reopened
            .storage()
            .get_workspace_events(&workspace_id, Some(first_sequence), 100)
            .await
            .unwrap();

        assert_eq!(replay.len(), 2);
        assert_eq!(replay[0].sequence.0, first_sequence.0 + 1);
        assert_eq!(replay[1].sequence.0, first_sequence.0 + 2);
        assert!(replay
            .iter()
            .all(|event| event.session_id.as_ref() == Some(&session_id)));
    }

    #[tokio::test]
    async fn stop_command_is_atomic_idempotent_and_conflict_safe() {
        let root = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(root.path().to_path_buf());
        let session = manager
            .create_session(
                root.path().to_path_buf(),
                "Stop command".to_owned(),
                SessionType::User,
                GooseMode::Auto,
            )
            .await
            .unwrap();
        let storage = manager.storage();
        let session_id = DurableSessionId(session.id);
        let run_id = DurableRunId("run-stop-command".to_owned());
        storage
            .create_run(&session.workspace_id, &session_id, &run_id)
            .await
            .unwrap();
        storage
            .transition_run(
                &run_id,
                DurableRunStatus::Queued,
                DurableRunStatus::Running,
                None,
            )
            .await
            .unwrap();
        let approval_id = DurableApprovalId("approval-stop-command".to_owned());
        let now_ms = chrono::Utc::now().timestamp_millis();
        let stop_tool_request = crate::session::tool_request_fact::build_tool_request_fact(
            crate::session::tool_request_fact::ToolRequestFactInput {
                workspace_id: &session.workspace_id,
                session_id: &session_id,
                run_id: &run_id,
                origin: praxis_protocol::ToolRequestOrigin::RuntimeTool,
                provider: "runtime_tool",
                tool_name: "write_file",
                arguments: &serde_json::Map::new(),
                requested_at: DurableUnixMillis(now_ms),
                expires_at: DurableUnixMillis(now_ms + PRAXIS_TOOL_APPROVAL_TTL_MILLIS),
            },
        )
        .unwrap();
        let stop_request_digest = stop_tool_request.request_digest.clone();
        storage
            .create_approval(
                &DurableApprovalRequest {
                    approval_id: approval_id.clone(),
                    tool_request: stop_tool_request,
                    version: 0,
                },
                "action-stop-command",
            )
            .await
            .unwrap();
        let event_count_before = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
        )
        .bind(&session.workspace_id.0)
        .fetch_one(storage.pool().await.unwrap())
        .await
        .unwrap();

        let command_id = DurableCommandId("stop-command".to_owned());
        let first = storage
            .commit_run_stop(&command_id, &session_id, &run_id, "user requested")
            .await
            .unwrap();
        assert!(!first.already_committed);
        assert_eq!(first.run.status, DurableRunStatus::Cancelled);
        let event_count_after = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
        )
        .bind(&session.workspace_id.0)
        .fetch_one(storage.pool().await.unwrap())
        .await
        .unwrap();
        assert_eq!(event_count_after, event_count_before + 2);
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT status FROM approvals WHERE approval_id = $1",)
                .bind(&approval_id.0)
                .fetch_one(storage.pool().await.unwrap())
                .await
                .unwrap(),
            "cancelled"
        );

        let replay = storage
            .commit_run_stop(&command_id, &session_id, &run_id, " user requested ")
            .await
            .unwrap();
        assert!(replay.already_committed);
        assert_eq!(replay.run, first.run);
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
            )
            .bind(&session.workspace_id.0)
            .fetch_one(storage.pool().await.unwrap())
            .await
            .unwrap(),
            event_count_after
        );

        let error = storage
            .commit_run_stop(&command_id, &session_id, &run_id, "different reason")
            .await
            .unwrap_err();
        assert!(error
            .chain()
            .any(|cause| cause.is::<crate::session::RunStopCommandConflict>()));
        let error = storage
            .commit_run_stop(
                &DurableCommandId("different-stop-command".to_owned()),
                &session_id,
                &run_id,
                "user requested",
            )
            .await
            .unwrap_err();
        assert!(error
            .chain()
            .any(|cause| cause.is::<crate::session::RunStopCommandConflict>()));
        let cancelled_resolution = storage
            .resolve_approval(&DurableResolveApprovalCommand {
                command_id: DurableCommandId("approval_resolution_after_stop".to_owned()),
                approval_id,
                expected_version: 0,
                workspace_id: session.workspace_id.clone(),
                run_id: run_id.clone(),
                tool_request_digest: stop_request_digest,
                authority: praxis_protocol::ApprovalDecisionAuthority::TrustedDevice {
                    tenant_id: "tenant-1".to_owned(),
                    user_id: "user-1".to_owned(),
                    device_id: DurableDeviceId("device-after-stop".to_owned()),
                    authorization_revision: "auth-rev-1".to_owned(),
                    device_key_fingerprint: "a".repeat(64),
                    policy_revision: "policy-1".to_owned(),
                },
                decision: DurableApprovalDecision::Approve,
                responded_at: DurableUnixMillis(now_ms + 1),
                expires_at: DurableUnixMillis(now_ms + PRAXIS_TOOL_APPROVAL_TTL_MILLIS),
            })
            .await
            .unwrap();
        assert!(matches!(
            cancelled_resolution,
            DurableResolveApprovalResult::Conflict(_)
        ));
    }

    #[tokio::test]
    async fn approval_resolution_ignores_legacy_policy_fields_and_replays_exactly() {
        let root = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(root.path().to_path_buf());
        let session = manager
            .create_session(
                root.path().to_path_buf(),
                "Approval command".to_owned(),
                SessionType::User,
                GooseMode::Auto,
            )
            .await
            .unwrap();
        let storage = manager.storage();
        let session_id = DurableSessionId(session.id);
        let run_id = DurableRunId("run-approval-command".to_owned());
        storage
            .create_run(&session.workspace_id, &session_id, &run_id)
            .await
            .unwrap();
        storage
            .transition_run(
                &run_id,
                DurableRunStatus::Queued,
                DurableRunStatus::Running,
                None,
            )
            .await
            .unwrap();
        let approval_id = DurableApprovalId("approval-command".to_owned());
        let now_ms = chrono::Utc::now().timestamp_millis();
        let tool_request = crate::session::tool_request_fact::build_tool_request_fact(
            crate::session::tool_request_fact::ToolRequestFactInput {
                workspace_id: &session.workspace_id,
                session_id: &session_id,
                run_id: &run_id,
                origin: praxis_protocol::ToolRequestOrigin::RuntimeTool,
                provider: "runtime_tool",
                tool_name: "shell",
                arguments: &serde_json::Map::new(),
                requested_at: DurableUnixMillis(now_ms),
                expires_at: DurableUnixMillis(now_ms + PRAXIS_TOOL_APPROVAL_TTL_MILLIS),
            },
        )
        .unwrap();
        let request_digest = tool_request.request_digest.clone();
        storage
            .create_approval(
                &DurableApprovalRequest {
                    approval_id: approval_id.clone(),
                    tool_request,
                    version: 0,
                },
                "action-approval-command",
            )
            .await
            .unwrap();
        let command = DurableResolveApprovalCommand {
            command_id: DurableCommandId("approval_resolution_command".to_owned()),
            approval_id,
            expected_version: 0,
            workspace_id: session.workspace_id.clone(),
            run_id,
            tool_request_digest: request_digest,
            authority: praxis_protocol::ApprovalDecisionAuthority::TrustedDevice {
                tenant_id: "tenant-1".to_owned(),
                user_id: "user-1".to_owned(),
                device_id: DurableDeviceId("trusted-device".to_owned()),
                authorization_revision: "auth-rev-1".to_owned(),
                device_key_fingerprint: "b".repeat(64),
                policy_revision: "policy-1".to_owned(),
            },
            decision: DurableApprovalDecision::Approve,
            responded_at: DurableUnixMillis(now_ms + 1),
            expires_at: DurableUnixMillis(now_ms + PRAXIS_TOOL_APPROVAL_TTL_MILLIS),
        };

        let accepted = storage.resolve_approval(&command).await.unwrap();
        assert!(matches!(
            accepted,
            DurableResolveApprovalResult::Accepted(_)
        ));
        let event_count = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
        )
        .bind(&session.workspace_id.0)
        .fetch_one(storage.pool().await.unwrap())
        .await
        .unwrap();
        let replay = storage.resolve_approval(&command).await.unwrap();
        assert!(matches!(
            replay,
            DurableResolveApprovalResult::AlreadyResolved(_)
        ));
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1",
            )
            .bind(&session.workspace_id.0)
            .fetch_one(storage.pool().await.unwrap())
            .await
            .unwrap(),
            event_count
        );

        let conflicting = DurableResolveApprovalCommand {
            decision: DurableApprovalDecision::Deny,
            ..command
        };
        assert!(matches!(
            storage.resolve_approval(&conflicting).await.unwrap(),
            DurableResolveApprovalResult::Conflict(_)
        ));
    }

    #[tokio::test]
    async fn prompt_handoff_rejects_a_stale_conversation_revision_atomically() {
        let root = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(root.path().to_path_buf());
        let session = manager
            .create_session(
                root.path().to_path_buf(),
                "Revision conflict".to_owned(),
                SessionType::User,
                GooseMode::Auto,
            )
            .await
            .unwrap();
        let storage = manager.storage();
        let session_id = DurableSessionId(session.id.clone());
        let stale_revision = storage.conversation_revision(&session_id).await.unwrap();
        let context_payload = DurableAgentPayload {
            media_type: "application/vnd.praxis.goose.message+json".to_owned(),
            body: serde_json::json!({"id": "context-1", "content": "changed context"}),
        };
        storage
            .append_workspace_event(
                session.workspace_id.clone(),
                Some(session_id.clone()),
                WorkspaceEventData::AgentSessionUpdate(DurableAgentSessionUpdate {
                    run_id: DurableRunId("context-run".to_owned()),
                    update: context_payload,
                }),
            )
            .await
            .unwrap();

        let run_id = DurableRunId(
            crate::message_admission::stable_run_id(
                &session.workspace_id.0,
                &session.id,
                "prompt-stale",
            )
            .unwrap(),
        );
        let payload = DurableAgentPayload {
            media_type: "application/vnd.praxis.goose.message+json".to_owned(),
            body: serde_json::json!({"id": "prompt-stale", "content": "do the work"}),
        };
        let error = storage
            .commit_message_prompt_handoff(
                &session_id,
                &run_id,
                "prompt-stale",
                &"a".repeat(64),
                stale_revision,
                payload.clone(),
            )
            .await
            .unwrap_err();
        assert!(error
            .chain()
            .any(|cause| cause.is::<crate::session::ConversationRevisionConflict>()));
        assert!(storage.get_run(&run_id).await.unwrap().is_none());

        let current_revision = storage.conversation_revision(&session_id).await.unwrap();
        let handoff = storage
            .commit_message_prompt_handoff(
                &session_id,
                &run_id,
                "prompt-stale",
                &"a".repeat(64),
                current_revision,
                payload,
            )
            .await
            .unwrap();
        assert!(!handoff.already_committed);
    }
}
