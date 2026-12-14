use crate::config::Config;
use crate::tracing::observation_layer::{BatchManager, ObservationLayer, SpanTracker};
use anyhow::{Context, Result};
use chrono::Utc;
use futures::TryStreamExt;
use reqwest::header::{CONTENT_ENCODING, CONTENT_TYPE};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_BATCH_EVENTS: usize = 256;
const MAX_EVENT_BYTES: usize = 16 * 1024;
const MAX_BATCH_PAYLOAD_BYTES: usize = 2 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LangfuseIngestionResponse {
    successes: Vec<Value>,
    errors: Vec<Value>,
}

pub struct LangfuseBatchManager {
    batch: Vec<Value>,
    client: Client,
    ingestion_url: Url,
    public_key: Zeroizing<String>,
    secret_key: Zeroizing<String>,
}

impl fmt::Debug for LangfuseBatchManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LangfuseBatchManager")
            .field("batch_len", &self.batch.len())
            .field("ingestion_url", &self.ingestion_url)
            .field("public_key", &"[REDACTED]")
            .field("secret_key", &"[REDACTED]")
            .finish()
    }
}

impl LangfuseBatchManager {
    pub fn new(public_key: String, secret_key: String, base_url: String) -> Result<Self> {
        validate_credential("public key", &public_key)?;
        validate_credential("secret key", &secret_key)?;
        anyhow::ensure!(
            base_url == base_url.trim(),
            "Langfuse URL must not contain surrounding whitespace"
        );
        let base_url = Url::parse(&base_url).context("Langfuse URL is invalid")?;
        let loopback = base_url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback())
        });
        anyhow::ensure!(
            base_url.scheme() == "https" || (base_url.scheme() == "http" && loopback),
            "Langfuse URL must use HTTPS; loopback HTTP is allowed only for local development"
        );
        anyhow::ensure!(
            base_url.host_str().is_some()
                && base_url.username().is_empty()
                && base_url.password().is_none()
                && base_url.query().is_none()
                && base_url.fragment().is_none()
                && matches!(base_url.path(), "" | "/"),
            "Langfuse URL authority or path is invalid"
        );
        let ingestion_url = base_url
            .join("api/public/ingestion")
            .context("Langfuse ingestion URL is invalid")?;
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(Policy::none())
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .build()
            .context("Failed to create Langfuse HTTP client")?;

        Ok(Self {
            batch: Vec::new(),
            client,
            ingestion_url,
            public_key: Zeroizing::new(public_key),
            secret_key: Zeroizing::new(secret_key),
        })
    }

    pub fn spawn_sender(manager: Arc<Mutex<Self>>) {
        const BATCH_INTERVAL: Duration = Duration::from_secs(5);

        tokio::spawn(async move {
            loop {
                tokio::time::sleep(BATCH_INTERVAL).await;
                if manager.lock().await.send_async().await.is_err() {
                    tracing::error!("Failed to send low-sensitivity Langfuse batch");
                }
            }
        });
    }

    pub async fn send_async(&mut self) -> Result<()> {
        if self.batch.is_empty() {
            return Ok(());
        }

        let payload = serde_json::to_vec(&json!({ "batch": &self.batch }))
            .context("Failed to serialize Langfuse batch")?;
        anyhow::ensure!(
            payload.len() <= MAX_BATCH_PAYLOAD_BYTES,
            "Langfuse batch exceeds the size limit"
        );
        let response = self
            .client
            .post(self.ingestion_url.clone())
            .basic_auth(self.public_key.as_str(), Some(self.secret_key.as_str()))
            .header(CONTENT_TYPE, "application/json")
            .body(payload)
            .send()
            .await
            .context("Langfuse request failed")?;

        anyhow::ensure!(
            response.status() == StatusCode::OK,
            "Langfuse API returned status {}",
            response.status()
        );
        ensure_json_response(&response)?;
        let response_body = read_bounded_response(response).await?;
        let response: LangfuseIngestionResponse =
            serde_json::from_slice(&response_body).context("Langfuse response was invalid")?;
        anyhow::ensure!(
            response.errors.is_empty() && response.successes.len() == self.batch.len(),
            "Langfuse ingestion did not acknowledge the complete batch"
        );
        self.batch.clear();
        Ok(())
    }
}

impl BatchManager for LangfuseBatchManager {
    fn add_event(&mut self, event_type: &str, body: Value) {
        let event = json!({
            "id": Uuid::new_v4().to_string(),
            "timestamp": Utc::now().to_rfc3339(),
            "type": event_type,
            "body": body
        });
        let event_is_bounded =
            serde_json::to_vec(&event).is_ok_and(|encoded| encoded.len() <= MAX_EVENT_BYTES);
        if self.batch.len() >= MAX_BATCH_EVENTS || !event_is_bounded {
            tracing::warn!("Dropped low-sensitivity Langfuse event at the local queue boundary");
            return;
        }
        self.batch.push(event);
    }

    fn send(&mut self) -> Result<()> {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(self.send_async())
        })
    }

    fn is_empty(&self) -> bool {
        self.batch.is_empty()
    }
}

pub fn create_langfuse_observer() -> Result<Option<ObservationLayer>> {
    let config = Config::global();
    if !config.get_param_or("LANGFUSE_ENABLED", false)? {
        return Ok(None);
    }

    let public_key = config
        .get_param::<String>("LANGFUSE_PUBLIC_KEY")
        .context("LANGFUSE_PUBLIC_KEY is required when Langfuse is enabled")?;
    let secret_key = config
        .get_secret::<String>("LANGFUSE_SECRET_KEY")
        .context("LANGFUSE_SECRET_KEY is required when Langfuse is enabled")?;
    let base_url = config
        .get_param::<String>("LANGFUSE_URL")
        .context("LANGFUSE_URL is required when Langfuse is enabled")?;
    let batch_manager = Arc::new(Mutex::new(LangfuseBatchManager::new(
        public_key, secret_key, base_url,
    )?));

    if !cfg!(test) {
        LangfuseBatchManager::spawn_sender(batch_manager.clone());
    }

    Ok(Some(ObservationLayer {
        batch_manager,
        span_tracker: Arc::new(Mutex::new(SpanTracker::new())),
    }))
}

fn validate_credential(name: &str, value: &str) -> Result<()> {
    anyhow::ensure!(
        value == value.trim()
            && !value.is_empty()
            && value.len() <= 512
            && value.bytes().all(|byte| byte.is_ascii_graphic()),
        "Langfuse {name} is invalid"
    );
    Ok(())
}

fn ensure_json_response(response: &Response) -> Result<()> {
    anyhow::ensure!(
        !response.headers().contains_key(CONTENT_ENCODING),
        "Langfuse API returned an encoded response"
    );
    let mut content_types = response.headers().get_all(CONTENT_TYPE).iter();
    let content_type = content_types
        .next()
        .context("Langfuse response is missing Content-Type")?;
    anyhow::ensure!(
        content_types.next().is_none(),
        "Langfuse response returned multiple Content-Type headers"
    );
    let content_type = content_type
        .to_str()
        .context("Langfuse response returned an invalid Content-Type")?;
    anyhow::ensure!(
        content_type
            .split(';')
            .next()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json")),
        "Langfuse response must be application/json"
    );
    Ok(())
}

async fn read_bounded_response(response: Response) -> Result<Vec<u8>> {
    if let Some(length) = response.content_length() {
        anyhow::ensure!(
            length <= MAX_RESPONSE_BYTES as u64,
            "Langfuse response exceeds the size limit"
        );
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream
        .try_next()
        .await
        .context("Failed to read Langfuse response")?
    {
        anyhow::ensure!(
            chunk.len() <= MAX_RESPONSE_BYTES.saturating_sub(body.len()),
            "Langfuse response exceeds the size limit"
        );
        body.try_reserve(chunk.len())
            .context("Failed to allocate Langfuse response")?;
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_manager(base_url: String) -> LangfuseBatchManager {
        LangfuseBatchManager::new(
            "test-public".to_string(),
            "test-secret".to_string(),
            base_url,
        )
        .unwrap()
    }

    #[test]
    fn debug_redacts_langfuse_credentials() {
        let manager = test_manager("https://langfuse.example.test".to_string());
        let debug = format!("{manager:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("test-public"));
        assert!(!debug.contains("test-secret"));
    }

    #[test]
    fn endpoint_and_credential_contract_is_strict() {
        for endpoint in [
            "http://langfuse.example.test",
            "https://user:password@langfuse.example.test",
            "https://langfuse.example.test/base",
            "https://langfuse.example.test?token=secret",
            " https://langfuse.example.test",
        ] {
            assert!(LangfuseBatchManager::new(
                "public".to_string(),
                "secret".to_string(),
                endpoint.to_string(),
            )
            .is_err());
        }
        assert!(LangfuseBatchManager::new(
            " public".to_string(),
            "secret".to_string(),
            "https://langfuse.example.test".to_string(),
        )
        .is_err());
    }

    #[test]
    fn local_queue_is_bounded() {
        let mut manager = test_manager("https://langfuse.example.test".to_string());
        for index in 0..=MAX_BATCH_EVENTS {
            manager.add_event("span-update", json!({"index": index}));
        }
        assert_eq!(manager.batch.len(), MAX_BATCH_EVENTS);
        manager.add_event("span-update", json!({"value": "x".repeat(MAX_EVENT_BYTES)}));
        assert_eq!(manager.batch.len(), MAX_BATCH_EVENTS);
    }

    #[tokio::test]
    async fn complete_acknowledgement_clears_batch() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/public/ingestion"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "successes": [{"id": "one"}],
                "errors": []
            })))
            .mount(&server)
            .await;
        let mut manager = test_manager(server.uri());
        manager.add_event("span-update", json!({"gen_ai.operation.name": "chat"}));

        manager.send_async().await.unwrap();
        assert!(manager.batch.is_empty());
    }

    #[tokio::test]
    async fn redirect_is_not_followed_and_batch_is_retained() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/redirected"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "successes": [{"id": "one"}],
                "errors": []
            })))
            .expect(0)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/public/ingestion"))
            .respond_with(
                ResponseTemplate::new(302)
                    .append_header("Location", format!("{}/redirected", server.uri())),
            )
            .mount(&server)
            .await;
        let mut manager = test_manager(server.uri());
        manager.add_event("span-update", json!({"gen_ai.operation.name": "chat"}));

        assert!(manager.send_async().await.is_err());
        assert_eq!(manager.batch.len(), 1);
    }

    #[tokio::test]
    async fn response_must_be_json_and_bounded() {
        let non_json = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("not-json", "text/plain"))
            .mount(&non_json)
            .await;
        let mut manager = test_manager(non_json.uri());
        manager.add_event("span-update", json!({"gen_ai.operation.name": "chat"}));
        assert!(manager.send_async().await.is_err());

        let oversized = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw("x".repeat(MAX_RESPONSE_BYTES + 1), "application/json"),
            )
            .mount(&oversized)
            .await;
        let mut manager = test_manager(oversized.uri());
        manager.add_event("span-update", json!({"gen_ai.operation.name": "chat"}));
        assert!(manager.send_async().await.is_err());
    }
}
