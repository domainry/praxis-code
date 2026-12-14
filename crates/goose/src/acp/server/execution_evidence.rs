use super::*;
use crate::acp::praxis_workspace::{
    collect_workspace_git_status, collect_workspace_pull_request_status,
};

const EXECUTION_EVIDENCE_CONTRACT_VERSION: &str = "praxis-code-execution-evidence-v1";

impl AcpConnection {
    pub(crate) async fn on_get_execution_evidence(
        &self,
        req: GetExecutionEvidenceRequest,
    ) -> Result<GetExecutionEvidenceResponse, agent_client_protocol::Error> {
        get_execution_evidence(&self.services, &self.services.local_state, req).await
    }
}

#[cfg(feature = "acp-http")]
impl RuntimeApplication {
    pub(crate) async fn on_get_execution_evidence(
        &self,
        req: GetExecutionEvidenceRequest,
    ) -> Result<GetExecutionEvidenceResponse, agent_client_protocol::Error> {
        get_execution_evidence(&self.services, &self.local_state, req).await
    }
}

async fn get_execution_evidence(
    services: &StateMachineServices,
    local_state: &RuntimeLocalState,
    req: GetExecutionEvidenceRequest,
) -> Result<GetExecutionEvidenceResponse, agent_client_protocol::Error> {
    let workspace_id = required_execution_identifier(&req.workspace_id, "workspaceId")?;
    let session_id = required_execution_identifier(&req.session_id, "sessionId")?;
    let run_id = required_execution_identifier(&req.expected_run_id, "expectedRunId")?;
    let initial =
        require_latest_terminal_run(services, local_state, workspace_id, session_id, run_id)
            .await?;
    let session = services
        .session_manager
        .get_session(session_id, false)
        .await
        .map_err(|_| {
            agent_client_protocol::Error::resource_not_found(Some(session_id.to_string()))
        })?;

    let repository = collect_workspace_git_status(&session.working_dir)
        .await
        .map_err(|_| {
            agent_client_protocol::Error::internal_error()
                .data("Workspace Git execution facts are unavailable")
        })?;
    let pull_request = collect_workspace_pull_request_status(&session.working_dir)
        .await
        .map_err(|_| {
            agent_client_protocol::Error::internal_error()
                .data("Workspace pull request execution facts are unavailable")
        })?;
    let confirmed_repository = collect_workspace_git_status(&session.working_dir)
        .await
        .map_err(|_| {
            agent_client_protocol::Error::internal_error()
                .data("Workspace Git execution facts are unavailable")
        })?;
    if repository != confirmed_repository {
        return Err(agent_client_protocol::Error::invalid_params()
            .data("Workspace Git state changed while execution facts were collected"));
    }

    let confirmed =
        require_latest_terminal_run(services, local_state, workspace_id, session_id, run_id)
            .await?;
    if initial.status != confirmed.status || initial.finished_at != confirmed.finished_at {
        return Err(agent_client_protocol::Error::invalid_params()
            .data("Run state changed while execution facts were collected"));
    }

    let run_status = match confirmed.status {
        DurableRunStatus::Completed => ExecutionEvidenceRunStatus::Completed,
        DurableRunStatus::Failed => ExecutionEvidenceRunStatus::Failed,
        DurableRunStatus::Cancelled => ExecutionEvidenceRunStatus::Cancelled,
        _ => unreachable!("terminal Run was checked above"),
    };
    let observed_change_count = u32::try_from(repository.changes.len()).unwrap_or(u32::MAX);
    let pull_request = ExecutionEvidencePullRequestObservation {
        provider: pull_request.provider,
        pull_request: pull_request
            .pull_request
            .map(|pull_request| ExecutionEvidencePullRequest {
                number: pull_request.number,
                title: pull_request.title,
                state: pull_request.state,
                url: pull_request.url,
                is_draft: pull_request.is_draft,
                head_ref_name: pull_request.head_ref_name,
                base_ref_name: pull_request.base_ref_name,
            }),
    };

    Ok(GetExecutionEvidenceResponse {
        contract_version: EXECUTION_EVIDENCE_CONTRACT_VERSION.to_string(),
        workspace_id: confirmed.workspace_id.0,
        session_id: confirmed.session_id.0,
        run_id: confirmed.run_id.0,
        run_status,
        observed_at: chrono::Utc::now().timestamp_millis(),
        repository: ExecutionEvidenceRepository {
            branch: repository.branch,
            head: repository.head,
            clean: observed_change_count == 0,
            observed_change_count,
        },
        pull_request,
    })
}

async fn require_latest_terminal_run(
    services: &StateMachineServices,
    local_state: &RuntimeLocalState,
    workspace_id: &str,
    session_id: &str,
    expected_run_id: &str,
) -> Result<crate::session::DurableRunRecord, agent_client_protocol::Error> {
    if let Some(active_run_id) = services.runtime.runs.agent_run_id(session_id) {
        return Err(
            agent_client_protocol::Error::invalid_params().data(serde_json::json!({
                "message": "Session has an active Run; execution evidence requires a terminal Run",
                "activeRunId": active_run_id,
            })),
        );
    }

    if local_state.workspace_id().0 != workspace_id {
        return Err(agent_client_protocol::Error::invalid_params()
            .data("Execution evidence request targets another Workspace"));
    }
    let run = local_state
        .get_run(&DurableRunId(expected_run_id.to_string()))
        .await
        .internal_err_ctx("Failed to read Run execution evidence state")?
        .ok_or_else(|| {
            agent_client_protocol::Error::resource_not_found(Some(expected_run_id.to_string()))
                .data("Run not found")
        })?;
    if run.session_id.0 != session_id || &run.workspace_id != local_state.workspace_id() {
        return Err(agent_client_protocol::Error::invalid_params()
            .data("Run does not belong to the requested Session and Workspace"));
    }
    if !matches!(
        run.status,
        DurableRunStatus::Completed | DurableRunStatus::Failed | DurableRunStatus::Cancelled
    ) {
        return Err(agent_client_protocol::Error::invalid_params()
            .data("Run has not reached a terminal state"));
    }
    let latest = local_state
        .get_latest_run_for_session(&DurableSessionId(session_id.to_string()))
        .await
        .internal_err_ctx("Failed to read latest Session Run")?
        .ok_or_else(|| {
            agent_client_protocol::Error::resource_not_found(Some(session_id.to_string()))
                .data("Session has no Run")
        })?;
    if latest.run_id != run.run_id {
        return Err(
            agent_client_protocol::Error::invalid_params().data(serde_json::json!({
                "message": "expectedRunId is not the latest Run in the Session",
                "expectedRunId": expected_run_id,
                "latestRunId": latest.run_id.0,
            })),
        );
    }
    Ok(run)
}

fn required_execution_identifier<'a>(
    value: &'a str,
    _field: &str,
) -> Result<&'a str, agent_client_protocol::Error> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 256
        || value.contains('/')
        || value.contains('?')
        || value.contains('#')
    {
        return Err(agent_client_protocol::Error::invalid_params()
            .data("Execution evidence identifier is invalid"));
    }
    Ok(value)
}
