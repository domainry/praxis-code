use super::*;
use praxis_protocol::{EventSequence, RuntimeFactBatch, WorkspaceId};

impl RuntimeApplication {
    pub(crate) async fn list_runtime_facts(
        &self,
        workspace_id: &WorkspaceId,
        after: Option<EventSequence>,
        limit: u32,
    ) -> Result<RuntimeFactBatch, agent_client_protocol::Error> {
        if self.local_state.workspace_id() != workspace_id {
            return Err(agent_client_protocol::Error::resource_not_found(None));
        }
        let mut facts = self
            .local_state
            .get_fact_outbox(after, limit.saturating_add(1))
            .await
            .internal_err_ctx("Failed to read Runtime fact outbox")?;
        let has_more = facts.len() > limit as usize;
        if has_more {
            facts.truncate(limit as usize);
        }
        let last_sequence = facts
            .last()
            .map(|fact| fact.source_sequence)
            .unwrap_or_else(|| after.unwrap_or(EventSequence(0)));
        Ok(RuntimeFactBatch {
            workspace_id: workspace_id.clone(),
            facts,
            last_sequence,
            has_more,
        })
    }
}
