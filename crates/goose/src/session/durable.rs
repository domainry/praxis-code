use super::runtime_fact_outbox::append_runtime_fact_in_transaction;
use super::session_manager::SessionStorage;
use super::tool_request_fact::{effective_tool_risk, minimum_risk_floor};
use anyhow::{anyhow, ensure, Result};
use praxis_protocol::{
    validate_tool_request_fact, AgentPayload, AgentSessionUpdate, ApprovalConflict,
    ApprovalDecision, ApprovalDecisionAuthority, ApprovalId, ApprovalRequest, ApprovalResolution,
    ApprovalStatus, CommandId, EventId, EventSequence, ResolveApprovalCommand,
    ResolveApprovalResult, Run as ProtocolRun, RunError, RunId, RunStatus, RunStatusChanged,
    SessionId, ToolRiskLevel, UnixMillis, WorkspaceEvent, WorkspaceEventData, WorkspaceId,
};
use sha2::Digest;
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

#[derive(Debug, Clone, PartialEq)]
pub struct DurableMessageHandoff {
    pub run: DurableRunRecord,
    pub already_committed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DurableStopHandoff {
    pub run: DurableRunRecord,
    pub already_committed: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("message ID conflicts with an existing command")]
pub struct MessageCommandConflict;

#[derive(Debug, thiserror::Error)]
#[error("Run stop command conflicts with the committed command")]
pub struct RunStopCommandConflict;

#[derive(Debug, thiserror::Error)]
#[error("conversation changed after admission")]
pub struct ConversationRevisionConflict;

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

    pub async fn conversation_revision(&self, session_id: &SessionId) -> Result<u64> {
        let pool = self.read_pool().await?;
        let session_workspace =
            sqlx::query_scalar::<_, String>("SELECT workspace_id FROM sessions WHERE id = $1")
                .bind(&session_id.0)
                .fetch_optional(pool)
                .await?
                .ok_or_else(|| anyhow!("Conversation Session does not exist"))?;
        ensure!(
            session_workspace == self.workspace_id.0,
            "Conversation Session belongs to another Workspace"
        );
        let revision = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COALESCE(MAX(event_seq), 0)
            FROM workspace_events
            WHERE workspace_id = $1 AND session_id = $2
            "#,
        )
        .bind(&self.workspace_id.0)
        .bind(&session_id.0)
        .fetch_one(pool)
        .await?;
        u64::try_from(revision).map_err(Into::into)
    }

    pub async fn create_run(
        &self,
        workspace_id: &WorkspaceId,
        session_id: &SessionId,
        run_id: &RunId,
    ) -> Result<DurableRunRecord> {
        ensure!(
            !self.quiescing.load(Ordering::SeqCst),
            "Praxis Runtime Workspace is preparing a safe checkpoint"
        );
        let pool = self.pool().await?;
        let created_at = now();
        let mut tx = crate::database::begin_storage_write(pool).await?;
        ensure!(
            !self.quiescing.load(Ordering::SeqCst),
            "Praxis Runtime Workspace is preparing a safe checkpoint"
        );
        let result = sqlx::query(
            r#"
            INSERT INTO runs (
                run_id, workspace_id, session_id, status, created_at, updated_at
            ) VALUES ($1, $2, $3, 'queued', $4, $5)
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(&run_id.0)
        .bind(&workspace_id.0)
        .bind(&session_id.0)
        .bind(created_at.0)
        .bind(created_at.0)
        .execute(&mut *tx)
        .await?;

        let event = match result.rows_affected() {
            1 => {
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
            _ => {
                let existing = sqlx::query(
                    r#"
                    SELECT run_id, workspace_id, session_id, status, created_at,
                           started_at, finished_at, error_json
                    FROM runs
                    WHERE run_id = $1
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
        };
        tx.commit().await?;
        self.event_hub.publish(event);
        self.get_run(run_id)
            .await?
            .ok_or_else(|| anyhow!("new run was not persisted"))
    }

    pub async fn commit_message_prompt_handoff(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
        message_id: &str,
        content_digest: &str,
        expected_revision: u64,
        payload: AgentPayload,
    ) -> Result<DurableMessageHandoff> {
        ensure!(
            !self.quiescing.load(Ordering::SeqCst),
            "Praxis Runtime Workspace is preparing a safe checkpoint"
        );
        ensure!(
            !message_id.is_empty() && message_id.len() <= 256,
            "message_id is invalid"
        );
        ensure!(
            content_digest.len() == 64
                && content_digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "message content digest is invalid"
        );
        let pool = self.pool().await?;
        let committed_at = now();
        let mut tx = crate::database::begin_storage_write(pool).await?;
        ensure!(
            !self.quiescing.load(Ordering::SeqCst),
            "Praxis Runtime Workspace is preparing a safe checkpoint"
        );

        if let Some(command) = sqlx::query(
            r#"
            SELECT session_id, run_id, use_kind, content_digest
            FROM message_commands
            WHERE message_id = $1
            "#,
        )
        .bind(message_id)
        .fetch_optional(&mut *tx)
        .await?
        {
            if command.try_get::<String, _>("session_id")? != session_id.0
                || command.try_get::<String, _>("run_id")? != run_id.0
                || command.try_get::<String, _>("use_kind")? != "prompt"
                || command.try_get::<String, _>("content_digest")? != content_digest
            {
                return Err(MessageCommandConflict.into());
            }
            let run = sqlx::query(
                r#"
                SELECT run_id, workspace_id, session_id, status, created_at,
                       started_at, finished_at, error_json
                FROM runs
                WHERE run_id = $1
                "#,
            )
            .bind(&run_id.0)
            .fetch_optional(&mut *tx)
            .await?
            .map(run_from_row)
            .transpose()?
            .ok_or_else(|| anyhow!("message command has no durable Run"))?;
            tx.rollback().await?;
            return Ok(DurableMessageHandoff {
                run,
                already_committed: true,
            });
        }

        let session_workspace =
            sqlx::query_scalar::<_, String>("SELECT workspace_id FROM sessions WHERE id = $1")
                .bind(&session_id.0)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| anyhow!("message command Session does not exist"))?;
        ensure!(
            session_workspace == self.workspace_id.0,
            "message command Session belongs to another Workspace"
        );
        ensure_conversation_revision(&mut tx, &self.workspace_id, session_id, expected_revision)
            .await?;

        sqlx::query(
            r#"
            INSERT INTO runs (
                run_id, workspace_id, session_id, status, created_at, updated_at
            ) VALUES ($1, $2, $3, 'queued', $4, $5)
            "#,
        )
        .bind(&run_id.0)
        .bind(&self.workspace_id.0)
        .bind(&session_id.0)
        .bind(committed_at.0)
        .bind(committed_at.0)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            r#"
            INSERT INTO message_commands (
                message_id, session_id, run_id, use_kind, content_digest, committed_at
            ) VALUES ($1, $2, $3, 'prompt', $4, $5)
            "#,
        )
        .bind(message_id)
        .bind(&session_id.0)
        .bind(&run_id.0)
        .bind(content_digest)
        .bind(committed_at.0)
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
        tx.commit().await?;
        self.event_hub.publish(run_event);
        self.event_hub.publish(message_event);
        let run = self
            .get_run(run_id)
            .await?
            .ok_or_else(|| anyhow!("message command Run was not persisted"))?;
        Ok(DurableMessageHandoff {
            run,
            already_committed: false,
        })
    }

    pub async fn commit_message_steer_handoff(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
        message_id: &str,
        content_digest: &str,
        expected_revision: u64,
        payload: AgentPayload,
    ) -> Result<bool> {
        ensure!(
            !message_id.is_empty() && message_id.len() <= 256,
            "message_id is invalid"
        );
        ensure!(
            content_digest.len() == 64
                && content_digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "message content digest is invalid"
        );
        let pool = self.pool().await?;
        let committed_at = now();
        let mut tx = crate::database::begin_storage_write(pool).await?;
        if let Some(command) = sqlx::query(
            r#"
            SELECT session_id, run_id, use_kind, content_digest
            FROM message_commands
            WHERE message_id = $1
            "#,
        )
        .bind(message_id)
        .fetch_optional(&mut *tx)
        .await?
        {
            if command.try_get::<String, _>("session_id")? != session_id.0
                || command.try_get::<String, _>("run_id")? != run_id.0
                || command.try_get::<String, _>("use_kind")? != "steer"
                || command.try_get::<String, _>("content_digest")? != content_digest
            {
                return Err(MessageCommandConflict.into());
            }
            tx.rollback().await?;
            return Ok(true);
        }

        let run_status = sqlx::query_scalar::<_, String>(
            "SELECT status FROM runs WHERE run_id = $1 AND session_id = $2 AND workspace_id = $3",
        )
        .bind(&run_id.0)
        .bind(&session_id.0)
        .bind(&self.workspace_id.0)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow!("Steer target Run does not exist"))?;
        ensure!(
            matches!(run_status.as_str(), "running" | "awaiting_input"),
            "Steer target Run is not active"
        );
        ensure_conversation_revision(&mut tx, &self.workspace_id, session_id, expected_revision)
            .await?;
        sqlx::query(
            r#"
            INSERT INTO message_commands (
                message_id, session_id, run_id, use_kind, content_digest, committed_at
            ) VALUES ($1, $2, $3, 'steer', $4, $5)
            "#,
        )
        .bind(message_id)
        .bind(&session_id.0)
        .bind(&run_id.0)
        .bind(content_digest)
        .bind(committed_at.0)
        .execute(&mut *tx)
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
        tx.commit().await?;
        self.event_hub.publish(message_event);
        Ok(false)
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
        let mut tx = crate::database::begin_storage_write(pool).await?;
        let identity = sqlx::query(
            "SELECT workspace_id, session_id FROM runs WHERE run_id = $1 AND status = $2",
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
            SET status = $1,
                started_at = COALESCE(started_at, $2),
                finished_at = $3,
                error_json = $4,
                updated_at = $5
            WHERE run_id = $6 AND status = $7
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
        let finished = match self.transition_run(run_id, run.status, next, error).await {
            Ok(finished) => finished,
            Err(transition_error) => {
                let current = self
                    .get_run(run_id)
                    .await?
                    .ok_or_else(|| anyhow!("run disappeared during terminal transition"))?;
                if !is_terminal(current.status) {
                    return Err(transition_error);
                }
                current
            }
        };
        self.cancel_pending_approvals_for_run(&finished).await?;
        Ok(finished)
    }

    pub async fn commit_run_stop(
        &self,
        command_id: &CommandId,
        session_id: &SessionId,
        run_id: &RunId,
        reason: &str,
    ) -> Result<DurableStopHandoff> {
        let reason = reason.trim();
        ensure!(
            !reason.is_empty() && reason.len() <= 1024,
            "Run stop reason must be 1-1024 bytes"
        );
        let pool = self.pool().await?;
        let committed_at = now();
        let mut tx = crate::database::begin_storage_write(pool).await?;

        if let Some(row) = sqlx::query(
            r#"
            SELECT c.command_id, c.session_id AS command_session_id, c.reason,
                   r.run_id, r.workspace_id, r.session_id, r.status, r.created_at,
                   r.started_at, r.finished_at, r.error_json
            FROM run_stop_commands c
            JOIN runs r ON r.run_id = c.run_id
            WHERE c.command_id = $1 OR c.run_id = $2
            "#,
        )
        .bind(&command_id.0)
        .bind(&run_id.0)
        .fetch_optional(&mut *tx)
        .await?
        {
            if row.try_get::<String, _>("command_id")? != command_id.0
                || row.try_get::<String, _>("run_id")? != run_id.0
                || row.try_get::<String, _>("command_session_id")? != session_id.0
                || row.try_get::<String, _>("reason")? != reason
                || row.try_get::<String, _>("workspace_id")? != self.workspace_id.0
            {
                return Err(RunStopCommandConflict.into());
            }
            let run = run_from_row(row)?;
            tx.rollback().await?;
            return Ok(DurableStopHandoff {
                run,
                already_committed: true,
            });
        }

        let row = sqlx::query(
            r#"
            SELECT run_id, workspace_id, session_id, status, created_at,
                   started_at, finished_at, error_json
            FROM runs
            WHERE run_id = $1 AND session_id = $2 AND workspace_id = $3
            "#,
        )
        .bind(&run_id.0)
        .bind(&session_id.0)
        .bind(&self.workspace_id.0)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow!("Run stop target does not exist"))?;
        let mut run = run_from_row(row)?;
        ensure!(
            matches!(
                run.status,
                RunStatus::Queued | RunStatus::Running | RunStatus::AwaitingInput
            ),
            "Run stop target is not active"
        );
        let previous = run.status;
        let updated = sqlx::query(
            r#"
            UPDATE runs
            SET status = 'cancelled', finished_at = $1, error_json = NULL, updated_at = $2
            WHERE run_id = $3 AND session_id = $4 AND workspace_id = $5 AND status = $6
            "#,
        )
        .bind(committed_at.0)
        .bind(committed_at.0)
        .bind(&run_id.0)
        .bind(&session_id.0)
        .bind(&self.workspace_id.0)
        .bind(status_text(previous))
        .execute(&mut *tx)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "Run stop target changed concurrently"
        );
        sqlx::query(
            r#"
            INSERT INTO run_stop_commands (command_id, run_id, session_id, reason, committed_at)
            VALUES ($1, $2, $3, $4, $5)
            "#,
        )
        .bind(&command_id.0)
        .bind(&run_id.0)
        .bind(&session_id.0)
        .bind(reason)
        .bind(committed_at.0)
        .execute(&mut *tx)
        .await?;

        run.status = RunStatus::Cancelled;
        run.finished_at = Some(committed_at);
        run.error = None;
        let run_event = append_event_in_transaction(
            &mut tx,
            run.workspace_id.clone(),
            Some(run.session_id.clone()),
            WorkspaceEventData::RunStatusChanged(RunStatusChanged {
                run_id: run.run_id.clone(),
                previous,
                current: RunStatus::Cancelled,
                error: None,
            }),
        )
        .await?;
        let approval_events =
            cancel_pending_approvals_in_transaction(&mut tx, &run, committed_at).await?;
        tx.commit().await?;
        self.event_hub.publish(run_event);
        for event in approval_events {
            self.event_hub.publish(event);
        }
        Ok(DurableStopHandoff {
            run,
            already_committed: false,
        })
    }

    pub async fn get_run(&self, run_id: &RunId) -> Result<Option<DurableRunRecord>> {
        let pool = self.read_pool().await?;
        let row = sqlx::query(
            r#"
            SELECT run_id, workspace_id, session_id, status, created_at,
                   started_at, finished_at, error_json
            FROM runs
            WHERE run_id = $1
            "#,
        )
        .bind(&run_id.0)
        .fetch_optional(pool)
        .await?;
        row.map(run_from_row).transpose()
    }

    pub(crate) async fn latest_session_runs(
        &self,
        ids: &[&str],
    ) -> Result<std::collections::HashMap<String, DurableRunRecord>> {
        if ids.is_empty() {
            return Ok(Default::default());
        }
        sqlx::query(
            r#"
            SELECT run_id, workspace_id, session_id, status,
                   created_at, started_at, finished_at, error_json
            FROM (SELECT *, ROW_NUMBER() OVER (PARTITION BY session_id ORDER BY created_at DESC, run_id DESC) AS rank
                  FROM runs WHERE session_id IN (SELECT value FROM json_each($1)))
            WHERE rank = 1
            "#,
        )
        .bind(sqlx::types::Json(ids))
        .fetch_all(self.read_pool().await?)
        .await?
        .into_iter()
        .map(|row| {
            let run = run_from_row(row)?;
            Ok((run.session_id.0.clone(), run))
        })
        .collect()
    }

    pub async fn get_latest_run_for_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<DurableRunRecord>> {
        let pool = self.read_pool().await?;
        let row = sqlx::query(
            r#"
            SELECT run_id, workspace_id, session_id, status, created_at,
                   started_at, finished_at, error_json
            FROM runs
            WHERE session_id = $1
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
        let pool = self.read_pool().await?;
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

    pub async fn last_activity_at(&self) -> Result<Option<UnixMillis>> {
        let pool = self.read_pool().await?;
        let occurred_at = sqlx::query_scalar::<_, Option<i64>>(
            r#"
            SELECT MAX(activity_at)
            FROM (
                SELECT MAX(occurred_at) AS activity_at
                FROM workspace_events
                WHERE workspace_id = $1
                UNION ALL
                SELECT MAX(updated_at) AS activity_at
                FROM runs
                WHERE workspace_id = $2
                UNION ALL
                SELECT MAX(CAST(unixepoch(updated_at, 'subsec') * 1000 AS INTEGER)) AS activity_at
                FROM sessions
                WHERE workspace_id = $3
            )
            "#,
        )
        .bind(&self.workspace_id.0)
        .bind(&self.workspace_id.0)
        .bind(&self.workspace_id.0)
        .fetch_one(pool)
        .await?;
        Ok(occurred_at.filter(|value| *value > 0).map(UnixMillis))
    }

    pub(crate) async fn monitoring_counts(
        &self,
    ) -> Result<crate::runtime_monitoring::WorkspaceMonitoringCounts> {
        let pool = self.read_pool().await?;
        let row = sqlx::query(
            r#"
            SELECT
                (SELECT COUNT(*) FROM runs WHERE workspace_id = $1 AND status IN ('queued', 'running', 'awaiting_input')) AS active_runs,
                (SELECT COUNT(*) FROM approvals WHERE workspace_id = $1 AND status = 'pending') AS pending_approvals,
                (SELECT COUNT(*) FROM external_agent_sessions) AS provider_sessions,
                (SELECT COUNT(*) FROM workspace_events WHERE workspace_id = $1) AS workspace_events,
                (SELECT COUNT(*) FROM runtime_fact_outbox WHERE workspace_id = $1) AS fact_outbox_entries,
                (SELECT COUNT(*) FROM external_agent_usage_outbox WHERE workspace_id = $1) AS usage_outbox_entries
            "#,
        )
        .bind(&self.workspace_id.0)
        .fetch_one(pool)
        .await?;
        Ok(crate::runtime_monitoring::WorkspaceMonitoringCounts {
            active_runs: u64::try_from(row.get::<i64, _>("active_runs")).unwrap_or(0),
            pending_approvals: u64::try_from(row.get::<i64, _>("pending_approvals")).unwrap_or(0),
            provider_sessions: u64::try_from(row.get::<i64, _>("provider_sessions")).unwrap_or(0),
            workspace_events: u64::try_from(row.get::<i64, _>("workspace_events")).unwrap_or(0),
            fact_outbox_entries: u64::try_from(row.get::<i64, _>("fact_outbox_entries"))
                .unwrap_or(0),
            usage_outbox_entries: u64::try_from(row.get::<i64, _>("usage_outbox_entries"))
                .unwrap_or(0),
        })
    }

    pub async fn begin_quiesce(&self) -> Result<praxis_protocol::SafeCheckpoint> {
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

    async fn safe_checkpoint(&self) -> Result<praxis_protocol::SafeCheckpoint> {
        let pool = self.pool().await?;
        let mut tx = crate::database::begin_storage_write(pool).await?;
        let active_runs: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM runs WHERE status IN ('queued', 'running', 'awaiting_input')",
        )
        .fetch_one(&mut *tx)
        .await?;
        ensure!(active_runs == 0, "Workspace has an active Run");
        let event_sequence: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(event_seq), 0) FROM workspace_events WHERE workspace_id = $1",
        )
        .bind(&self.workspace_id.0)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        let mut checkpoint_digest = sha2::Sha256::new();
        checkpoint_digest.update(self.workspace_id.0.as_bytes());
        checkpoint_digest.update(event_sequence.to_be_bytes());
        let checkpoint_id = checkpoint_digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .concat();
        Ok(praxis_protocol::SafeCheckpoint {
            checkpoint_id: format!("checkpoint_{checkpoint_id}"),
            created_at: now(),
        })
    }

    pub async fn fail_incomplete_runs_after_restart(&self) -> Result<Vec<DurableRunRecord>> {
        let incomplete = self.list_incomplete_runs().await?;
        let mut recovered = Vec::with_capacity(incomplete.len());
        for run in incomplete {
            if run.status == RunStatus::Queued && self.is_resumable_message_run(&run).await? {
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

    async fn is_resumable_message_run(&self, run: &DurableRunRecord) -> Result<bool> {
        let count = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*)
            FROM message_commands
            WHERE run_id = $1 AND session_id = $2 AND use_kind = 'prompt'
            "#,
        )
        .bind(&run.run_id.0)
        .bind(&run.session_id.0)
        .fetch_one(self.read_pool().await?)
        .await?;
        Ok(count == 1)
    }

    pub async fn append_workspace_event(
        &self,
        workspace_id: WorkspaceId,
        session_id: Option<SessionId>,
        data: WorkspaceEventData,
    ) -> Result<WorkspaceEvent> {
        let pool = self.pool().await?;
        let mut tx = crate::database::begin_storage_write(pool).await?;
        let event = append_event_in_transaction(&mut tx, workspace_id, session_id, data).await?;
        tx.commit().await?;
        self.event_hub.publish(event.clone());
        Ok(event)
    }

    pub async fn create_approval(&self, request: &ApprovalRequest, action_id: &str) -> Result<()> {
        validate_tool_request_fact(&request.tool_request)?;
        ensure!(
            request.tool_request.minimum_risk
                >= minimum_risk_floor(request.tool_request.origin, request.tool_request.capability,),
            "tool request minimum risk violated Runtime floor"
        );
        let pool = self.pool().await?;
        let mut tx = crate::database::begin_storage_write(pool).await?;
        let run = sqlx::query(
            "SELECT session_id, status FROM runs WHERE run_id = $1 AND workspace_id = $2",
        )
        .bind(&request.tool_request.run_id.0)
        .bind(&request.tool_request.workspace_id.0)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow!("approval run does not exist in the workspace"))?;
        let session_id = SessionId(run.try_get("session_id")?);
        ensure!(
            session_id == request.tool_request.session_id,
            "approval tool request session does not match run session"
        );
        ensure!(
            parse_status(run.try_get("status")?)? == RunStatus::Running,
            "approval run is not running"
        );

        sqlx::query(
            r#"
            INSERT INTO approvals (
                approval_id, workspace_id, run_id, action_id, status, version,
                request_json, created_at
            ) VALUES ($1, $2, $3, $4, 'pending', $5, $6, $7)
            "#,
        )
        .bind(&request.approval_id.0)
        .bind(&request.tool_request.workspace_id.0)
        .bind(&request.tool_request.run_id.0)
        .bind(action_id)
        .bind(i64::try_from(request.version)?)
        .bind(serde_json::to_string(request)?)
        .bind(request.tool_request.requested_at.0)
        .execute(&mut *tx)
        .await?;

        let now = now();
        let updated = sqlx::query(
            "UPDATE runs SET status = 'awaiting_input', updated_at = $1 WHERE run_id = $2 AND status = 'running'",
        )
        .bind(now.0)
        .bind(&request.tool_request.run_id.0)
        .execute(&mut *tx)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "approval run changed concurrently"
        );

        let status_event = append_event_in_transaction(
            &mut tx,
            request.tool_request.workspace_id.clone(),
            Some(session_id.clone()),
            WorkspaceEventData::RunStatusChanged(RunStatusChanged {
                run_id: request.tool_request.run_id.clone(),
                previous: RunStatus::Running,
                current: RunStatus::AwaitingInput,
                error: None,
            }),
        )
        .await?;
        let approval_event = append_event_in_transaction(
            &mut tx,
            request.tool_request.workspace_id.clone(),
            Some(session_id),
            WorkspaceEventData::ApprovalRequested(request.clone()),
        )
        .await?;
        tx.commit().await?;
        self.event_hub.publish(status_event);
        self.event_hub.publish(approval_event);
        Ok(())
    }

    pub async fn get_approval_target(
        &self,
        approval_id: &ApprovalId,
    ) -> Result<Option<ApprovalTarget>> {
        let pool = self.read_pool().await?;
        let row = sqlx::query(
            r#"
            SELECT a.workspace_id, a.run_id, a.action_id, r.session_id
            FROM approvals a
            JOIN runs r ON r.run_id = a.run_id
            WHERE a.approval_id = $1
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
        let mut tx = crate::database::begin_storage_write(pool).await?;
        let events = cancel_pending_approvals_in_transaction(&mut tx, run, now()).await?;
        tx.commit().await?;
        for event in events {
            self.event_hub.publish(event);
        }
        Ok(())
    }

    pub async fn resolve_approval(
        &self,
        command: &ResolveApprovalCommand,
    ) -> Result<ResolveApprovalResult> {
        ensure!(
            !command.command_id.0.trim().is_empty()
                && command.responded_at.0 > 0
                && command.expires_at.0 > command.responded_at.0,
            "approval resolution command metadata is invalid"
        );
        let pool = self.pool().await?;
        let mut tx = crate::database::begin_storage_write(pool).await?;
        let row = sqlx::query(
            r#"
            SELECT a.workspace_id, a.run_id, a.status, a.version, a.request_json,
                   a.resolution_json, a.resolution_command_json, r.session_id
            FROM approvals a
            JOIN runs r ON r.run_id = a.run_id
            WHERE a.approval_id = $1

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
        validate_tool_request_fact(&request.tool_request)?;
        ensure!(
            command.workspace_id == request.tool_request.workspace_id
                && command.run_id == request.tool_request.run_id
                && command.tool_request_digest == request.tool_request.request_digest,
            "approval resolution command bindings do not match the stored tool request"
        );
        if effective_tool_risk(&request.tool_request) >= ToolRiskLevel::High
            && command.decision == ApprovalDecision::Approve
        {
            ensure!(
                matches!(
                    command.authority,
                    ApprovalDecisionAuthority::TrustedDevice { .. }
                ),
                "high-risk tool approval requires trusted device authority"
            );
        }

        let current_status = parse_approval_status(row.try_get("status")?)?;
        let current_version = u64::try_from(row.try_get::<i64, _>("version")?)?;

        if current_status != ApprovalStatus::Pending {
            let resolution: ApprovalResolution = serde_json::from_str(
                &row.try_get::<Option<String>, _>("resolution_json")?
                    .ok_or_else(|| anyhow!("resolved approval has no resolution"))?,
            )?;
            let matching_command = row
                .try_get::<Option<String>, _>("resolution_command_json")?
                .map(|json| serde_json::from_str::<ResolveApprovalCommand>(&json))
                .transpose()?
                .is_some_and(|committed| committed == *command);
            if !matching_command {
                return Ok(ResolveApprovalResult::Conflict(ApprovalConflict {
                    approval_id: command.approval_id.clone(),
                    current_status,
                    current_version,
                }));
            }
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
        let resolved_at = now();
        let expired = request.tool_request.expires_at.0 <= resolved_at.0
            || command.expires_at.0 <= resolved_at.0;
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
            authority: (!expired).then(|| command.authority.clone()),
            resolved_at,
            version,
        };
        let updated = sqlx::query(
            r#"
            UPDATE approvals
            SET status = $1, version = $2, resolution_json = $3, resolution_command_json = $4, resolved_at = $5
            WHERE approval_id = $6 AND status = 'pending' AND version = $7
            "#,
        )
        .bind(approval_status_text(status))
        .bind(i64::try_from(version)?)
        .bind(serde_json::to_string(&resolution)?)
        .bind(serde_json::to_string(command)?)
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
            "UPDATE runs SET status = 'running', updated_at = $1 WHERE run_id = $2 AND status = 'awaiting_input'",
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
                run_id: request.tool_request.run_id,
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
        let pool = self.read_pool().await?;
        let after = i64::try_from(after.unwrap_or(EventSequence(0)).0)?;
        let rows = sqlx::query(
            r#"
            SELECT event_id, workspace_id, event_seq, session_id, occurred_at, event_json
            FROM workspace_events
            WHERE workspace_id = $1 AND event_seq > $2
            ORDER BY event_seq
            LIMIT $3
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

async fn ensure_conversation_revision(
    tx: &mut Transaction<'_, Sqlite>,
    workspace_id: &WorkspaceId,
    session_id: &SessionId,
    expected_revision: u64,
) -> Result<()> {
    let actual_revision = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COALESCE(MAX(event_seq), 0)
        FROM workspace_events
        WHERE workspace_id = $1 AND session_id = $2
        "#,
    )
    .bind(&workspace_id.0)
    .bind(&session_id.0)
    .fetch_one(&mut **tx)
    .await?;
    if u64::try_from(actual_revision)? != expected_revision {
        return Err(ConversationRevisionConflict.into());
    }
    Ok(())
}

async fn cancel_pending_approvals_in_transaction(
    tx: &mut Transaction<'_, Sqlite>,
    run: &DurableRunRecord,
    resolved_at: UnixMillis,
) -> Result<Vec<WorkspaceEvent>> {
    let pending = sqlx::query(
        "SELECT approval_id, version FROM approvals WHERE run_id = $1 AND status = 'pending'",
    )
    .bind(&run.run_id.0)
    .fetch_all(&mut **tx)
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
            authority: None,
            resolved_at,
            version,
        };
        let updated = sqlx::query(
            r#"
            UPDATE approvals
            SET status = 'cancelled', version = $1, resolution_json = $2, resolved_at = $3
            WHERE approval_id = $4 AND status = 'pending' AND version = $5
            "#,
        )
        .bind(i64::try_from(version)?)
        .bind(serde_json::to_string(&resolution)?)
        .bind(resolution.resolved_at.0)
        .bind(&approval_id.0)
        .bind(i64::try_from(current_version)?)
        .execute(&mut **tx)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "approval changed concurrently"
        );
        events.push(
            append_event_in_transaction(
                tx,
                run.workspace_id.clone(),
                Some(run.session_id.clone()),
                WorkspaceEventData::ApprovalResolved(resolution),
            )
            .await?,
        );
    }
    Ok(events)
}

async fn append_event_in_transaction(
    tx: &mut Transaction<'_, Sqlite>,
    workspace_id: WorkspaceId,
    session_id: Option<SessionId>,
    data: WorkspaceEventData,
) -> Result<WorkspaceEvent> {
    let sequence: i64 = sqlx::query_scalar(
        r#"
        SELECT MAX(
            COALESCE((SELECT MAX(event_seq) FROM workspace_events WHERE workspace_id = $1), 0),
            COALESCE((SELECT MAX(source_event_seq) FROM runtime_fact_outbox WHERE workspace_id = $1), 0)
        ) + 1
        "#,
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
        ) VALUES ($1, $2, $3, $4, $5, $6)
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
    append_runtime_fact_in_transaction(tx, &event).await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::schema;
    use praxis_protocol::{WorkspaceStatus, WorkspaceStatusChanged};

    async fn local_pool() -> (tempfile::TempDir, sqlx::SqlitePool) {
        let directory = tempfile::tempdir().unwrap();
        let pool = crate::database::open(directory.path(), "durable-test")
            .await
            .unwrap();
        schema::create(&pool.writer).await.unwrap();
        (directory, pool.writer.clone())
    }

    fn lifecycle_event() -> WorkspaceEventData {
        WorkspaceEventData::WorkspaceStatusChanged(WorkspaceStatusChanged {
            previous: WorkspaceStatus::Starting,
            current: WorkspaceStatus::Ready,
            reason: Some("must-not-enter-the-fact-outbox".to_owned()),
        })
    }

    #[tokio::test]
    async fn latest_session_runs_matches_single_reads_and_limits_scope() {
        use crate::config::GooseMode;
        use crate::session::{SessionManager, SessionType};

        let root = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(root.path().to_path_buf());
        let storage = manager.storage();
        let mut ids = Vec::new();
        for index in 0..3 {
            let session = manager
                .create_session(
                    root.path().to_path_buf(),
                    format!("Task {index}"),
                    SessionType::User,
                    GooseMode::Auto,
                )
                .await
                .unwrap();
            let id = SessionId(session.id);
            storage
                .create_run(&session.workspace_id, &id, &RunId(format!("run-{index}")))
                .await
                .unwrap();
            ids.push(id);
        }
        let rows = storage
            .latest_session_runs(&[&ids[0].0, &ids[1].0, "missing"])
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        for id in &ids[..2] {
            assert_eq!(
                rows.get(&id.0),
                storage
                    .get_latest_run_for_session(id)
                    .await
                    .unwrap()
                    .as_ref()
            );
        }
        assert!(storage.latest_session_runs(&[]).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn workspace_event_and_runtime_fact_commit_atomically() {
        let (_dir, pool) = local_pool().await;
        let workspace_id = WorkspaceId("workspace-1".to_owned());
        let mut tx = crate::database::begin_storage_write(&pool).await.unwrap();
        append_event_in_transaction(&mut tx, workspace_id.clone(), None, lifecycle_event())
            .await
            .unwrap();

        let event_count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM workspace_events")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let fact_count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM runtime_fact_outbox")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!((event_count, fact_count), (1, 1));
        tx.rollback().await.unwrap();

        let event_count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM workspace_events")
            .fetch_one(&pool)
            .await
            .unwrap();
        let fact_count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM runtime_fact_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!((event_count, fact_count), (0, 0));

        let mut tx = crate::database::begin_storage_write(&pool).await.unwrap();
        let event = append_event_in_transaction(&mut tx, workspace_id, None, lifecycle_event())
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let stored = sqlx::query(
            "SELECT source_event_seq, fact_json FROM runtime_fact_outbox WHERE fact_id = $1",
        )
        .bind(&event.event_id.0)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored.try_get::<i64, _>("source_event_seq").unwrap(), 1);
        assert!(!stored
            .try_get::<String, _>("fact_json")
            .unwrap()
            .contains("must-not-enter-the-fact-outbox"));
    }

    #[tokio::test]
    async fn outbox_failure_rolls_back_the_source_event() {
        let (_dir, pool) = local_pool().await;
        sqlx::query("DROP TABLE runtime_fact_outbox")
            .execute(&pool)
            .await
            .unwrap();
        let mut tx = crate::database::begin_storage_write(&pool).await.unwrap();
        let result = append_event_in_transaction(
            &mut tx,
            WorkspaceId("workspace-1".to_owned()),
            None,
            lifecycle_event(),
        )
        .await;
        assert!(result.is_err());
        tx.rollback().await.unwrap();

        let event_count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM workspace_events")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(event_count, 0);
    }

    async fn setup_running_run(
        tool_name: &str,
        origin: praxis_protocol::ToolRequestOrigin,
        ttl_millis: i64,
    ) -> (
        tempfile::TempDir,
        Arc<SessionStorage>,
        WorkspaceId,
        SessionId,
        RunId,
        ApprovalId,
        praxis_protocol::ToolRequestFact,
    ) {
        use crate::config::GooseMode;
        use crate::session::tool_request_fact::{build_tool_request_fact, ToolRequestFactInput};
        use crate::session::{SessionManager, SessionType};

        let root = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(root.path().to_path_buf());
        let session = manager
            .create_session(
                root.path().to_path_buf(),
                "Approval test".to_owned(),
                SessionType::User,
                GooseMode::Auto,
            )
            .await
            .unwrap();
        let storage = manager.storage();
        let session_id = SessionId(session.id);
        let run_id = RunId(format!("run-{}", uuid::Uuid::now_v7()));
        storage
            .create_run(&session.workspace_id, &session_id, &run_id)
            .await
            .unwrap();
        storage
            .transition_run(&run_id, RunStatus::Queued, RunStatus::Running, None)
            .await
            .unwrap();
        let requested_at = now();
        let expires_at = UnixMillis(requested_at.0 + ttl_millis);
        let mut arguments = serde_json::Map::new();
        arguments.insert(
            "command".to_owned(),
            serde_json::json!("echo super-secret-value"),
        );
        let tool_request = build_tool_request_fact(ToolRequestFactInput {
            workspace_id: &session.workspace_id,
            session_id: &session_id,
            run_id: &run_id,
            origin,
            provider: "codex-acp",
            tool_name,
            arguments: &arguments,
            requested_at,
            expires_at,
        })
        .unwrap();
        let approval_id = ApprovalId(format!("approval-{}", uuid::Uuid::now_v7()));
        storage
            .create_approval(
                &ApprovalRequest {
                    approval_id: approval_id.clone(),
                    tool_request: tool_request.clone(),
                    version: 0,
                },
                "action-1",
            )
            .await
            .unwrap();
        (
            root,
            storage.clone(),
            session.workspace_id,
            session_id,
            run_id,
            approval_id,
            tool_request,
        )
    }

    #[tokio::test]
    async fn high_risk_approval_rejects_enterprise_policy_approve_and_accepts_deny_or_trusted_device(
    ) {
        use praxis_protocol::{DeviceId, ToolRequestOrigin};

        let (_root, storage, workspace_id, _session_id, run_id, approval_id, tool_request) =
            setup_running_run("shell", ToolRequestOrigin::ExternalCodingAgent, 60_000).await;
        let responded_at = now();

        let policy_approve = ResolveApprovalCommand {
            command_id: CommandId("cmd-policy-approve".to_owned()),
            approval_id: approval_id.clone(),
            expected_version: 0,
            workspace_id: workspace_id.clone(),
            run_id: run_id.clone(),
            tool_request_digest: tool_request.request_digest.clone(),
            authority: ApprovalDecisionAuthority::EnterprisePolicy {
                tenant_id: "tenant-1".to_owned(),
                policy_revision: "policy-1".to_owned(),
            },
            decision: ApprovalDecision::Approve,
            responded_at,
            expires_at: UnixMillis(responded_at.0 + 60_000),
        };
        assert!(storage.resolve_approval(&policy_approve).await.is_err());

        let tampered_digest = ResolveApprovalCommand {
            command_id: CommandId("cmd-tampered".to_owned()),
            tool_request_digest: "0".repeat(64),
            authority: ApprovalDecisionAuthority::TrustedDevice {
                tenant_id: "tenant-1".to_owned(),
                user_id: "user-1".to_owned(),
                device_id: DeviceId("device-a".to_owned()),
                authorization_revision: "auth-1".to_owned(),
                device_key_fingerprint: "a".repeat(64),
                policy_revision: "policy-1".to_owned(),
            },
            ..policy_approve.clone()
        };
        assert!(storage.resolve_approval(&tampered_digest).await.is_err());

        let policy_deny = ResolveApprovalCommand {
            command_id: CommandId("cmd-policy-deny".to_owned()),
            decision: ApprovalDecision::Deny,
            ..policy_approve
        };
        let denied = storage.resolve_approval(&policy_deny).await.unwrap();
        assert!(matches!(
            denied,
            ResolveApprovalResult::Accepted(ApprovalResolution {
                status: ApprovalStatus::Denied,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn multi_device_race_accepts_only_first_valid_approval_and_conflicts_second() {
        use praxis_protocol::{DeviceId, ToolRequestOrigin};

        let (_root, storage, workspace_id, _session_id, run_id, approval_id, tool_request) =
            setup_running_run("shell", ToolRequestOrigin::ExternalCodingAgent, 60_000).await;
        let responded_at = now();

        let make_command =
            |device: &str, cmd: &str, decision: ApprovalDecision| ResolveApprovalCommand {
                command_id: CommandId(cmd.to_owned()),
                approval_id: approval_id.clone(),
                expected_version: 0,
                workspace_id: workspace_id.clone(),
                run_id: run_id.clone(),
                tool_request_digest: tool_request.request_digest.clone(),
                authority: ApprovalDecisionAuthority::TrustedDevice {
                    tenant_id: "tenant-1".to_owned(),
                    user_id: "user-1".to_owned(),
                    device_id: DeviceId(device.to_owned()),
                    authorization_revision: "auth-1".to_owned(),
                    device_key_fingerprint: "c".repeat(64),
                    policy_revision: "policy-1".to_owned(),
                },
                decision,
                responded_at,
                expires_at: UnixMillis(responded_at.0 + 60_000),
            };

        let device_a = make_command("device-a", "cmd-device-a", ApprovalDecision::Approve);
        let device_b = make_command("device-b", "cmd-device-b", ApprovalDecision::Deny);
        let device_c = make_command("device-c", "cmd-device-c", ApprovalDecision::Approve);

        let (res_a, res_b, res_c) = tokio::join!(
            storage.resolve_approval(&device_a),
            storage.resolve_approval(&device_b),
            storage.resolve_approval(&device_c),
        );
        let results = [res_a.unwrap(), res_b.unwrap(), res_c.unwrap()];
        let accepted_count = results
            .iter()
            .filter(|result| matches!(result, ResolveApprovalResult::Accepted(_)))
            .count();
        let conflict_count = results
            .iter()
            .filter(|result| matches!(result, ResolveApprovalResult::Conflict(_)))
            .count();
        assert_eq!(accepted_count, 1, "exactly one device must win the race");
        assert_eq!(conflict_count, 2, "all losing devices must get Conflict");

        let facts = storage
            .get_runtime_facts(&workspace_id, None, 100)
            .await
            .unwrap();
        let resolved_facts = facts
            .iter()
            .filter(|fact| {
                matches!(
                    fact.data,
                    praxis_protocol::RuntimeFactData::ApprovalResolved(_)
                )
            })
            .count();
        assert_eq!(
            resolved_facts, 1,
            "fact outbox must emit exactly one approval_resolved fact"
        );
        for fact in &facts {
            let encoded = serde_json::to_string(fact).unwrap();
            assert!(!encoded.contains("super-secret-value"));
            assert!(!encoded.contains("device-a"));
            assert!(!encoded.contains("device-b"));
            assert!(!encoded.contains("device-c"));
        }
        // Verify strictly monotonic sequence cursor pagination
        let mut prev = 0;
        for fact in &facts {
            assert!(fact.source_sequence.0 > prev);
            prev = fact.source_sequence.0;
        }
        let after_second = storage
            .get_runtime_facts(&workspace_id, Some(EventSequence(2)), 100)
            .await
            .unwrap();
        assert!(after_second.iter().all(|fact| fact.source_sequence.0 > 2));
    }

    #[tokio::test]
    async fn expired_approval_command_resolves_as_expired() {
        use praxis_protocol::{DeviceId, ToolRequestOrigin};

        let (_root, storage, workspace_id, _session_id, run_id, approval_id, tool_request) =
            setup_running_run("shell", ToolRequestOrigin::ExternalCodingAgent, 60_000).await;
        let past_command = ResolveApprovalCommand {
            command_id: CommandId("cmd-expired".to_owned()),
            approval_id,
            expected_version: 0,
            workspace_id,
            run_id,
            tool_request_digest: tool_request.request_digest,
            authority: ApprovalDecisionAuthority::TrustedDevice {
                tenant_id: "tenant-1".to_owned(),
                user_id: "user-1".to_owned(),
                device_id: DeviceId("device-a".to_owned()),
                authorization_revision: "auth-1".to_owned(),
                device_key_fingerprint: "d".repeat(64),
                policy_revision: "policy-1".to_owned(),
            },
            decision: ApprovalDecision::Approve,
            responded_at: UnixMillis(100),
            expires_at: UnixMillis(200),
        };
        let outcome = storage.resolve_approval(&past_command).await.unwrap();
        assert!(matches!(
            outcome,
            ResolveApprovalResult::Expired(ApprovalResolution {
                status: ApprovalStatus::Expired,
                authority: None,
                ..
            })
        ));
    }
}
