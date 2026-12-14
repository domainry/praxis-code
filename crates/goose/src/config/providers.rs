use super::base::{Config, ConfigError};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_yaml::Mapping;

const PROVIDERS_CONFIG_KEY: &str = "providers";
const ACTIVE_PROVIDER_KEY: &str = "active_provider";

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ProviderEntry {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub configured: bool,
}

fn parse_providers_map(raw: Mapping) -> Result<IndexMap<String, ProviderEntry>, ConfigError> {
    let mut map = IndexMap::with_capacity(raw.len());
    for (key, value) in raw {
        let key = key.as_str().ok_or_else(|| {
            ConfigError::DeserializeError("provider configuration keys must be strings".to_string())
        })?;
        map.insert(key.to_string(), serde_yaml::from_value(value)?);
    }
    Ok(map)
}

fn get_providers_map(config: &Config) -> Result<IndexMap<String, ProviderEntry>, ConfigError> {
    let raw: Mapping = config
        .get_optional_param(PROVIDERS_CONFIG_KEY)?
        .unwrap_or_default();
    parse_providers_map(raw)
}

pub fn get_provider_entry(
    config: &Config,
    name: &str,
) -> Result<Option<ProviderEntry>, ConfigError> {
    Ok(get_providers_map(config)?.get(name).cloned())
}

pub fn set_provider_entry(
    config: &Config,
    name: &str,
    entry: &ProviderEntry,
) -> Result<(), ConfigError> {
    let name = name.to_string();
    let entry = entry.clone();
    config.update_param::<Mapping, _, _>(PROVIDERS_CONFIG_KEY, |raw| {
        let mut map = parse_providers_map(raw)?;
        map.insert(name, entry);
        Ok(map)
    })
}

pub fn get_active_provider(config: &Config) -> Result<Option<String>, ConfigError> {
    if let Some(provider) = config.get_optional_runtime_or_env_param("GOOSE_PROVIDER")? {
        return Ok(Some(provider));
    }
    config.get_optional_persisted_param(ACTIVE_PROVIDER_KEY)
}

pub fn get_active_model(config: &Config) -> Result<Option<String>, ConfigError> {
    if let Some(model) = config.get_optional_runtime_or_env_param("GOOSE_MODEL")? {
        return Ok(Some(model));
    }
    if let Some(provider_name) = get_active_provider(config)? {
        if let Some(entry) = get_provider_entry(config, &provider_name)? {
            if !entry.model.is_empty() {
                return Ok(Some(entry.model));
            }
        }
    }
    Ok(None)
}

pub fn set_active_provider(config: &Config, name: &str, model: &str) -> Result<(), ConfigError> {
    let entry = ProviderEntry {
        enabled: true,
        model: model.to_string(),
        configured: true,
    };
    config.update_write_config_values(|values| {
        let raw = match values.get(PROVIDERS_CONFIG_KEY) {
            Some(value) => serde_yaml::from_value(value.clone())?,
            None => Mapping::new(),
        };
        let mut providers = parse_providers_map(raw)?;
        providers.insert(name.to_string(), entry);
        values.insert(
            serde_yaml::to_value(ACTIVE_PROVIDER_KEY)?,
            serde_yaml::to_value(name)?,
        );
        values.insert(
            serde_yaml::to_value(PROVIDERS_CONFIG_KEY)?,
            serde_yaml::to_value(providers)?,
        );
        Ok(())
    })
}

pub fn clear_active_provider(config: &Config) -> Result<(), ConfigError> {
    match config.delete(ACTIVE_PROVIDER_KEY) {
        Ok(()) | Err(ConfigError::NotFound(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tempfile::NamedTempFile;

    fn new_test_config() -> Config {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        Config::new_with_file_secrets(config_file.path(), secrets_file.path()).unwrap()
    }

    #[test]
    fn test_set_and_get_provider_entry() {
        let config = new_test_config();
        let entry = ProviderEntry {
            enabled: true,
            model: "gpt-4o".to_string(),
            configured: true,
        };
        set_provider_entry(&config, "openai", &entry).unwrap();

        let loaded = get_provider_entry(&config, "openai").unwrap().unwrap();
        assert!(loaded.enabled);
        assert_eq!(loaded.model, "gpt-4o");
        assert!(loaded.configured);
    }

    #[test]
    fn test_set_active_provider_writes_structured_keys() {
        let config = new_test_config();
        set_active_provider(&config, "claude-acp", "current").unwrap();

        let active: String = config.get_param(ACTIVE_PROVIDER_KEY).unwrap();
        assert_eq!(active, "claude-acp");

        let entry = get_provider_entry(&config, "claude-acp").unwrap().unwrap();
        assert!(entry.enabled);
        assert!(entry.configured);
        assert_eq!(entry.model, "current");
    }

    #[test]
    fn test_clear_active_provider_preserves_provider_entries() {
        let config = new_test_config();
        set_active_provider(&config, "openai", "gpt-4o").unwrap();

        clear_active_provider(&config).unwrap();

        assert!(get_active_provider(&config).unwrap().is_none());
        let entry = get_provider_entry(&config, "openai").unwrap().unwrap();
        assert_eq!(entry.model, "gpt-4o");
        assert!(entry.configured);
    }

    #[test]
    fn test_flat_provider_keys_are_not_persistent_provider_defaults() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", None::<&str>),
            ("GOOSE_MODEL", None::<&str>),
        ]);
        let config = new_test_config();
        config.set_param("GOOSE_PROVIDER", "anthropic").unwrap();
        config.set_param("GOOSE_MODEL", "claude").unwrap();

        assert!(get_active_provider(&config).unwrap().is_none());
        assert!(get_active_model(&config).unwrap().is_none());
    }

    #[test]
    fn runtime_seal_hides_process_provider_environment() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", Some("host-provider")),
            ("GOOSE_MODEL", Some("host-model")),
        ]);
        let config = new_test_config();
        config
            .install_runtime_overrides(HashMap::new(), HashMap::new())
            .unwrap();

        assert!(get_active_provider(&config).unwrap().is_none());
        assert!(get_active_model(&config).unwrap().is_none());
    }

    #[test]
    fn runtime_seal_uses_only_injected_provider_overrides() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", Some("host-provider")),
            ("GOOSE_MODEL", Some("host-model")),
        ]);
        let config = new_test_config();
        config
            .install_runtime_overrides(
                HashMap::from([
                    (
                        "GOOSE_PROVIDER".to_string(),
                        serde_json::Value::String("runtime-provider".to_string()),
                    ),
                    (
                        "GOOSE_MODEL".to_string(),
                        serde_json::Value::String("runtime-model".to_string()),
                    ),
                ]),
                HashMap::new(),
            )
            .unwrap();

        assert_eq!(
            get_active_provider(&config).unwrap().as_deref(),
            Some("runtime-provider")
        );
        assert_eq!(
            get_active_model(&config).unwrap().as_deref(),
            Some("runtime-model")
        );
    }

    #[test]
    fn test_get_active_model_from_provider_entry() {
        let config = new_test_config();
        set_active_provider(&config, "openai", "gpt-4o").unwrap();

        let result = get_active_model(&config).unwrap();
        assert_eq!(result, Some("gpt-4o".to_string()));
    }

    #[test]
    fn test_multiple_providers_preserved() {
        let config = new_test_config();
        set_active_provider(&config, "openai", "gpt-4o").unwrap();
        set_active_provider(&config, "anthropic", "claude-3-opus").unwrap();

        let openai = get_provider_entry(&config, "openai").unwrap().unwrap();
        assert_eq!(openai.model, "gpt-4o");
        assert!(openai.configured);

        let anthropic = get_provider_entry(&config, "anthropic").unwrap().unwrap();
        assert_eq!(anthropic.model, "claude-3-opus");
        assert!(anthropic.configured);

        assert_eq!(
            get_active_provider(&config).unwrap(),
            Some("anthropic".to_string())
        );
    }
}
