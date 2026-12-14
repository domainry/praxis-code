use anyhow::Result;
use futures::future::BoxFuture;
use oi_kit_providers::api_client::TlsConfig;
use oi_kit_providers::base::ProviderDescriptor;
use oi_kit_providers::databricks::DatabricksProvider;
use oi_kit_providers::databricks_auth::{
    DatabricksAuth, DatabricksOauthTokenProvider, DatabricksRefreshHook,
    DatabricksSessionIdProvider, DatabricksTokenResolver,
};
use std::sync::Arc;

use crate::config::{Config, ConfigError, ExtensionConfig};
use crate::providers::base::ProviderDef;

pub struct DatabricksProviderDef;

impl ProviderDescriptor for DatabricksProviderDef {
    fn metadata() -> oi_kit_providers::base::ProviderMetadata {
        DatabricksProvider::metadata().with_setup(
            crate::providers::catalog::ProviderSetupMetadata::new(
                crate::providers::catalog::ProviderSetupCategory::Model,
                crate::providers::catalog::ProviderSetupMethod::HostWithOauthFallback,
                crate::providers::catalog::ProviderSetupGroup::Default,
            )
            .with_capabilities(false, true, false)
            .with_field(
                "DATABRICKS_HOST",
                "Host URL",
                Some("https://dbc-...cloud.databricks.com"),
                None,
            )
            .with_field(
                "DATABRICKS_TOKEN",
                "Access Token",
                Some("Paste your access token"),
                None,
            ),
        )
    }
}

impl ProviderDef for DatabricksProviderDef {
    type Provider = DatabricksProvider;

    fn from_env(
        _extensions: Vec<ExtensionConfig>,
        tls_config: Option<TlsConfig>,
    ) -> BoxFuture<'static, Result<Self::Provider>> {
        Box::pin(from_env(tls_config))
    }
}

pub async fn from_env(tls_config: Option<TlsConfig>) -> Result<DatabricksProvider> {
    let config = Config::global();
    let host = load_host(config)?;
    let retry_config =
        DatabricksProvider::load_retry_config(|key| Ok(config.get_optional_param::<String>(key)?))?;
    let auth = match config.get_secret("DATABRICKS_TOKEN") {
        Ok(api_key) => DatabricksAuth::token(api_key),
        Err(ConfigError::NotFound(_)) => DatabricksAuth::oauth(host.clone()),
        Err(error) => return Err(error.into()),
    };

    DatabricksProvider::new(
        host,
        auth,
        retry_config,
        tls_config,
        Some(oauth_token_provider()),
        Some(token_resolver()),
        Some(crate::session_context::session_id_request_builder()),
        resolve_instance_id()?,
        Some(refresh_hook()),
        Some(session_id_provider()),
    )
}

pub async fn cleanup() -> Result<()> {
    crate::providers::oauth::cleanup_oauth_cache()
}

fn load_host(config: &Config) -> Result<String> {
    config.get_param("DATABRICKS_HOST").map_err(|_| {
        ConfigError::NotFound("DATABRICKS_HOST is unavailable or invalid".to_string()).into()
    })
}

fn resolve_instance_id() -> Result<Option<String>> {
    let enabled = Config::global()
        .get_optional_param::<bool>("GOOSE_DATABRICKS_CLIENT_REQUEST_ID")?
        .unwrap_or(false);
    Ok(enabled.then(|| crate::instance_id::get_instance_id().to_string()))
}

fn token_resolver() -> DatabricksTokenResolver {
    Arc::new(
        || match Config::global().get_secret::<String>("DATABRICKS_TOKEN") {
            Ok(token) => Ok(Some(token)),
            Err(ConfigError::NotFound(_)) => Ok(None),
            Err(error) => Err(error.into()),
        },
    )
}

fn refresh_hook() -> DatabricksRefreshHook {
    Arc::new(|| {
        Config::global().invalidate_secrets_cache();
        crate::providers::oauth::force_oauth_token_refresh();
    })
}

fn session_id_provider() -> DatabricksSessionIdProvider {
    Arc::new(crate::session_context::current_session_id)
}

fn oauth_token_provider() -> DatabricksOauthTokenProvider {
    Arc::new(|host, client_id, redirect_url, scopes| {
        Box::pin(async move {
            crate::providers::oauth::get_oauth_token_async(
                &host,
                &client_id,
                &redirect_url,
                &scopes,
            )
            .await
        })
    })
}
