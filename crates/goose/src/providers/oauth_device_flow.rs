//! Shared OAuth 2.0 Device Authorization Grant (RFC 8628) helper.
//!
//! Used by providers that authenticate via device-code flow (kimicode,
//! githubcopilot). Handles the authorization request, user-interaction UI,
//! polling loop with RFC 8628 `authorization_pending` / `slow_down` semantics,
//! and optional `refresh_token` grant (RFC 6749 §6).

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Duration, Utc};
use reqwest::header::HeaderMap;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use super::oauth_transport::{
    parse_bounded_json, read_bounded_json_body, validate_endpoint, validate_oauth_credential,
};

tokio::task_local! {
    /// When set, called instead of the default CLI announce when a device code
    /// is obtained. Args: (user_code, verification_uri, expires_in_secs).
    /// Set by the ACP server to forward the code to the desktop UI.
    static DEVICE_CODE_ANNOUNCE: Box<dyn Fn(String, String, u64) + Send + Sync>;
}

pub async fn with_device_code_announce<F, T>(
    announce: Box<dyn Fn(String, String, u64) + Send + Sync>,
    fut: F,
) -> T
where
    F: std::future::Future<Output = T>,
{
    DEVICE_CODE_ANNOUNCE.scope(announce, fut).await
}

/// Fallback poll interval when the server omits `interval` (RFC 8628 §3.2).
const DEFAULT_POLL_INTERVAL_SECS: u64 = 5;

/// Fallback device-code window when the server omits `expires_in` (RFC 8628 §3.2).
const DEFAULT_DEVICE_CODE_LIFETIME_SECS: u64 = 300;

/// Extra seconds added to the poll interval after an RFC 8628 `slow_down`.
const SLOW_DOWN_BACKOFF_SECS: u64 = 5;

/// How a provider expects the device-authorization and token request bodies to
/// be encoded. RFC 8628 §3.1 specifies `application/x-www-form-urlencoded`, but
/// GitHub accepts JSON when `Accept: application/json` is set.
#[derive(Debug, Clone, Copy)]
pub enum RequestEncoding {
    Form,
    Json,
}

/// Connection details for a provider's device flow.
#[derive(Clone)]
pub struct DeviceFlowConfig<'a> {
    /// `device_authorization_endpoint` (RFC 8628 §3.1).
    /// `None` when only the refresh grant is needed.
    pub device_auth_url: Option<&'a str>,
    /// `token_endpoint` used for both device-code polling and refresh grants.
    pub token_url: &'a str,
    /// Public OAuth client identifier.
    pub client_id: &'a str,
    /// Space-separated scope string, or `None` to omit the parameter.
    pub scopes: Option<&'a str>,
    /// Provider-specific headers (user-agent, platform markers, `Accept`, etc.).
    pub extra_headers: HeaderMap,
    /// Body encoding for device-auth, polling, and refresh requests.
    pub encoding: RequestEncoding,
}

impl std::fmt::Debug for DeviceFlowConfig<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceFlowConfig")
            .field("device_auth_url", &"[REDACTED]")
            .field("token_url", &"[REDACTED]")
            .field("client_id", &"[REDACTED]")
            .field("scopes", &"[REDACTED]")
            .field("extra_headers", &"[REDACTED]")
            .field("encoding", &self.encoding)
            .finish()
    }
}

/// Fields returned by `/device_authorization` (RFC 8628 §3.2).
#[derive(Clone, Deserialize)]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    /// Pre-populated URI with user_code embedded, used when the provider
    /// supports it (e.g. Kimi). Fall back to `verification_uri` otherwise.
    pub verification_uri_complete: Option<String>,
    pub interval: Option<u64>,
    pub expires_in: Option<u64>,
}

impl std::fmt::Debug for DeviceCodeResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceCodeResponse")
            .field("device_code", &"[REDACTED]")
            .field("user_code", &"[REDACTED]")
            .field("verification_uri", &"[REDACTED]")
            .field(
                "verification_uri_complete",
                &self
                    .verification_uri_complete
                    .as_ref()
                    .map(|_| "[REDACTED]"),
            )
            .field("interval", &self.interval)
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

impl DeviceCodeResponse {
    /// URI the user should visit. Prefers the `_complete` form when present.
    pub fn verification_url(&self) -> &str {
        self.verification_uri_complete
            .as_deref()
            .unwrap_or(&self.verification_uri)
    }
}

/// Access + optional refresh credentials from a device-code exchange.
#[derive(Clone)]
pub struct DeviceFlowTokens {
    pub access_token: String,
    /// Some providers (GitHub Copilot) do not issue a refresh token.
    pub refresh_token: Option<String>,
    /// Derived from `expires_in` on the token response. `None` when the server
    /// omits it (RFC 6749 §5.1 permits that).
    pub expires_at: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for DeviceFlowTokens {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceFlowTokens")
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("token refresh failed ({status})")]
pub struct DeviceFlowTokenRefreshError {
    pub status: reqwest::StatusCode,
    pub invalid_grant: bool,
}

// ── Public entry points ──────────────────────────────────────────────────────

/// Request a device code from the authorization server.
pub async fn request_device_code(
    client: &Client,
    cfg: &DeviceFlowConfig<'_>,
) -> Result<DeviceCodeResponse> {
    #[derive(Serialize)]
    struct DeviceAuthReq<'a> {
        client_id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        scope: Option<&'a str>,
    }

    let body = DeviceAuthReq {
        client_id: cfg.client_id,
        scope: cfg.scopes,
    };

    let url = cfg
        .device_auth_url
        .ok_or_else(|| anyhow!("device_auth_url is required for device code request"))?;
    let response = send_request(client, cfg, url, &body)
        .await
        .context("failed to request device authorization")?;
    let (status, response) = parse_bounded_json::<DeviceCodeResponse>(response)
        .await
        .context("failed to parse device authorization response")?;
    anyhow::ensure!(
        status.is_success(),
        "device authorization request failed ({status})"
    );
    Ok(response)
}

/// Poll the token endpoint until the user authorizes (or the device code expires).
/// Implements RFC 8628 §3.5 — handles `authorization_pending` and `slow_down`.
pub async fn poll_for_tokens(
    client: &Client,
    cfg: &DeviceFlowConfig<'_>,
    device_code: &str,
    interval_secs: u64,
    expires_in_secs: u64,
) -> Result<DeviceFlowTokens> {
    #[derive(Serialize)]
    struct PollReq<'a> {
        client_id: &'a str,
        device_code: &'a str,
        grant_type: &'static str,
    }

    let req = PollReq {
        client_id: cfg.client_id,
        device_code,
        grant_type: "urn:ietf:params:oauth:grant-type:device_code",
    };

    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(expires_in_secs);
    let mut effective_interval = interval_secs;

    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow!("timed out waiting for user authorization"));
        }
        tokio::time::sleep(tokio::time::Duration::from_secs(effective_interval)).await;

        let response = send_request(client, cfg, cfg.token_url, &req)
            .await
            .context("failed to poll for token")?;

        // RFC 8628 §3.5 returns pending/slow_down as 4xx with a JSON error
        // payload, so don't `error_for_status()` before parsing. If the body
        // is unparseable AND the status is non-2xx, surface the HTTP status.
        match parse_token_response(response).await? {
            TokenPollOutcome::Issued(tokens) => return Ok(tokens),
            TokenPollOutcome::Pending => {
                tracing::debug!("authorization pending, continuing to poll");
            }
            TokenPollOutcome::SlowDown => {
                tracing::debug!("slow_down received, increasing poll interval");
                effective_interval += SLOW_DOWN_BACKOFF_SECS;
            }
            TokenPollOutcome::Failed(err) => {
                return Err(anyhow!("authorization failed: {}", err));
            }
        }
    }
}

/// High-level flow: request a device code, print user-facing instructions,
/// open the browser, and poll until tokens are issued.
pub async fn run_device_flow(
    client: &Client,
    cfg: &DeviceFlowConfig<'_>,
) -> Result<DeviceFlowTokens> {
    let device = request_device_code(client, cfg).await?;
    announce_user_action(&device);

    let interval = device.interval.unwrap_or(DEFAULT_POLL_INTERVAL_SECS);
    let expires_in = device
        .expires_in
        .unwrap_or(DEFAULT_DEVICE_CODE_LIFETIME_SECS);

    poll_for_tokens(client, cfg, &device.device_code, interval, expires_in).await
}

/// Exchange a refresh token for a new access token (RFC 6749 §6).
pub async fn refresh_device_flow_token(
    client: &Client,
    cfg: &DeviceFlowConfig<'_>,
    refresh_token: &str,
) -> Result<DeviceFlowTokens> {
    #[derive(Serialize)]
    struct RefreshReq<'a> {
        client_id: &'a str,
        grant_type: &'static str,
        refresh_token: &'a str,
    }

    let req = RefreshReq {
        client_id: cfg.client_id,
        grant_type: "refresh_token",
        refresh_token,
    };

    let response = send_request(client, cfg, cfg.token_url, &req)
        .await
        .context("failed to refresh token")?;
    let status = response.status();
    let bytes = match read_bounded_json_body(response).await {
        Ok((_, bytes)) => bytes,
        Err(_) if !status.is_success() => {
            return Err(anyhow::Error::new(DeviceFlowTokenRefreshError {
                status,
                invalid_grant: false,
            }));
        }
        Err(error) => return Err(error).context("failed to read token refresh response"),
    };
    let raw = serde_json::from_slice::<TokenResponseBody>(&bytes);

    if !status.is_success() {
        let invalid_grant =
            raw.ok().and_then(|body| body.error).as_deref() == Some("invalid_grant");
        return Err(anyhow::Error::new(DeviceFlowTokenRefreshError {
            status,
            invalid_grant,
        }));
    }

    let raw = raw.context("failed to parse token refresh response")?;

    let access_token = raw
        .access_token
        .ok_or_else(|| anyhow!("refresh response missing access_token"))?;
    validated_device_flow_tokens(access_token, raw.refresh_token, raw.expires_in)
}

fn validated_device_flow_tokens(
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
) -> Result<DeviceFlowTokens> {
    validate_oauth_credential(&access_token)?;
    if let Some(refresh_token) = refresh_token.as_deref() {
        validate_oauth_credential(refresh_token)?;
    }
    if let Some(expires_in) = expires_in {
        anyhow::ensure!(
            (1..=86_400).contains(&expires_in),
            "OAuth credential lifetime is invalid"
        );
    }
    Ok(DeviceFlowTokens {
        access_token,
        refresh_token,
        expires_at: expires_in.map(|secs| Utc::now() + Duration::seconds(secs)),
    })
}

// ── Internals ────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct TokenResponseBody {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    error: Option<String>,
}

impl std::fmt::Debug for TokenResponseBody {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TokenResponseBody")
            .field(
                "access_token",
                &self.access_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_in", &self.expires_in)
            .field("error", &self.error.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

enum TokenPollOutcome {
    Issued(DeviceFlowTokens),
    Pending,
    SlowDown,
    Failed(String),
}

async fn parse_token_response(response: reqwest::Response) -> Result<TokenPollOutcome> {
    let status = response.status();
    let bytes = match read_bounded_json_body(response).await {
        Ok((_, bytes)) => bytes,
        Err(_) if !status.is_success() => {
            return Err(anyhow!("token poll request failed ({status})"));
        }
        Err(error) => return Err(error).context("failed to read token poll response"),
    };

    let body: TokenResponseBody = match serde_json::from_slice(&bytes) {
        Ok(p) => p,
        Err(e) => {
            if !status.is_success() {
                return Err(anyhow!("token poll request failed ({status})"));
            }
            return Err(anyhow::Error::new(e).context("failed to parse token poll response"));
        }
    };

    if let Some(access_token) = body.access_token {
        return Ok(TokenPollOutcome::Issued(validated_device_flow_tokens(
            access_token,
            body.refresh_token,
            body.expires_in,
        )?));
    }

    Ok(match body.error.as_deref() {
        Some("authorization_pending") => TokenPollOutcome::Pending,
        Some("slow_down") => TokenPollOutcome::SlowDown,
        Some(err) => TokenPollOutcome::Failed(err.to_string()),
        None => TokenPollOutcome::Failed(
            "unexpected token response: no access_token and no error code".to_string(),
        ),
    })
}

async fn send_request<T: Serialize + ?Sized>(
    client: &Client,
    cfg: &DeviceFlowConfig<'_>,
    url: &str,
    body: &T,
) -> Result<reqwest::Response> {
    let url = validate_endpoint(url)?;
    let builder = client
        .post(url)
        .timeout(std::time::Duration::from_secs(
            super::base::DEFAULT_PROVIDER_TIMEOUT_SECS,
        ))
        .headers(cfg.extra_headers.clone());
    let builder = match cfg.encoding {
        RequestEncoding::Form => builder.form(body),
        RequestEncoding::Json => builder.json(body),
    };
    Ok(builder.send().await?)
}

fn announce_user_action(device: &DeviceCodeResponse) {
    let verify_url = device.verification_url().to_string();

    if DEVICE_CODE_ANNOUNCE
        .try_with(|f| {
            let expires_in = device
                .expires_in
                .unwrap_or(DEFAULT_DEVICE_CODE_LIFETIME_SECS);
            f(device.user_code.clone(), verify_url.clone(), expires_in)
        })
        .is_ok()
    {
        return;
    }

    let copied = arboard::Clipboard::new()
        .ok()
        .and_then(|mut cb| cb.set_text(&device.user_code).ok())
        .is_some();
    if webbrowser::open(&verify_url).is_err() {
        tracing::warn!("Failed to open OAuth browser");
    }
    // stderr keeps stdout clean for CLI workflows parsing provider output.
    let clipboard_hint = if copied { " (copied to clipboard)" } else { "" };
    eprintln!(
        "Please visit {} and enter code {}{}",
        verify_url, device.user_code, clipboard_hint
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn make_cfg<'a>(device_auth_url: Option<&'a str>, token_url: &'a str) -> DeviceFlowConfig<'a> {
        DeviceFlowConfig {
            device_auth_url,
            token_url,
            client_id: "test-client",
            scopes: None,
            extra_headers: HeaderMap::new(),
            encoding: RequestEncoding::Form,
        }
    }

    #[test]
    fn oauth_debug_redacts_credentials_and_provider_data() {
        let mut cfg = make_cfg(
            Some("https://issuer.example/device?secret=device-url-secret"),
            "https://issuer.example/token?secret=token-url-secret",
        );
        cfg.client_id = "client-id-secret";
        cfg.scopes = Some("scope-secret");
        cfg.extra_headers.insert(
            "x-provider-secret",
            reqwest::header::HeaderValue::from_static("header-secret"),
        );
        let device = DeviceCodeResponse {
            device_code: "device-code-secret".to_string(),
            user_code: "user-code-secret".to_string(),
            verification_uri: "https://verify.example/user-code-secret".to_string(),
            verification_uri_complete: Some(
                "https://verify.example/complete?code=user-code-secret".to_string(),
            ),
            interval: Some(5),
            expires_in: Some(300),
        };
        let tokens = DeviceFlowTokens {
            access_token: "access-token-secret".to_string(),
            refresh_token: Some("refresh-token-secret".to_string()),
            expires_at: None,
        };
        let response = TokenResponseBody {
            access_token: Some("response-access-secret".to_string()),
            refresh_token: Some("response-refresh-secret".to_string()),
            expires_in: Some(900),
            error: Some("provider-error-secret".to_string()),
        };

        let debug = format!("{cfg:?} {device:?} {tokens:?} {response:?}");
        for secret in [
            "device-url-secret",
            "token-url-secret",
            "client-id-secret",
            "scope-secret",
            "header-secret",
            "device-code-secret",
            "user-code-secret",
            "access-token-secret",
            "refresh-token-secret",
            "response-access-secret",
            "response-refresh-secret",
            "provider-error-secret",
        ] {
            assert!(!debug.contains(secret), "debug output exposed {secret}");
        }
        assert!(debug.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn poll_returns_issued_tokens_when_server_responds_immediately() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "the_token",
                "refresh_token": "the_refresh",
                "expires_in": 1800,
            })))
            .mount(&server)
            .await;

        let token_url = format!("{}/token", server.uri());
        let cfg = make_cfg(None, &token_url);

        let client = Client::new();
        let tokens = poll_for_tokens(&client, &cfg, "device-abc", 0, 30)
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "the_token");
        assert_eq!(tokens.refresh_token.as_deref(), Some("the_refresh"));
        assert!(tokens.expires_at.is_some());
    }

    #[tokio::test]
    async fn poll_handles_authorization_pending_then_success() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": "authorization_pending",
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "issued",
                "expires_in": 900,
            })))
            .mount(&server)
            .await;

        let token_url = format!("{}/token", server.uri());
        let cfg = make_cfg(None, &token_url);

        let client = Client::new();
        let tokens = poll_for_tokens(&client, &cfg, "device-abc", 0, 30)
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "issued");
        assert!(tokens.refresh_token.is_none());
    }

    #[tokio::test]
    async fn poll_handles_slow_down_then_success() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": "slow_down",
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "issued",
                "expires_in": 900,
            })))
            .mount(&server)
            .await;

        let token_url = format!("{}/token", server.uri());
        let cfg = make_cfg(None, &token_url);

        let client = Client::new();
        let tokens = poll_for_tokens(&client, &cfg, "device-abc", 0, 30)
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "issued");
    }

    #[tokio::test]
    async fn poll_times_out_when_user_never_authorizes() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": "authorization_pending",
            })))
            .mount(&server)
            .await;

        let token_url = format!("{}/token", server.uri());
        let cfg = make_cfg(None, &token_url);

        let client = Client::new();
        let err = poll_for_tokens(&client, &cfg, "device-abc", 0, 0)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("timed out"), "got: {}", err);
    }

    #[tokio::test]
    async fn poll_surfaces_http_status_on_unparseable_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(502).set_body_string("Bad Gateway"))
            .mount(&server)
            .await;

        let token_url = format!("{}/token", server.uri());
        let cfg = make_cfg(None, &token_url);

        let client = Client::new();
        let err = poll_for_tokens(&client, &cfg, "device-abc", 0, 5)
            .await
            .unwrap_err();
        let msg = format!("{:#}", err);
        assert!(msg.contains("502"), "expected status in error: {}", msg);
        assert!(msg.contains("Bad Gateway"), "expected body: {}", msg);
    }

    #[tokio::test]
    async fn poll_surfaces_server_error_message() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": "access_denied",
            })))
            .mount(&server)
            .await;

        let token_url = format!("{}/token", server.uri());
        let cfg = make_cfg(None, &token_url);

        let client = Client::new();
        let err = poll_for_tokens(&client, &cfg, "device-abc", 0, 5)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("access_denied"), "got: {}", err);
    }

    #[tokio::test]
    async fn request_device_code_parses_complete_response() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/device_authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "device_code": "dc",
                "user_code": "UC-1",
                "verification_uri": "https://example.com/activate",
                "verification_uri_complete": "https://example.com/activate?user_code=UC-1",
                "interval": 3,
                "expires_in": 600,
            })))
            .mount(&server)
            .await;

        let device_url = format!("{}/device_authorization", server.uri());
        let cfg = make_cfg(Some(&device_url), "");

        let client = Client::new();
        let resp = request_device_code(&client, &cfg).await.unwrap();
        assert_eq!(resp.device_code, "dc");
        assert_eq!(resp.user_code, "UC-1");
        assert_eq!(
            resp.verification_url(),
            "https://example.com/activate?user_code=UC-1"
        );
        assert_eq!(resp.interval, Some(3));
    }

    #[tokio::test]
    async fn refresh_token_returns_new_credentials() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "new_access",
                "refresh_token": "new_refresh",
                "expires_in": 3600,
            })))
            .mount(&server)
            .await;

        let token_url = format!("{}/token", server.uri());
        let cfg = make_cfg(None, &token_url);

        let client = Client::new();
        let tokens = refresh_device_flow_token(&client, &cfg, "old_refresh")
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "new_access");
        assert_eq!(tokens.refresh_token.as_deref(), Some("new_refresh"));
    }

    #[tokio::test]
    async fn refresh_token_allows_server_to_omit_refresh_token() {
        // RFC 6749 §6: server MAY omit refresh_token; caller should reuse prior.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "new_access",
                "expires_in": 3600,
            })))
            .mount(&server)
            .await;

        let token_url = format!("{}/token", server.uri());
        let cfg = make_cfg(None, &token_url);

        let client = Client::new();
        let tokens = refresh_device_flow_token(&client, &cfg, "old_refresh")
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "new_access");
        assert!(tokens.refresh_token.is_none());
    }
}
