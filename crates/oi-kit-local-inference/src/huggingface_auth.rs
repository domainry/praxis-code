use crate::{config_resolver, paths::Paths};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const HUGGINGFACE_TOKEN_SECRET_KEY: &str = "HF_TOKEN";
pub const HUGGINGFACE_OAUTH_CACHE_PATH: &str = "huggingface/oauth/tokens.json";
const HUGGINGFACE_OAUTH_TOKEN_VERSION: u8 = 1;
const MAX_HUGGINGFACE_TOKEN_FILE_BYTES: usize = 64 * 1024;
const MAX_HUGGINGFACE_TOKEN_BYTES: usize = 16 * 1024;

pub type TokenResolver = fn() -> BoxFuture<'static, Result<Option<String>>>;

static TOKEN_RESOLVER: OnceLock<TokenResolver> = OnceLock::new();

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HuggingFaceTokenData {
    pub version: u8,
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for HuggingFaceTokenData {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HuggingFaceTokenData")
            .field("version", &self.version)
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl HuggingFaceTokenData {
    pub fn is_expired(&self) -> bool {
        self.expires_at
            .is_some_and(|expires_at| expires_at <= Utc::now())
    }
}

pub fn oauth_cache_path() -> PathBuf {
    Paths::in_config_dir(HUGGINGFACE_OAUTH_CACHE_PATH)
}

fn load_oauth_token_from_path(path: &Path) -> Result<Option<HuggingFaceTokenData>> {
    let contents = match read_private_token_file(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(anyhow!("Hugging Face OAuth token could not be loaded")),
    };
    let token: HuggingFaceTokenData = serde_json::from_str(&contents)
        .map_err(|_| anyhow!("Hugging Face OAuth token could not be loaded"))?;
    if token.version != HUGGINGFACE_OAUTH_TOKEN_VERSION {
        return Err(anyhow!("Hugging Face OAuth token version is unsupported"));
    }
    validate_token(&token.access_token)?;
    if let Some(refresh_token) = token.refresh_token.as_deref() {
        validate_token(refresh_token)?;
    }
    Ok(Some(token))
}

pub fn usable_oauth_token() -> Result<Option<String>> {
    let Some(token) = load_oauth_token_from_path(&oauth_cache_path())? else {
        return Ok(None);
    };
    if token.is_expired() {
        return Err(anyhow!("Hugging Face OAuth token is expired"));
    }
    Ok(Some(token.access_token))
}

pub fn hf_token_secret() -> Result<Option<String>> {
    validate_optional_token(config_resolver::string_param(HUGGINGFACE_TOKEN_SECRET_KEY)?)
}

pub fn set_token_resolver(resolve_token: TokenResolver) {
    let _ = TOKEN_RESOLVER.set(resolve_token);
}

pub async fn resolve_token_async() -> Result<Option<String>> {
    if let Some(resolve_token) = TOKEN_RESOLVER.get() {
        return validate_optional_token(resolve_token().await?);
    }

    resolve_token_from_sources(usable_oauth_token(), hf_token_secret)
}

fn resolve_token_from_sources(
    oauth_token: Result<Option<String>>,
    secret_source: impl FnOnce() -> Result<Option<String>>,
) -> Result<Option<String>> {
    if let Some(token) = oauth_token? {
        return Ok(Some(token));
    }
    secret_source()
}

fn validate_optional_token(token: Option<String>) -> Result<Option<String>> {
    token.map(validate_owned_token).transpose()
}

fn validate_owned_token(token: String) -> Result<String> {
    validate_token(&token)?;
    Ok(token)
}

fn validate_token(token: &str) -> Result<()> {
    let payload = token.trim_end_matches('=');
    if token.is_empty()
        || token.len() > MAX_HUGGINGFACE_TOKEN_BYTES
        || payload.is_empty()
        || payload.len() + token[payload.len()..].len() != token.len()
        || !payload.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'+' | b'/')
        })
        || !token[payload.len()..].bytes().all(|byte| byte == b'=')
    {
        return Err(anyhow!("Hugging Face token is invalid"));
    }
    Ok(())
}

fn read_private_token_file(path: &Path) -> io::Result<String> {
    use std::io::Read;

    let file = open_private_token_file(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_HUGGINGFACE_TOKEN_FILE_BYTES as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Hugging Face token file is invalid",
        ));
    }

    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take((MAX_HUGGINGFACE_TOKEN_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_HUGGINGFACE_TOKEN_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Hugging Face token file is too large",
        ));
    }
    String::from_utf8(bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Hugging Face token file is not UTF-8",
        )
    })
}

#[cfg(unix)]
fn open_private_token_file(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Hugging Face token file ownership or permissions are invalid",
        ));
    }
    Ok(file)
}

#[cfg(windows)]
fn open_private_token_file(path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use winapi::um::winbase::FILE_FLAG_OPEN_REPARSE_POINT;
    use winapi::um::winnt::FILE_ATTRIBUTE_REPARSE_POINT;

    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Hugging Face token file is not a regular file",
        ));
    }
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn open_private_token_file(path: &Path) -> io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new().read(true).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Hugging Face token file is not a regular file",
        ));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn token_path(directory: &TempDir) -> PathBuf {
        directory.path().join("tokens.json")
    }

    fn valid_token_data() -> HuggingFaceTokenData {
        HuggingFaceTokenData {
            version: HUGGINGFACE_OAUTH_TOKEN_VERSION,
            access_token: "hf_access-token.fixture".to_string(),
            refresh_token: Some("hf_refresh-token.fixture".to_string()),
            expires_at: Some(Utc::now() + chrono::Duration::minutes(5)),
        }
    }

    fn write_private_test_file(path: &Path, contents: impl AsRef<[u8]>) {
        std::fs::write(path, contents).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    #[test]
    fn token_debug_redacts_credentials() {
        let debug = format!(
            "{:?}",
            HuggingFaceTokenData {
                version: HUGGINGFACE_OAUTH_TOKEN_VERSION,
                access_token: "local-access-secret".to_string(),
                refresh_token: Some("local-refresh-secret".to_string()),
                expires_at: None,
            }
        );

        assert!(!debug.contains("local-access-secret"));
        assert!(!debug.contains("local-refresh-secret"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn current_private_token_document_loads() {
        let directory = tempfile::tempdir().unwrap();
        let path = token_path(&directory);
        write_private_test_file(&path, serde_json::to_vec(&valid_token_data()).unwrap());

        let loaded = load_oauth_token_from_path(&path).unwrap().unwrap();

        assert_eq!(loaded.version, HUGGINGFACE_OAUTH_TOKEN_VERSION);
        assert_eq!(loaded.access_token, "hf_access-token.fixture");
    }

    #[test]
    fn absent_token_document_is_not_an_error() {
        let directory = tempfile::tempdir().unwrap();

        assert!(load_oauth_token_from_path(&token_path(&directory))
            .unwrap()
            .is_none());
    }

    #[test]
    fn malformed_or_ambiguous_token_documents_fail_closed() {
        let directory = tempfile::tempdir().unwrap();
        let path = token_path(&directory);
        for document in [
            r#"{"access_token":"hf_token"}"#,
            r#"{"version":2,"access_token":"hf_token"}"#,
            r#"{"version":1,"access_token":"hf_token","unknown":true}"#,
            r#"{"version":1,"access_token":""}"#,
            r#"{"version":1,"access_token":"token\r\ninjected"}"#,
            "not-json",
        ] {
            write_private_test_file(&path, document);
            assert!(
                load_oauth_token_from_path(&path).is_err(),
                "accepted {document}"
            );
        }
    }

    #[test]
    fn oauth_failure_does_not_fall_back_to_another_token_source() {
        let result = resolve_token_from_sources(
            Err(anyhow!("OAuth token cache is invalid")),
            || -> Result<Option<String>> {
                panic!("secret source must not be queried after an OAuth cache failure")
            },
        );

        assert!(result.is_err());
    }

    #[test]
    fn missing_oauth_document_uses_explicit_secret_source() {
        let result = resolve_token_from_sources(Ok(None), || {
            Ok(Some("hf_secret-source.fixture".to_string()))
        })
        .unwrap();

        assert_eq!(result.as_deref(), Some("hf_secret-source.fixture"));
    }

    #[cfg(unix)]
    #[test]
    fn token_document_rejects_unsafe_file_boundaries() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target.json");
        write_private_test_file(&target, serde_json::to_vec(&valid_token_data()).unwrap());

        let symlink_path = directory.path().join("symlink.json");
        symlink(&target, &symlink_path).unwrap();
        assert!(load_oauth_token_from_path(&symlink_path).is_err());

        let public_path = directory.path().join("public.json");
        write_private_test_file(
            &public_path,
            serde_json::to_vec(&valid_token_data()).unwrap(),
        );
        std::fs::set_permissions(&public_path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(load_oauth_token_from_path(&public_path).is_err());

        let hardlink_path = directory.path().join("hardlink.json");
        std::fs::hard_link(&target, &hardlink_path).unwrap();
        assert!(load_oauth_token_from_path(&hardlink_path).is_err());

        let oversized_path = directory.path().join("oversized.json");
        write_private_test_file(
            &oversized_path,
            vec![b'x'; MAX_HUGGINGFACE_TOKEN_FILE_BYTES + 1],
        );
        assert!(load_oauth_token_from_path(&oversized_path).is_err());

        let non_utf8_path = directory.path().join("non-utf8.json");
        write_private_test_file(&non_utf8_path, [0xff, 0xfe]);
        assert!(load_oauth_token_from_path(&non_utf8_path).is_err());
    }
}
