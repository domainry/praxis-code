use crate::runtime_monitoring::{global_monitoring, RuntimeSloOperation};
use praxis_protocol::{ApprovalStatus, ResolveApprovalResult, RunStatus, WorkspaceEventData};
use std::time::Instant;

#[derive(Clone, Copy, Default)]
pub(crate) struct RuntimeMetrics;

#[derive(Clone, Copy)]
pub(crate) enum RuntimeOperation {
    RecoverIncompleteRuns,
    CreateRun,
    CommitPrompt,
    CommitSteer,
    TransitionRun,
    FinishRun,
    AppendEvent,
    CreateApproval,
    ResolveApproval,
}

impl RuntimeMetrics {
    pub(crate) fn record_operation(
        self,
        operation: RuntimeOperation,
        started_at: Instant,
        succeeded: bool,
    ) {
        global_monitoring().record_operation(operation.slo_operation(), succeeded);
        tracing::info!(
            monotonic_counter.praxis.code_runtime_operations = 1_u64,
            histogram.praxis.code_runtime_operation_duration_ms =
                started_at.elapsed().as_millis() as u64,
            operation = operation.as_str(),
            outcome = if succeeded { "success" } else { "failure" },
            "Praxis Runtime operation"
        );
    }

    pub(crate) fn record_run_created(self, status: RunStatus) {
        tracing::info!(
            monotonic_counter.praxis.code_runs_created = 1_u64,
            status = run_status(status),
            "Praxis Runtime Run created"
        );
    }

    pub(crate) fn record_run_transition(self, previous: RunStatus, current: RunStatus) {
        tracing::info!(
            monotonic_counter.praxis.code_run_transitions = 1_u64,
            previous = run_status(previous),
            current = run_status(current),
            "Praxis Runtime Run transition"
        );
    }

    pub(crate) fn record_run_terminal(self, status: RunStatus) {
        tracing::info!(
            monotonic_counter.praxis.code_runs_terminal = 1_u64,
            status = run_status(status),
            "Praxis Runtime Run terminal"
        );
    }

    pub(crate) fn record_approval_result(self, result: &ResolveApprovalResult) {
        let (outcome, status) = match result {
            ResolveApprovalResult::Accepted(resolution) => {
                ("accepted", Some(approval_status(resolution.status)))
            }
            ResolveApprovalResult::AlreadyResolved(resolution) => {
                ("already_resolved", Some(approval_status(resolution.status)))
            }
            ResolveApprovalResult::Expired(resolution) => {
                ("expired", Some(approval_status(resolution.status)))
            }
            ResolveApprovalResult::Conflict(conflict) => {
                ("conflict", Some(approval_status(conflict.current_status)))
            }
            ResolveApprovalResult::NotFound => ("not_found", None),
        };
        tracing::info!(
            monotonic_counter.praxis.code_approval_resolutions = 1_u64,
            outcome,
            status = status.unwrap_or("unknown"),
            "Praxis Runtime Approval resolution"
        );
    }

    pub(crate) fn record_workspace_event(self, data: &WorkspaceEventData) {
        tracing::info!(
            monotonic_counter.praxis.code_workspace_events = 1_u64,
            event = workspace_event_kind(data),
            "Praxis Runtime Workspace event"
        );
    }
}

impl RuntimeOperation {
    const fn slo_operation(self) -> RuntimeSloOperation {
        match self {
            Self::RecoverIncompleteRuns
            | Self::CreateRun
            | Self::CommitPrompt
            | Self::CommitSteer
            | Self::TransitionRun
            | Self::FinishRun => RuntimeSloOperation::RunLifecycle,
            Self::AppendEvent => RuntimeSloOperation::EventPersistence,
            Self::CreateApproval | Self::ResolveApproval => RuntimeSloOperation::ApprovalResolution,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::RecoverIncompleteRuns => "recover_incomplete_runs",
            Self::CreateRun => "create_run",
            Self::CommitPrompt => "commit_prompt",
            Self::CommitSteer => "commit_steer",
            Self::TransitionRun => "transition_run",
            Self::FinishRun => "finish_run",
            Self::AppendEvent => "append_event",
            Self::CreateApproval => "create_approval",
            Self::ResolveApproval => "resolve_approval",
        }
    }
}

const fn run_status(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Queued => "queued",
        RunStatus::Running => "running",
        RunStatus::AwaitingInput => "awaiting_input",
        RunStatus::Completed => "completed",
        RunStatus::Failed => "failed",
        RunStatus::Cancelled => "cancelled",
    }
}

const fn approval_status(status: ApprovalStatus) -> &'static str {
    match status {
        ApprovalStatus::Pending => "pending",
        ApprovalStatus::Approved => "approved",
        ApprovalStatus::Denied => "denied",
        ApprovalStatus::Expired => "expired",
        ApprovalStatus::Cancelled => "cancelled",
    }
}

const fn workspace_event_kind(data: &WorkspaceEventData) -> &'static str {
    match data {
        WorkspaceEventData::WorkspaceStatusChanged(_) => "workspace_status_changed",
        WorkspaceEventData::RuntimeStatusChanged(_) => "runtime_status_changed",
        WorkspaceEventData::RunCreated(_) => "run_created",
        WorkspaceEventData::RunStatusChanged(_) => "run_status_changed",
        WorkspaceEventData::AgentSessionUpdate(_) => "agent_session_update",
        WorkspaceEventData::ApprovalRequested(_) => "approval_requested",
        WorkspaceEventData::ApprovalResolved(_) => "approval_resolved",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_dimensions_are_closed_low_cardinality_values() {
        assert_eq!(
            RuntimeOperation::ResolveApproval.as_str(),
            "resolve_approval"
        );
        assert_eq!(run_status(RunStatus::AwaitingInput), "awaiting_input");
        assert_eq!(approval_status(ApprovalStatus::Cancelled), "cancelled");
    }
}
