use super::*;
use domainry_code_protocol::{
    ConversationContentBlock, ConversationRunAccepted, ConversationSession,
    ConversationSessionList, CreateConversationSessionRequest, Run as ProtocolRun,
    SteerConversationRunRequest, SubmitConversationPromptRequest,
};

struct PreparedDomainryRun {
    accepted: ConversationRunAccepted,
    message: Message,
    cancel_token: CancellationToken,
}

enum PreparedDomainryPrompt {
    Accepted(ConversationRunAccepted),
    Execute(Box<PreparedDomainryRun>),
}

enum DomainryRunStart {
    Started,
    AlreadyActive,
}

impl AcpConnection {
    pub(crate) async fn create_domainry_session(
        &self,
        request: CreateConversationSessionRequest,
    ) -> Result<ConversationSession, agent_client_protocol::Error> {
        let cwd = self.session_cwd.clone().ok_or_else(|| {
            agent_client_protocol::Error::internal_error()
                .data("Domainry Runtime has no fixed Workspace directory")
        })?;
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
        let tags = validate_domainry_tags(&request.tags)?;

        let config = Config::global();
        let mode = config.get_goose_mode().unwrap_or_default();
        let session = self
            .services
            .session_manager
            .create_session(cwd, title, SessionType::User, mode)
            .await
            .internal_err_ctx("Failed to create Domainry Session")?;
        let configured = async {
            let (provider, model_config) = resolve_default_provider_model_config(config)?;
            let extension_data = enabled_extensions_data(
                &session,
                selected_builtin_extensions(config, &self.builtin_selection),
            )?;
            self.services
                .session_manager
                .update(&session.id)
                .provider_name(provider)
                .model_config(model_config)
                .extension_data(extension_data)
                .apply()
                .await
                .internal_err_ctx("Failed to configure Domainry Session")?;
            if !tags.is_empty() {
                self.services
                    .session_manager
                    .set_session_tags(&session.id, &tags)
                    .await
                    .internal_err_ctx("Failed to save Domainry Session tags")?;
            }
            let session = self
                .services
                .session_manager
                .get_session(&session.id, false)
                .await
                .internal_err_ctx("Failed to reload Domainry Session")?;
            self.services.provider(&session.id).await.map_err(|_| {
                agent_client_protocol::Error::internal_error()
                    .data("Failed to start external Coding Agent Provider")
            })?;
            Ok::<_, agent_client_protocol::Error>(session)
        }
        .await;

        match configured {
            Ok(session) => self.domainry_session(&session).await,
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

    pub(crate) async fn list_domainry_sessions(
        &self,
    ) -> Result<ConversationSessionList, agent_client_protocol::Error> {
        let sessions = self
            .services
            .session_manager
            .list_sessions_by_types(&[SessionType::User])
            .await
            .internal_err_ctx("Failed to list Domainry Sessions")?;
        let mut result = Vec::with_capacity(sessions.len());
        for session in sessions {
            result.push(self.domainry_session(&session).await?);
        }
        Ok(ConversationSessionList {
            workspace_id: self
                .services
                .session_manager
                .storage()
                .workspace_id()
                .clone(),
            sessions: result,
        })
    }

    pub(crate) async fn get_domainry_session(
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
        self.domainry_session(&session).await
    }

    pub(crate) async fn get_domainry_run(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<ProtocolRun, agent_client_protocol::Error> {
        let run = self
            .services
            .session_manager
            .storage()
            .get_run(&DurableRunId(run_id.to_string()))
            .await
            .internal_err_ctx("Failed to load Domainry Run")?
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

    async fn domainry_session(
        &self,
        session: &Session,
    ) -> Result<ConversationSession, agent_client_protocol::Error> {
        let last_run = self
            .services
            .session_manager
            .storage()
            .get_latest_run_for_session(&DurableSessionId(session.id.clone()))
            .await
            .internal_err_ctx("Failed to load Domainry Session Run")?
            .map(protocol_run);
        Ok(ConversationSession {
            workspace_id: session.workspace_id.clone(),
            session_id: DurableSessionId(session.id.clone()),
            title: session.name.clone(),
            created_at: DurableUnixMillis(session.created_at.timestamp_millis()),
            updated_at: DurableUnixMillis(session.updated_at.timestamp_millis()),
            last_run,
        })
    }

    pub(crate) async fn start_domainry_prompt(
        self: &Arc<Self>,
        session_id: String,
        request: SubmitConversationPromptRequest,
    ) -> Result<ConversationRunAccepted, agent_client_protocol::Error> {
        let prepared = match self.prepare_domainry_prompt(&session_id, request).await? {
            PreparedDomainryPrompt::Accepted(accepted) => return Ok(accepted),
            PreparedDomainryPrompt::Execute(prepared) => *prepared,
        };
        let accepted = prepared.accepted.clone();
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            if engine.execute_domainry_run(prepared).await.is_err() {
                warn!(session_id, "Domainry Run task failed");
            }
        });
        Ok(accepted)
    }

    async fn prepare_domainry_prompt(
        &self,
        session_id: &str,
        request: SubmitConversationPromptRequest,
    ) -> Result<PreparedDomainryPrompt, agent_client_protocol::Error> {
        self.services
            .session_manager
            .get_session(session_id, false)
            .await
            .map_err(|_| {
                agent_client_protocol::Error::resource_not_found(Some(session_id.to_string()))
            })?;
        validate_domainry_content(&request.content)?;
        let guard_message = crate::conversation_guard::canonical_domainry_message(&request.content)
            .invalid_params_err_ctx("Guard rejected Domainry HTTP message")?;
        let mut message = domainry_message(&request.content);
        let proposed_run_id = format!("run_{}", Uuid::new_v4());
        let guard = self.conversation_guard.as_ref().ok_or_else(|| {
            agent_client_protocol::Error::internal_error()
                .data("Domainry Runtime has no Conversation Guard")
        })?;
        let admitted = guard
            .admit_message(
                self.services.session_manager.storage(),
                crate::conversation_guard::MessageAdmissionRequest {
                    session_id,
                    message_id: &request.message_id,
                    conversation_context: &request.conversation_context,
                    guard_content: &guard_message.content,
                    guard_attachments: guard_message.attachments,
                    use_kind: "prompt",
                    proposed_run_id: &proposed_run_id,
                },
            )
            .await
            .map_err(guard_admission_error)?;
        message = message.with_id(admitted.message_id.clone());
        let run_id = admitted.run_id.clone();
        let storage = self.services.session_manager.storage();
        let accepted = ConversationRunAccepted {
            workspace_id: storage.workspace_id().clone(),
            session_id: DurableSessionId(session_id.to_string()),
            run_id: DurableRunId(run_id.clone()),
            message_id: admitted.message_id.clone(),
        };
        if admitted.already_processed {
            let existing = storage
                .get_run(&DurableRunId(run_id.clone()))
                .await
                .internal_err_ctx("Failed to load guarded Run")?
                .ok_or_else(|| {
                    agent_client_protocol::Error::internal_error()
                        .data("Processed Guard Envelope has no durable Run")
                })?;
            if existing.session_id.0 != session_id {
                return Err(agent_client_protocol::Error::invalid_params()
                    .data("Processed Guard Envelope belongs to another Session"));
            }
            if existing.status != DurableRunStatus::Queued {
                return Ok(PreparedDomainryPrompt::Accepted(accepted));
            }
        } else {
            storage
                .commit_guarded_prompt_handoff(
                    &DurableSessionId(session_id.to_string()),
                    &DurableRunId(run_id.clone()),
                    &admitted.message_id,
                    self.durable_agent_payload(&message)?,
                )
                .await
                .internal_err_ctx("Failed to commit guarded HTTP Prompt")?;
        }

        let cancel_token = CancellationToken::new();
        if matches!(
            self.start_domainry_active_run(session_id, &run_id, cancel_token.clone())
                .await?,
            DomainryRunStart::AlreadyActive
        ) {
            return Ok(PreparedDomainryPrompt::Accepted(accepted));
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
        Ok(PreparedDomainryPrompt::Execute(Box::new(
            PreparedDomainryRun {
                accepted,
                message,
                cancel_token,
            },
        )))
    }

    async fn start_domainry_active_run(
        &self,
        session_id: &str,
        run_id: &str,
        cancel_token: CancellationToken,
    ) -> Result<DomainryRunStart, agent_client_protocol::Error> {
        self.services
            .start_prompt_run(
                session_id,
                self.connection_id,
                Attachment {
                    client: client_context(&self.services.goose_platform, None),
                    session_names: None,
                },
                run_id.to_string(),
                cancel_token,
            )
            .await
            .map(|_| DomainryRunStart::Started)
            .or_else(|error| match error {
                StartRunError::AgentRunExists {
                    run_id: active_run_id,
                } if active_run_id == run_id => Ok(DomainryRunStart::AlreadyActive),
                StartRunError::AgentRunExists { run_id } => {
                    Err(agent_client_protocol::Error::invalid_params()
                        .data(format!("Session already has active Run {run_id}")))
                }
                StartRunError::LiveVoiceInteractionExists => {
                    Err(agent_client_protocol::Error::invalid_params()
                        .data("Session has an active Live interaction"))
                }
                StartRunError::LiveVoiceInteractionMissing => unreachable!(),
                StartRunError::Persistence { message } => {
                    Err(agent_client_protocol::Error::internal_error().data(message))
                }
            })
    }

    async fn execute_domainry_run(
        &self,
        prepared: PreparedDomainryRun,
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
                let durable_error = DurableRunError {
                    code: "reply_start_failed".to_string(),
                    message: "External Coding Agent failed to start the Run".to_string(),
                    retryable: false,
                };
                let _ = self
                    .finish_durable_run(&run_id, DurableRunStatus::Failed, Some(&durable_error))
                    .await;
                self.clear_active_run(&session_id, &run_id).await;
                return Err(agent_client_protocol::Error::internal_error()
                    .data("External Coding Agent failed to start the Run"));
            }
        };
        let result = self
            .forward_domainry_agent_stream(&session_id, &run_id, &cancel_token, stream)
            .await;
        let (status, durable_error) = match &result {
            Ok(outcome) if outcome.was_cancelled => (DurableRunStatus::Cancelled, None),
            Ok(_) => (DurableRunStatus::Completed, None),
            Err(_) => (
                DurableRunStatus::Failed,
                Some(DurableRunError {
                    code: "agent_stream_failed".to_string(),
                    message: "External Coding Agent stream failed".to_string(),
                    retryable: false,
                }),
            ),
        };
        let durable_result = self
            .finish_durable_run(&run_id, status, durable_error.as_ref())
            .await;
        self.clear_active_run(&session_id, &run_id).await;
        durable_result?;
        result.map(|_| ())
    }

    async fn forward_domainry_agent_stream(
        &self,
        session_id: &str,
        run_id: &str,
        cancel_token: &CancellationToken,
        mut stream: BoxStream<'_, Result<crate::agents::AgentEvent>>,
    ) -> Result<AgentStreamOutcome, agent_client_protocol::Error> {
        let mut output_token_limit_reached = false;
        let mut output_limit = OutputTokenLimitTracker::default();
        let mut last_message_was_error = false;
        while let Some(event) = stream.next().await {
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
                                    self.persist_domainry_approval(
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
                                        "Domainry HTTP Runtime does not expose form elicitation",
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

    async fn persist_domainry_approval(
        &self,
        _session_id: &str,
        run_id: &str,
        action_id: &str,
        _tool_name: &str,
        _arguments: serde_json::Map<String, serde_json::Value>,
        _prompt: Option<String>,
    ) -> Result<(), agent_client_protocol::Error> {
        let approval_id = DurableApprovalId(format!("approval_{}", Uuid::now_v7()));
        let storage = self.services.session_manager.storage();
        storage
            .create_approval(
                &DurableApprovalRequest {
                    approval_id,
                    workspace_id: storage.workspace_id().clone(),
                    run_id: DurableRunId(run_id.to_string()),
                    title: "External Coding Agent tool approval".to_string(),
                    description: "The external Coding Agent requested permission to execute a tool"
                        .to_string(),
                    risk: DurableApprovalRisk::High,
                    trusted_device_required: true,
                    requested_at: DurableUnixMillis(chrono::Utc::now().timestamp_millis()),
                    expires_at: None,
                    version: 0,
                },
                action_id,
            )
            .await
            .internal_err_ctx("Failed to persist Domainry tool approval")
    }

    pub(crate) async fn steer_domainry_run(
        &self,
        session_id: &str,
        run_id: &str,
        request: SteerConversationRunRequest,
    ) -> Result<ConversationRunAccepted, agent_client_protocol::Error> {
        if request.expected_run_id.0 != run_id {
            return Err(agent_client_protocol::Error::invalid_params()
                .data("expectedRunId does not match the Run path"));
        }
        validate_domainry_content(&request.content)?;
        let active_run_id = self.require_active_run(session_id, run_id).await?;
        let guard_message = crate::conversation_guard::canonical_domainry_message(&request.content)
            .invalid_params_err_ctx("Guard rejected Domainry HTTP steer")?;
        let guard = self.conversation_guard.as_ref().ok_or_else(|| {
            agent_client_protocol::Error::internal_error()
                .data("Domainry Runtime has no Conversation Guard")
        })?;
        let admitted = guard
            .admit_message(
                self.services.session_manager.storage(),
                crate::conversation_guard::MessageAdmissionRequest {
                    session_id,
                    message_id: &request.message_id,
                    conversation_context: &request.conversation_context,
                    guard_content: &guard_message.content,
                    guard_attachments: guard_message.attachments,
                    use_kind: "steer",
                    proposed_run_id: &active_run_id,
                },
            )
            .await
            .map_err(guard_admission_error)?;
        if !admitted.already_processed {
            let message = domainry_message(&request.content).with_id(admitted.message_id.clone());
            self.services
                .session_manager
                .storage()
                .commit_guarded_steer_handoff(
                    &DurableSessionId(session_id.to_string()),
                    &DurableRunId(active_run_id.clone()),
                    &admitted.message_id,
                    self.durable_agent_payload(&message)?,
                )
                .await
                .internal_err_ctx("Failed to commit guarded HTTP Steer")?;
            if self.services.steer(session_id, message).await.is_err() {
                if let Some(token) = self.runs().agent_cancel_token(session_id) {
                    token.cancel();
                }
                let _ = self
                    .finish_durable_run(&active_run_id, DurableRunStatus::Cancelled, None)
                    .await;
                return Err(agent_client_protocol::Error::internal_error()
                    .data("HTTP Steer could not be queued; the Run was cancelled"));
            }
        }
        Ok(ConversationRunAccepted {
            workspace_id: self
                .services
                .session_manager
                .storage()
                .workspace_id()
                .clone(),
            session_id: DurableSessionId(session_id.to_string()),
            run_id: DurableRunId(active_run_id),
            message_id: admitted.message_id,
        })
    }

    pub(crate) async fn stop_domainry_run(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<ProtocolRun, agent_client_protocol::Error> {
        let active_run_id = self.require_active_run(session_id, run_id).await?;
        if let Some(token) = self.runs().agent_cancel_token(session_id) {
            token.cancel();
        }
        self.finish_durable_run(&active_run_id, DurableRunStatus::Cancelled, None)
            .await?;
        self.get_domainry_run(session_id, &active_run_id).await
    }
}

fn validate_domainry_content(
    content: &[ConversationContentBlock],
) -> Result<(), agent_client_protocol::Error> {
    if content.is_empty() {
        return Err(
            agent_client_protocol::Error::invalid_params().data("Conversation content is required")
        );
    }
    Ok(())
}

fn guard_admission_error(error: anyhow::Error) -> agent_client_protocol::Error {
    let guard_failure = error.chain().any(|cause| {
        cause
            .downcast_ref::<crate::conversation_guard_api::Error>()
            .is_some()
    });
    if guard_failure {
        agent_client_protocol::Error::internal_error().data(serde_json::json!({
            "code": "guard_unavailable",
            "message": "Conversation Guard is unavailable; retry with the same message ID"
        }))
    } else {
        agent_client_protocol::Error::invalid_params().data("Conversation message was not admitted")
    }
}

fn validate_domainry_tags(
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

fn domainry_message(content: &[ConversationContentBlock]) -> Message {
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
