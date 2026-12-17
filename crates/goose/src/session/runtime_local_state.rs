use super::durable::{ApprovalTarget, DurableMessageHandoff, DurableRunRecord, DurableStopHandoff};
use super::external_agent_usage_outbox::ExternalAgentUsageObservation;
use super::runtime_fact_outbox::RuntimeFact;
use super::runtime_metrics::{RuntimeMetrics, RuntimeOperation};
use super::session_manager::SessionStorage;
use anyhow::Result;
use praxis_protocol::{
    AgentPayload, ApprovalRequest, CommandId, EventSequence, ResolveApprovalCommand,
    ResolveApprovalResult, RunError, RunId, RunStatus, SafeCheckpoint, SessionId, UnixMillis,
    WorkspaceEvent, WorkspaceEventData, WorkspaceId,
};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::broadcast;

#[derive(Clone)]
pub(crate) struct RuntimeLocalState {
    storage: Arc<SessionStorage>,
    metrics: RuntimeMetrics,
}

impl RuntimeLocalState {
    pub(crate) fn new(storage: Arc<SessionStorage>) -> Self {
        Self {
            storage,
            metrics: RuntimeMetrics,
        }
    }

    pub(crate) fn workspace_id(&self) -> &WorkspaceId {
        self.storage.workspace_id()
    }

    pub(crate) async fn conversation_revision(&self, session_id: &SessionId) -> Result<u64> {
        self.storage.conversation_revision(session_id).await
    }

    pub(crate) async fn get_run(&self, run_id: &RunId) -> Result<Option<DurableRunRecord>> {
        self.storage.get_run(run_id).await
    }

    pub(crate) async fn latest_session_runs(
        &self,
        ids: &[&str],
    ) -> Result<std::collections::HashMap<String, DurableRunRecord>> {
        self.storage.latest_session_runs(ids).await
    }

    pub(crate) async fn get_latest_run_for_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<DurableRunRecord>> {
        self.storage.get_latest_run_for_session(session_id).await
    }

    pub(crate) async fn create_run(
        &self,
        workspace_id: &WorkspaceId,
        session_id: &SessionId,
        run_id: &RunId,
    ) -> Result<DurableRunRecord> {
        let started_at = Instant::now();
        let result = self
            .storage
            .create_run(workspace_id, session_id, run_id)
            .await;
        self.metrics
            .record_operation(RuntimeOperation::CreateRun, started_at, result.is_ok());
        if let Ok(run) = &result {
            self.metrics.record_run_created(run.status);
        }
        result
    }

    pub(crate) async fn commit_prompt(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
        message_id: &str,
        content_digest: &str,
        expected_revision: u64,
        payload: AgentPayload,
    ) -> Result<DurableMessageHandoff> {
        let started_at = Instant::now();
        let result = self
            .storage
            .commit_message_prompt_handoff(
                session_id,
                run_id,
                message_id,
                content_digest,
                expected_revision,
                payload,
            )
            .await;
        self.metrics
            .record_operation(RuntimeOperation::CommitPrompt, started_at, result.is_ok());
        result
    }

    pub(crate) async fn commit_steer(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
        message_id: &str,
        content_digest: &str,
        expected_revision: u64,
        payload: AgentPayload,
    ) -> Result<bool> {
        let started_at = Instant::now();
        let result = self
            .storage
            .commit_message_steer_handoff(
                session_id,
                run_id,
                message_id,
                content_digest,
                expected_revision,
                payload,
            )
            .await;
        self.metrics
            .record_operation(RuntimeOperation::CommitSteer, started_at, result.is_ok());
        result
    }

    pub(crate) async fn transition_run(
        &self,
        run_id: &RunId,
        expected: RunStatus,
        next: RunStatus,
        error: Option<&RunError>,
    ) -> Result<DurableRunRecord> {
        let started_at = Instant::now();
        let result = self
            .storage
            .transition_run(run_id, expected, next, error)
            .await;
        self.metrics
            .record_operation(RuntimeOperation::TransitionRun, started_at, result.is_ok());
        if result.is_ok() {
            self.metrics.record_run_transition(expected, next);
        }
        result
    }

    pub(crate) async fn finish_run(
        &self,
        run_id: &RunId,
        next: RunStatus,
        error: Option<&RunError>,
    ) -> Result<DurableRunRecord> {
        let started_at = Instant::now();
        let result = self.storage.finish_run(run_id, next, error).await;
        self.metrics
            .record_operation(RuntimeOperation::FinishRun, started_at, result.is_ok());
        if let Ok(run) = &result {
            self.metrics.record_run_terminal(run.status);
        }
        result
    }

    pub(crate) async fn commit_stop(
        &self,
        command_id: &CommandId,
        session_id: &SessionId,
        run_id: &RunId,
        reason: &str,
    ) -> Result<DurableStopHandoff> {
        self.storage
            .commit_run_stop(command_id, session_id, run_id, reason)
            .await
    }

    pub(crate) async fn list_incomplete_runs(&self) -> Result<Vec<DurableRunRecord>> {
        self.storage.list_incomplete_runs().await
    }

    pub(crate) async fn recover_incomplete_runs(&self) -> Result<Vec<DurableRunRecord>> {
        let started_at = Instant::now();
        let result = self.storage.fail_incomplete_runs_after_restart().await;
        self.metrics.record_operation(
            RuntimeOperation::RecoverIncompleteRuns,
            started_at,
            result.is_ok(),
        );
        if let Ok(runs) = &result {
            for run in runs {
                self.metrics.record_run_terminal(run.status);
            }
        }
        result
    }

    pub(crate) async fn last_activity_at(&self) -> Result<Option<UnixMillis>> {
        self.storage.last_activity_at().await
    }

    pub(crate) async fn monitoring_counts(
        &self,
    ) -> Result<crate::runtime_monitoring::WorkspaceMonitoringCounts> {
        self.storage.monitoring_counts().await
    }

    pub(crate) async fn begin_quiesce(&self) -> Result<SafeCheckpoint> {
        self.storage.begin_quiesce().await
    }

    pub(crate) fn end_quiesce(&self) {
        self.storage.end_quiesce();
    }

    pub(crate) async fn append_event(
        &self,
        session_id: Option<SessionId>,
        data: WorkspaceEventData,
    ) -> Result<WorkspaceEvent> {
        let started_at = Instant::now();
        let result = self
            .storage
            .append_workspace_event(self.workspace_id().clone(), session_id, data)
            .await;
        self.metrics
            .record_operation(RuntimeOperation::AppendEvent, started_at, result.is_ok());
        if let Ok(event) = &result {
            self.metrics.record_workspace_event(&event.data);
        }
        result
    }

    pub(crate) async fn create_approval(
        &self,
        request: &ApprovalRequest,
        action_id: &str,
    ) -> Result<()> {
        let started_at = Instant::now();
        let result = self.storage.create_approval(request, action_id).await;
        self.metrics
            .record_operation(RuntimeOperation::CreateApproval, started_at, result.is_ok());
        result
    }

    pub(crate) async fn get_approval_target(
        &self,
        approval_id: &praxis_protocol::ApprovalId,
    ) -> Result<Option<ApprovalTarget>> {
        self.storage.get_approval_target(approval_id).await
    }

    pub(crate) async fn resolve_approval(
        &self,
        command: &ResolveApprovalCommand,
    ) -> Result<ResolveApprovalResult> {
        let started_at = Instant::now();
        let result = self.storage.resolve_approval(command).await;
        self.metrics.record_operation(
            RuntimeOperation::ResolveApproval,
            started_at,
            result.is_ok(),
        );
        if let Ok(resolution) = &result {
            self.metrics.record_approval_result(resolution);
        }
        result
    }

    pub(crate) async fn get_events(
        &self,
        after: Option<EventSequence>,
        limit: u32,
    ) -> Result<Vec<WorkspaceEvent>> {
        self.storage
            .get_workspace_events(self.workspace_id(), after, limit)
            .await
    }

    pub(crate) async fn get_fact_outbox(
        &self,
        after: Option<EventSequence>,
        limit: u32,
    ) -> Result<Vec<RuntimeFact>> {
        self.storage
            .get_runtime_facts(self.workspace_id(), after, limit)
            .await
    }

    // Stage A typed read port reserved for the authenticated outbox pull API.
    #[allow(dead_code)]
    pub(crate) async fn get_external_agent_usage_outbox(
        &self,
        after: u64,
        limit: u32,
    ) -> Result<Vec<ExternalAgentUsageObservation>> {
        self.storage
            .get_external_agent_usage_observations(after, limit)
            .await
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<WorkspaceEvent> {
        self.storage.event_hub().subscribe()
    }
}
