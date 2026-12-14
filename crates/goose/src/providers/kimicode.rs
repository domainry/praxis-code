use crate::config::paths::Paths;
use anyhow::Result;
use async_stream::try_stream;
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use futures::TryStreamExt;
use oi_kit_providers::formats::anthropic::AnthropicFormatOptions;
use oi_kit_providers::http_status::read_json_response;
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;
use std::time::Duration as StdDuration;
use tokio::pin;
use tokio_util::io::StreamReader;
use uuid::Uuid;

use super::api_client::{ApiClient, RequestBuilderDecorator};
use super::base::{
    ConfigKey, MessageStream, Provider, ProviderDef, ProviderMetadata,
    DEFAULT_PROVIDER_TIMEOUT_SECS,
};
use super::formats::anthropic::{create_request, response_to_streaming_message};
use super::oauth_device_flow::{
    refresh_device_flow_token, run_device_flow, DeviceFlowConfig, DeviceFlowTokenRefreshError,
    DeviceFlowTokens, RequestEncoding,
};
use super::oauth_transport::{client_for_endpoints, validate_oauth_credential};
use super::openai_compatible::handle_status;
use super::private_file::{
    read_private_credential_file, read_private_credential_file_async, write_private_file,
};
use super::retry::ProviderRetry;
use crate::conversation::message::Message;
use futures::future::BoxFuture;
use oi_kit_providers::errors::ProviderError;
use oi_kit_providers::model::ModelConfig;
use oi_kit_providers::request_log::{start_log, LoggerHandleExt};
use rmcp::model::Tool;

const KIMI_CODE_PROVIDER_NAME: &str = "kimi_code";
pub const KIMI_CODE_DEFAULT_MODEL: &str = "kimi-for-coding";
/// Known models for the provider metadata registration. The live catalogue is
/// fetched from `/v1/models` at request time; this constant is only used for
/// `ProviderMetadata`, e.g. when the catalogue fetch fails. As of 2026-07 the
/// platform serves these ids verbatim (`k3`, not `kimi-k3`).
pub const KIMI_CODE_KNOWN_MODELS: &[&str] = &[
    "kimi-for-coding",
    "kimi-for-coding-highspeed",
    "k3",
    "k3-256k",
];

const KIMI_CODE_DOC_URL: &str = "https://www.kimi.com/code/docs/en/";
const KIMI_CODE_CLIENT_ID: &str = "17e5f671-d194-4dfb-9706-5516cb48c098";
const KIMI_AUTH_HOST: &str = "https://auth.kimi.com";
const KIMI_API_BASE: &str = "https://api.kimi.com/coding";
const KIMI_MSH_PLATFORM: &str = "kimi_cli";
const KIMI_MSH_VERSION: &str = "0.1.0";

/// Refresh the access token if it expires within this many seconds.
const REFRESH_THRESHOLD_SECS: i64 = 300;

/// Fallback access-token lifetime when the server omits `expires_in`.
const DEFAULT_TOKEN_LIFETIME_SECS: i64 = 3600;

// ── Token persistence ────────────────────────────────────────────────────────

const TOKEN_CACHE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct KimiToken {
    access_token: String,
    refresh_token: String,
    expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for KimiToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("KimiToken")
            .field("access_token", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredKimiToken {
    version: u32,
    token: KimiToken,
}

fn decode_cached_token(raw: &str) -> Result<KimiToken> {
    let stored: StoredKimiToken = serde_json::from_str(raw)?;
    anyhow::ensure!(
        stored.version == TOKEN_CACHE_VERSION,
        "unsupported Kimi Code token cache version"
    );
    validate_oauth_credential(&stored.token.access_token)?;
    validate_oauth_credential(&stored.token.refresh_token)?;
    Ok(stored.token)
}

/// Normalize helper output into the on-disk `KimiToken` shape. When the helper
/// returns `None` for `refresh_token` or `expires_at`, fall back to the prior
/// refresh token (per RFC 6749 §6) and a default lifetime.
fn tokens_to_kimi(tokens: DeviceFlowTokens, prior_refresh: Option<&str>) -> KimiToken {
    let refresh_token = tokens
        .refresh_token
        .or_else(|| prior_refresh.map(str::to_string))
        .unwrap_or_default();
    let expires_at = tokens
        .expires_at
        .unwrap_or_else(|| Utc::now() + Duration::seconds(DEFAULT_TOKEN_LIFETIME_SECS));
    KimiToken {
        access_token: tokens.access_token,
        refresh_token,
        expires_at,
    }
}

struct TokenCache {
    path: std::path::PathBuf,
}

impl std::fmt::Debug for TokenCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TokenCache")
            .field("path", &"[REDACTED]")
            .finish()
    }
}

pub(crate) fn has_configured_token() -> bool {
    match read_private_credential_file(&TokenCache::new().path) {
        Ok(raw) => decode_cached_token(&raw).is_ok(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

impl TokenCache {
    fn new() -> Self {
        Self {
            path: Paths::in_config_dir("kimicode/token.json"),
        }
    }

    async fn load(&self) -> Result<Option<KimiToken>> {
        let raw = match read_private_credential_file_async(self.path.clone()).await {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(anyhow::anyhow!("Kimi token cache could not be loaded")),
        };
        decode_cached_token(&raw).map(Some)
    }

    async fn save(&self, token: &KimiToken) -> Result<()> {
        validate_oauth_credential(&token.access_token)?;
        validate_oauth_credential(&token.refresh_token)?;
        let contents = serde_json::to_string(&StoredKimiToken {
            version: TOKEN_CACHE_VERSION,
            token: token.clone(),
        })?;
        write_private_file(&self.path, &contents)?;
        Ok(())
    }

    async fn clear(&self) -> Result<()> {
        match tokio::fs::remove_file(&self.path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

// ── Provider ─────────────────────────────────────────────────────────────────

#[derive(serde::Serialize)]
pub struct KimiCodeProvider {
    #[serde(skip)]
    client: Client,
    #[serde(skip)]
    oauth_client: Client,
    #[serde(skip)]
    token_cache: TokenCache,
    #[serde(skip)]
    cached_token: tokio::sync::Mutex<Option<KimiToken>>,
    #[serde(skip)]
    device_id: String,
    #[serde(skip)]
    auth_host: String,
    #[serde(skip)]
    api_base: String,
    #[serde(skip)]
    name: String,
    #[serde(skip)]
    request_builder: RequestBuilderDecorator,
}

impl KimiCodeProvider {
    pub async fn cleanup() -> Result<()> {
        TokenCache::new().clear().await
    }

    pub async fn from_env(
        tls_config: Option<crate::providers::api_client::TlsConfig>,
    ) -> Result<Self> {
        let oauth_client = client_for_endpoints(&[KIMI_AUTH_HOST], tls_config.as_ref())?;
        let client = ApiClient::http_client(tls_config.as_ref())?;
        let device_id = Self::get_or_create_device_id().await?;
        Ok(Self {
            client,
            oauth_client,
            token_cache: TokenCache::new(),
            cached_token: tokio::sync::Mutex::new(None),
            device_id,
            auth_host: KIMI_AUTH_HOST.to_string(),
            api_base: KIMI_API_BASE.to_string(),
            name: KIMI_CODE_PROVIDER_NAME.to_string(),
            request_builder: crate::session_context::session_id_request_builder(),
        })
    }

    fn is_valid_device_id(id: &str) -> bool {
        !id.is_empty() && HeaderValue::from_str(id).is_ok()
    }

    async fn get_or_create_device_id() -> Result<String> {
        let path = Paths::in_config_dir("kimicode/device_id");
        match read_private_credential_file_async(path.clone()).await {
            Ok(raw) => {
                let id = raw.trim().to_string();
                anyhow::ensure!(
                    Self::is_valid_device_id(&id),
                    "Kimi Code device ID is invalid"
                );
                return Ok(id);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(anyhow::anyhow!("Kimi device identity could not be loaded")),
        }
        let id = Uuid::new_v4().to_string().replace('-', "");
        let write_path = path.clone();
        let write_id = id.clone();
        tokio::task::spawn_blocking(move || write_private_file(&write_path, &write_id))
            .await
            .map_err(|_| anyhow::anyhow!("Kimi device identity could not be saved"))?
            .map_err(|_| anyhow::anyhow!("Kimi device identity could not be saved"))?;
        Ok(id)
    }

    fn kimi_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "X-Msh-Platform",
            HeaderValue::from_static(KIMI_MSH_PLATFORM),
        );
        headers.insert("X-Msh-Version", HeaderValue::from_static(KIMI_MSH_VERSION));
        // Normally validated in `get_or_create_device_id`; skip the header if
        // that validation was bypassed (e.g. test-constructed provider).
        if let Ok(value) = HeaderValue::from_str(&self.device_id) {
            headers.insert("X-Msh-Device-Id", value);
        }
        headers
    }

    // ── Token management ─────────────────────────────────────────────────────

    async fn get_access_token(&self) -> Result<String, ProviderError> {
        Ok(self.ensure_token().await?.access_token)
    }

    async fn ensure_token(&self) -> Result<KimiToken, ProviderError> {
        let mut guard = self.cached_token.lock().await;

        if let Some(token) = guard.clone() {
            let usable = self.use_or_refresh(token).await?;
            *guard = Some(usable.clone());
            return Ok(usable);
        }

        if let Some(token) = self.token_cache.load().await.map_err(|_| {
            ProviderError::ExecutionError(
                "Kimi Code credential cache could not be loaded".to_string(),
            )
        })? {
            let usable = self.use_or_refresh(token).await?;
            *guard = Some(usable.clone());
            return Ok(usable);
        }

        Err(ProviderError::NotConfigured)
    }

    async fn use_or_refresh(&self, mut token: KimiToken) -> Result<KimiToken, ProviderError> {
        let mut reloaded = false;

        loop {
            if token.expires_at - Utc::now() > Duration::seconds(REFRESH_THRESHOLD_SECS) {
                return Ok(token);
            }
            match self.do_refresh_token(&token.refresh_token).await {
                Ok(refreshed) => {
                    tracing::debug!("kimicode: token refreshed");
                    self.token_cache.save(&refreshed).await.map_err(|_| {
                        ProviderError::ExecutionError(
                            "Kimi Code refreshed credential could not be saved".to_string(),
                        )
                    })?;
                    return Ok(refreshed);
                }
                Err(error) => {
                    tracing::debug!("kimicode: token refresh failed");
                    if !reloaded {
                        reloaded = true;
                        if let Some(persisted) = self.token_cache.load().await.map_err(|_| {
                            ProviderError::ExecutionError(
                                "Kimi Code credential cache could not be loaded".to_string(),
                            )
                        })? {
                            if persisted != token {
                                token = persisted;
                                continue;
                            }
                        }
                    }
                    if token.expires_at > Utc::now() {
                        tracing::debug!("kimicode: falling back to still-unexpired token");
                        return Ok(token);
                    }
                    return Err(kimi_refresh_error(error));
                }
            }
        }
    }

    async fn device_flow_login(&self) -> Result<KimiToken> {
        let device_auth_url = format!("{}/api/oauth/device_authorization", self.auth_host);
        let token_url = format!("{}/api/oauth/token", self.auth_host);
        let cfg = DeviceFlowConfig {
            device_auth_url: Some(&device_auth_url),
            token_url: &token_url,
            client_id: KIMI_CODE_CLIENT_ID,
            scopes: None,
            extra_headers: self.kimi_headers(),
            encoding: RequestEncoding::Form,
        };
        let tokens = run_device_flow(&self.oauth_client, &cfg).await?;
        Ok(tokens_to_kimi(tokens, None))
    }

    async fn do_refresh_token(&self, refresh_token: &str) -> Result<KimiToken> {
        let token_url = format!("{}/api/oauth/token", self.auth_host);
        let cfg = DeviceFlowConfig {
            device_auth_url: None,
            token_url: &token_url,
            client_id: KIMI_CODE_CLIENT_ID,
            scopes: None,
            extra_headers: self.kimi_headers(),
            encoding: RequestEncoding::Form,
        };
        let tokens = refresh_device_flow_token(&self.oauth_client, &cfg, refresh_token).await?;
        // RFC 6749 §6: the server MAY omit `refresh_token` from a refresh
        // response, in which case the client should keep reusing the prior one.
        Ok(tokens_to_kimi(tokens, Some(refresh_token)))
    }

    // ── HTTP ─────────────────────────────────────────────────────────────────

    async fn post(&self, payload: &Value) -> Result<reqwest::Response, ProviderError> {
        let access_token = self.get_access_token().await?;

        let builder = self
            .client
            .post(format!("{}/v1/messages", self.api_base))
            .bearer_auth(access_token)
            .headers(self.kimi_headers())
            .json(payload);

        let request = (self.request_builder)(builder)
            .map_err(|e| ProviderError::ExecutionError(e.to_string()))?;
        oi_kit_providers::http_status::send_bounded(
            request,
            StdDuration::from_secs(DEFAULT_PROVIDER_TIMEOUT_SECS),
        )
        .await
    }
}

fn kimi_refresh_error(error: anyhow::Error) -> ProviderError {
    let refresh_error = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<DeviceFlowTokenRefreshError>());
    let status = refresh_error.map(|error| error.status).or_else(|| {
        error
            .chain()
            .find_map(|cause| cause.downcast_ref::<reqwest::Error>())
            .and_then(reqwest::Error::status)
    });
    let details = match status {
        Some(status) => format!("kimicode token refresh failed ({status})"),
        None => "kimicode token refresh failed".to_string(),
    };

    if refresh_error.is_some_and(|error| error.invalid_grant) {
        return ProviderError::Authentication(details);
    }

    match status {
        Some(reqwest::StatusCode::TOO_MANY_REQUESTS) => ProviderError::RateLimitExceeded {
            details,
            retry_delay: None,
        },
        Some(status) if status.is_server_error() => ProviderError::ServerError(details),
        Some(_) => ProviderError::RequestFailed(details),
        _ => ProviderError::RequestFailed(details),
    }
}

// ── ProviderDef ───────────────────────────────────────────────────────────────

impl oi_kit_providers::base::ProviderDescriptor for KimiCodeProvider {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::new(
            KIMI_CODE_PROVIDER_NAME,
            "Kimi Code",
            "Kimi Code AI models optimized for coding tasks",
            KIMI_CODE_DEFAULT_MODEL,
            KIMI_CODE_KNOWN_MODELS.to_vec(),
            KIMI_CODE_DOC_URL,
            vec![ConfigKey::new_oauth_device_code(
                "KIMI_CODE_TOKEN",
                true,
                true,
                None,
                false,
            )],
        )
        .with_setup_steps(vec![
            "Run `goose configure` and select 'Kimi Code'",
            "A browser window will open — log in to kimi.com and enter the displayed code",
            "Once authorized, Goose will save your token automatically",
        ])
    }
}

impl ProviderDef for KimiCodeProvider {
    type Provider = Self;

    fn from_env(
        _extensions: Vec<crate::config::ExtensionConfig>,
        tls_config: Option<crate::providers::api_client::TlsConfig>,
    ) -> BoxFuture<'static, Result<Self::Provider>> {
        Box::pin(Self::from_env(tls_config))
    }
}

// ── Provider trait ────────────────────────────────────────────────────────────

#[async_trait]
impl Provider for KimiCodeProvider {
    fn get_name(&self) -> &str {
        &self.name
    }

    async fn stream(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        let mut payload = create_request(
            KIMI_CODE_PROVIDER_NAME,
            model_config,
            system,
            messages,
            tools,
            AnthropicFormatOptions::default(),
        )
        .map_err(|e| ProviderError::RequestFailed(e.to_string()))?;
        payload
            .as_object_mut()
            .unwrap()
            .insert("stream".to_string(), Value::Bool(true));

        let mut log = start_log(model_config, &payload)
            .map_err(|e| ProviderError::RequestFailed(e.to_string()))?;

        let response = self
            .with_retry(|| async {
                let resp = self.post(&payload).await?;
                handle_status(resp).await
            })
            .await
            .inspect_err(|_| {
                let _ = log.request_failed();
            })?;

        let stream = response.bytes_stream().map_err(io::Error::other);

        Ok(Box::pin(try_stream! {
            let stream_reader = StreamReader::new(stream);
            let framed = tokio_util::codec::FramedRead::new(
                stream_reader,
                tokio_util::codec::LinesCodec::new(),
            )
            .map_err(anyhow::Error::from);

            let message_stream = response_to_streaming_message(framed);
            pin!(message_stream);
            while let Some(message) = futures::StreamExt::next(&mut message_stream).await {
                let (message, usage) = message.map_err(ProviderError::from_stream_error)?;
                log.write(&message, usage.as_ref().map(|f| f.usage).as_ref())?;
                yield (message, usage);
            }
        }))
    }

    async fn fetch_supported_models(&self) -> Result<Vec<String>, ProviderError> {
        #[derive(Deserialize)]
        struct ModelEntry {
            id: String,
        }
        #[derive(Deserialize)]
        struct ModelsResp {
            data: Vec<ModelEntry>,
        }

        let access_token = self.get_access_token().await?;

        let resp = self
            .client
            .get(format!("{}/v1/models", self.api_base))
            .timeout(StdDuration::from_secs(DEFAULT_PROVIDER_TIMEOUT_SECS))
            .bearer_auth(access_token)
            .headers(self.kimi_headers())
            .send()
            .await
            .map_err(|e| ProviderError::RequestFailed(e.to_string()))?;
        let resp = handle_status(resp).await?;

        let parsed: ModelsResp = read_json_response(resp).await.map_err(|_| {
            ProviderError::RequestFailed("Kimi models response is invalid".to_string())
        })?;
        let mut models: Vec<String> = parsed.data.into_iter().map(|m| m.id).collect();
        models.sort();
        Ok(models)
    }

    async fn configure_oauth(&self) -> Result<(), ProviderError> {
        match self.ensure_token().await {
            Ok(_) => {}
            Err(ProviderError::NotConfigured | ProviderError::Authentication(_)) => {
                let token = self.device_flow_login().await.map_err(|e| {
                    ProviderError::Authentication(format!("OAuth flow failed: {}", e))
                })?;
                self.token_cache.save(&token).await.map_err(|e| {
                    ProviderError::Authentication(format!("Failed to save OAuth token: {}", e))
                })?;
                *self.cached_token.lock().await = Some(token);
            }
            Err(error) => return Err(error),
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use oi_kit_providers::base::ProviderDescriptor as _;
    use serde_json::json;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_provider(server_uri: &str, device_id: &str) -> KimiCodeProvider {
        KimiCodeProvider {
            client: Client::new(),
            oauth_client: Client::new(),
            token_cache: TokenCache {
                path: std::env::temp_dir()
                    .join(format!("goose-kimicode-test-{}.json", Uuid::new_v4())),
            },
            cached_token: tokio::sync::Mutex::new(None),
            device_id: device_id.to_string(),
            auth_host: server_uri.to_string(),
            api_base: server_uri.to_string(),
            name: KIMI_CODE_PROVIDER_NAME.to_string(),
            request_builder: std::sync::Arc::new(Ok),
        }
    }

    // ── KimiToken serde ───────────────────────────────────────────────────────

    #[test]
    fn kimi_token_roundtrip() {
        let token = KimiToken {
            access_token: "acc_test".to_string(),
            refresh_token: "ref_test".to_string(),
            expires_at: Utc::now() + Duration::seconds(3600),
        };
        let json = serde_json::to_string(&token).expect("serialize");
        let decoded: KimiToken = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.access_token, token.access_token);
        assert_eq!(decoded.refresh_token, token.refresh_token);
        assert_eq!(decoded.expires_at.timestamp(), token.expires_at.timestamp());
    }

    #[test]
    fn kimi_token_debug_redacts_credentials() {
        let token = KimiToken {
            access_token: "access-secret".to_string(),
            refresh_token: "refresh-secret".to_string(),
            expires_at: Utc::now() + Duration::seconds(3600),
        };
        let debug = format!("{token:?}");
        assert!(!debug.contains("access-secret"));
        assert!(!debug.contains("refresh-secret"));
    }

    #[tokio::test]
    async fn corrupt_token_cache_is_not_treated_as_signed_out() {
        let directory = tempfile::tempdir().unwrap();
        let mut provider = test_provider("http://localhost", "abc");
        provider.token_cache.path = directory.path().join("token.json");
        write_private_file(&provider.token_cache.path, "{}").unwrap();

        let error = provider.ensure_token().await.unwrap_err();
        assert!(matches!(error, ProviderError::ExecutionError(_)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn token_cache_replaces_loose_file_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token.json");
        tokio::fs::write(&path, "{}").await.unwrap();
        tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .await
            .unwrap();
        let cache = TokenCache { path: path.clone() };
        cache
            .save(&KimiToken {
                access_token: "access".to_string(),
                refresh_token: "refresh".to_string(),
                expires_at: Utc::now() + Duration::seconds(3600),
            })
            .await
            .unwrap();

        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // ── Headers ───────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn kimi_headers_contains_required_fields() {
        let provider = test_provider("http://localhost", "testdeviceid");
        let headers = provider.kimi_headers();
        assert_eq!(
            headers.get("X-Msh-Platform").and_then(|v| v.to_str().ok()),
            Some(KIMI_MSH_PLATFORM)
        );
        assert_eq!(
            headers.get("X-Msh-Version").and_then(|v| v.to_str().ok()),
            Some(KIMI_MSH_VERSION)
        );
        assert_eq!(
            headers.get("X-Msh-Device-Id").and_then(|v| v.to_str().ok()),
            Some("testdeviceid")
        );
    }

    #[tokio::test]
    async fn kimi_headers_skips_invalid_device_id_without_panic() {
        // U+0000 is an invalid header byte; must not panic.
        let provider = test_provider("http://localhost", "bad\u{0000}id");
        let headers = provider.kimi_headers();
        assert!(headers.get("X-Msh-Device-Id").is_none());
        assert!(headers.contains_key("X-Msh-Platform"));
    }

    #[test]
    fn validates_device_id_rejects_invalid_bytes() {
        assert!(KimiCodeProvider::is_valid_device_id("abc123"));
        assert!(!KimiCodeProvider::is_valid_device_id(""));
        assert!(!KimiCodeProvider::is_valid_device_id("bad\u{0000}id"));
        assert!(!KimiCodeProvider::is_valid_device_id("bad\nid"));
    }

    // ── Metadata ──────────────────────────────────────────────────────────────

    #[test]
    fn metadata_has_oauth_device_code_key() {
        let meta = KimiCodeProvider::metadata();
        let key = meta
            .config_keys
            .iter()
            .find(|k| k.name == "KIMI_CODE_TOKEN")
            .expect("KIMI_CODE_TOKEN config key should exist");
        assert!(key.oauth_flow, "should be an OAuth flow key");
        assert!(key.device_code_flow, "should use device code flow");
        assert!(key.secret, "token should be stored securely");
    }

    #[test]
    fn metadata_has_setup_steps() {
        let meta = KimiCodeProvider::metadata();
        assert!(
            !meta.setup_steps.is_empty(),
            "setup_steps should be populated"
        );
    }

    // ── Refresh / poll behavior ──────────────────────────────────────────────

    #[tokio::test]
    async fn use_or_refresh_returns_fresh_token_without_calling_endpoint() {
        let server = MockServer::start().await;
        // Refusing all requests proves no network call was made.
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        let fresh = KimiToken {
            access_token: "acc".to_string(),
            refresh_token: "ref".to_string(),
            expires_at: Utc::now() + Duration::seconds(REFRESH_THRESHOLD_SECS + 600),
        };

        let usable = provider.use_or_refresh(fresh.clone()).await.unwrap();
        assert_eq!(usable.access_token, "acc");
    }

    #[tokio::test]
    async fn use_or_refresh_falls_back_to_existing_token_when_refresh_fails() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/oauth/token"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        // Inside refresh threshold but not yet expired.
        let near_stale = KimiToken {
            access_token: "still_good".to_string(),
            refresh_token: "ref".to_string(),
            expires_at: Utc::now() + Duration::seconds(60),
        };

        let usable = provider.use_or_refresh(near_stale).await.unwrap();
        assert_eq!(usable.access_token, "still_good");
    }

    #[tokio::test]
    async fn use_or_refresh_preserves_transient_error_for_expired_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/oauth/token"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        let expired = KimiToken {
            access_token: "expired".to_string(),
            refresh_token: "ref".to_string(),
            expires_at: Utc::now() - Duration::seconds(1),
        };

        let error = provider.use_or_refresh(expired).await.unwrap_err();

        assert!(
            matches!(error, ProviderError::ServerError(_)),
            "expected ServerError, got {error:?}"
        );
    }

    #[tokio::test]
    async fn use_or_refresh_only_authenticates_for_invalid_grant() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/oauth/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": "invalid_grant",
            })))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        let expired = KimiToken {
            access_token: "expired".to_string(),
            refresh_token: "rejected".to_string(),
            expires_at: Utc::now() - Duration::seconds(1),
        };

        let error = provider.use_or_refresh(expired).await.unwrap_err();

        assert!(matches!(error, ProviderError::Authentication(_)));
    }

    #[tokio::test]
    async fn use_or_refresh_does_not_authenticate_for_invalid_client() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/oauth/token"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "error": "invalid_client",
            })))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        let expired = KimiToken {
            access_token: "expired".to_string(),
            refresh_token: "still-valid".to_string(),
            expires_at: Utc::now() - Duration::seconds(1),
        };

        let error = provider.use_or_refresh(expired).await.unwrap_err();

        assert!(matches!(error, ProviderError::RequestFailed(_)));
    }

    #[tokio::test]
    async fn use_or_refresh_does_not_authenticate_for_proxy_rejection() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/oauth/token"))
            .respond_with(ResponseTemplate::new(403).set_body_string("request rejected by proxy"))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        let expired = KimiToken {
            access_token: "expired".to_string(),
            refresh_token: "still-valid".to_string(),
            expires_at: Utc::now() - Duration::seconds(1),
        };

        let error = provider.use_or_refresh(expired).await.unwrap_err();

        assert!(matches!(error, ProviderError::RequestFailed(_)));
    }

    #[tokio::test]
    async fn use_or_refresh_returns_new_token_on_successful_refresh() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "new_access",
                "refresh_token": "new_refresh",
                "expires_in": 3600,
            })))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        let near_stale = KimiToken {
            access_token: "old".to_string(),
            refresh_token: "old_refresh".to_string(),
            expires_at: Utc::now() + Duration::seconds(60),
        };

        let usable = provider.use_or_refresh(near_stale).await.unwrap();
        assert_eq!(usable.access_token, "new_access");
        assert_eq!(usable.refresh_token, "new_refresh");
    }

    #[tokio::test]
    async fn use_or_refresh_reloads_token_rotated_by_another_provider() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/oauth/token"))
            .and(body_string_contains("refresh_token=old_refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "new_access",
                "refresh_token": "new_refresh",
                "expires_in": 3600,
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/oauth/token"))
            .and(body_string_contains("refresh_token=old_refresh"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": "invalid_grant",
            })))
            .mount(&server)
            .await;

        let first = test_provider(&server.uri(), "first");
        let mut second = test_provider(&server.uri(), "second");
        second.token_cache.path = first.token_cache.path.clone();
        let expired = KimiToken {
            access_token: "old_access".to_string(),
            refresh_token: "old_refresh".to_string(),
            expires_at: Utc::now() - Duration::seconds(1),
        };

        let refreshed = first.use_or_refresh(expired.clone()).await.unwrap();
        let reloaded = second.use_or_refresh(expired).await.unwrap();

        assert_eq!(refreshed.access_token, "new_access");
        assert_eq!(reloaded, refreshed);
    }

    // NOTE: RFC 8628 polling behavior (authorization_pending, slow_down, missing
    // refresh_token, HTTP errors during polling) is covered by
    // `providers::oauth_device_flow` tests. Tests here focus on Kimi-specific
    // integration — token cache, refresh-fallback when server omits refresh_token.

    #[tokio::test]
    async fn use_or_refresh_preserves_refresh_token_when_server_omits_it() {
        // RFC 6749 §6: if the refresh response omits `refresh_token`, the
        // client should keep reusing the prior one.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "new_access",
                "expires_in": 3600,
            })))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        let near_stale = KimiToken {
            access_token: "old".to_string(),
            refresh_token: "original_refresh".to_string(),
            expires_at: Utc::now() + Duration::seconds(60),
        };

        let usable = provider.use_or_refresh(near_stale).await.unwrap();
        assert_eq!(usable.access_token, "new_access");
        assert_eq!(usable.refresh_token, "original_refresh");
    }

    // ── fetch_supported_models ────────────────────────────────────────────────

    async fn seed_fresh_token(provider: &KimiCodeProvider) {
        *provider.cached_token.lock().await = Some(KimiToken {
            access_token: "fresh-access".to_string(),
            refresh_token: "fresh-refresh".to_string(),
            expires_at: Utc::now() + Duration::seconds(3600),
        });
    }

    #[tokio::test]
    async fn fetch_supported_models_returns_server_catalogue() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {"id": "kimi-for-coding"},
                    {"id": "future-model"}
                ],
                "object": "list",
            })))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        seed_fresh_token(&provider).await;

        let models = provider.fetch_supported_models().await.unwrap();
        // Results are sorted alphabetically, matching peer providers.
        assert_eq!(
            models,
            vec!["future-model".to_string(), "kimi-for-coding".to_string()]
        );
    }

    #[tokio::test]
    async fn fetch_supported_models_propagates_server_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let provider = test_provider(&server.uri(), "abc");
        seed_fresh_token(&provider).await;

        let err = provider.fetch_supported_models().await.unwrap_err();
        assert!(
            matches!(err, ProviderError::ServerError(_)),
            "expected ServerError, got {:?}",
            err
        );
    }

    #[tokio::test]
    async fn fetch_supported_models_does_not_authenticate_when_unconfigured() {
        let server = MockServer::start().await;
        let provider = test_provider(&server.uri(), "abc");

        let err = provider.fetch_supported_models().await.unwrap_err();

        assert_eq!(err, ProviderError::NotConfigured);
        assert!(server.received_requests().await.unwrap().is_empty());
    }
}
