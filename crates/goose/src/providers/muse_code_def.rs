use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use futures::future::BoxFuture;
use oi_kit_providers::anthropic::{
    AnthropicFormatOptions, AnthropicProvider, AnthropicProviderBuilder, ANTHROPIC_API_VERSION,
};
use oi_kit_providers::api_client::{ApiClient, AuthMethod, AuthProvider, TlsConfig};
use oi_kit_providers::base::{
    model_info_for_provider_model, ConfigKey, MessageStream, ModelInfo, Provider,
    ProviderDescriptor, ProviderMetadata,
};
use oi_kit_providers::errors::ProviderError;
use oi_kit_providers::model::ModelConfig;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, USER_AGENT};
use reqwest::Client;
use rmcp::model::Tool;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration as StdDuration;
use tokio::sync::Mutex as TokioMutex;

use crate::config::paths::Paths;
use crate::config::Config;
use crate::conversation::message::Message;
use crate::providers::base::ProviderDef;
use crate::providers::oauth_device_flow::{
    run_device_flow, DeviceFlowConfig, DeviceFlowTokens, RequestEncoding,
};
use crate::providers::oauth_transport::{
    client_for_endpoints, parse_bounded_json, validate_oauth_credential,
};
use crate::providers::private_file::{read_private_credential_file, write_private_file};

pub const MUSE_CODE_PROVIDER_NAME: &str = "muse_code";
pub const MUSE_CODE_API_HOST: &str = "https://api.meta.ai";
pub const MUSE_CODE_AUTH_HOST: &str = "https://auth.meta.com";
pub const MUSE_CODE_CLIENT_ID: &str = "1031625952748946";
const MUSE_CODE_DOC_URL: &str = "https://ai.developer.meta.com/docs/muse-code/subscriptions";
const MUSE_CODE_USER_AGENT: &str = "goose-muse-code";

const MUSE_CODE_KNOWN_MODELS: &[&str] = &[
    "muse-spark-1.3",
    "muse-spark-1.2",
    "muse-spark-1.1",
    "muse-spark-1.2-contributor",
    "muse-spark-1.3-contributor",
];

const REFRESH_THRESHOLD_SECS: i64 = 300;
/// Minted Model API keys are valid for about a day. The identity token is not
/// renewable: auth.meta.com does not issue a refresh_token and rejects
/// grant_type=refresh_token. Re-mint from the stored identity token instead.
const API_KEY_LIFETIME_SECS: i64 = 24 * 60 * 60;

static GLOBAL_MUSE_REFRESH_MUTEX: std::sync::OnceLock<TokioMutex<()>> = std::sync::OnceLock::new();

fn global_muse_refresh_mutex() -> &'static TokioMutex<()> {
    GLOBAL_MUSE_REFRESH_MUTEX.get_or_init(|| TokioMutex::new(()))
}

static MUSE_TOKEN_GENERATION: AtomicU64 = AtomicU64::new(0);

pub struct MuseCodeProviderDef;

pub struct MuseCodeProvider {
    inner: AnthropicProvider,
    auth: Arc<MuseCodeAuth>,
}

const TOKEN_CACHE_VERSION: u32 = 1;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct MuseToken {
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    api_key: String,
    expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for MuseToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MuseToken")
            .field("access_token", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .field("api_key", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

fn validate_muse_token(token: &MuseToken) -> Result<()> {
    anyhow::ensure!(
        !token.access_token.is_empty() || !token.api_key.is_empty(),
        "Muse credential is invalid"
    );
    for credential in [&token.access_token, &token.refresh_token, &token.api_key] {
        if !credential.is_empty() {
            validate_oauth_credential(credential)?;
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredMuseToken {
    version: u32,
    token: MuseToken,
}

#[derive(Deserialize)]
struct MintedKey {
    api_key: Option<String>,
}

impl std::fmt::Debug for MintedKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MintedKey")
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

#[derive(Clone)]
pub(crate) struct TokenCache {
    path: PathBuf,
}

impl std::fmt::Debug for TokenCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TokenCache")
            .field("path", &"[REDACTED]")
            .finish()
    }
}

struct MuseCodeAuth {
    cache: TokenCache,
    client: Client,
    api_host: String,
    auth_host: String,
    client_id: String,
}

struct SharedAuthProvider(Arc<MuseCodeAuth>);

fn known_models() -> Vec<ModelInfo> {
    MUSE_CODE_KNOWN_MODELS
        .iter()
        .map(|&name| model_info_for_provider_model(MUSE_CODE_PROVIDER_NAME, name))
        .collect()
}

fn tokens_to_muse(tokens: DeviceFlowTokens) -> MuseToken {
    MuseToken {
        access_token: tokens.access_token,
        refresh_token: String::new(),
        api_key: String::new(),
        expires_at: Utc::now(),
    }
}

fn minted_key_expiry() -> DateTime<Utc> {
    Utc::now() + Duration::seconds(API_KEY_LIFETIME_SECS)
}

fn mint_error(status: reqwest::StatusCode) -> ProviderError {
    let details = format!("key mint failed ({status})");
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return ProviderError::Authentication(format!(
            "Meta session expired ({status}). Sign in to Muse Code again."
        ));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return ProviderError::RateLimitExceeded {
            details,
            retry_delay: None,
        };
    }
    if status.is_server_error() {
        return ProviderError::ServerError(details);
    }
    ProviderError::RequestFailed(details)
}

fn join_url(host: &str, path: &str) -> String {
    format!("{}{}", host.trim_end_matches('/'), path)
}

pub(crate) fn has_configured_token() -> bool {
    TokenCache::new().has_token() || matches!(muse_cli_token(), Ok(Some(_)))
}

fn muse_cli_auth_path() -> Result<PathBuf> {
    if let Some(path) =
        crate::config::Config::global().get_optional_param::<String>("MUSE_AUTH_PATH")?
    {
        if !path.trim().is_empty() {
            return Ok(PathBuf::from(path));
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Ok(PathBuf::from(xdg).join("muse/auth.json"));
        }
    }
    dirs::home_dir()
        .map(|home| home.join(".config/muse/auth.json"))
        .ok_or_else(|| anyhow::anyhow!("Muse CLI credential path is unavailable"))
}

fn muse_cli_keychain_token() -> Result<Option<MuseToken>> {
    #[cfg(feature = "system-keyring")]
    {
        let custom_auth_path =
            crate::config::Config::global().get_optional_param::<String>("MUSE_AUTH_PATH")?;
        let keyring_disabled = crate::config::Config::global()
            .get_optional_param::<bool>("GOOSE_DISABLE_KEYRING")?
            .unwrap_or(false);
        if custom_auth_path.is_some() || keyring_disabled {
            return Ok(None);
        }

        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Stored {
            #[serde(default)]
            api_key: String,
            #[serde(default)]
            access_token: String,
        }

        let entry = keyring::Entry::new("ai.meta.dev.credentials", "meta")?;
        let raw = match entry.get_password() {
            Ok(raw) => raw,
            Err(keyring::Error::NoEntry) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let stored: Stored = serde_json::from_str(&raw)?;
        if stored.api_key.is_empty() {
            return Ok(None);
        }
        Ok(Some(MuseToken {
            access_token: stored.access_token,
            refresh_token: String::new(),
            api_key: stored.api_key,
            expires_at: minted_key_expiry(),
        }))
    }

    #[cfg(not(feature = "system-keyring"))]
    {
        Ok(None)
    }
}

fn muse_cli_token() -> Result<Option<MuseToken>> {
    if let Some(token) = muse_cli_keychain_token()? {
        return Ok(Some(token));
    }

    #[derive(Deserialize)]
    struct AuthFile {
        providers: Providers,
    }
    #[derive(Deserialize)]
    struct Providers {
        meta: MetaSlot,
    }
    #[derive(Deserialize)]
    struct MetaSlot {
        mechanism: String,
        #[serde(default)]
        access_token: String,
        #[serde(default)]
        api_key: String,
        expires_at: Option<f64>,
    }

    let path = muse_cli_auth_path()?;
    let raw = match read_private_credential_file(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(anyhow::anyhow!("Muse CLI credentials could not be loaded")),
    };
    let parsed: AuthFile = serde_json::from_str(&raw)?;
    if parsed.providers.meta.mechanism != "oauth" {
        return Ok(None);
    }
    let api_key = parsed.providers.meta.api_key;
    let access_token = parsed.providers.meta.access_token;
    if api_key.is_empty() && access_token.is_empty() {
        return Ok(None);
    }
    let expires_at = match parsed.providers.meta.expires_at {
        Some(timestamp) if timestamp.is_finite() => {
            DateTime::from_timestamp(timestamp as i64, 0)
                .ok_or_else(|| anyhow::anyhow!("Muse CLI credential expiry is invalid"))?
        }
        Some(_) => return Err(anyhow::anyhow!("Muse CLI credential expiry is invalid")),
        None => minted_key_expiry(),
    };
    let token = MuseToken {
        access_token,
        refresh_token: String::new(),
        api_key,
        expires_at,
    };
    validate_muse_token(&token)?;
    Ok(Some(token))
}

impl TokenCache {
    fn new() -> Self {
        Self {
            path: Paths::in_config_dir("muse_code/token.json"),
        }
    }

    fn load(&self) -> Result<Option<MuseToken>> {
        let raw = match read_private_credential_file(&self.path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(anyhow::anyhow!("Muse token cache could not be loaded")),
        };
        let stored: StoredMuseToken = serde_json::from_str(&raw)?;
        anyhow::ensure!(
            stored.version == TOKEN_CACHE_VERSION,
            "unsupported Muse Code token cache version"
        );
        validate_muse_token(&stored.token)?;
        Ok(Some(stored.token))
    }

    pub(crate) fn has_token(&self) -> bool {
        self.load().map(|token| token.is_some()).unwrap_or(true)
    }

    fn save(&self, token: &MuseToken) -> Result<()> {
        validate_muse_token(token)?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_private_file(
            &self.path,
            &serde_json::to_string(&StoredMuseToken {
                version: TOKEN_CACHE_VERSION,
                token: token.clone(),
            })?,
        )?;
        Ok(())
    }

    fn clear(&self) -> anyhow::Result<()> {
        let result = match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        };
        if result.is_ok() {
            MUSE_TOKEN_GENERATION.fetch_add(1, Ordering::SeqCst);
        }
        result
    }
}

impl MuseCodeAuth {
    fn oauth_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(USER_AGENT, HeaderValue::from_static(MUSE_CODE_USER_AGENT));
        headers
    }

    fn device_flow_config<'a>(
        &'a self,
        device_auth_url: &'a str,
        token_url: &'a str,
    ) -> DeviceFlowConfig<'a> {
        DeviceFlowConfig {
            device_auth_url: Some(device_auth_url),
            token_url,
            client_id: &self.client_id,
            scopes: None,
            extra_headers: Self::oauth_headers(),
            encoding: RequestEncoding::Form,
        }
    }

    async fn device_flow_login(&self) -> Result<MuseToken> {
        let device_auth_url = join_url(&self.auth_host, "/oidc/device/authorization/");
        let token_url = join_url(&self.auth_host, "/oidc/device/token/");
        let cfg = self.device_flow_config(&device_auth_url, &token_url);
        let tokens = run_device_flow(&self.client, &cfg).await?;
        let mut token = tokens_to_muse(tokens);
        token.api_key = self.mint_api_key(&token.access_token).await?;
        token.expires_at = minted_key_expiry();
        Ok(token)
    }

    async fn mint_api_key(&self, access_token: &str) -> Result<String> {
        let url = join_url(&self.api_host, "/muse-code/key");
        let response = self
            .client
            .post(url)
            .header(ACCEPT, "application/json")
            .header(USER_AGENT, MUSE_CODE_USER_AGENT)
            .header("x-api-version", "1.0.0")
            .bearer_auth(access_token)
            .json(&serde_json::json!({}))
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(mint_error(status).into());
        }
        let (_, minted) = parse_bounded_json::<MintedKey>(response).await?;
        minted
            .api_key
            .filter(|key| !key.is_empty())
            .ok_or_else(|| anyhow::anyhow!("mint response missing api_key"))
    }

    async fn renew_api_key(&self, token: &MuseToken) -> Result<MuseToken, ProviderError> {
        if token.access_token.is_empty() {
            return Err(ProviderError::Authentication(
                "Meta session cannot be renewed. Sign in to Muse Code again.".to_string(),
            ));
        }
        let api_key = self
            .mint_api_key(&token.access_token)
            .await
            .map_err(|error| match error.downcast::<ProviderError>() {
                Ok(provider_error) => provider_error,
                Err(error) => {
                    ProviderError::Authentication(format!("Failed to renew Muse API key: {error}"))
                }
            })?;
        Ok(MuseToken {
            api_key,
            expires_at: minted_key_expiry(),
            ..token.clone()
        })
    }

    async fn get_valid_token(&self) -> Result<MuseToken, ProviderError> {
        let generation = MUSE_TOKEN_GENERATION.load(Ordering::SeqCst);
        if let Some(token) = self.cache.load().map_err(|_| {
            ProviderError::Authentication(
                "Muse Code credential cache could not be loaded".to_string(),
            )
        })? {
            match self.use_or_refresh(token, generation).await {
                Ok(token) => return self.ensure_api_key(token, generation).await,
                Err(ProviderError::NotConfigured) => {}
                Err(error) => return Err(error),
            }
        }

        if let Some(token) = muse_cli_token().map_err(|_| {
            ProviderError::Authentication("Muse CLI credential could not be loaded".to_string())
        })? {
            if token.expires_at > Utc::now() {
                return self.ensure_api_key(token, generation).await;
            }
        }

        Err(ProviderError::NotConfigured)
    }

    async fn ensure_api_key(
        &self,
        mut token: MuseToken,
        generation: u64,
    ) -> Result<MuseToken, ProviderError> {
        if !token.api_key.is_empty() {
            return Ok(token);
        }
        if token.access_token.is_empty() {
            return Err(ProviderError::NotConfigured);
        }
        token.api_key = self
            .mint_api_key(&token.access_token)
            .await
            .map_err(|error| {
                ProviderError::Authentication(format!("Failed to mint Muse API key: {error}"))
            })?;
        self.save_unless_cleaned(&token, generation).await?;
        Ok(token)
    }

    async fn save_unless_cleaned(
        &self,
        token: &MuseToken,
        generation: u64,
    ) -> Result<(), ProviderError> {
        let _guard = global_muse_refresh_mutex().lock().await;
        if MUSE_TOKEN_GENERATION.load(Ordering::SeqCst) != generation {
            return Err(ProviderError::Authentication(
                "Muse Code credential was removed during authentication".to_string(),
            ));
        }
        self.cache.save(token).map_err(|error| {
            ProviderError::Authentication(format!("Failed to save Muse Code credential: {error}"))
        })
    }

    async fn use_or_refresh(
        &self,
        token: MuseToken,
        generation: u64,
    ) -> Result<MuseToken, ProviderError> {
        if !token.api_key.is_empty()
            && token.expires_at - Utc::now() > Duration::seconds(REFRESH_THRESHOLD_SECS)
        {
            return Ok(token);
        }

        if token.access_token.is_empty() {
            if !token.api_key.is_empty() && token.expires_at > Utc::now() {
                return Ok(token);
            }
            let _ = self.cache.clear();
            return Err(ProviderError::Authentication(
                "Meta session expired. Sign in to Muse Code again.".to_string(),
            ));
        }

        let _guard = global_muse_refresh_mutex().lock().await;
        if MUSE_TOKEN_GENERATION.load(Ordering::SeqCst) != generation {
            return Err(ProviderError::Authentication(
                "Muse Code credential was removed during authentication".to_string(),
            ));
        }
        if let Some(reloaded) = self.cache.load().map_err(|_| {
            ProviderError::Authentication(
                "Muse Code credential cache could not be loaded".to_string(),
            )
        })? {
            if reloaded != token
                && !reloaded.api_key.is_empty()
                && reloaded.expires_at - Utc::now() > Duration::seconds(REFRESH_THRESHOLD_SECS)
            {
                return Ok(reloaded);
            }
        }
        drop(_guard);

        match self.renew_api_key(&token).await {
            Ok(renewed) => {
                self.save_unless_cleaned(&renewed, generation).await?;
                Ok(renewed)
            }
            Err(error) => {
                if matches!(error, ProviderError::Authentication(_)) {
                    let _guard = global_muse_refresh_mutex().lock().await;
                    if MUSE_TOKEN_GENERATION.load(Ordering::SeqCst) == generation {
                        let _ = self.cache.clear();
                    }
                }
                Err(error)
            }
        }
    }
}

#[async_trait]
impl AuthProvider for SharedAuthProvider {
    async fn get_auth_header(&self) -> Result<(String, String)> {
        let token = self.0.get_valid_token().await.map_err(anyhow::Error::new)?;
        if token.api_key.is_empty() {
            return Err(ProviderError::Authentication(
                "Muse Code API key is missing. Sign in again.".to_string(),
            )
            .into());
        }
        Ok((
            "Authorization".to_string(),
            format!("Bearer {}", token.api_key),
        ))
    }
}

impl MuseCodeProvider {
    pub async fn cleanup() -> Result<()> {
        let _guard = global_muse_refresh_mutex().lock().await;
        TokenCache::new().clear()?;
        Ok(())
    }
}

async fn from_env(tls_config: Option<TlsConfig>) -> Result<MuseCodeProvider> {
    let config = Config::global();
    let host: String = config.get_param_or("MUSE_CODE_HOST", MUSE_CODE_API_HOST.to_string())?;
    let auth_host: String =
        config.get_param_or("MUSE_CODE_AUTH_HOST", MUSE_CODE_AUTH_HOST.to_string())?;
    let client_id: String =
        config.get_param_or("MUSE_CODE_CLIENT_ID", MUSE_CODE_CLIENT_ID.to_string())?;

    let auth = Arc::new(MuseCodeAuth {
        cache: TokenCache::new(),
        client: client_for_endpoints(&[&auth_host, &host], tls_config.as_ref())?,
        api_host: host.clone(),
        auth_host,
        client_id,
    });

    let api_client = ApiClient::with_timeout_and_tls(
        host,
        AuthMethod::Custom(Box::new(SharedAuthProvider(Arc::clone(&auth)))),
        StdDuration::from_secs(crate::providers::base::DEFAULT_PROVIDER_TIMEOUT_SECS),
        tls_config,
    )?
    .with_request_builder(crate::session_context::session_id_request_builder())
    .with_header("anthropic-version", ANTHROPIC_API_VERSION)?;

    Ok(MuseCodeProvider {
        inner: AnthropicProviderBuilder::new(api_client)
            .name(MUSE_CODE_PROVIDER_NAME)
            .custom_models(Some(known_models()))
            .format_options(AnthropicFormatOptions {
                // Meta's Messages adapter is stateless. Replay thinking so
                // multi-turn tool loops keep the chain of thought.
                preserve_unsigned_thinking: true,
                preserve_thinking_context: true,
                ..AnthropicFormatOptions::default()
            })
            .build(),
        auth,
    })
}

impl ProviderDescriptor for MuseCodeProviderDef {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::with_models(
            MUSE_CODE_PROVIDER_NAME,
            "Meta Muse Code",
            "Muse Spark models from a Meta Muse Code subscription",
            "muse-spark-1.3",
            known_models(),
            MUSE_CODE_DOC_URL,
            vec![
                ConfigKey::new_oauth_device_code("MUSE_CODE_TOKEN", true, true, None, false),
                ConfigKey::new(
                    "MUSE_CODE_HOST",
                    false,
                    false,
                    Some(MUSE_CODE_API_HOST),
                    false,
                ),
                ConfigKey::new(
                    "MUSE_CODE_AUTH_HOST",
                    false,
                    false,
                    Some(MUSE_CODE_AUTH_HOST),
                    false,
                ),
                ConfigKey::new(
                    "MUSE_CODE_CLIENT_ID",
                    false,
                    false,
                    Some(MUSE_CODE_CLIENT_ID),
                    false,
                ),
            ],
        )
        .with_setup_steps(vec![
            "Run `goose configure` and select 'Meta Muse Code'",
            "A browser window will open — sign in to Meta and confirm the displayed code",
            "Once authorized, Goose will save your token automatically",
        ])
        .with_setup(
            crate::providers::catalog::ProviderSetupMetadata::new(
                crate::providers::catalog::ProviderSetupCategory::Model,
                crate::providers::catalog::ProviderSetupMethod::OauthDeviceCode,
                crate::providers::catalog::ProviderSetupGroup::Default,
            )
            .with_docs_url(MUSE_CODE_DOC_URL)
            .with_native_connect_query("Meta Muse Code")
            .with_capabilities(false, true, false),
        )
    }
}

impl ProviderDef for MuseCodeProviderDef {
    type Provider = MuseCodeProvider;

    fn from_env(
        _extensions: Vec<crate::config::ExtensionConfig>,
        tls_config: Option<TlsConfig>,
    ) -> BoxFuture<'static, Result<Self::Provider>> {
        Box::pin(from_env(tls_config))
    }
}

#[async_trait]
impl Provider for MuseCodeProvider {
    fn get_name(&self) -> &str {
        self.inner.get_name()
    }

    async fn stream(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        self.auth.get_valid_token().await?;
        self.inner
            .stream(model_config, system, messages, tools)
            .await
    }

    async fn fetch_supported_models(&self) -> Result<Vec<String>, ProviderError> {
        self.auth.get_valid_token().await?;
        self.inner.fetch_supported_models().await
    }

    async fn configure_oauth(&self) -> Result<(), ProviderError> {
        let generation = MUSE_TOKEN_GENERATION.load(Ordering::SeqCst);
        let token = self
            .auth
            .device_flow_login()
            .await
            .map_err(|_| ProviderError::Authentication("OAuth flow failed".to_string()))?;
        self.auth.save_unless_cleaned(&token, generation).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::oauth_device_flow::with_device_code_announce;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn fresh_token(access: &str) -> MuseToken {
        MuseToken {
            access_token: access.to_string(),
            refresh_token: "refresh-secret".to_string(),
            api_key: access.to_string(),
            expires_at: Utc::now() + Duration::hours(1),
        }
    }

    #[test]
    fn token_debug_redacts_credentials() {
        let debug = format!("{:?}", fresh_token("access-secret"));
        assert!(!debug.contains("access-secret"));
        assert!(!debug.contains("refresh-secret"));
    }

    #[test]
    fn minted_key_debug_redacts_api_key() {
        let debug = format!(
            "{:?}",
            MintedKey {
                api_key: Some("minted-api-key-secret".to_string()),
            }
        );

        assert!(!debug.contains("minted-api-key-secret"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn corrupt_cache_is_not_replaced_by_cli_credentials() {
        let directory = tempfile::tempdir().unwrap();
        let cache_path = directory.path().join("token.json");
        write_private_file(&cache_path, "{}").unwrap();
        let auth = MuseCodeAuth {
            cache: TokenCache { path: cache_path },
            client: reqwest::Client::new(),
            api_host: MUSE_CODE_API_HOST.to_string(),
            auth_host: MUSE_CODE_AUTH_HOST.to_string(),
            client_id: MUSE_CODE_CLIENT_ID.to_string(),
        };

        let error = auth.get_valid_token().await.unwrap_err();
        assert!(matches!(error, ProviderError::Authentication(_)));
    }

    #[test]
    fn metadata_declares_subscription_models_and_oauth() {
        let metadata = MuseCodeProviderDef::metadata();
        assert_eq!(metadata.name, "muse_code");
        assert_eq!(metadata.default_model, "muse-spark-1.3");
        assert_eq!(
            metadata
                .known_models
                .iter()
                .map(|model| model.name.as_str())
                .collect::<Vec<_>>(),
            vec![
                "muse-spark-1.3",
                "muse-spark-1.2",
                "muse-spark-1.1",
                "muse-spark-1.2-contributor",
                "muse-spark-1.3-contributor"
            ]
        );
        assert_eq!(
            metadata
                .known_models
                .iter()
                .map(|model| model.context_limit)
                .collect::<Vec<_>>(),
            vec![Some(1_048_576); 5]
        );
        assert!(
            metadata.known_models.iter().all(|model| model.reasoning),
            "muse-spark models should resolve as reasoning models via the canonical registry"
        );
        let key = metadata
            .config_keys
            .iter()
            .find(|key| key.name == "MUSE_CODE_TOKEN")
            .expect("MUSE_CODE_TOKEN config key should exist");
        assert!(key.oauth_flow);
        assert!(key.device_code_flow);
        assert!(key.secret);
    }

    #[test]
    fn spark_models_resolve_output_limits_via_canonical_registry() {
        // Spark reasons before emitting content; without a max_tokens from the
        // canonical registry the wire omits it and Meta falls back to 4096,
        // which reasoning exhausts before returning any visible content.
        for model in [
            "muse-spark-1.3",
            "muse-spark-1.2",
            "muse-spark-1.2-contributor",
            "muse-spark-1.3-contributor",
        ] {
            let config = ModelConfig::new(model).with_canonical_limits(MUSE_CODE_PROVIDER_NAME);
            assert_eq!(
                config.max_tokens,
                Some(131_072),
                "{model} should resolve its canonical output limit"
            );
        }
    }

    #[test]
    fn spark_requests_use_adaptive_thinking_and_replay_it() {
        use oi_kit_providers::conversation::message::MessageContent;
        use oi_kit_providers::formats::anthropic::create_request;

        let config =
            ModelConfig::new("muse-spark-1.3").with_canonical_limits(MUSE_CODE_PROVIDER_NAME);
        let messages = vec![
            Message::assistant().with_content(MessageContent::thinking("plan", "sig")),
            Message::user().with_text("continue"),
        ];
        let payload = create_request(
            MUSE_CODE_PROVIDER_NAME,
            &config,
            "system",
            &messages,
            &[],
            AnthropicFormatOptions {
                preserve_unsigned_thinking: true,
                preserve_thinking_context: true,
                ..AnthropicFormatOptions::default()
            },
        )
        .expect("request should build");

        assert_eq!(payload["thinking"]["type"], "adaptive");
        assert!(payload
            .get("thinking")
            .unwrap()
            .get("budget_tokens")
            .is_none());
        assert_ne!(payload["thinking"]["type"], "disabled");
        let replayed = &payload["messages"][0]["content"][0];
        assert_eq!(replayed["type"], "thinking");
        assert_eq!(replayed["thinking"], "plan");
    }

    #[tokio::test]
    async fn from_env_builds_provider_against_configured_host_with_bearer_auth() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data": [{"id": "muse-spark-1.2"}]})),
            )
            .mount(&server)
            .await;

        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", None::<&str>),
            ("META_MODEL_API_KEY", None::<&str>),
            ("MUSE_CODE_HOST", None::<&str>),
            ("MUSE_CODE_AUTH_HOST", None::<&str>),
            ("MUSE_CODE_CLIENT_ID", None::<&str>),
            ("MUSE_AUTH_PATH", None::<&str>),
            ("XDG_CONFIG_HOME", None::<&str>),
        ]);
        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        std::env::set_var(
            "GOOSE_PATH_ROOT",
            temp_dir
                .path()
                .canonicalize()
                .expect("tempdir should canonicalize"),
        );
        std::env::set_var("MUSE_CODE_HOST", server.uri());
        std::env::set_var("MUSE_CODE_AUTH_HOST", server.uri());
        TokenCache::new()
            .save(&fresh_token("test-key"))
            .expect("token should save");

        let provider = MuseCodeProviderDef::from_env(Vec::new(), None)
            .await
            .expect("provider should build");

        let models = provider
            .fetch_supported_models()
            .await
            .expect("models should be fetched from the configured host");
        assert_eq!(models, vec!["muse-spark-1.2".to_string()]);

        let requests = server.received_requests().await.expect("requests recorded");
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0]
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer test-key")
        );
    }

    #[tokio::test]
    async fn fetch_supported_models_does_not_authenticate_when_unconfigured() {
        let server = MockServer::start().await;
        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", None::<&str>),
            ("MUSE_CODE_HOST", None::<&str>),
            ("MUSE_AUTH_PATH", None::<&str>),
            ("XDG_CONFIG_HOME", None::<&str>),
        ]);
        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        std::env::set_var(
            "GOOSE_PATH_ROOT",
            temp_dir
                .path()
                .canonicalize()
                .expect("tempdir should canonicalize"),
        );
        std::env::set_var("MUSE_CODE_HOST", server.uri());
        std::env::set_var("MUSE_CODE_AUTH_HOST", server.uri());
        std::env::set_var(
            "MUSE_AUTH_PATH",
            temp_dir
                .path()
                .join("missing-auth.json")
                .to_string_lossy()
                .as_ref(),
        );

        let provider = MuseCodeProviderDef::from_env(Vec::new(), None)
            .await
            .expect("provider should build without a token");
        let err = provider.fetch_supported_models().await.unwrap_err();
        assert_eq!(err, ProviderError::NotConfigured);
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn configure_oauth_replaces_cached_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oidc/device/authorization/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "device_code": "dc-1",
                "user_code": "GSWR-PTCX",
                "verification_uri": format!("{}/oauth/device/", server.uri()),
                "verification_uri_complete": format!("{}/oauth/device/?code=GSWR-PTCX", server.uri()),
                "expires_in": 600,
                "interval": 1
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/oidc/device/token/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "muse-access",
                "refresh_token": "muse-refresh",
                "expires_in": 3600
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/muse-code/key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "api_key": "LLM-muse-key"
            })))
            .mount(&server)
            .await;

        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", None::<&str>),
            ("MUSE_CODE_HOST", None::<&str>),
            ("MUSE_CODE_AUTH_HOST", None::<&str>),
            ("MUSE_CODE_CLIENT_ID", None::<&str>),
            ("MUSE_AUTH_PATH", None::<&str>),
            ("XDG_CONFIG_HOME", None::<&str>),
        ]);
        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        std::env::set_var(
            "GOOSE_PATH_ROOT",
            temp_dir
                .path()
                .canonicalize()
                .expect("tempdir should canonicalize"),
        );
        std::env::set_var("MUSE_CODE_HOST", server.uri());
        std::env::set_var("MUSE_CODE_AUTH_HOST", server.uri());
        std::env::set_var(
            "MUSE_AUTH_PATH",
            temp_dir
                .path()
                .join("missing-auth.json")
                .to_string_lossy()
                .as_ref(),
        );
        TokenCache::new()
            .save(&fresh_token("old-access"))
            .expect("existing token should save");

        let provider = MuseCodeProviderDef::from_env(Vec::new(), None)
            .await
            .expect("provider should build");
        with_device_code_announce(Box::new(|_, _, _| {}), provider.configure_oauth())
            .await
            .expect("device flow should complete");

        let stored = TokenCache::new()
            .load()
            .expect("token cache should be readable")
            .expect("token should be cached");
        assert_eq!(stored.access_token, "muse-access");
        assert!(
            stored.refresh_token.is_empty(),
            "Meta does not issue a renewable refresh token"
        );
        assert_eq!(stored.api_key, "LLM-muse-key");
        assert!(
            stored.expires_at - Utc::now() > Duration::hours(23),
            "minted key should be valid for about a day"
        );
    }

    #[tokio::test]
    async fn configure_oauth_restores_previous_token_when_sign_in_fails() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oidc/device/authorization/"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", None::<&str>),
            ("MUSE_CODE_HOST", None::<&str>),
            ("MUSE_CODE_AUTH_HOST", None::<&str>),
            ("MUSE_CODE_CLIENT_ID", None::<&str>),
            ("MUSE_AUTH_PATH", None::<&str>),
            ("XDG_CONFIG_HOME", None::<&str>),
        ]);
        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        std::env::set_var(
            "GOOSE_PATH_ROOT",
            temp_dir
                .path()
                .canonicalize()
                .expect("tempdir should canonicalize"),
        );
        std::env::set_var("MUSE_CODE_HOST", server.uri());
        std::env::set_var("MUSE_CODE_AUTH_HOST", server.uri());
        std::env::set_var(
            "MUSE_AUTH_PATH",
            temp_dir
                .path()
                .join("missing-auth.json")
                .to_string_lossy()
                .as_ref(),
        );
        TokenCache::new()
            .save(&fresh_token("old-access"))
            .expect("existing token should save");

        let provider = MuseCodeProviderDef::from_env(Vec::new(), None)
            .await
            .expect("provider should build");
        let err = provider.configure_oauth().await.unwrap_err();
        assert!(matches!(err, ProviderError::Authentication(_)));

        let stored = TokenCache::new()
            .load()
            .expect("token cache should be readable")
            .expect("previous token should remain");
        assert_eq!(stored.access_token, "old-access");
    }

    #[tokio::test]
    async fn uses_muse_cli_auth_json_when_goose_cache_is_empty() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data": [{"id": "muse-spark-1.2"}]})),
            )
            .mount(&server)
            .await;

        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", None::<&str>),
            ("MUSE_CODE_HOST", None::<&str>),
            ("MUSE_AUTH_PATH", None::<&str>),
            ("XDG_CONFIG_HOME", None::<&str>),
        ]);
        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        let cli_path = temp_dir.path().join("muse-auth.json");
        write_private_file(
            &cli_path,
            &serde_json::to_string(&json!({
                "providers": {
                    "meta": {
                        "mechanism": "oauth",
                        "access_token": "cli-access",
                        "api_key": "LLM-cli-key",
                        "expires_at": (Utc::now() + Duration::hours(1)).timestamp()
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        std::env::set_var(
            "GOOSE_PATH_ROOT",
            temp_dir
                .path()
                .canonicalize()
                .expect("tempdir should canonicalize"),
        );
        std::env::set_var("MUSE_CODE_HOST", server.uri());
        std::env::set_var("MUSE_CODE_AUTH_HOST", server.uri());
        std::env::set_var("MUSE_AUTH_PATH", cli_path);

        let provider = MuseCodeProviderDef::from_env(Vec::new(), None)
            .await
            .expect("provider should build");
        provider
            .fetch_supported_models()
            .await
            .expect("cli token should authorize");

        let requests = server.received_requests().await.expect("requests recorded");
        assert_eq!(
            requests[0]
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer LLM-cli-key")
        );
    }

    #[tokio::test]
    async fn expired_api_key_is_reminted_from_the_identity_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/muse-code/key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "api_key": "LLM-renewed"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data": [{"id": "muse-spark-1.3"}]})),
            )
            .mount(&server)
            .await;

        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", None::<&str>),
            ("MUSE_CODE_HOST", None::<&str>),
            ("MUSE_CODE_AUTH_HOST", None::<&str>),
            ("MUSE_AUTH_PATH", None::<&str>),
            ("XDG_CONFIG_HOME", None::<&str>),
        ]);
        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        std::env::set_var(
            "GOOSE_PATH_ROOT",
            temp_dir
                .path()
                .canonicalize()
                .expect("tempdir should canonicalize"),
        );
        std::env::set_var("MUSE_CODE_HOST", server.uri());
        std::env::set_var("MUSE_CODE_AUTH_HOST", server.uri());
        std::env::set_var(
            "MUSE_AUTH_PATH",
            temp_dir
                .path()
                .join("missing-auth.json")
                .to_string_lossy()
                .as_ref(),
        );
        TokenCache::new()
            .save(&MuseToken {
                access_token: "identity-token".to_string(),
                refresh_token: String::new(),
                api_key: "LLM-stale".to_string(),
                expires_at: Utc::now() - Duration::minutes(1),
            })
            .expect("stale token should save");

        let provider = MuseCodeProviderDef::from_env(Vec::new(), None)
            .await
            .expect("provider should build");
        provider
            .fetch_supported_models()
            .await
            .expect("expired key should be reminted");

        let stored = TokenCache::new()
            .load()
            .expect("token cache should be readable")
            .expect("renewed token should be cached");
        assert_eq!(stored.api_key, "LLM-renewed");
        assert_eq!(stored.access_token, "identity-token");
        assert!(stored.refresh_token.is_empty());
        let requests = server.received_requests().await.expect("requests recorded");
        assert!(
            requests
                .iter()
                .any(|request| request.url.path() == "/muse-code/key"),
            "renewal must mint a key instead of calling the token endpoint"
        );
        assert!(
            requests
                .iter()
                .all(|request| !request.url.path().contains("/oidc/device/token")),
            "identity tokens are not refreshable"
        );
    }

    #[tokio::test]
    async fn expired_session_without_identity_token_requires_sign_in() {
        let server = MockServer::start().await;
        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", None::<&str>),
            ("MUSE_CODE_HOST", None::<&str>),
            ("MUSE_AUTH_PATH", None::<&str>),
            ("XDG_CONFIG_HOME", None::<&str>),
        ]);
        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        std::env::set_var(
            "GOOSE_PATH_ROOT",
            temp_dir
                .path()
                .canonicalize()
                .expect("tempdir should canonicalize"),
        );
        std::env::set_var("MUSE_CODE_HOST", server.uri());
        std::env::set_var("MUSE_CODE_AUTH_HOST", server.uri());
        std::env::set_var(
            "MUSE_AUTH_PATH",
            temp_dir
                .path()
                .join("missing-auth.json")
                .to_string_lossy()
                .as_ref(),
        );
        TokenCache::new()
            .save(&MuseToken {
                access_token: String::new(),
                refresh_token: "not-a-meta-refresh-token".to_string(),
                api_key: "LLM-stale".to_string(),
                expires_at: Utc::now() - Duration::minutes(1),
            })
            .expect("stale token should save");

        let provider = MuseCodeProviderDef::from_env(Vec::new(), None)
            .await
            .expect("provider should build");
        let err = provider.fetch_supported_models().await.unwrap_err();
        assert!(matches!(err, ProviderError::Authentication(_)));
        assert!(TokenCache::new().load().unwrap().is_none());
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn configure_oauth_does_not_restore_credential_removed_during_sign_in() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oidc/device/authorization/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "device_code": "device",
                "user_code": "ABCD-EFGH",
                "verification_uri": format!("{}/oauth/device/", server.uri()),
                "expires_in": 600,
                "interval": 1
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/oidc/device/token/"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(std::time::Duration::from_millis(300))
                    .set_body_json(json!({
                        "access_token": "muse-access",
                        "refresh_token": "muse-refresh",
                        "expires_in": 3600
                    })),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/muse-code/key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "api_key": "LLM-muse-key"
            })))
            .mount(&server)
            .await;

        let _guard = env_lock::lock_env([
            ("GOOSE_PATH_ROOT", None::<&str>),
            ("MUSE_CODE_HOST", None::<&str>),
            ("MUSE_CODE_AUTH_HOST", None::<&str>),
            ("MUSE_CODE_CLIENT_ID", None::<&str>),
            ("MUSE_AUTH_PATH", None::<&str>),
            ("XDG_CONFIG_HOME", None::<&str>),
        ]);
        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        std::env::set_var(
            "GOOSE_PATH_ROOT",
            temp_dir
                .path()
                .canonicalize()
                .expect("tempdir should canonicalize"),
        );
        std::env::set_var("MUSE_CODE_HOST", server.uri());
        std::env::set_var("MUSE_CODE_AUTH_HOST", server.uri());
        std::env::set_var(
            "MUSE_AUTH_PATH",
            temp_dir
                .path()
                .join("missing-auth.json")
                .to_string_lossy()
                .as_ref(),
        );
        TokenCache::new()
            .save(&fresh_token("old-access"))
            .expect("existing token should save");

        let provider = MuseCodeProviderDef::from_env(Vec::new(), None)
            .await
            .expect("provider should build");
        let sign_in = tokio::spawn(async move {
            with_device_code_announce(Box::new(|_, _, _| {}), provider.configure_oauth()).await
        });
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        MuseCodeProvider::cleanup()
            .await
            .expect("disconnect should remove the credential");

        let err = sign_in
            .await
            .expect("sign-in task should finish")
            .expect_err("in-flight sign-in should not undo disconnect");
        assert!(matches!(err, ProviderError::Authentication(_)));
        assert!(
            TokenCache::new().load().unwrap().is_none(),
            "disconnect during sign-in must not be overwritten"
        );
    }
}
