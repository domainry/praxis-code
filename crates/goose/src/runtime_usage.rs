use futures::StreamExt;
use oi_kit_providers::base::MessageStream;
use oi_kit_providers::conversation::message::Message;
use oi_kit_providers::conversation::token_usage::ProviderUsage;
use oi_kit_providers::errors::ProviderError;
use oi_kit_providers::model::ModelConfig;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::OnceLock;

use domainry_code_protocol::{RuntimeConversationScope, RuntimeUsageBootstrap};

static RUNTIME_USAGE: OnceLock<Arc<RuntimeUsageClient>> = OnceLock::new();

pub struct RuntimeUsageClient {
    endpoint: String,
    grant_token: String,
    input_micros_per_million: i64,
    output_micros_per_million: i64,
    max_output_tokens: i64,
    tenant_id: String,
    scope: UsageScope,
    http: reqwest::Client,
}

impl RuntimeUsageClient {
    pub fn install(
        config: RuntimeUsageBootstrap,
        conversation: &RuntimeConversationScope,
        model_id: &str,
    ) -> anyhow::Result<()> {
        let endpoint = config.endpoint.trim().trim_end_matches('/').to_string();
        anyhow::ensure!(
            endpoint.starts_with("http://") || endpoint.starts_with("https://"),
            "Workspace Runtime Usage endpoint must use http or https"
        );
        anyhow::ensure!(
            !config.grant_token.trim().is_empty(),
            "Workspace Runtime requires a Usage grant"
        );
        anyhow::ensure!(
            config.input_micros_per_million >= 0
                && config.output_micros_per_million >= 0
                && config.max_output_tokens > 0,
            "Workspace Runtime Usage pricing is invalid"
        );
        anyhow::ensure!(
            !conversation.tenant_id.trim().is_empty()
                && !conversation.organization_id.trim().is_empty()
                && !conversation.user_id.trim().is_empty()
                && !conversation.role_key.trim().is_empty()
                && !conversation.workspace_id.0.trim().is_empty()
                && !model_id.trim().is_empty(),
            "Workspace Runtime Usage scope is incomplete"
        );
        let client = Arc::new(Self {
            endpoint,
            grant_token: config.grant_token,
            input_micros_per_million: config.input_micros_per_million,
            output_micros_per_million: config.output_micros_per_million,
            max_output_tokens: config.max_output_tokens,
            tenant_id: conversation.tenant_id.clone(),
            scope: UsageScope {
                organization_id: conversation.organization_id.clone(),
                user_id: conversation.user_id.clone(),
                role: conversation.role_key.clone(),
                workspace_id: conversation.workspace_id.0.clone(),
                model_id: model_id.to_string(),
            },
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(15))
                .build()?,
        });
        RUNTIME_USAGE
            .set(client)
            .map_err(|_| anyhow::anyhow!("Workspace Runtime Usage client is already installed"))
    }

    async fn reserve(
        self: &Arc<Self>,
        system: &str,
        messages: &[Message],
        model_config: &ModelConfig,
    ) -> Result<Reservation, ProviderError> {
        let serialized_messages = serde_json::to_vec(messages)
            .map_err(|error| ProviderError::UsageError(error.to_string()))?;
        let estimated_input_tokens = (system.len() + serialized_messages.len()).div_ceil(4) as i64;
        let requested_output = model_config
            .max_tokens
            .map(i64::from)
            .filter(|value| *value > 0)
            .unwrap_or(self.max_output_tokens)
            .min(self.max_output_tokens);
        let estimated_cost = token_cost(
            estimated_input_tokens,
            requested_output,
            self.input_micros_per_million,
            self.output_micros_per_million,
        )
        .max(1);
        let key = format!("runtime-reserve-{}", uuid::Uuid::now_v7());
        let response: QuotaDecision = self
            .post(
                "/v1/quota-reservations",
                &ReserveRequest {
                    tenant_id: self.tenant_id.clone(),
                    scope: self.scope.clone(),
                    session_id: crate::session_context::current_session_id().unwrap_or_default(),
                    run_id: crate::session_context::current_run_id().unwrap_or_default(),
                    estimated_cost_micros: estimated_cost,
                    ttl_seconds: 30 * 60,
                },
                &key,
            )
            .await?;
        if !response.allowed {
            return Err(ProviderError::CreditsExhausted {
                details: format!("Domainry Usage denied the model call: {}", response.reason),
                top_up_url: None,
            });
        }
        if response.reservation_id.trim().is_empty() {
            return Err(ProviderError::UsageError(
                "Domainry Usage allowed a call without a reservation".to_string(),
            ));
        }
        Ok(Reservation {
            id: response.reservation_id,
            operation_id: uuid::Uuid::now_v7().to_string(),
            client: self.clone(),
            settled: Arc::new(AtomicBool::new(false)),
        })
    }

    async fn commit(
        &self,
        reservation_id: &str,
        operation_id: &str,
        usage: Option<&ProviderUsage>,
    ) -> Result<(), ProviderError> {
        let input_tokens = usage
            .and_then(|usage| usage.usage.input_tokens)
            .unwrap_or(0);
        let output_tokens = usage
            .and_then(|usage| usage.usage.output_tokens)
            .unwrap_or(0);
        let cost_micros = token_cost(
            input_tokens,
            output_tokens,
            self.input_micros_per_million,
            self.output_micros_per_million,
        );
        let _: serde_json::Value = self
            .post(
                "/v1/quota-reservations/commit",
                &CommitRequest {
                    reservation_id: reservation_id.to_string(),
                    input_tokens,
                    output_tokens,
                    cost_micros,
                    occurred_at: chrono::Utc::now(),
                },
                &format!("runtime-commit-{operation_id}"),
            )
            .await?;
        Ok(())
    }

    async fn release(
        &self,
        reservation_id: &str,
        operation_id: &str,
        reason: &str,
    ) -> Result<(), ProviderError> {
        let _: serde_json::Value = self
            .post(
                "/v1/quota-reservations/release",
                &ReleaseRequest {
                    reservation_id: reservation_id.to_string(),
                    reason: reason.to_string(),
                },
                &format!("runtime-release-{operation_id}"),
            )
            .await?;
        Ok(())
    }

    async fn post<I: Serialize + ?Sized, O: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        input: &I,
        idempotency_key: &str,
    ) -> Result<O, ProviderError> {
        let response = self
            .http
            .post(format!("{}{}", self.endpoint, path))
            .bearer_auth(&self.grant_token)
            .header("Idempotency-Key", idempotency_key)
            .json(input)
            .send()
            .await
            .map_err(|error| ProviderError::NetworkError(error.to_string()))?;
        let status = response.status();
        let body = response
            .bytes()
            .await
            .map_err(|error| ProviderError::NetworkError(error.to_string()))?;
        if !status.is_success() {
            return Err(ProviderError::UsageError(format!(
                "Domainry Usage returned {status}"
            )));
        }
        serde_json::from_slice(&body).map_err(|error| ProviderError::UsageError(error.to_string()))
    }
}

pub async fn reserve(
    system: &str,
    messages: &[Message],
    model_config: &ModelConfig,
) -> Result<Option<Reservation>, ProviderError> {
    let Some(client) = RUNTIME_USAGE.get() else {
        return Ok(None);
    };
    client
        .reserve(system, messages, model_config)
        .await
        .map(Some)
}

pub async fn release(reservation: Reservation, reason: &str) {
    reservation.release(reason).await;
}

pub fn meter(stream: MessageStream, reservation: Option<Reservation>) -> MessageStream {
    let Some(reservation) = reservation else {
        return stream;
    };
    Box::pin(async_stream::stream! {
        let mut stream = stream;
        let mut final_usage = None;
        while let Some(item) = stream.next().await {
            match item {
                Ok((message, usage)) => {
                    if let Some(usage) = usage.as_ref() {
                        final_usage = Some(usage.clone());
                    }
                    yield Ok((message, usage));
                }
                Err(error) => {
                    reservation.release("provider_error").await;
                    yield Err(error);
                    return;
                }
            }
        }
        if let Err(error) = reservation.commit(final_usage.as_ref()).await {
            yield Err(error);
        }
    })
}

pub struct Reservation {
    id: String,
    operation_id: String,
    client: Arc<RuntimeUsageClient>,
    settled: Arc<AtomicBool>,
}

impl Reservation {
    async fn commit(self, usage: Option<&ProviderUsage>) -> Result<(), ProviderError> {
        let result = self
            .client
            .commit(&self.id, &self.operation_id, usage)
            .await;
        if result.is_ok() {
            self.settled.store(true, Ordering::Release);
        }
        result
    }

    async fn release(self, reason: &str) {
        if self
            .client
            .release(&self.id, &self.operation_id, reason)
            .await
            .is_ok()
        {
            self.settled.store(true, Ordering::Release);
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.settled.swap(true, Ordering::AcqRel) {
            return;
        }
        let client = self.client.clone();
        let reservation_id = self.id.clone();
        let operation_id = self.operation_id.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = client
                    .release(&reservation_id, &operation_id, "stream_cancelled")
                    .await;
            });
        }
    }
}

fn token_cost(input_tokens: i64, output_tokens: i64, input_price: i64, output_price: i64) -> i64 {
    let numerator = i128::from(input_tokens.max(0)) * i128::from(input_price.max(0))
        + i128::from(output_tokens.max(0)) * i128::from(output_price.max(0));
    let rounded = (numerator + 999_999) / 1_000_000;
    i64::try_from(rounded).unwrap_or(i64::MAX)
}

#[derive(Clone, Serialize)]
struct UsageScope {
    organization_id: String,
    user_id: String,
    role: String,
    workspace_id: String,
    model_id: String,
}

#[derive(Serialize)]
struct ReserveRequest {
    tenant_id: String,
    scope: UsageScope,
    session_id: String,
    run_id: String,
    estimated_cost_micros: i64,
    ttl_seconds: i64,
}

#[derive(Deserialize)]
struct QuotaDecision {
    allowed: bool,
    reason: String,
    #[serde(default)]
    reservation_id: String,
}

#[derive(Serialize)]
struct CommitRequest {
    reservation_id: String,
    input_tokens: i64,
    output_tokens: i64,
    cost_micros: i64,
    occurred_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize)]
struct ReleaseRequest {
    reservation_id: String,
    reason: String,
}
