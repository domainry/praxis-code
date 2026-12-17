use super::session_manager::SessionStorage;
use anyhow::{anyhow, ensure, Result};
use praxis_protocol::{RunId, SessionId, UnixMillis, WorkspaceId};
use sha2::{Digest, Sha256};
use sqlx::{Row, Sqlite, Transaction};

const OBSERVATION_ID_CONTEXT: &str = "praxis-external-agent-usage-observation-v1";

// Stage A typed read port reserved for the authenticated outbox pull API.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExternalAgentUsageObservation {
    pub(crate) observation_id: String,
    pub(crate) workspace_id: WorkspaceId,
    pub(crate) source_sequence: u64,
    pub(crate) session_id: SessionId,
    pub(crate) run_id: RunId,
    pub(crate) message_id: String,
    pub(crate) agent_provider: String,
    pub(crate) provider_model: String,
    pub(crate) input_tokens: i64,
    pub(crate) output_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cache_write_tokens: i64,
    pub(crate) observed_at: UnixMillis,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingExternalAgentUsageObservation {
    observation_id: String,
    workspace_id: WorkspaceId,
    session_id: SessionId,
    run_id: RunId,
    message_id: String,
    agent_provider: String,
    provider_model: String,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ExternalAgentUsagePreparation {
    NotApplicable,
    Replay,
    New(PendingExternalAgentUsageObservation),
}

pub(super) struct ExternalAgentUsageCandidate<'a> {
    pub(super) workspace_id: &'a WorkspaceId,
    pub(super) session_id: &'a str,
    pub(super) message_id: Option<&'a str>,
    pub(super) agent_provider: Option<&'a str>,
    pub(super) provider_model: &'a str,
    pub(super) input_tokens: Option<i64>,
    pub(super) output_tokens: Option<i64>,
    pub(super) cache_read_tokens: Option<i64>,
    pub(super) cache_write_tokens: Option<i64>,
}

pub(super) async fn prepare_external_agent_usage_observation(
    tx: &mut Transaction<'_, Sqlite>,
    candidate: ExternalAgentUsageCandidate<'_>,
) -> Result<ExternalAgentUsagePreparation> {
    let (Some(message_id), Some(agent_provider)) = (candidate.message_id, candidate.agent_provider)
    else {
        return Ok(ExternalAgentUsagePreparation::NotApplicable);
    };
    let Some(run_id) = sqlx::query_scalar::<_, String>(
        r#"
        SELECT run_id
        FROM runs
        WHERE workspace_id = $1 AND session_id = $2
          AND status IN ('running', 'awaiting_input')
        LIMIT 1
        "#,
    )
    .bind(&candidate.workspace_id.0)
    .bind(candidate.session_id)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(ExternalAgentUsagePreparation::NotApplicable);
    };

    let pending = PendingExternalAgentUsageObservation::new(
        candidate.workspace_id.clone(),
        SessionId(candidate.session_id.to_owned()),
        RunId(run_id),
        message_id.to_owned(),
        agent_provider.to_owned(),
        candidate.provider_model.to_owned(),
        candidate.input_tokens,
        candidate.output_tokens,
        candidate.cache_read_tokens,
        candidate.cache_write_tokens,
    )?;
    if pending.total_tokens()? == 0 {
        return Ok(ExternalAgentUsagePreparation::NotApplicable);
    }

    let existing = sqlx::query(
        r#"
        SELECT workspace_id, session_id, run_id, message_id,
               agent_provider, provider_model,
               input_tokens, output_tokens, cache_read_tokens, cache_write_tokens
        FROM external_agent_usage_outbox
        WHERE observation_id = $1
        "#,
    )
    .bind(&pending.observation_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(existing) = existing else {
        return Ok(ExternalAgentUsagePreparation::New(pending));
    };
    ensure!(
        pending.matches_row(&existing)?,
        "External Agent usage observation conflicts with an existing source binding"
    );
    Ok(ExternalAgentUsagePreparation::Replay)
}

pub(super) async fn append_external_agent_usage_observation(
    tx: &mut Transaction<'_, Sqlite>,
    pending: PendingExternalAgentUsageObservation,
    source_sequence: i64,
    observed_at: UnixMillis,
) -> Result<()> {
    ensure!(source_sequence > 0, "Usage source sequence is invalid");
    sqlx::query(
        r#"
        INSERT INTO external_agent_usage_outbox (
            observation_id, workspace_id, source_usage_seq, session_id, run_id, message_id,
            agent_provider, provider_model,
            input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
            observed_at
        ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
        "#,
    )
    .bind(&pending.observation_id)
    .bind(&pending.workspace_id.0)
    .bind(source_sequence)
    .bind(&pending.session_id.0)
    .bind(&pending.run_id.0)
    .bind(&pending.message_id)
    .bind(&pending.agent_provider)
    .bind(&pending.provider_model)
    .bind(pending.input_tokens)
    .bind(pending.output_tokens)
    .bind(pending.cache_read_tokens)
    .bind(pending.cache_write_tokens)
    .bind(observed_at.0)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

impl PendingExternalAgentUsageObservation {
    #[allow(clippy::too_many_arguments)]
    fn new(
        workspace_id: WorkspaceId,
        session_id: SessionId,
        run_id: RunId,
        message_id: String,
        agent_provider: String,
        provider_model: String,
        input_tokens: Option<i64>,
        output_tokens: Option<i64>,
        cache_read_tokens: Option<i64>,
        cache_write_tokens: Option<i64>,
    ) -> Result<Self> {
        for value in [
            &workspace_id.0,
            &session_id.0,
            &run_id.0,
            &message_id,
            &agent_provider,
            &provider_model,
        ] {
            ensure!(
                valid_identity(value),
                "Usage observation identity is invalid"
            );
        }
        let input_tokens = nonnegative_tokens(input_tokens)?;
        let output_tokens = nonnegative_tokens(output_tokens)?;
        let cache_read_tokens = nonnegative_tokens(cache_read_tokens)?;
        let cache_write_tokens = nonnegative_tokens(cache_write_tokens)?;
        let observation_id = observation_id(
            &workspace_id,
            &session_id,
            &run_id,
            &message_id,
            &agent_provider,
            &provider_model,
        );
        let pending = Self {
            observation_id,
            workspace_id,
            session_id,
            run_id,
            message_id,
            agent_provider,
            provider_model,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
        };
        pending.total_tokens()?;
        Ok(pending)
    }

    fn total_tokens(&self) -> Result<i64> {
        [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cache_write_tokens,
        ]
        .into_iter()
        .try_fold(0_i64, |total, value| {
            total
                .checked_add(value)
                .ok_or_else(|| anyhow!("Usage token total overflows"))
        })
    }

    fn matches_row(&self, row: &sqlx::sqlite::SqliteRow) -> Result<bool> {
        Ok(
            self.workspace_id.0 == row.try_get::<String, _>("workspace_id")?
                && self.session_id.0 == row.try_get::<String, _>("session_id")?
                && self.run_id.0 == row.try_get::<String, _>("run_id")?
                && self.message_id == row.try_get::<String, _>("message_id")?
                && self.agent_provider == row.try_get::<String, _>("agent_provider")?
                && self.provider_model == row.try_get::<String, _>("provider_model")?
                && self.input_tokens == row.try_get::<i64, _>("input_tokens")?
                && self.output_tokens == row.try_get::<i64, _>("output_tokens")?
                && self.cache_read_tokens == row.try_get::<i64, _>("cache_read_tokens")?
                && self.cache_write_tokens == row.try_get::<i64, _>("cache_write_tokens")?,
        )
    }
}

impl SessionStorage {
    #[allow(dead_code)]
    pub(crate) async fn get_external_agent_usage_observations(
        &self,
        after: u64,
        limit: u32,
    ) -> Result<Vec<ExternalAgentUsageObservation>> {
        ensure!((1..=1001).contains(&limit), "usage limit must be 1-1001");
        let rows = sqlx::query(
            r#"
            SELECT observation_id, workspace_id, source_usage_seq, session_id, run_id, message_id,
                   agent_provider, provider_model,
                   input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                   observed_at
            FROM external_agent_usage_outbox
            WHERE workspace_id = $1 AND source_usage_seq > $2
            ORDER BY source_usage_seq
            LIMIT $3
            "#,
        )
        .bind(&self.workspace_id().0)
        .bind(i64::try_from(after)?)
        .bind(i64::from(limit))
        .fetch_all(self.read_pool().await?)
        .await?;
        rows.into_iter().map(observation_from_row).collect()
    }
}

#[allow(dead_code)]
fn observation_from_row(row: sqlx::sqlite::SqliteRow) -> Result<ExternalAgentUsageObservation> {
    Ok(ExternalAgentUsageObservation {
        observation_id: row.try_get("observation_id")?,
        workspace_id: WorkspaceId(row.try_get("workspace_id")?),
        source_sequence: u64::try_from(row.try_get::<i64, _>("source_usage_seq")?)?,
        session_id: SessionId(row.try_get("session_id")?),
        run_id: RunId(row.try_get("run_id")?),
        message_id: row.try_get("message_id")?,
        agent_provider: row.try_get("agent_provider")?,
        provider_model: row.try_get("provider_model")?,
        input_tokens: row.try_get("input_tokens")?,
        output_tokens: row.try_get("output_tokens")?,
        cache_read_tokens: row.try_get("cache_read_tokens")?,
        cache_write_tokens: row.try_get("cache_write_tokens")?,
        observed_at: UnixMillis(row.try_get("observed_at")?),
    })
}

fn observation_id(
    workspace_id: &WorkspaceId,
    session_id: &SessionId,
    run_id: &RunId,
    message_id: &str,
    agent_provider: &str,
    provider_model: &str,
) -> String {
    let mut digest = Sha256::new();
    for value in [
        OBSERVATION_ID_CONTEXT,
        &workspace_id.0,
        &session_id.0,
        &run_id.0,
        message_id,
        agent_provider,
        provider_model,
    ] {
        digest.update(value.as_bytes());
        digest.update(b"\n");
    }
    let encoded = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("usage_{encoded}")
}

fn nonnegative_tokens(value: Option<i64>) -> Result<i64> {
    let value = value.unwrap_or(0);
    ensure!(value >= 0, "Usage token count is negative");
    Ok(value)
}

fn valid_identity(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':' | b'/')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(tokens: [Option<i64>; 4]) -> Result<PendingExternalAgentUsageObservation> {
        PendingExternalAgentUsageObservation::new(
            WorkspaceId("workspace-1".to_owned()),
            SessionId("session-1".to_owned()),
            RunId("run-1".to_owned()),
            "message-1".to_owned(),
            "codex-acp".to_owned(),
            "current".to_owned(),
            tokens[0],
            tokens[1],
            tokens[2],
            tokens[3],
        )
    }

    #[test]
    fn observation_identity_is_stable_but_token_changes_conflict() {
        let first = pending([Some(10), Some(20), None, None]).unwrap();
        let changed = pending([Some(10), Some(21), None, None]).unwrap();

        assert_eq!(first.observation_id, changed.observation_id);
        assert_ne!(first, changed);
    }

    #[test]
    fn negative_and_overflowing_tokens_fail_closed() {
        assert!(pending([Some(-1), Some(2), None, None]).is_err());
        assert!(pending([Some(i64::MAX), Some(1), None, None]).is_err());
    }

    #[test]
    fn observation_has_no_cost_trust_scope_or_provider_payload_fields() {
        let source = include_str!("external_agent_usage_outbox.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        for forbidden in [
            "tenant_id",
            "user_id",
            "runtime_id",
            "provider_cost",
            "pricing",
            "usage_trusted",
            "provider_payload",
            "credential",
            "secret",
        ] {
            assert!(!source.contains(forbidden), "forbidden field: {forbidden}");
        }
    }
}
