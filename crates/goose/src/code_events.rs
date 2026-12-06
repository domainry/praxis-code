use crate::session::SessionStorage;
use anyhow::{anyhow, ensure, Result};
use chrono::{DateTime, TimeZone, Utc};
use domainry_code_protocol::{
    ApprovalRisk, RunStatus, RuntimeCodeEventBootstrap, WorkspaceEvent, WorkspaceEventData,
};
use serde::{Deserialize, Serialize};
use sqlx::{Row, Sqlite, Transaction};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::Mutex;

const CONTRACT_VERSION: &str = "domainry-console-code-event-v1";
const APPLICATION_SERVICE_TOKEN_PATH: &str = "/identity/application-service/token";
const BASE_RETRY_SECONDS: i64 = 2;
const MAX_RETRY_SECONDS: i64 = 300;

static CODE_EVENTS: OnceLock<Arc<CodeEventClient>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CodeEventPayload {
    contract_version: String,
    source_event_id: String,
    event_type: String,
    workspace_id: String,
    session_id: String,
    session_name: String,
    run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<String>,
    occurred_at: String,
}

#[derive(Serialize)]
struct PublishRequest<'a> {
    #[serde(flatten)]
    event: &'a CodeEventPayload,
    organization_id: &'a str,
    recipient_user_id: &'a str,
    recipient_role: &'a str,
}

#[derive(Serialize)]
struct TokenExchangeRequest<'a> {
    application: ApplicationRef<'a>,
    audience: &'a str,
    grants: [ApplicationServiceGrant<'a>; 1],
}

#[derive(Serialize)]
struct ApplicationRef<'a> {
    tenant_id: &'a str,
    application_key: &'a str,
}

#[derive(Serialize)]
struct ApplicationServiceGrant<'a> {
    resource: &'a str,
    action: &'a str,
}

#[derive(Deserialize)]
struct TokenExchangeResponse {
    access_token: String,
    expires_at: DateTime<Utc>,
}

struct CachedToken {
    access_token: String,
    expires_at: DateTime<Utc>,
}

pub struct CodeEventClient {
    config: RuntimeCodeEventBootstrap,
    http: reqwest::Client,
    token: Mutex<Option<CachedToken>>,
}

impl CodeEventClient {
    pub fn install(config: RuntimeCodeEventBootstrap) -> Result<()> {
        validate_config(&config)?;
        let client = Arc::new(Self {
            config,
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .build()?,
            token: Mutex::new(None),
        });
        CODE_EVENTS
            .set(client)
            .map_err(|_| anyhow!("Workspace Runtime code event client is already installed"))
    }

    async fn deliver(&self, event: &CodeEventPayload) -> Result<(), &'static str> {
        if event.workspace_id != self.config.workspace_id.0 {
            return Err("workspace_mismatch");
        }
        let token = self.access_token().await?;
        let response = self
            .http
            .post(&self.config.event_endpoint)
            .bearer_auth(token)
            .header("Idempotency-Key", &event.source_event_id)
            .json(&PublishRequest {
                event,
                organization_id: &self.config.organization_id,
                recipient_user_id: &self.config.recipient_user_id,
                recipient_role: &self.config.recipient_role,
            })
            .send()
            .await
            .map_err(|_| "event_network_error")?;
        if response.status().is_success() {
            return Ok(());
        }
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            *self.token.lock().await = None;
            return Err("event_token_rejected");
        }
        if response.status().is_client_error() {
            return Err("event_request_rejected");
        }
        Err("event_service_unavailable")
    }

    async fn access_token(&self) -> Result<String, &'static str> {
        let mut cached = self.token.lock().await;
        let refresh_at = Utc::now() + chrono::Duration::seconds(30);
        if let Some(token) = cached
            .as_ref()
            .filter(|token| token.expires_at > refresh_at)
        {
            return Ok(token.access_token.clone());
        }
        let response = self
            .http
            .post(format!(
                "{}{}",
                self.config.identity_endpoint, APPLICATION_SERVICE_TOKEN_PATH
            ))
            .bearer_auth(&self.config.service_credential)
            .json(&TokenExchangeRequest {
                application: ApplicationRef {
                    tenant_id: &self.config.tenant_id,
                    application_key: &self.config.application_key,
                },
                audience: &self.config.audience,
                grants: [ApplicationServiceGrant {
                    resource: "console.code_events",
                    action: "publish",
                }],
            })
            .send()
            .await
            .map_err(|_| "identity_network_error")?;
        if !response.status().is_success() {
            return Err(if response.status().is_client_error() {
                "identity_exchange_rejected"
            } else {
                "identity_unavailable"
            });
        }
        let token: TokenExchangeResponse = response
            .json()
            .await
            .map_err(|_| "identity_response_invalid")?;
        if token.access_token.trim().is_empty() || token.expires_at <= Utc::now() {
            return Err("identity_response_invalid");
        }
        let access_token = token.access_token.clone();
        *cached = Some(CachedToken {
            access_token,
            expires_at: token.expires_at,
        });
        Ok(token.access_token)
    }
}

pub async fn enqueue_for_event(
    tx: &mut Transaction<'_, Sqlite>,
    event: &WorkspaceEvent,
) -> Result<()> {
    let Some(mut payload) = payload_for_event(event)? else {
        return Ok(());
    };
    payload.session_name = sqlx::query_scalar::<_, String>(
        "SELECT name FROM sessions WHERE id = ? AND workspace_id = ? AND user_set_name = TRUE",
    )
    .bind(&payload.session_id)
    .bind(&payload.workspace_id)
    .fetch_optional(&mut **tx)
    .await?
    .filter(|name| !name.trim().is_empty())
    .unwrap_or_else(|| payload.session_id.clone());
    sqlx::query(
        r#"
        INSERT INTO code_event_outbox (
            source_event_id, event_type, payload_json, occurred_at, attempts, next_attempt_at
        ) VALUES (?, ?, ?, ?, 0, ?)
        "#,
    )
    .bind(&payload.source_event_id)
    .bind(&payload.event_type)
    .bind(serde_json::to_string(&payload)?)
    .bind(event.occurred_at.0)
    .bind(event.occurred_at.0)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub fn start_outbox_worker(storage: Arc<SessionStorage>) {
    let Some(client) = CODE_EVENTS.get().cloned() else {
        return;
    };
    tokio::spawn(async move {
        loop {
            match process_next(&storage, &client).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => tracing::warn!(%error, "Code event Outbox processing failed"),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

async fn process_next(storage: &SessionStorage, client: &CodeEventClient) -> Result<bool> {
    let now = Utc::now().timestamp_millis();
    let row = sqlx::query(
        r#"
        SELECT source_event_id, payload_json, attempts
        FROM code_event_outbox
        WHERE delivered_at IS NULL AND next_attempt_at <= ?
        ORDER BY occurred_at, source_event_id
        LIMIT 1
        "#,
    )
    .bind(now)
    .fetch_optional(storage.pool().await?)
    .await?;
    let Some(row) = row else {
        return Ok(false);
    };
    let source_event_id: String = row.try_get("source_event_id")?;
    let attempts: i64 = row.try_get("attempts")?;
    let payload_json: String = row.try_get("payload_json")?;
    let event: CodeEventPayload = serde_json::from_str(&payload_json)?;
    match client.deliver(&event).await {
        Ok(()) => {
            sqlx::query(
                "UPDATE code_event_outbox SET delivered_at = ?, last_error_code = NULL WHERE source_event_id = ? AND delivered_at IS NULL",
            )
            .bind(Utc::now().timestamp_millis())
            .bind(source_event_id)
            .execute(storage.pool().await?)
            .await?;
        }
        Err(code) => {
            let attempts = attempts.saturating_add(1);
            let shift = u32::try_from(attempts.saturating_sub(1).min(20)).unwrap_or(20);
            let retry_seconds = BASE_RETRY_SECONDS
                .saturating_mul(1_i64.checked_shl(shift).unwrap_or(i64::MAX))
                .min(MAX_RETRY_SECONDS);
            sqlx::query(
                "UPDATE code_event_outbox SET attempts = ?, next_attempt_at = ?, last_error_code = ? WHERE source_event_id = ? AND delivered_at IS NULL",
            )
            .bind(attempts)
            .bind(Utc::now().timestamp_millis() + retry_seconds * 1000)
            .bind(code)
            .bind(source_event_id)
            .execute(storage.pool().await?)
            .await?;
        }
    }
    Ok(true)
}

fn payload_for_event(event: &WorkspaceEvent) -> Result<Option<CodeEventPayload>> {
    let Some(session_id) = event.session_id.as_ref() else {
        return Ok(None);
    };
    let (event_type, run_id, approval_id, approval_kind, error_code) = match &event.data {
        WorkspaceEventData::RunCreated(run) => {
            ("code.run.created", run.run_id.0.clone(), None, None, None)
        }
        WorkspaceEventData::RunStatusChanged(status) if status.current == RunStatus::Completed => (
            "code.run.completed",
            status.run_id.0.clone(),
            None,
            None,
            None,
        ),
        WorkspaceEventData::RunStatusChanged(status) if status.current == RunStatus::Failed => (
            "code.run.failed",
            status.run_id.0.clone(),
            None,
            None,
            Some(
                status
                    .error
                    .as_ref()
                    .map(|error| error.code.clone())
                    .filter(|code| !code.trim().is_empty())
                    .unwrap_or_else(|| "run_failed".to_string()),
            ),
        ),
        WorkspaceEventData::RunStatusChanged(status) if status.current == RunStatus::Cancelled => (
            "code.run.cancelled",
            status.run_id.0.clone(),
            None,
            None,
            None,
        ),
        WorkspaceEventData::ApprovalRequested(request) => (
            "code.approval.requested",
            request.run_id.0.clone(),
            Some(request.approval_id.0.clone()),
            Some(
                match request.risk {
                    ApprovalRisk::Low => "low",
                    ApprovalRisk::Medium => "medium",
                    ApprovalRisk::High => "high",
                }
                .to_string(),
            ),
            None,
        ),
        _ => return Ok(None),
    };
    let occurred_at = Utc
        .timestamp_millis_opt(event.occurred_at.0)
        .single()
        .ok_or_else(|| anyhow!("Workspace event timestamp is invalid"))?
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    Ok(Some(CodeEventPayload {
        contract_version: CONTRACT_VERSION.to_string(),
        source_event_id: event.event_id.0.clone(),
        event_type: event_type.to_string(),
        workspace_id: event.workspace_id.0.clone(),
        session_id: session_id.0.clone(),
        session_name: String::new(),
        run_id,
        approval_id,
        approval_kind,
        error_code,
        occurred_at,
    }))
}

fn validate_config(config: &RuntimeCodeEventBootstrap) -> Result<()> {
    for (label, value) in [
        ("Identity endpoint", &config.identity_endpoint),
        ("code event endpoint", &config.event_endpoint),
    ] {
        let endpoint = reqwest::Url::parse(value)
            .map_err(|_| anyhow!("Workspace Runtime {label} must be an absolute URL"))?;
        ensure!(
            matches!(endpoint.scheme(), "http" | "https") && endpoint.host().is_some(),
            "Workspace Runtime {label} must use http or https and include a host"
        );
    }
    ensure!(
        !config.application_key.trim().is_empty()
            && !config.audience.trim().is_empty()
            && !config.service_credential.trim().is_empty()
            && !config.tenant_id.trim().is_empty()
            && !config.organization_id.trim().is_empty()
            && !config.recipient_user_id.trim().is_empty()
            && !config.recipient_role.trim().is_empty()
            && !config.workspace_id.0.trim().is_empty(),
        "Workspace Runtime code event configuration is incomplete"
    );
    Ok(())
}
