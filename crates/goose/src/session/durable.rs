use super::session_manager::SessionStorage;
use anyhow::{anyhow, ensure, Result};
use domainry_code_protocol::{
    AgentPayload, AgentSessionUpdate, ApprovalConflict, ApprovalDecision, ApprovalId,
    ApprovalRequest, ApprovalResolution, ApprovalStatus, EventId, EventSequence,
    ResolveApprovalCommand, ResolveApprovalResult, Run as ProtocolRun, RunError, RunId, RunStatus,
    RunStatusChanged, SessionId, UnixMillis, WorkspaceEvent, WorkspaceEventData, WorkspaceId,
};
use sqlx::{Row, Sqlite, Transaction};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::sync::broadcast;

const EVENT_CHANNEL_CAPACITY: usize = 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct DurableRunRecord {
    pub run_id: RunId,
    pub workspace_id: WorkspaceId,
    pub session_id: SessionId,
    pub status: RunStatus,
    pub created_at: UnixMillis,
    pub started_at: Option<UnixMillis>,
    pub finished_at: Option<UnixMillis>,
    pub error: Option<RunError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalTarget {
    pub workspace_id: WorkspaceId,
    pub run_id: RunId,
    pub session_id: SessionId,
    pub action_id: String,
}

#[derive(Debug)]
pub struct WorkspaceEventHub {
    sender: broadcast::Sender<WorkspaceEvent>,
}

impl Default for WorkspaceEventHub {
    fn default() -> Self {
        let (sender, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self { sender }
    }
}

impl WorkspaceEventHub {
    pub fn subscribe(&self) -> broadcast::Receiver<WorkspaceEvent> {
        self.sender.subscribe()
    }

    fn publish(&self, event: WorkspaceEvent) {
        let _ = self.sender.send(event);
    }
}

impl SessionStorage {
    pub fn event_hub(&self) -> &Arc<WorkspaceEventHub> {
        &self.event_hub
    }

    pub async fn create_run(
        &self,
        workspace_id: &WorkspaceId,
        session_id: &SessionId,
        run_id: &RunId,
    ) -> Result<DurableRunRecord> {
        ensure!(
            !self.quiescing.load(Ordering::SeqCst),
            "Workspace Runtime is preparing a safe checkpoint"
        );
        let pool = self.pool().await?;
        let created_at = now();
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        ensure!(
            !self.quiescing.load(Ordering::SeqCst),
            "Workspace Runtime is preparing a safe checkpoint"
        );
        let result = sqlx::query(
            r#"
            INSERT INTO runs (
                run_id, workspace_id, session_id, status, created_at, updated_at
            ) VALUES (?, ?, ?, 'queued', ?, ?)
            "#,
        )
        .bind(&run_id.0)
        .bind(&workspace_id.0)
        .bind(&session_id.0)
        .bind(created_at.0)
        .bind(created_at.0)
        .execute(&mut *tx)
        .await;

        let event = match result {
            Ok(_) => {
                append_event_in_transaction(
                    &mut tx,
                    workspace_id.clone(),
                    Some(session_id.clone()),
                    WorkspaceEventData::RunCreated(ProtocolRun {
                        run_id: run_id.clone(),
                        workspace_id: workspace_id.clone(),
                        session_id: session_id.clone(),
                        status: RunStatus::Queued,
                        started_at: None,
                        finished_at: None,
                        error: None,
                    }),
                )
                .await?
            }
            Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
                let existing = sqlx::query(
                    r#"
                    SELECT run_id, workspace_id, session_id, status, created_at,
                           started_at, finished_at, error_json
                    FROM runs
                    WHERE run_id = ?
                    "#,
                )
                .bind(&run_id.0)
                .fetch_optional(&mut *tx)
                .await?
                .map(run_from_row)
                .transpose()?;
                if let Some(existing) = existing {
                    ensure!(
                        existing.workspace_id == *workspace_id
                            && existing.session_id == *session_id
                            && existing.status == RunStatus::Queued,
                        "run_id is already bound to a different or started Run"
                    );
                    tx.rollback().await?;
                    return Ok(existing);
                }
                return Err(anyhow!("session already has an active run"));
            }
            Err(error) => return Err(error.into()),
        };
        tx.commit().await?;
        self.event_hub.publish(event);
        self.get_run(run_id)
            .await?
            .ok_or_else(|| anyhow!("new run was not persisted"))
    }

    pub async fn transition_run(
        &self,
        run_id: &RunId,
        expected: RunStatus,
        next: RunStatus,
        error: Option<&RunError>,
    ) -> Result<DurableRunRecord> {
        ensure!(
            valid_transition(expected, next),
            "invalid run status transition"
        );
        let pool = self.pool().await?;
        let now = now();
        let started_at = (next == RunStatus::Running).then_some(now.0);
        let finished_at = is_terminal(next).then_some(now.0);
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let identity = sqlx::query(
            "SELECT workspace_id, session_id FROM runs WHERE run_id = ? AND status = ?",
        )
        .bind(&run_id.0)
        .bind(status_text(expected))
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow!("run status changed concurrently"))?;
        let workspace_id = WorkspaceId(identity.try_get("workspace_id")?);
        let session_id = SessionId(identity.try_get("session_id")?);
        let result = sqlx::query(
            r#"
            UPDATE runs
            SET status = ?,
                started_at = COALESCE(started_at, ?),
                finished_at = ?,
                error_json = ?,
                updated_at = ?
            WHERE run_id = ? AND status = ?
            "#,
        )
        .bind(status_text(next))
        .bind(started_at)
        .bind(finished_at)
        .bind(error.map(serde_json::to_string).transpose()?)
        .bind(now.0)
        .bind(&run_id.0)
        .bind(status_text(expected))
        .execute(&mut *tx)
        .await?;
        ensure!(
            result.rows_affected() == 1,
            "run status changed concurrently"
        );
        let event = append_event_in_transaction(
            &mut tx,
            workspace_id,
            Some(session_id),
            WorkspaceEventData::RunStatusChanged(RunStatusChanged {
                run_id: run_id.clone(),
                previous: expected,
                current: next,
                error: error.cloned(),
            }),
        )
        .await?;
        crate::code_events::enqueue_for_event(&mut tx, &event).await?;
        tx.commit().await?;
        self.event_hub.publish(event);
        self.get_run(run_id)
            .await?
            .ok_or_else(|| anyhow!("run disappeared after transition"))
    }

    pub async fn finish_run(
        &self,
        run_id: &RunId,
        next: RunStatus,
        error: Option<&RunError>,
    ) -> Result<DurableRunRecord> {
        ensure!(is_terminal(next), "finish_run requires a terminal status");
        let run = self
            .get_run(run_id)
            .await?
            .ok_or_else(|| anyhow!("run does not exist"))?;
        if is_terminal(run.status) {
            self.cancel_pending_approvals_for_run(&run).await?;
            return Ok(run);
        }
        let finished = self.transition_run(run_id, run.status, next, error).await?;
        self.cancel_pending_approvals_for_run(&finished).await?;
        Ok(finished)
    }

    pub async fn get_run(&self, run_id: &RunId) -> Result<Option<DurableRunRecord>> {
        let pool = self.pool().await?;
        let row = sqlx::query(
            r#"
            SELECT run_id, workspace_id, session_id, status, created_at,
                   started_at, finished_at, error_json
            FROM runs
            WHERE run_id = ?
            "#,
        )
        .bind(&run_id.0)
        .fetch_optional(pool)
        .await?;
        row.map(run_from_row).transpose()
    }

    pub async fn get_latest_run_for_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<DurableRunRecord>> {
        let pool = self.pool().await?;
        let row = sqlx::query(
            r#"
            SELECT run_id, workspace_id, session_id, status, created_at,
                   started_at, finished_at, error_json
            FROM runs
            WHERE session_id = ?
            ORDER BY created_at DESC, run_id DESC
            LIMIT 1
            "#,
        )
        .bind(&session_id.0)
        .fetch_optional(pool)
        .await?;
        row.map(run_from_row).transpose()
    }

    pub async fn list_incomplete_runs(&self) -> Result<Vec<DurableRunRecord>> {
        let pool = self.pool().await?;
        sqlx::query(
            r#"
            SELECT run_id, workspace_id, session_id, status, created_at,
                   started_at, finished_at, error_json
            FROM runs
            WHERE status IN ('queued', 'running', 'awaiting_input')
            ORDER BY created_at, run_id
            "#,
        )
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(run_from_row)
        .collect()
    }

    pub async fn begin_quiesce(&self) -> Result<domainry_code_protocol::SafeCheckpoint> {
        self.quiescing.store(true, Ordering::SeqCst);
        let result = self.safe_checkpoint().await;
        if result.is_err() {
            self.quiescing.store(false, Ordering::SeqCst);
        }
        result
    }

    pub fn end_quiesce(&self) {
        self.quiescing.store(false, Ordering::SeqCst);
    }

    async fn safe_checkpoint(&self) -> Result<domainry_code_protocol::SafeCheckpoint> {
        let pool = self.pool().await?;
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let active_runs: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM runs WHERE status IN ('queued', 'running', 'awaiting_input')",
        )
        .fetch_one(&mut *tx)
        .await?;
        ensure!(active_runs == 0, "Workspace has an active Run");
        let event_sequence: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(event_seq), 0) FROM workspace_events WHERE workspace_id = ?",
        )
        .bind(&self.workspace_id.0)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(domainry_code_protocol::SafeCheckpoint {
            kind: domainry_code_protocol::CheckpointKind::AgentIdle,
            event_sequence: EventSequence(u64::try_from(event_sequence)?),
            completed_run_id: None,
            created_at: now(),
        })
    }

    pub async fn fail_incomplete_runs_after_restart(&self) -> Result<Vec<DurableRunRecord>> {
        let incomplete = self.list_incomplete_runs().await?;
        let mut recovered = Vec::with_capacity(incomplete.len());
        for run in incomplete {
            if run.status == RunStatus::Queued && self.is_resumable_guarded_run(&run).await? {
                continue;
            }
            let error = RunError {
                code: "runtime_restarted".to_string(),
                message: "Runtime restarted before the Run reached a terminal state".to_string(),
                retryable: true,
            };
            recovered.push(
                self.finish_run(&run.run_id, RunStatus::Failed, Some(&error))
                    .await?,
            );
        }
        Ok(recovered)
    }

    async fn is_resumable_guarded_run(&self, run: &DurableRunRecord) -> Result<bool> {
        let count = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*)
            FROM conversation_message_admissions
            WHERE run_id = ? AND session_id = ? AND use_kind = 'prompt' AND status = 'processed'
            "#,
        )
        .bind(&run.run_id.0)
        .bind(&run.session_id.0)
        .fetch_one(self.pool().await?)
        .await?;
        Ok(count == 1)
    }

    pub async fn commit_guarded_prompt_handoff(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
        message_id: &str,
        payload: AgentPayload,
    ) -> Result<DurableRunRecord> {
        ensure!(
            !self.quiescing.load(Ordering::SeqCst),
            "Workspace Runtime is preparing a safe checkpoint"
        );
        let pool = self.pool().await?;
        let created_at = now();
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        ensure!(
            !self.quiescing.load(Ordering::SeqCst),
            "Workspace Runtime is preparing a safe checkpoint"
        );
        let envelope = sqlx::query(
            r#"
            SELECT session_id, run_id, use_kind, status
            FROM conversation_message_admissions
            WHERE message_id = ?
            "#,
        )
        .bind(message_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow!("Guard Envelope does not exist"))?;
        ensure!(
            envelope.try_get::<String, _>("session_id")? == session_id.0
                && envelope.try_get::<String, _>("run_id")? == run_id.0
                && envelope.try_get::<String, _>("use_kind")? == "prompt"
                && envelope.try_get::<String, _>("status")? == "admitted",
            "Guard prompt Envelope is not ready for durable handoff"
        );
        sqlx::query(
            r#"
            INSERT INTO runs (
                run_id, workspace_id, session_id, status, created_at, updated_at
            ) VALUES (?, ?, ?, 'queued', ?, ?)
            "#,
        )
        .bind(&run_id.0)
        .bind(&self.workspace_id.0)
        .bind(&session_id.0)
        .bind(created_at.0)
        .bind(created_at.0)
        .execute(&mut *tx)
        .await?;
        let run_event = append_event_in_transaction(
            &mut tx,
            self.workspace_id.clone(),
            Some(session_id.clone()),
            WorkspaceEventData::RunCreated(ProtocolRun {
                run_id: run_id.clone(),
                workspace_id: self.workspace_id.clone(),
                session_id: session_id.clone(),
                status: RunStatus::Queued,
                started_at: None,
                finished_at: None,
                error: None,
            }),
        )
        .await?;
        let message_event = append_event_in_transaction(
            &mut tx,
            self.workspace_id.clone(),
            Some(session_id.clone()),
            WorkspaceEventData::AgentSessionUpdate(AgentSessionUpdate {
                run_id: run_id.clone(),
                update: payload,
            }),
        )
        .await?;
        let updated = sqlx::query(
            r#"
            UPDATE conversation_message_admissions
            SET status = 'processed', processed_at = ?
            WHERE message_id = ? AND status = 'admitted'
            "#,
        )
        .bind(created_at.0)
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "Guard prompt handoff lost its Envelope"
        );
        tx.commit().await?;
        self.event_hub.publish(run_event);
        self.event_hub.publish(message_event);
        self.get_run(run_id)
            .await?
            .ok_or_else(|| anyhow!("Guarded Run was not persisted"))
    }

    pub async fn commit_guarded_steer_handoff(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
        message_id: &str,
        payload: AgentPayload,
    ) -> Result<()> {
        let pool = self.pool().await?;
        let committed_at = now();
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let envelope = sqlx::query(
            r#"
            SELECT session_id, run_id, use_kind, status
            FROM conversation_message_admissions
            WHERE message_id = ?
            "#,
        )
        .bind(message_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow!("Guard Envelope does not exist"))?;
        ensure!(
            envelope.try_get::<String, _>("session_id")? == session_id.0
                && envelope.try_get::<String, _>("run_id")? == run_id.0
                && envelope.try_get::<String, _>("use_kind")? == "steer"
                && envelope.try_get::<String, _>("status")? == "admitted",
            "Guard steer Envelope is not ready for durable handoff"
        );
        let run_status = sqlx::query_scalar::<_, String>(
            "SELECT status FROM runs WHERE run_id = ? AND session_id = ?",
        )
        .bind(&run_id.0)
        .bind(&session_id.0)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow!("Steer target Run does not exist"))?;
        ensure!(
            matches!(run_status.as_str(), "running" | "awaiting_input"),
            "Steer target Run is not active"
        );
        let message_event = append_event_in_transaction(
            &mut tx,
            self.workspace_id.clone(),
            Some(session_id.clone()),
            WorkspaceEventData::AgentSessionUpdate(AgentSessionUpdate {
                run_id: run_id.clone(),
                update: payload,
            }),
        )
        .await?;
        let updated = sqlx::query(
            r#"
            UPDATE conversation_message_admissions
            SET status = 'processed', processed_at = ?
            WHERE message_id = ? AND status = 'admitted'
            "#,
        )
        .bind(committed_at.0)
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "Guard steer handoff lost its Envelope"
        );
        tx.commit().await?;
        self.event_hub.publish(message_event);
        Ok(())
    }

    pub async fn append_workspace_event(
        &self,
        workspace_id: WorkspaceId,
        session_id: Option<SessionId>,
        data: WorkspaceEventData,
    ) -> Result<WorkspaceEvent> {
        let pool = self.pool().await?;
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let event = append_event_in_transaction(&mut tx, workspace_id, session_id, data).await?;
        tx.commit().await?;
        self.event_hub.publish(event.clone());
        Ok(event)
    }

    pub async fn create_approval(&self, request: &ApprovalRequest, action_id: &str) -> Result<()> {
        let pool = self.pool().await?;
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let run = sqlx::query(
            "SELECT session_id, status FROM runs WHERE run_id = ? AND workspace_id = ?",
        )
        .bind(&request.run_id.0)
        .bind(&request.workspace_id.0)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow!("approval run does not exist in the workspace"))?;
        let session_id = SessionId(run.try_get("session_id")?);
        ensure!(
            parse_status(run.try_get("status")?)? == RunStatus::Running,
            "approval run is not running"
        );

        sqlx::query(
            r#"
            INSERT INTO approvals (
                approval_id, workspace_id, run_id, action_id, status, version,
                request_json, created_at
            ) VALUES (?, ?, ?, ?, 'pending', ?, ?, ?)
            "#,
        )
        .bind(&request.approval_id.0)
        .bind(&request.workspace_id.0)
        .bind(&request.run_id.0)
        .bind(action_id)
        .bind(i64::try_from(request.version)?)
        .bind(serde_json::to_string(request)?)
        .bind(request.requested_at.0)
        .execute(&mut *tx)
        .await?;

        let now = now();
        let updated = sqlx::query(
            "UPDATE runs SET status = 'awaiting_input', updated_at = ? WHERE run_id = ? AND status = 'running'",
        )
        .bind(now.0)
        .bind(&request.run_id.0)
        .execute(&mut *tx)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "approval run changed concurrently"
        );

        let status_event = append_event_in_transaction(
            &mut tx,
            request.workspace_id.clone(),
            Some(session_id.clone()),
            WorkspaceEventData::RunStatusChanged(RunStatusChanged {
                run_id: request.run_id.clone(),
                previous: RunStatus::Running,
                current: RunStatus::AwaitingInput,
                error: None,
            }),
        )
        .await?;
        let approval_event = append_event_in_transaction(
            &mut tx,
            request.workspace_id.clone(),
            Some(session_id),
            WorkspaceEventData::ApprovalRequested(request.clone()),
        )
        .await?;
        crate::code_events::enqueue_for_event(&mut tx, &approval_event).await?;
        tx.commit().await?;
        self.event_hub.publish(status_event);
        self.event_hub.publish(approval_event);
        Ok(())
    }

    pub async fn get_approval_target(
        &self,
        approval_id: &ApprovalId,
    ) -> Result<Option<ApprovalTarget>> {
        let pool = self.pool().await?;
        let row = sqlx::query(
            r#"
            SELECT a.workspace_id, a.run_id, a.action_id, r.session_id
            FROM approvals a
            JOIN runs r ON r.run_id = a.run_id
            WHERE a.approval_id = ?
            "#,
        )
        .bind(&approval_id.0)
        .fetch_optional(pool)
        .await?;
        row.map(|row| {
            Ok(ApprovalTarget {
                workspace_id: WorkspaceId(row.try_get("workspace_id")?),
                run_id: RunId(row.try_get("run_id")?),
                session_id: SessionId(row.try_get("session_id")?),
                action_id: row.try_get("action_id")?,
            })
        })
        .transpose()
    }

    async fn cancel_pending_approvals_for_run(&self, run: &DurableRunRecord) -> Result<()> {
        let pool = self.pool().await?;
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let pending = sqlx::query(
            "SELECT approval_id, version FROM approvals WHERE run_id = ? AND status = 'pending'",
        )
        .bind(&run.run_id.0)
        .fetch_all(&mut *tx)
        .await?;
        let mut events = Vec::with_capacity(pending.len());
        for row in pending {
            let approval_id = ApprovalId(row.try_get("approval_id")?);
            let current_version = u64::try_from(row.try_get::<i64, _>("version")?)?;
            let version = current_version
                .checked_add(1)
                .ok_or_else(|| anyhow!("approval version overflow"))?;
            let resolution = ApprovalResolution {
                approval_id: approval_id.clone(),
                status: ApprovalStatus::Cancelled,
                resolved_by_device_id: None,
                resolved_at: now(),
                version,
            };
            sqlx::query(
                "UPDATE approvals SET status = 'cancelled', version = ?, resolution_json = ?, resolved_at = ? WHERE approval_id = ? AND status = 'pending' AND version = ?",
            )
            .bind(i64::try_from(version)?)
            .bind(serde_json::to_string(&resolution)?)
            .bind(resolution.resolved_at.0)
            .bind(&approval_id.0)
            .bind(i64::try_from(current_version)?)
            .execute(&mut *tx)
            .await?;
            events.push(
                append_event_in_transaction(
                    &mut tx,
                    run.workspace_id.clone(),
                    Some(run.session_id.clone()),
                    WorkspaceEventData::ApprovalResolved(resolution),
                )
                .await?,
            );
        }
        tx.commit().await?;
        for event in events {
            self.event_hub.publish(event);
        }
        Ok(())
    }

    pub async fn resolve_approval(
        &self,
        command: &ResolveApprovalCommand,
        trusted_device: bool,
    ) -> Result<ResolveApprovalResult> {
        let pool = self.pool().await?;
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query(
            r#"
            SELECT a.workspace_id, a.run_id, a.status, a.version, a.request_json,
                   a.resolution_json, r.session_id
            FROM approvals a
            JOIN runs r ON r.run_id = a.run_id
            WHERE a.approval_id = ?
            "#,
        )
        .bind(&command.approval_id.0)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(ResolveApprovalResult::NotFound);
        };

        let request: ApprovalRequest =
            serde_json::from_str(&row.try_get::<String, _>("request_json")?)?;
        let current_status = parse_approval_status(row.try_get("status")?)?;
        let current_version = u64::try_from(row.try_get::<i64, _>("version")?)?;

        if current_status != ApprovalStatus::Pending {
            let resolution: ApprovalResolution = serde_json::from_str(
                &row.try_get::<Option<String>, _>("resolution_json")?
                    .ok_or_else(|| anyhow!("resolved approval has no resolution"))?,
            )?;
            return Ok(if current_status == ApprovalStatus::Expired {
                ResolveApprovalResult::Expired(resolution)
            } else {
                ResolveApprovalResult::AlreadyResolved(resolution)
            });
        }

        if current_version != command.expected_version {
            return Ok(ResolveApprovalResult::Conflict(ApprovalConflict {
                approval_id: command.approval_id.clone(),
                current_status,
                current_version,
            }));
        }
        ensure!(
            command.decision == ApprovalDecision::Deny
                || !request.trusted_device_required
                || trusted_device,
            "approving this request requires a trusted device"
        );

        let resolved_at = now();
        let expired = request
            .expires_at
            .is_some_and(|expires_at| expires_at.0 <= resolved_at.0);
        let status = if expired {
            ApprovalStatus::Expired
        } else {
            match command.decision {
                ApprovalDecision::Approve => ApprovalStatus::Approved,
                ApprovalDecision::Deny => ApprovalStatus::Denied,
            }
        };
        let version = current_version
            .checked_add(1)
            .ok_or_else(|| anyhow!("approval version overflow"))?;
        let resolution = ApprovalResolution {
            approval_id: command.approval_id.clone(),
            status,
            resolved_by_device_id: (!expired).then(|| command.device_id.clone()),
            resolved_at,
            version,
        };
        let updated = sqlx::query(
            r#"
            UPDATE approvals
            SET status = ?, version = ?, resolution_json = ?, resolved_at = ?
            WHERE approval_id = ? AND status = 'pending' AND version = ?
            "#,
        )
        .bind(approval_status_text(status))
        .bind(i64::try_from(version)?)
        .bind(serde_json::to_string(&resolution)?)
        .bind(resolved_at.0)
        .bind(&command.approval_id.0)
        .bind(i64::try_from(current_version)?)
        .execute(&mut *tx)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "approval changed concurrently"
        );

        let resumed = sqlx::query(
            "UPDATE runs SET status = 'running', updated_at = ? WHERE run_id = ? AND status = 'awaiting_input'",
        )
        .bind(resolved_at.0)
        .bind(row.try_get::<String, _>("run_id")?)
        .execute(&mut *tx)
        .await?;
        ensure!(
            resumed.rows_affected() == 1,
            "approval run is not awaiting input"
        );

        let workspace_id = WorkspaceId(row.try_get("workspace_id")?);
        let session_id = SessionId(row.try_get("session_id")?);
        let approval_event = append_event_in_transaction(
            &mut tx,
            workspace_id.clone(),
            Some(session_id.clone()),
            WorkspaceEventData::ApprovalResolved(resolution.clone()),
        )
        .await?;
        let run_event = append_event_in_transaction(
            &mut tx,
            workspace_id,
            Some(session_id),
            WorkspaceEventData::RunStatusChanged(RunStatusChanged {
                run_id: request.run_id,
                previous: RunStatus::AwaitingInput,
                current: RunStatus::Running,
                error: None,
            }),
        )
        .await?;
        tx.commit().await?;
        self.event_hub.publish(approval_event);
        self.event_hub.publish(run_event);
        Ok(if expired {
            ResolveApprovalResult::Expired(resolution)
        } else {
            ResolveApprovalResult::Accepted(resolution)
        })
    }

    pub async fn get_workspace_events(
        &self,
        workspace_id: &WorkspaceId,
        after: Option<EventSequence>,
        limit: u32,
    ) -> Result<Vec<WorkspaceEvent>> {
        ensure!((1..=1001).contains(&limit), "event limit must be 1-1001");
        let pool = self.pool().await?;
        let after = i64::try_from(after.unwrap_or(EventSequence(0)).0)?;
        let rows = sqlx::query(
            r#"
            SELECT event_id, workspace_id, event_seq, session_id, occurred_at, event_json
            FROM workspace_events
            WHERE workspace_id = ? AND event_seq > ?
            ORDER BY event_seq
            LIMIT ?
            "#,
        )
        .bind(&workspace_id.0)
        .bind(after)
        .bind(i64::from(limit))
        .fetch_all(pool)
        .await?;

        rows.into_iter().map(event_from_row).collect()
    }
}

async fn append_event_in_transaction(
    tx: &mut Transaction<'_, Sqlite>,
    workspace_id: WorkspaceId,
    session_id: Option<SessionId>,
    data: WorkspaceEventData,
) -> Result<WorkspaceEvent> {
    let sequence: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(event_seq), 0) + 1 FROM workspace_events WHERE workspace_id = ?",
    )
    .bind(&workspace_id.0)
    .fetch_one(&mut **tx)
    .await?;
    let sequence = u64::try_from(sequence).map_err(|_| anyhow!("event sequence overflow"))?;
    let event = WorkspaceEvent {
        event_id: EventId(format!("event_{}", uuid::Uuid::now_v7())),
        workspace_id,
        sequence: EventSequence(sequence),
        session_id,
        occurred_at: now(),
        data,
    };
    sqlx::query(
        r#"
        INSERT INTO workspace_events (
            event_id, workspace_id, event_seq, session_id, occurred_at, event_json
        ) VALUES (?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&event.event_id.0)
    .bind(&event.workspace_id.0)
    .bind(i64::try_from(event.sequence.0)?)
    .bind(event.session_id.as_ref().map(|id| id.0.as_str()))
    .bind(event.occurred_at.0)
    .bind(serde_json::to_string(&event.data)?)
    .execute(&mut **tx)
    .await?;
    Ok(event)
}

fn run_from_row(row: sqlx::sqlite::SqliteRow) -> Result<DurableRunRecord> {
    let error = row
        .try_get::<Option<String>, _>("error_json")?
        .map(|json| serde_json::from_str(&json))
        .transpose()?;
    Ok(DurableRunRecord {
        run_id: RunId(row.try_get("run_id")?),
        workspace_id: WorkspaceId(row.try_get("workspace_id")?),
        session_id: SessionId(row.try_get("session_id")?),
        status: parse_status(row.try_get("status")?)?,
        created_at: UnixMillis(row.try_get("created_at")?),
        started_at: row.try_get::<Option<i64>, _>("started_at")?.map(UnixMillis),
        finished_at: row
            .try_get::<Option<i64>, _>("finished_at")?
            .map(UnixMillis),
        error,
    })
}

fn event_from_row(row: sqlx::sqlite::SqliteRow) -> Result<WorkspaceEvent> {
    let sequence = u64::try_from(row.try_get::<i64, _>("event_seq")?)?;
    Ok(WorkspaceEvent {
        event_id: EventId(row.try_get("event_id")?),
        workspace_id: WorkspaceId(row.try_get("workspace_id")?),
        sequence: EventSequence(sequence),
        session_id: row
            .try_get::<Option<String>, _>("session_id")?
            .map(SessionId),
        occurred_at: UnixMillis(row.try_get("occurred_at")?),
        data: serde_json::from_str(&row.try_get::<String, _>("event_json")?)?,
    })
}

fn status_text(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Queued => "queued",
        RunStatus::Running => "running",
        RunStatus::AwaitingInput => "awaiting_input",
        RunStatus::Completed => "completed",
        RunStatus::Failed => "failed",
        RunStatus::Cancelled => "cancelled",
    }
}

fn parse_status(status: String) -> Result<RunStatus> {
    match status.as_str() {
        "queued" => Ok(RunStatus::Queued),
        "running" => Ok(RunStatus::Running),
        "awaiting_input" => Ok(RunStatus::AwaitingInput),
        "completed" => Ok(RunStatus::Completed),
        "failed" => Ok(RunStatus::Failed),
        "cancelled" => Ok(RunStatus::Cancelled),
        _ => Err(anyhow!("unknown run status {status}")),
    }
}

fn approval_status_text(status: ApprovalStatus) -> &'static str {
    match status {
        ApprovalStatus::Pending => "pending",
        ApprovalStatus::Approved => "approved",
        ApprovalStatus::Denied => "denied",
        ApprovalStatus::Expired => "expired",
        ApprovalStatus::Cancelled => "cancelled",
    }
}

fn parse_approval_status(status: String) -> Result<ApprovalStatus> {
    match status.as_str() {
        "pending" => Ok(ApprovalStatus::Pending),
        "approved" => Ok(ApprovalStatus::Approved),
        "denied" => Ok(ApprovalStatus::Denied),
        "expired" => Ok(ApprovalStatus::Expired),
        "cancelled" => Ok(ApprovalStatus::Cancelled),
        _ => Err(anyhow!("unknown approval status {status}")),
    }
}

fn valid_transition(current: RunStatus, next: RunStatus) -> bool {
    matches!(
        (current, next),
        (
            RunStatus::Queued,
            RunStatus::Running | RunStatus::Failed | RunStatus::Cancelled
        ) | (
            RunStatus::Running,
            RunStatus::AwaitingInput
                | RunStatus::Completed
                | RunStatus::Failed
                | RunStatus::Cancelled
        ) | (
            RunStatus::AwaitingInput,
            RunStatus::Running | RunStatus::Failed | RunStatus::Cancelled
        )
    )
}

fn is_terminal(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled
    )
}

fn now() -> UnixMillis {
    UnixMillis(chrono::Utc::now().timestamp_millis())
}
