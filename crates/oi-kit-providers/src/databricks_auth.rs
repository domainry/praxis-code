use anyhow::Result;
use async_trait::async_trait;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use crate::api_client::AuthProvider;

const DEFAULT_CLIENT_ID: &str = "databricks-cli";
const DEFAULT_REDIRECT_URL: &str = "http://localhost";
const DEFAULT_SCOPES: &[&str] = &["all-apis", "offline_access"];

pub type DatabricksOauthTokenFuture = Pin<Box<dyn Future<Output = Result<String>> + Send>>;
pub type DatabricksOauthTokenProvider =
    Arc<dyn Fn(String, String, String, Vec<String>) -> DatabricksOauthTokenFuture + Send + Sync>;
pub type DatabricksTokenResolver = Arc<dyn Fn() -> Result<Option<String>> + Send + Sync>;
pub type DatabricksRefreshHook = Arc<dyn Fn() + Send + Sync>;
pub type DatabricksSessionIdProvider = Arc<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Clone)]
pub enum DatabricksAuth {
    Token(String),
    OAuth {
        host: String,
        client_id: String,
        redirect_url: String,
        scopes: Vec<String>,
    },
}

impl std::fmt::Debug for DatabricksAuth {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Token(_) => formatter.debug_tuple("Token").field(&"[REDACTED]").finish(),
            Self::OAuth {
                host,
                client_id,
                redirect_url,
                scopes,
            } => formatter
                .debug_struct("OAuth")
                .field("host", host)
                .field("client_id", client_id)
                .field("redirect_url", redirect_url)
                .field("scopes", scopes)
                .finish(),
        }
    }
}

impl DatabricksAuth {
    pub fn oauth(host: String) -> Self {
        Self::OAuth {
            host,
            client_id: DEFAULT_CLIENT_ID.to_string(),
            redirect_url: DEFAULT_REDIRECT_URL.to_string(),
            scopes: DEFAULT_SCOPES.iter().map(|s| s.to_string()).collect(),
        }
    }

    pub fn token(token: String) -> Self {
        Self::Token(token)
    }
}

pub struct DatabricksAuthProvider {
    pub auth: DatabricksAuth,
    pub token_cache: Arc<Mutex<Option<String>>>,
    pub oauth_token_provider: Option<DatabricksOauthTokenProvider>,
    pub token_resolver: Option<DatabricksTokenResolver>,
}

#[async_trait]
impl AuthProvider for DatabricksAuthProvider {
    async fn get_auth_header(&self) -> Result<(String, String)> {
        let token = match &self.auth {
            DatabricksAuth::Token(original) => {
                let cached = self.token_cache.lock().unwrap().clone();
                match cached {
                    Some(t) => t,
                    None => {
                        let fresh = match &self.token_resolver {
                            Some(resolve) => resolve()?.unwrap_or_else(|| original.clone()),
                            None => original.clone(),
                        };
                        *self.token_cache.lock().unwrap() = Some(fresh.clone());
                        fresh
                    }
                }
            }
            DatabricksAuth::OAuth {
                host,
                client_id,
                redirect_url,
                scopes,
            } => {
                let Some(provider) = &self.oauth_token_provider else {
                    anyhow::bail!("Databricks OAuth token provider is not configured")
                };
                provider(
                    host.clone(),
                    client_id.clone(),
                    redirect_url.clone(),
                    scopes.clone(),
                )
                .await?
            }
        };
        Ok(("Authorization".to_string(), format!("Bearer {token}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_debug_is_redacted() {
        let debug = format!(
            "{:?}",
            DatabricksAuth::token("databricks-secret".to_string())
        );

        assert!(!debug.contains("databricks-secret"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn token_storage_failure_does_not_reuse_or_switch_credentials() {
        let provider = DatabricksAuthProvider {
            auth: DatabricksAuth::token("original-token".to_string()),
            token_cache: Arc::new(Mutex::new(None)),
            oauth_token_provider: None,
            token_resolver: Some(Arc::new(|| anyhow::bail!("credential storage failed"))),
        };

        let error = provider.get_auth_header().await.unwrap_err();

        assert_eq!(error.to_string(), "credential storage failed");
        assert!(provider.token_cache.lock().unwrap().is_none());
    }
}
