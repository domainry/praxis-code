use anyhow::Result;
use futures::future::BoxFuture;
use oi_kit_providers::base::ProviderDescriptor;
use oi_kit_providers::snowflake::SnowflakeProvider;

use crate::config::{Config, ExtensionConfig};
use crate::providers::api_client::TlsConfig;
use crate::providers::base::{ProviderDef, ProviderMetadata};

pub struct SnowflakeProviderDef;

impl ProviderDescriptor for SnowflakeProviderDef {
    fn metadata() -> ProviderMetadata {
        SnowflakeProvider::metadata().with_setup(
            crate::providers::catalog::ProviderSetupMetadata::new(
                crate::providers::catalog::ProviderSetupCategory::Model,
                crate::providers::catalog::ProviderSetupMethod::ConfigFields,
                crate::providers::catalog::ProviderSetupGroup::Additional,
            )
            .with_field(
                "SNOWFLAKE_HOST",
                "Host URL",
                Some("https://your-account.snowflakecomputing.com"),
                None,
            )
            .with_field(
                "SNOWFLAKE_TOKEN",
                "Access Token",
                Some("Paste your access token"),
                None,
            ),
        )
    }
}

impl ProviderDef for SnowflakeProviderDef {
    type Provider = SnowflakeProvider;

    fn from_env(
        _extensions: Vec<ExtensionConfig>,
        tls_config: Option<TlsConfig>,
    ) -> BoxFuture<'static, Result<Self::Provider>> {
        Box::pin(from_env(tls_config))
    }
}

pub async fn from_env(tls_config: Option<TlsConfig>) -> Result<SnowflakeProvider> {
    let config = Config::global();
    let host = config.get_param("SNOWFLAKE_HOST")?;
    let token = config.get_secret("SNOWFLAKE_TOKEN")?;

    SnowflakeProvider::new(
        host,
        token,
        tls_config,
        Some(crate::session_context::session_id_request_builder()),
    )
}
