use super::session_manager::SessionStorage;
use anyhow::{ensure, Result};
pub(crate) use praxis_protocol::RuntimeFact;
use praxis_protocol::{
    ApprovalRequestedFact, ApprovalResolvedFact, ApprovalStatus, EventSequence, RunCreatedFact,
    RunStatusFact, RuntimeFactData, RuntimeStatusFact, SessionId, WorkspaceEvent,
    WorkspaceEventData, WorkspaceId, WorkspaceStatusFact,
};
use sqlx::{Row, Sqlite, Transaction};

const MAXIMUM_RUNTIME_FACT_BYTES: usize = 4 * 1024;

fn runtime_fact_from_event(event: &WorkspaceEvent) -> Option<RuntimeFact> {
    let data = match &event.data {
        WorkspaceEventData::WorkspaceStatusChanged(change) => {
            RuntimeFactData::WorkspaceStatusChanged(WorkspaceStatusFact {
                previous: change.previous,
                current: change.current,
            })
        }
        WorkspaceEventData::RuntimeStatusChanged(change) => {
            RuntimeFactData::RuntimeStatusChanged(RuntimeStatusFact {
                runtime_id: change.runtime_id.clone(),
                previous: change.previous,
                current: change.current,
            })
        }
        WorkspaceEventData::RunCreated(run) => RuntimeFactData::RunCreated(RunCreatedFact {
            run_id: run.run_id.clone(),
            status: run.status,
        }),
        WorkspaceEventData::RunStatusChanged(change) => {
            RuntimeFactData::RunStatusChanged(RunStatusFact {
                run_id: change.run_id.clone(),
                previous: change.previous,
                current: change.current,
            })
        }
        WorkspaceEventData::ApprovalRequested(request) => {
            RuntimeFactData::ApprovalRequested(ApprovalRequestedFact {
                approval_id: request.approval_id.clone(),
                run_id: request.tool_request.run_id.clone(),
                status: ApprovalStatus::Pending,
            })
        }
        WorkspaceEventData::ApprovalResolved(resolution) => {
            RuntimeFactData::ApprovalResolved(ApprovalResolvedFact {
                approval_id: resolution.approval_id.clone(),
                status: resolution.status,
            })
        }
        WorkspaceEventData::AgentSessionUpdate(_) => return None,
    };
    Some(RuntimeFact {
        source_event_id: event.event_id.clone(),
        workspace_id: event.workspace_id.clone(),
        source_sequence: event.sequence,
        session_id: event.session_id.clone(),
        occurred_at: event.occurred_at,
        data,
    })
}

fn runtime_fact_kind(fact: &RuntimeFact) -> &'static str {
    match &fact.data {
        RuntimeFactData::WorkspaceStatusChanged(_) => "workspace_status_changed",
        RuntimeFactData::RuntimeStatusChanged(_) => "runtime_status_changed",
        RuntimeFactData::RunCreated(_) => "run_created",
        RuntimeFactData::RunStatusChanged(_) => "run_status_changed",
        RuntimeFactData::ApprovalRequested(_) => "approval_requested",
        RuntimeFactData::ApprovalResolved(_) => "approval_resolved",
    }
}

pub(super) async fn append_runtime_fact_in_transaction(
    tx: &mut Transaction<'_, Sqlite>,
    event: &WorkspaceEvent,
) -> Result<()> {
    let Some(fact) = runtime_fact_from_event(event) else {
        return Ok(());
    };
    let fact_json = serde_json::to_string(&fact)?;
    ensure!(
        fact_json.len() <= MAXIMUM_RUNTIME_FACT_BYTES,
        "Runtime fact exceeds the fixed low-sensitivity envelope"
    );
    sqlx::query(
        r#"
        INSERT INTO runtime_fact_outbox (
            fact_id, workspace_id, source_event_seq, session_id,
            occurred_at, fact_kind, fact_json
        ) VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#,
    )
    .bind(&fact.source_event_id.0)
    .bind(&fact.workspace_id.0)
    .bind(i64::try_from(fact.source_sequence.0)?)
    .bind(fact.session_id.as_ref().map(|id| id.0.as_str()))
    .bind(fact.occurred_at.0)
    .bind(runtime_fact_kind(&fact))
    .bind(fact_json)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

impl SessionStorage {
    pub(crate) async fn get_runtime_facts(
        &self,
        workspace_id: &WorkspaceId,
        after: Option<EventSequence>,
        limit: u32,
    ) -> Result<Vec<RuntimeFact>> {
        ensure!(
            workspace_id == self.workspace_id(),
            "Runtime fact Workspace does not belong to this Runtime"
        );
        ensure!((1..=1001).contains(&limit), "fact limit must be 1-1001");
        let rows = sqlx::query(
            r#"
            SELECT fact_id, workspace_id, source_event_seq, session_id,
                   occurred_at, fact_kind, fact_json
            FROM runtime_fact_outbox
            WHERE workspace_id = $1 AND source_event_seq > $2
            ORDER BY source_event_seq
            LIMIT $3
            "#,
        )
        .bind(&workspace_id.0)
        .bind(i64::try_from(after.unwrap_or(EventSequence(0)).0)?)
        .bind(i64::from(limit))
        .fetch_all(self.read_pool().await?)
        .await?;
        rows.into_iter().map(runtime_fact_from_row).collect()
    }
}

fn runtime_fact_from_row(row: sqlx::sqlite::SqliteRow) -> Result<RuntimeFact> {
    let fact: RuntimeFact = serde_json::from_str(&row.try_get::<String, _>("fact_json")?)?;
    let sequence = u64::try_from(row.try_get::<i64, _>("source_event_seq")?)?;
    let session_id = row
        .try_get::<Option<String>, _>("session_id")?
        .map(SessionId);
    ensure!(
        fact.source_event_id.0 == row.try_get::<String, _>("fact_id")?
            && fact.workspace_id.0 == row.try_get::<String, _>("workspace_id")?
            && fact.source_sequence == EventSequence(sequence)
            && fact.session_id == session_id
            && fact.occurred_at.0 == row.try_get::<i64, _>("occurred_at")?
            && runtime_fact_kind(&fact) == row.try_get::<String, _>("fact_kind")?,
        "Runtime fact envelope does not match its indexed columns"
    );
    Ok(fact)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tool_request_fact::{build_tool_request_fact, ToolRequestFactInput};
    use praxis_protocol::{
        AgentPayload, AgentSessionUpdate, ApprovalDecisionAuthority, ApprovalId, ApprovalRequest,
        ApprovalResolution, DeviceId, EventId, Run, RunError, RunId, RunStatus, RunStatusChanged,
        ToolRequestOrigin, UnixMillis,
    };

    fn event(data: WorkspaceEventData) -> WorkspaceEvent {
        WorkspaceEvent {
            event_id: EventId("event-1".to_owned()),
            workspace_id: WorkspaceId("workspace-1".to_owned()),
            sequence: EventSequence(7),
            session_id: Some(SessionId("session-1".to_owned())),
            occurred_at: UnixMillis(100),
            data,
        }
    }

    #[test]
    fn agent_payload_never_enters_the_runtime_fact_outbox() {
        let source = event(WorkspaceEventData::AgentSessionUpdate(AgentSessionUpdate {
            run_id: RunId("run-1".to_owned()),
            update: AgentPayload {
                media_type: "application/json".to_owned(),
                body: serde_json::json!({"providerToken": "secret", "prompt": "sensitive"}),
            },
        }));

        assert!(runtime_fact_from_event(&source).is_none());
    }

    #[test]
    fn run_error_body_is_not_projected() {
        let source = event(WorkspaceEventData::RunStatusChanged(RunStatusChanged {
            run_id: RunId("run-1".to_owned()),
            previous: RunStatus::Running,
            current: RunStatus::Failed,
            error: Some(RunError {
                code: "provider_auth_failed".to_owned(),
                message: "upstream bearer secret".to_owned(),
                retryable: false,
            }),
        }));

        let encoded = serde_json::to_string(&runtime_fact_from_event(&source).unwrap()).unwrap();
        assert!(!encoded.contains("upstream bearer secret"));
        assert!(!encoded.contains("provider_auth_failed"));
        assert!(!encoded.contains("error"));
    }

    #[test]
    fn approval_payload_and_device_identity_are_not_projected() {
        let mut arguments = serde_json::Map::new();
        arguments.insert(
            "command".to_owned(),
            serde_json::json!("leaking tool input secret"),
        );
        let tool_request = build_tool_request_fact(ToolRequestFactInput {
            workspace_id: &WorkspaceId("workspace-1".to_owned()),
            session_id: &SessionId("session-1".to_owned()),
            run_id: &RunId("run-1".to_owned()),
            origin: ToolRequestOrigin::ExternalCodingAgent,
            provider: "codex-acp",
            tool_name: "shell",
            arguments: &arguments,
            requested_at: UnixMillis(90),
            expires_at: UnixMillis(110),
        })
        .unwrap();
        let requested = event(WorkspaceEventData::ApprovalRequested(ApprovalRequest {
            approval_id: ApprovalId("approval-1".to_owned()),
            tool_request,
            version: 1,
        }));
        let resolved = event(WorkspaceEventData::ApprovalResolved(ApprovalResolution {
            approval_id: ApprovalId("approval-1".to_owned()),
            status: ApprovalStatus::Approved,
            authority: Some(ApprovalDecisionAuthority::TrustedDevice {
                tenant_id: "tenant-secret".to_owned(),
                user_id: "user-secret".to_owned(),
                device_id: DeviceId("device-secret".to_owned()),
                authorization_revision: "auth-rev-1".to_owned(),
                device_key_fingerprint: "a".repeat(64),
                policy_revision: "policy-1".to_owned(),
            }),
            resolved_at: UnixMillis(100),
            version: 2,
        }));

        let requested_json =
            serde_json::to_string(&runtime_fact_from_event(&requested).unwrap()).unwrap();
        let resolved_json =
            serde_json::to_string(&runtime_fact_from_event(&resolved).unwrap()).unwrap();
        assert!(!requested_json.contains("leaking tool input secret"));
        assert!(!requested_json.contains("codex-acp"));
        assert!(!resolved_json.contains("device-secret"));
        assert!(!resolved_json.contains("tenant-secret"));
        assert!(!resolved_json.contains("user-secret"));
    }

    #[test]
    fn run_created_fact_contains_only_lifecycle_identifiers_and_status() {
        let source = event(WorkspaceEventData::RunCreated(Run {
            run_id: RunId("run-1".to_owned()),
            workspace_id: WorkspaceId("workspace-1".to_owned()),
            session_id: SessionId("session-1".to_owned()),
            status: RunStatus::Queued,
            started_at: None,
            finished_at: None,
            error: None,
        }));

        let encoded = serde_json::to_string(&runtime_fact_from_event(&source).unwrap()).unwrap();
        assert!(encoded.contains("run_created"));
        assert!(encoded.contains("run-1"));
        assert!(!encoded.contains("prompt"));
        assert!(!encoded.contains("token"));
    }
}
