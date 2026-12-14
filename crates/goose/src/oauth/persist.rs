use rmcp::transport::auth::{AuthError, CredentialStore, StoredCredentials};
use serde::{Deserialize, Serialize};

use crate::config::{Config, ConfigError};

const PERSISTED_CREDENTIALS_VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistedCredentials {
    version: u8,
    credentials: StoredCredentials,
    requested_scopes: Option<Vec<String>>,
}

impl PersistedCredentials {
    fn current(credentials: StoredCredentials, requested_scopes: Option<Vec<String>>) -> Self {
        Self {
            version: PERSISTED_CREDENTIALS_VERSION,
            credentials,
            requested_scopes,
        }
    }

    fn validate(self) -> Result<Self, AuthError> {
        if self.version != PERSISTED_CREDENTIALS_VERSION {
            return Err(AuthError::InternalError(
                "OAuth credentials use an unsupported format".to_string(),
            ));
        }
        Ok(self)
    }
}

/// Goose-specific credential store that uses the Config system
///
/// This implementation stores OAuth credentials in the goose configuration
/// system, which handles secure storage (e.g., keychain integration).

#[derive(Clone)]
pub struct GooseCredentialStore {
    name: String,
}

impl GooseCredentialStore {
    pub fn new(name: String) -> Self {
        Self { name }
    }

    fn secret_key(&self) -> String {
        format!("oauth_creds_{}", self.name)
    }

    fn load_persisted(&self) -> Result<Option<PersistedCredentials>, AuthError> {
        let config = Config::global();
        let key = self.secret_key();

        match config.get_secret::<PersistedCredentials>(&key) {
            Ok(credentials) => credentials.validate().map(Some),
            Err(ConfigError::NotFound(_)) => Ok(None),
            Err(_) => Err(AuthError::InternalError(
                "OAuth credentials could not be loaded".to_string(),
            )),
        }
    }

    fn save_persisted(&self, credentials: PersistedCredentials) -> Result<(), AuthError> {
        let config = Config::global();
        let key = self.secret_key();

        config.set_secret(&key, &credentials).map_err(|_| {
            AuthError::InternalError("OAuth credentials could not be saved".to_string())
        })
    }

    pub fn load_requested_scopes(&self) -> Result<Option<Vec<String>>, AuthError> {
        Ok(self
            .load_persisted()?
            .and_then(|credentials| credentials.requested_scopes))
    }

    pub fn save_with_requested_scopes(
        &self,
        credentials: StoredCredentials,
        requested_scopes: Option<Vec<String>>,
    ) -> Result<(), AuthError> {
        self.save_persisted(PersistedCredentials::current(credentials, requested_scopes))
    }
}

#[async_trait::async_trait]
impl CredentialStore for GooseCredentialStore {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        Ok(self
            .load_persisted()?
            .map(|credentials| credentials.credentials))
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let requested_scopes = self.load_requested_scopes()?;
        self.save_with_requested_scopes(credentials, requested_scopes)
    }

    async fn clear(&self) -> Result<(), AuthError> {
        let config = Config::global();
        let key = self.secret_key();

        config.delete_secret(&key).map_err(|_| {
            AuthError::InternalError("OAuth credentials could not be cleared".to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credentials() -> StoredCredentials {
        StoredCredentials::new(
            "client-id".to_string(),
            None,
            vec!["scope.read".to_string()],
            Some(123),
        )
    }

    #[test]
    fn persisted_credentials_reject_flat_unversioned_shape() {
        let flat = serde_json::to_value(credentials()).unwrap();

        assert!(serde_json::from_value::<PersistedCredentials>(flat).is_err());
    }

    #[test]
    fn persisted_credentials_require_current_version() {
        let value = serde_json::to_value(PersistedCredentials {
            version: PERSISTED_CREDENTIALS_VERSION + 1,
            credentials: credentials(),
            requested_scopes: None,
        })
        .unwrap();
        let persisted: PersistedCredentials = serde_json::from_value(value).unwrap();

        assert!(persisted.validate().is_err());
    }

    #[test]
    fn persisted_credentials_round_trip_current_format() {
        let value = serde_json::to_value(PersistedCredentials::current(
            credentials(),
            Some(vec!["scope.read".to_string(), "scope.write".to_string()]),
        ))
        .unwrap();
        let persisted: PersistedCredentials = serde_json::from_value(value).unwrap();

        assert_eq!(persisted.version, PERSISTED_CREDENTIALS_VERSION);
        assert_eq!(persisted.credentials.client_id, "client-id");
        assert_eq!(
            persisted.requested_scopes,
            Some(vec!["scope.read".to_string(), "scope.write".to_string()])
        );
    }
}
