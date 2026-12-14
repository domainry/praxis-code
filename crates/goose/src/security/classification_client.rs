use crate::config::Config;
use anyhow::{Context, Result};
use futures::TryStreamExt;
use reqwest::header::{CONTENT_ENCODING, CONTENT_TYPE};
use reqwest::redirect::Policy;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::time::Duration;
use url::Url;
use zeroize::Zeroizing;

/// Request format following HuggingFace Inference Text Classification API specification
#[derive(Debug, Serialize)]
struct ClassificationRequest {
    inputs: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    parameters: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct ClassificationLabel {
    label: String,
    score: f32,
}

type ClassificationResponse = Vec<Vec<ClassificationLabel>>;

const DEFAULT_CLASSIFICATION_TIMEOUT_MS: u64 = 5_000;
const MAX_CLASSIFICATION_TIMEOUT_MS: u64 = 30_000;
const MAX_CLASSIFICATION_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Debug, Deserialize, Clone)]
pub struct ModelEndpointInfo {
    pub endpoint: String,
    pub model_type: Option<String>,
    #[serde(flatten)]
    pub extra_params: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ModelMappingConfig {
    #[serde(flatten)]
    pub models: HashMap<String, ModelEndpointInfo>,
}

pub struct ClassificationClient {
    endpoint_url: String,
    client: reqwest::Client,
    auth_token: Option<Zeroizing<String>>,
    extra_params: Option<HashMap<String, serde_json::Value>>,
}

impl fmt::Debug for ClassificationClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClassificationClient")
            .field("endpoint_url", &self.endpoint_url)
            .field(
                "auth_token",
                &self.auth_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "extra_param_count",
                &self.extra_params.as_ref().map(HashMap::len),
            )
            .finish()
    }
}

impl ClassificationClient {
    fn new(
        endpoint_url: String,
        timeout_ms: Option<u64>,
        auth_token: Option<Zeroizing<String>>,
        extra_params: Option<HashMap<String, serde_json::Value>>,
    ) -> Result<Self> {
        anyhow::ensure!(
            endpoint_url == endpoint_url.trim(),
            "Classifier endpoint must not contain surrounding whitespace"
        );
        let endpoint =
            Url::parse(&endpoint_url).context("Classifier endpoint is not a valid URL")?;
        let loopback = endpoint.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback())
        });
        anyhow::ensure!(
            endpoint.scheme() == "https"
                || (endpoint.scheme() == "http" && loopback && auth_token.is_none()),
            "Classifier endpoint must use HTTPS; unauthenticated loopback HTTP is allowed only for local development"
        );
        anyhow::ensure!(
            endpoint.host_str().is_some()
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.query().is_none()
                && endpoint.fragment().is_none(),
            "Classifier endpoint authority is invalid"
        );
        let timeout_ms = timeout_ms.unwrap_or(DEFAULT_CLASSIFICATION_TIMEOUT_MS);
        anyhow::ensure!(
            (1..=MAX_CLASSIFICATION_TIMEOUT_MS).contains(&timeout_ms),
            "Classifier timeout must be between 1 and {MAX_CLASSIFICATION_TIMEOUT_MS} milliseconds"
        );
        let timeout = Duration::from_millis(timeout_ms);

        let client = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(Policy::none())
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .build()
            .context("Failed to create HTTP client")?;

        Ok(Self {
            endpoint_url: endpoint.to_string(),
            client,
            auth_token,
            extra_params,
        })
    }

    pub fn from_model_name(model_name: &str, timeout_ms: Option<u64>) -> Result<Self> {
        let mapping = model_mapping()?;

        let model_info = mapping.models.get(model_name).context(format!(
            "Model '{}' not found in SECURITY_ML_MODEL_MAPPING",
            model_name
        ))?;

        tracing::debug!(model_name = %model_name, "Creating classification client from model mapping");

        Self::new(
            model_info.endpoint.clone(),
            timeout_ms,
            None,
            Some(model_info.extra_params.clone()),
        )
    }

    pub fn from_model_type(model_type: &str, timeout_ms: Option<u64>) -> Result<Self> {
        let mapping = model_mapping()?;

        let (_, model_info) = mapping
            .models
            .iter()
            .find(|(_, info)| info.model_type.as_deref() == Some(model_type))
            .context(format!(
                "No model with type '{}' found in SECURITY_ML_MODEL_MAPPING",
                model_type
            ))?;

        Self::new(
            model_info.endpoint.clone(),
            timeout_ms,
            None,
            Some(model_info.extra_params.clone()),
        )
    }

    pub fn from_endpoint(
        endpoint_url: String,
        timeout_ms: Option<u64>,
        auth_token: Option<String>,
    ) -> Result<Self> {
        let auth_token = auth_token.map(Zeroizing::new).and_then(|token| {
            let trimmed = Zeroizing::new(token.trim().to_string());
            (!trimmed.is_empty()).then_some(trimmed)
        });

        tracing::debug!(
            has_token = auth_token.is_some(),
            "Creating classification client"
        );

        Self::new(endpoint_url, timeout_ms, auth_token, None)
    }

    pub async fn classify(&self, text: &str) -> Result<f32> {
        let parameters = self
            .extra_params
            .as_ref()
            .map(serde_json::to_value)
            .transpose()?;

        let request = ClassificationRequest {
            inputs: text.to_string(),
            parameters,
        };

        let mut request_builder = self.client.post(&self.endpoint_url).json(&request);

        if let Some(token) = &self.auth_token {
            let authorization_value = Zeroizing::new(format!("Bearer {}", token.as_str()));
            let mut authorization =
                reqwest::header::HeaderValue::from_str(authorization_value.as_str())
                    .context("Classifier token is not a valid header value")?;
            authorization.set_sensitive(true);
            request_builder = request_builder.header(reqwest::header::AUTHORIZATION, authorization);
        }

        let response = request_builder
            .send()
            .await
            .context("Failed to send classification request")?;

        anyhow::ensure!(
            response.status() == StatusCode::OK,
            "Classification API returned error status {}",
            response.status()
        );
        ensure_json_response(&response)?;
        let response_body = read_bounded_response(response).await?;
        let classification_response: ClassificationResponse =
            serde_json::from_slice(&response_body)
                .context("Failed to parse classification response")?;

        anyhow::ensure!(
            classification_response.len() == 1,
            "Classification API must return exactly one result batch"
        );
        let batch_result = &classification_response[0];
        anyhow::ensure!(
            batch_result.len() == 2 && classifier_label_contract_is_valid(batch_result),
            "Classification API returned an invalid label set"
        );
        anyhow::ensure!(
            batch_result.iter().all(|label| label.score.is_finite()),
            "Classification API returned an invalid score"
        );

        let sum: f32 = batch_result.iter().map(|l| l.score).sum();
        let is_probabilities = batch_result
            .iter()
            .all(|label| label.score >= 0.0 && label.score <= 1.0)
            && (sum - 1.0).abs() < 0.1;

        let normalized_results: Vec<ClassificationLabel> = if is_probabilities {
            batch_result.to_vec()
        } else {
            self.apply_softmax(batch_result)?
        };

        let injection_score = normalized_results
            .iter()
            .find(|label| matches!(label.label.as_str(), "INJECTION" | "LABEL_1"))
            .map(|label| label.score)
            .context("Classification API returned an invalid label set")?;

        anyhow::ensure!(
            injection_score.is_finite() && (0.0..=1.0).contains(&injection_score),
            "Classification API returned an invalid score"
        );

        Ok(injection_score)
    }

    fn apply_softmax(&self, labels: &[ClassificationLabel]) -> Result<Vec<ClassificationLabel>> {
        if labels.is_empty() {
            return Ok(Vec::new());
        }

        let max_score = labels
            .iter()
            .map(|l| l.score)
            .fold(f32::NEG_INFINITY, f32::max);

        let exp_scores: Vec<f32> = labels.iter().map(|l| (l.score - max_score).exp()).collect();

        let sum_exp: f32 = exp_scores.iter().sum();

        if sum_exp == 0.0 || !sum_exp.is_finite() {
            anyhow::bail!("Softmax normalization failed: invalid sum");
        }

        let normalized: Vec<ClassificationLabel> = labels
            .iter()
            .zip(exp_scores.iter())
            .map(|(label, &exp_score)| ClassificationLabel {
                label: label.label.clone(),
                score: exp_score / sum_exp,
            })
            .collect();

        Ok(normalized)
    }
}

fn classifier_label_contract_is_valid(labels: &[ClassificationLabel]) -> bool {
    let symbolic = labels.iter().filter(|label| label.label == "SAFE").count() == 1
        && labels
            .iter()
            .filter(|label| label.label == "INJECTION")
            .count()
            == 1;
    let numeric = labels
        .iter()
        .filter(|label| label.label == "LABEL_0")
        .count()
        == 1
        && labels
            .iter()
            .filter(|label| label.label == "LABEL_1")
            .count()
            == 1;
    symbolic || numeric
}

fn model_mapping() -> Result<ModelMappingConfig> {
    Config::global()
        .get_param("SECURITY_ML_MODEL_MAPPING")
        .context("SECURITY_ML_MODEL_MAPPING is not configured or is invalid")
}

fn ensure_json_response(response: &reqwest::Response) -> Result<()> {
    anyhow::ensure!(
        !response.headers().contains_key(CONTENT_ENCODING),
        "Classification API returned an encoded response"
    );
    let mut content_types = response.headers().get_all(CONTENT_TYPE).iter();
    let content_type = content_types
        .next()
        .context("Classification API response is missing Content-Type")?;
    anyhow::ensure!(
        content_types.next().is_none(),
        "Classification API returned multiple Content-Type headers"
    );
    let content_type = content_type
        .to_str()
        .context("Classification API returned an invalid Content-Type")?;
    let media_type = content_type.split(';').next().unwrap_or_default().trim();
    anyhow::ensure!(
        media_type.eq_ignore_ascii_case("application/json"),
        "Classification API response must be application/json"
    );
    Ok(())
}

async fn read_bounded_response(response: reqwest::Response) -> Result<Vec<u8>> {
    if let Some(length) = response.content_length() {
        anyhow::ensure!(
            length <= MAX_CLASSIFICATION_RESPONSE_BYTES as u64,
            "Classification API response exceeds the size limit"
        );
    }

    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream
        .try_next()
        .await
        .context("Failed to read classification response")?
    {
        anyhow::ensure!(
            chunk.len() <= MAX_CLASSIFICATION_RESPONSE_BYTES.saturating_sub(body.len()),
            "Classification API response exceeds the size limit"
        );
        body.try_reserve(chunk.len())
            .context("Failed to allocate classification response")?;
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn debug_redacts_classifier_credentials_and_extra_values() {
        let client = ClassificationClient::new(
            "https://classifier.example.test/v1".to_string(),
            None,
            Some(Zeroizing::new("classifier-secret".to_string())),
            Some(HashMap::from([(
                "credential".to_string(),
                serde_json::Value::String("extra-secret".to_string()),
            )])),
        )
        .unwrap();

        let debug = format!("{client:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("classifier-secret"));
        assert!(!debug.contains("extra-secret"));
    }

    #[test]
    fn authenticated_or_remote_plaintext_endpoint_is_rejected() {
        assert!(ClassificationClient::from_endpoint(
            "http://127.0.0.1:8080/v1".to_string(),
            None,
            Some("secret".to_string())
        )
        .is_err());
        assert!(ClassificationClient::from_endpoint(
            "http://classifier.example.test/v1".to_string(),
            None,
            None
        )
        .is_err());
    }

    #[test]
    fn noncanonical_endpoint_and_invalid_timeout_are_rejected() {
        for endpoint in [
            " https://classifier.example.test/v1",
            "https://classifier.example.test/v1 ",
            "https://classifier.example.test/v1?token=secret",
        ] {
            assert!(ClassificationClient::from_endpoint(endpoint.to_string(), None, None).is_err());
        }
        for timeout in [0, MAX_CLASSIFICATION_TIMEOUT_MS + 1] {
            assert!(ClassificationClient::from_endpoint(
                "https://classifier.example.test/v1".to_string(),
                Some(timeout),
                None,
            )
            .is_err());
        }
    }

    #[tokio::test]
    async fn classifier_error_body_is_not_reflected() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500).set_body_string("secret-response-body"))
            .mount(&server)
            .await;
        let client = ClassificationClient::from_endpoint(server.uri(), None, None).unwrap();

        let error = client.classify("sensitive prompt").await.unwrap_err();
        assert!(!error.to_string().contains("secret-response-body"));
        assert!(!error.to_string().contains("sensitive prompt"));
    }

    #[tokio::test]
    async fn classifier_does_not_follow_redirects() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/redirected"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([[{
                    "label": "SAFE",
                    "score": 1.0
                }, {
                    "label": "INJECTION",
                    "score": 0.0
                }]])),
            )
            .expect(0)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/start"))
            .respond_with(
                ResponseTemplate::new(302)
                    .append_header("Location", format!("{}/redirected", server.uri())),
            )
            .mount(&server)
            .await;
        let client =
            ClassificationClient::from_endpoint(format!("{}/start", server.uri()), None, None)
                .unwrap();

        assert!(client.classify("sensitive prompt").await.is_err());
    }

    #[tokio::test]
    async fn classifier_requires_json_and_bounded_response() {
        let non_json_server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("not-json", "text/plain"))
            .mount(&non_json_server)
            .await;
        let client =
            ClassificationClient::from_endpoint(non_json_server.uri(), None, None).unwrap();
        assert!(client.classify("prompt").await.is_err());

        let oversized_server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                "x".repeat(MAX_CLASSIFICATION_RESPONSE_BYTES + 1),
                "application/json",
            ))
            .mount(&oversized_server)
            .await;
        let client =
            ClassificationClient::from_endpoint(oversized_server.uri(), None, None).unwrap();
        assert!(client.classify("prompt").await.is_err());
    }

    #[tokio::test]
    async fn unknown_classifier_label_is_rejected() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([[
                    {"label": "UNRECOGNIZED", "score": 1.0},
                    {"label": "SAFE", "score": 0.0}
                ]])),
            )
            .mount(&server)
            .await;
        let client = ClassificationClient::from_endpoint(server.uri(), None, None).unwrap();

        assert!(client.classify("prompt").await.is_err());
    }
}
