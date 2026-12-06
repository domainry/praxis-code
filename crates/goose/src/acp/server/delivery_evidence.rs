use super::*;
use crate::acp::domainry_workspace::{
    collect_workspace_git_status, collect_workspace_pull_request_status,
};

const DELIVERY_EVIDENCE_CONTRACT_VERSION: &str = "domainry-code-delivery-evidence-v1";

impl AcpConnection {
    pub(crate) async fn on_get_delivery_evidence(
        &self,
        req: GetDeliveryEvidenceRequest,
    ) -> Result<GetDeliveryEvidenceResponse, agent_client_protocol::Error> {
        let session_id = required_delivery_identifier(&req.session_id, "sessionId")?;
        let run_id = required_delivery_identifier(&req.expected_run_id, "expectedRunId")?;
        let initial = self
            .require_latest_terminal_delivery_run(session_id, run_id)
            .await?;

        let repository = collect_workspace_git_status().await.map_err(|_| {
            agent_client_protocol::Error::internal_error()
                .data("Workspace Git delivery evidence is unavailable")
        })?;
        let pull_request = collect_workspace_pull_request_status().await.map_err(|_| {
            agent_client_protocol::Error::internal_error()
                .data("Workspace pull request delivery evidence is unavailable")
        })?;
        let confirmed_repository = collect_workspace_git_status().await.map_err(|_| {
            agent_client_protocol::Error::internal_error()
                .data("Workspace Git delivery evidence is unavailable")
        })?;
        if repository != confirmed_repository {
            return Err(agent_client_protocol::Error::invalid_params()
                .data("Workspace Git state changed while delivery evidence was collected"));
        }

        let confirmed = self
            .require_latest_terminal_delivery_run(session_id, run_id)
            .await?;
        if initial.status != confirmed.status || initial.finished_at != confirmed.finished_at {
            return Err(agent_client_protocol::Error::invalid_params()
                .data("Run state changed while delivery evidence was collected"));
        }

        let run_status = match confirmed.status {
            DurableRunStatus::Completed => DeliveryEvidenceRunStatus::Completed,
            DurableRunStatus::Failed => DeliveryEvidenceRunStatus::Failed,
            DurableRunStatus::Cancelled => DeliveryEvidenceRunStatus::Cancelled,
            _ => unreachable!("terminal Run was checked above"),
        };
        let observed_change_count = u32::try_from(repository.changes.len()).unwrap_or(u32::MAX);
        let pull_request_provider = pull_request.provider;
        let pull_request = match pull_request.pull_request {
            Some(pull_request) => DeliveryEvidencePullRequestStatus {
                verification_status: DeliveryEvidenceVerificationStatus::Verified,
                provider: pull_request_provider,
                pull_request: Some(DeliveryEvidencePullRequest {
                    number: pull_request.number,
                    title: pull_request.title,
                    state: pull_request.state,
                    url: pull_request.url,
                    is_draft: pull_request.is_draft,
                    head_ref_name: pull_request.head_ref_name,
                    base_ref_name: pull_request.base_ref_name,
                }),
            },
            None => DeliveryEvidencePullRequestStatus {
                verification_status: DeliveryEvidenceVerificationStatus::NotVerified,
                provider: pull_request_provider,
                pull_request: None,
            },
        };
        let not_verified = || DeliveryEvidenceCheck {
            verification_status: DeliveryEvidenceVerificationStatus::NotVerified,
        };

        Ok(GetDeliveryEvidenceResponse {
            contract_version: DELIVERY_EVIDENCE_CONTRACT_VERSION.to_string(),
            workspace_id: confirmed.workspace_id.0,
            session_id: confirmed.session_id.0,
            run_id: confirmed.run_id.0,
            run_status,
            observed_at: chrono::Utc::now().timestamp_millis(),
            repository: DeliveryEvidenceRepository {
                branch: repository.branch,
                head: repository.head,
                clean: observed_change_count == 0,
                observed_change_count,
            },
            pull_request,
            tests: not_verified(),
            deployment: not_verified(),
            release: not_verified(),
        })
    }

    async fn require_latest_terminal_delivery_run(
        &self,
        session_id: &str,
        expected_run_id: &str,
    ) -> Result<crate::session::DurableRunRecord, agent_client_protocol::Error> {
        if let Some(active_run_id) = self.runs().agent_run_id(session_id) {
            return Err(agent_client_protocol::Error::invalid_params().data(serde_json::json!({
                "message": "Session has an active Run; delivery evidence requires a terminal Run",
                "activeRunId": active_run_id,
            })));
        }

        let storage = self.services.session_manager.storage();
        let run = storage
            .get_run(&DurableRunId(expected_run_id.to_string()))
            .await
            .internal_err_ctx("Failed to read Run delivery evidence state")?
            .ok_or_else(|| {
                agent_client_protocol::Error::resource_not_found(Some(expected_run_id.to_string()))
                    .data("Run not found")
            })?;
        if run.session_id.0 != session_id || &run.workspace_id != storage.workspace_id() {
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
        let latest = storage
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
}

fn required_delivery_identifier<'a>(
    value: &'a str,
    field: &str,
) -> Result<&'a str, agent_client_protocol::Error> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 256
        || value.contains('/')
        || value.contains('?')
        || value.contains('#')
    {
        return Err(
            agent_client_protocol::Error::invalid_params().data(format!("{field} is invalid"))
        );
    }
    Ok(value)
}
