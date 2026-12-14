use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PromptSourceViolation {
    SensitivePath,
    SecretMaterial,
    HiddenControl,
}

impl fmt::Display for PromptSourceViolation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::SensitivePath => "prompt source path is sensitive",
            Self::SecretMaterial => "prompt source contains credential material",
            Self::HiddenControl => "prompt source contains hidden control characters",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for PromptSourceViolation {}

pub(crate) struct PromptSourcePolicy;

impl PromptSourcePolicy {
    pub(crate) fn inspect(path: Option<&Path>, content: &str) -> Result<(), PromptSourceViolation> {
        if path.is_some_and(Self::is_sensitive_path) {
            return Err(PromptSourceViolation::SensitivePath);
        }
        if contains_hidden_control(content) {
            return Err(PromptSourceViolation::HiddenControl);
        }
        if contains_high_confidence_secret(content) {
            return Err(PromptSourceViolation::SecretMaterial);
        }
        Ok(())
    }

    pub(crate) fn is_sensitive_path(path: &Path) -> bool {
        let components = path
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .map(|component| component.to_ascii_lowercase())
            .collect::<Vec<_>>();
        if components.iter().any(|component| {
            matches!(
                component.as_str(),
                ".aws" | ".azure" | ".kube" | ".ssh" | ".gnupg"
            )
        }) {
            return true;
        }
        if components
            .windows(2)
            .any(|pair| pair == [".config", "gcloud"] || pair == [".docker", "config.json"])
        {
            return true;
        }

        let Some(file_name) = components.last() else {
            return false;
        };
        if file_name == ".env" || file_name.starts_with(".env.") {
            return true;
        }
        if matches!(
            file_name.as_str(),
            ".netrc"
                | ".npmrc"
                | ".pypirc"
                | "credentials"
                | "credentials.json"
                | "id_ed25519"
                | "id_rsa"
                | "service-account.json"
        ) {
            return true;
        }
        PathBuf::from(file_name)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(
                    extension,
                    "jks" | "key" | "keystore" | "p12" | "pem" | "pfx"
                )
            })
    }
}

pub(crate) fn contains_hidden_control(content: &str) -> bool {
    content.chars().any(|character| {
        (character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
            || matches!(
                character,
                '\u{200b}'
                    ..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2060}'..='\u{206f}'
                        | '\u{feff}'
                        | '\u{e0000}'..='\u{e007f}'
            )
    })
}

fn contains_high_confidence_secret(content: &str) -> bool {
    let upper = content.to_ascii_uppercase();
    if upper.contains("-----BEGIN PRIVATE KEY-----")
        || upper.contains("-----BEGIN RSA PRIVATE KEY-----")
        || upper.contains("-----BEGIN EC PRIVATE KEY-----")
        || upper.contains("-----BEGIN OPENSSH PRIVATE KEY-----")
    {
        return true;
    }
    if contains_token_prefix(content, "github_pat_", 20)
        || contains_token_prefix(content, "ghp_", 24)
        || contains_token_prefix(content, "gho_", 24)
        || contains_token_prefix(content, "xoxb-", 20)
        || contains_token_prefix(content, "xoxp-", 20)
        || contains_token_prefix(content, "sk-", 24)
        || contains_aws_access_key(content)
    {
        return true;
    }

    content.lines().any(line_contains_secret_assignment)
}

fn contains_token_prefix(content: &str, prefix: &str, minimum_tail: usize) -> bool {
    content.match_indices(prefix).any(|(start, _)| {
        content.get(start + prefix.len()..).is_some_and(|tail| {
            tail.chars()
                .take_while(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
                })
                .count()
                >= minimum_tail
        })
    })
}

fn contains_aws_access_key(content: &str) -> bool {
    ["AKIA", "ASIA"].into_iter().any(|prefix| {
        content.match_indices(prefix).any(|(start, _)| {
            content.get(start + prefix.len()..).is_some_and(|tail| {
                tail.chars()
                    .take(16)
                    .filter(|character| {
                        character.is_ascii_uppercase() || character.is_ascii_digit()
                    })
                    .count()
                    == 16
            })
        })
    })
}

fn line_contains_secret_assignment(line: &str) -> bool {
    let line = line.trim().strip_prefix("export ").unwrap_or(line.trim());
    let Some((key, value)) = line.split_once('=').or_else(|| line.split_once(':')) else {
        return false;
    };
    let key = key
        .trim()
        .trim_matches(|character| matches!(character, '\'' | '"'));
    if key.is_empty()
        || !key
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        return false;
    }
    let key = key.to_ascii_uppercase().replace('-', "_");
    if !matches_sensitive_key(&key) {
        return false;
    }

    let value = value
        .trim()
        .trim_end_matches(',')
        .trim()
        .trim_matches(|character| matches!(character, '\'' | '"'));
    looks_like_secret_value(value)
}

fn matches_sensitive_key(key: &str) -> bool {
    key == "PASSWORD"
        || key == "TOKEN"
        || key.ends_with("_PASSWORD")
        || key.ends_with("_TOKEN")
        || key.ends_with("_SECRET")
        || key.ends_with("_API_KEY")
        || key.ends_with("_ACCESS_KEY")
        || key.ends_with("_PRIVATE_KEY")
        || key.ends_with("_CLIENT_SECRET")
}

fn looks_like_secret_value(value: &str) -> bool {
    if value.len() < 12 || value.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if value.starts_with('$')
        || value.starts_with('<')
        || value.starts_with("{{")
        || lower.contains("example")
        || lower.contains("placeholder")
        || lower.contains("redacted")
        || lower.contains("changeme")
        || lower.contains("your_")
        || lower.contains("your-")
        || lower.starts_with("dummy")
        || lower.starts_with("sample")
        || lower.starts_with("test")
    {
        return false;
    }
    !value
        .chars()
        .all(|character| matches!(character, '*' | 'x' | 'X' | '-' | '_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_sensitive_paths_without_blocking_security_documentation() {
        assert!(PromptSourcePolicy::is_sensitive_path(Path::new(
            ".env.local"
        )));
        assert!(PromptSourcePolicy::is_sensitive_path(Path::new(
            ".aws/credentials"
        )));
        assert!(PromptSourcePolicy::is_sensitive_path(Path::new(
            "keys/service.pem"
        )));
        assert!(!PromptSourcePolicy::is_sensitive_path(Path::new(
            "docs/secret-handling.md"
        )));
    }

    #[test]
    fn rejects_credentials_but_allows_placeholders_and_prose() {
        assert_eq!(
            PromptSourcePolicy::inspect(None, "OPENAI_API_KEY=sk-abcdefghijklmnopqrstuvwxyz012345"),
            Err(PromptSourceViolation::SecretMaterial)
        );
        assert!(PromptSourcePolicy::inspect(None, "OPENAI_API_KEY=${OPENAI_API_KEY}").is_ok());
        assert!(PromptSourcePolicy::inspect(
            None,
            "Document how API tokens are supplied by the trusted gateway."
        )
        .is_ok());
    }

    #[test]
    fn rejects_hidden_instruction_controls() {
        assert_eq!(
            PromptSourcePolicy::inspect(None, "visible\u{202e}hidden"),
            Err(PromptSourceViolation::HiddenControl)
        );
    }
}
