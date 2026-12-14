use crate::subprocess::{configure_subprocess, SubprocessExt};
use chrono;
use reqwest::header;
use serde::Deserialize;
use std::fmt;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::sync::RwLock;

const AZURE_CLI_TIMEOUT: Duration = Duration::from_secs(10);
const AZURE_CLI_STDOUT_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_AZURE_CLI_STDOUT_BYTES: usize = 64 * 1024;
const MAX_AZURE_TOKEN_LIFETIME: u64 = 24 * 60 * 60;

/// Represents errors that can occur during Azure authentication.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// Error when loading credentials from the filesystem or environment
    #[error("Failed to load credentials: {0}")]
    Credentials(String),

    /// Error during token exchange
    #[error("Token exchange failed: {0}")]
    TokenExchange(String),
}

/// Represents an authentication token with its type and value.
#[derive(Clone)]
pub struct AuthToken {
    /// The type of the token (e.g., "Bearer")
    pub token_type: String,
    /// The actual token value
    pub token_value: String,
}

impl fmt::Debug for AuthToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthToken")
            .field("token_type", &self.token_type)
            .field("token_value", &"[REDACTED]")
            .finish()
    }
}

/// Represents the types of Azure credentials supported.
#[derive(Clone)]
pub enum AzureCredentials {
    /// API key based authentication
    ApiKey(String),
    /// Pre-acquired Microsoft Entra ID access token (e.g. AZURE_OPENAI_AD_TOKEN)
    BearerToken(String),
    /// Azure credential chain based authentication
    DefaultCredential,
}

impl fmt::Debug for AzureCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ApiKey(_) => "AzureCredentials::ApiKey([REDACTED])",
            Self::BearerToken(_) => "AzureCredentials::BearerToken([REDACTED])",
            Self::DefaultCredential => "AzureCredentials::DefaultCredential",
        })
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum DefaultCredentialPolicy {
    AllowAzureCli,
    RequireExplicitCredential,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum AzureResource {
    CognitiveServices,
    AiFoundryProject,
    AiFoundryModels,
}

impl AzureResource {
    fn as_str(self) -> &'static str {
        match self {
            Self::CognitiveServices => "https://cognitiveservices.azure.com",
            Self::AiFoundryProject => "https://ai.azure.com",
            Self::AiFoundryModels => "https://ml.azure.com",
        }
    }
}

/// Holds a cached token and its expiration time.
#[derive(Debug, Clone)]
struct CachedToken {
    token: AuthToken,
    expires_at: Instant,
}

/// Response from Azure token endpoint
#[derive(Clone, Deserialize)]
struct TokenResponse {
    #[serde(rename = "accessToken")]
    access_token: String,
    #[serde(rename = "tokenType")]
    token_type: String,
    #[serde(rename = "expires_on")]
    expires_on: u64,
}

impl fmt::Debug for TokenResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TokenResponse")
            .field("access_token", &"[REDACTED]")
            .field("token_type", &self.token_type)
            .field("expires_on", &self.expires_on)
            .finish()
    }
}

/// Azure authentication handler that manages credentials and token caching.
pub struct AzureAuth {
    credentials: AzureCredentials,
    resource: AzureResource,
    cached_token: Arc<RwLock<Option<CachedToken>>>,
}

impl fmt::Debug for AzureAuth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AzureAuth")
            .field("credentials", &self.credentials)
            .field("resource", &self.resource)
            .field("cached_token", &"[REDACTED]")
            .finish()
    }
}

fn validate_static_credential(value: &str) -> Result<(), AuthError> {
    if value.is_empty() || value.trim() != value || header::HeaderValue::from_str(value).is_err() {
        return Err(AuthError::Credentials(
            "Azure credential is invalid".to_string(),
        ));
    }
    Ok(())
}

fn validate_cli_token_response(
    mut response: TokenResponse,
    now: u64,
) -> Result<(TokenResponse, Duration), AuthError> {
    validate_static_credential(&response.access_token)
        .map_err(|_| AuthError::TokenExchange("Azure CLI returned invalid data".to_string()))?;
    if !response.token_type.eq_ignore_ascii_case("Bearer") {
        return Err(AuthError::TokenExchange(
            "Azure CLI returned invalid data".to_string(),
        ));
    }
    let lifetime = response
        .expires_on
        .checked_sub(now)
        .filter(|lifetime| *lifetime > 30 && *lifetime <= MAX_AZURE_TOKEN_LIFETIME);
    let Some(lifetime) = lifetime else {
        return Err(AuthError::TokenExchange(
            "Azure CLI returned invalid data".to_string(),
        ));
    };
    response.token_type = "Bearer".to_string();
    Ok((response, Duration::from_secs(lifetime - 30)))
}

async fn read_azure_cli_stdout(stdout: tokio::process::ChildStdout) -> Result<Vec<u8>, AuthError> {
    let mut stdout = stdout.take((MAX_AZURE_CLI_STDOUT_BYTES + 1) as u64);
    let mut bytes = Vec::new();
    stdout
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| AuthError::TokenExchange("Azure CLI output could not be read".to_string()))?;
    if bytes.len() > MAX_AZURE_CLI_STDOUT_BYTES {
        return Err(AuthError::TokenExchange(
            "Azure CLI returned too much data".to_string(),
        ));
    }
    Ok(bytes)
}

#[cfg(unix)]
fn terminate_azure_cli_process_group(pid: Option<u32>) {
    if let Some(pid) = pid {
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn terminate_azure_cli_process_group(_pid: Option<u32>) {}

impl AzureAuth {
    /// Creates a new Azure authentication handler.
    ///
    /// Initializes the authentication handler by:
    /// 1. Loading credentials from environment
    /// 2. Setting up an HTTP client for token requests
    /// 3. Initializing the token cache
    ///
    /// # Returns
    /// * `Result<Self, AuthError>` - A new AzureAuth instance or an error if initialization fails
    pub fn new(
        api_key: Option<String>,
        ad_token: Option<String>,
        default_credential_policy: DefaultCredentialPolicy,
    ) -> Result<Self, AuthError> {
        Self::new_with_resource(
            api_key,
            ad_token,
            AzureResource::CognitiveServices,
            default_credential_policy,
        )
    }

    pub fn new_with_resource(
        api_key: Option<String>,
        ad_token: Option<String>,
        resource: AzureResource,
        default_credential_policy: DefaultCredentialPolicy,
    ) -> Result<Self, AuthError> {
        let credentials = match (ad_token, api_key) {
            (Some(_), Some(_)) => {
                return Err(AuthError::Credentials(
                    "Multiple Azure credentials are configured".to_string(),
                ));
            }
            (Some(token), None) => {
                validate_static_credential(&token)?;
                AzureCredentials::BearerToken(token)
            }
            (None, Some(key)) => {
                validate_static_credential(&key)?;
                AzureCredentials::ApiKey(key)
            }
            (None, None) if default_credential_policy == DefaultCredentialPolicy::AllowAzureCli => {
                AzureCredentials::DefaultCredential
            }
            (None, None) => {
                return Err(AuthError::Credentials(
                    "Explicit Azure credentials are required".to_string(),
                ));
            }
        };

        Ok(Self {
            credentials,
            resource,
            cached_token: Arc::new(RwLock::new(None)),
        })
    }

    /// Returns the type of credentials being used.
    pub fn credential_type(&self) -> &AzureCredentials {
        &self.credentials
    }

    pub async fn invalidate_token(&self) {
        *self.cached_token.write().await = None;
    }

    /// Retrieves a valid authentication token.
    ///
    /// This method implements an efficient token management strategy:
    /// 1. For API key auth, returns the API key directly
    /// 2. For bearer token auth, returns the pre-acquired token directly
    /// 3. For Azure credential chain:
    ///    a. Checks the cache for a valid token
    ///    b. Returns the cached token if not expired
    ///    c. Obtains a new token if needed or expired
    ///    d. Uses double-checked locking for thread safety
    ///
    /// # Returns
    /// * `Result<AuthToken, AuthError>` - A valid authentication token or an error
    pub async fn get_token(&self) -> Result<AuthToken, AuthError> {
        match &self.credentials {
            AzureCredentials::ApiKey(key) => Ok(AuthToken {
                token_type: "Bearer".to_string(),
                token_value: key.clone(),
            }),
            AzureCredentials::BearerToken(token) => Ok(AuthToken {
                token_type: "Bearer".to_string(),
                token_value: token.clone(),
            }),
            AzureCredentials::DefaultCredential => self.get_default_credential_token().await,
        }
    }

    async fn get_default_credential_token(&self) -> Result<AuthToken, AuthError> {
        // Try read lock first for better concurrency
        if let Some(cached) = self.cached_token.read().await.as_ref() {
            if cached.expires_at > Instant::now() {
                return Ok(cached.token.clone());
            }
        }

        // Take write lock only if needed
        let mut token_guard = self.cached_token.write().await;

        // Double-check expiration after acquiring write lock
        if let Some(cached) = token_guard.as_ref() {
            if cached.expires_at > Instant::now() {
                return Ok(cached.token.clone());
            }
        }

        let az = if cfg!(windows) { "az.cmd" } else { "az" };
        let mut command = tokio::process::Command::new(az);
        command
            .scrub_inherited_sensitive_environment()
            .args([
                "account",
                "get-access-token",
                "--resource",
                self.resource.as_str(),
                "--output",
                "json",
                "--only-show-errors",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .set_no_window()
            .env_remove("AZURE_CONFIG_DIR");
        configure_subprocess(&mut command);
        let mut child = command
            .spawn()
            .map_err(|_| AuthError::TokenExchange("Azure CLI could not be started".to_string()))?;
        let stdout = child.stdout.take().ok_or_else(|| {
            AuthError::TokenExchange("Azure CLI output is unavailable".to_string())
        })?;
        let mut stdout_task = tokio::spawn(read_azure_cli_stdout(stdout));
        let pid = child.id();
        let status = match tokio::time::timeout(AZURE_CLI_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) => status,
            Ok(Err(_)) => {
                terminate_azure_cli_process_group(pid);
                let _ = child.kill().await;
                stdout_task.abort();
                return Err(AuthError::TokenExchange(
                    "Azure CLI credential request failed".to_string(),
                ));
            }
            Err(_) => {
                terminate_azure_cli_process_group(pid);
                let _ = child.kill().await;
                stdout_task.abort();
                return Err(AuthError::TokenExchange(
                    "Azure CLI credential request timed out".to_string(),
                ));
            }
        };
        let stdout = match tokio::time::timeout(AZURE_CLI_STDOUT_TIMEOUT, &mut stdout_task).await {
            Ok(Ok(result)) => result?,
            Ok(Err(_)) => {
                terminate_azure_cli_process_group(pid);
                return Err(AuthError::TokenExchange(
                    "Azure CLI output task failed".to_string(),
                ));
            }
            Err(_) => {
                terminate_azure_cli_process_group(pid);
                stdout_task.abort();
                return Err(AuthError::TokenExchange(
                    "Azure CLI output timed out".to_string(),
                ));
            }
        };

        if !status.success() {
            return Err(AuthError::TokenExchange(
                "Azure CLI credential request failed".to_string(),
            ));
        }

        let token_response: TokenResponse = serde_json::from_slice(&stdout)
            .map_err(|_| AuthError::TokenExchange("Azure CLI returned invalid data".to_string()))?;
        let now = u64::try_from(chrono::Utc::now().timestamp())
            .map_err(|_| AuthError::TokenExchange("System clock is invalid".to_string()))?;
        let (token_response, cache_duration) = validate_cli_token_response(token_response, now)?;

        let auth_token = AuthToken {
            token_type: token_response.token_type,
            token_value: token_response.access_token,
        };

        let expires_at = Instant::now() + cache_duration;

        *token_guard = Some(CachedToken {
            token: auth_token.clone(),
            expires_at,
        });

        Ok(auth_token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiple_or_invalid_explicit_credentials_are_rejected() {
        assert!(AzureAuth::new(
            Some("key".to_string()),
            Some("token".to_string()),
            DefaultCredentialPolicy::AllowAzureCli,
        )
        .is_err());
        for credential in ["", " token", "token\nInjected: value"] {
            assert!(AzureAuth::new(
                Some(credential.to_string()),
                None,
                DefaultCredentialPolicy::AllowAzureCli,
            )
            .is_err());
        }
    }

    #[test]
    fn test_api_key_when_no_ad_token() {
        let auth = AzureAuth::new(
            Some("key".to_string()),
            None,
            DefaultCredentialPolicy::AllowAzureCli,
        )
        .unwrap();
        assert!(matches!(
            auth.credential_type(),
            AzureCredentials::ApiKey(_)
        ));
    }

    #[test]
    fn managed_runtime_requires_an_explicit_credential() {
        assert!(AzureAuth::new(
            None,
            None,
            DefaultCredentialPolicy::RequireExplicitCredential,
        )
        .is_err());
        let auth = AzureAuth::new(None, None, DefaultCredentialPolicy::AllowAzureCli).unwrap();
        assert!(matches!(
            auth.credential_type(),
            AzureCredentials::DefaultCredential
        ));
    }

    #[tokio::test]
    async fn test_bearer_token_get_token() {
        let auth = AzureAuth::new(
            None,
            Some("my-token".to_string()),
            DefaultCredentialPolicy::AllowAzureCli,
        )
        .unwrap();
        let token = auth.get_token().await.unwrap();
        assert_eq!(token.token_type, "Bearer");
        assert_eq!(token.token_value, "my-token");
    }

    #[test]
    fn authentication_debug_output_redacts_credentials_and_tokens() {
        let auth = AzureAuth::new(
            None,
            Some("entra-token-must-not-be-logged".to_string()),
            DefaultCredentialPolicy::AllowAzureCli,
        )
        .unwrap();
        let response = TokenResponse {
            access_token: "cli-token-must-not-be-logged".to_string(),
            token_type: "Bearer".to_string(),
            expires_on: 4600,
        };
        let rendered = format!("{auth:?} {response:?}");
        assert!(!rendered.contains("entra-token-must-not-be-logged"));
        assert!(!rendered.contains("cli-token-must-not-be-logged"));
        assert!(rendered.contains("[REDACTED]"));
    }

    #[test]
    fn cli_token_response_requires_safe_bearer_with_bounded_lifetime() {
        let valid = TokenResponse {
            access_token: "access-token".to_string(),
            token_type: "bearer".to_string(),
            expires_on: 4600,
        };
        let (valid, duration) = validate_cli_token_response(valid, 1000).unwrap();
        assert_eq!(valid.token_type, "Bearer");
        assert_eq!(duration, Duration::from_secs(3570));

        for response in [
            TokenResponse {
                access_token: String::new(),
                token_type: "Bearer".to_string(),
                expires_on: 4600,
            },
            TokenResponse {
                access_token: "token\nInjected: value".to_string(),
                token_type: "Bearer".to_string(),
                expires_on: 4600,
            },
            TokenResponse {
                access_token: "token".to_string(),
                token_type: "Basic".to_string(),
                expires_on: 4600,
            },
            TokenResponse {
                access_token: "token".to_string(),
                token_type: "Bearer".to_string(),
                expires_on: 1030,
            },
            TokenResponse {
                access_token: "token".to_string(),
                token_type: "Bearer".to_string(),
                expires_on: 1000 + MAX_AZURE_TOKEN_LIFETIME + 1,
            },
        ] {
            assert!(validate_cli_token_response(response, 1000).is_err());
        }
    }
}
