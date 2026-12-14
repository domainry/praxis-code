use super::base::{Config, ConfigError, PERSISTED_EXTENSION_SECRET_PREFIX};
use crate::agents::extension::{Envs, PlatformExtensionDef, TransportConfig, PLATFORM_EXTENSIONS};
use crate::agents::ExtensionConfig;
use indexmap::IndexMap;
use regex::Regex;
use reqwest::header::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_yaml::Mapping;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::str::FromStr;
use std::sync::LazyLock;

pub const DEFAULT_EXTENSION: &str = "developer";
pub const DEFAULT_EXTENSION_TIMEOUT: u64 = 300;
pub const DEFAULT_EXTENSION_DESCRIPTION: &str = "";
pub const DEFAULT_DISPLAY_NAME: &str = "Developer";
const EXTENSIONS_CONFIG_KEY: &str = "extensions";
const PLATFORM_EXTENSIONS_CONFIG_KEY: &str = "platform_extensions";

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct ExtensionEntry {
    pub enabled: bool,
    #[serde(flatten)]
    pub config: ExtensionConfig,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PlatformExtensionSelection {
    enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    available_tools: Vec<String>,
}

pub use oi_kit_agent::extension::name_to_key;

pub(crate) fn is_extension_available(config: &ExtensionConfig) -> bool {
    match config {
        ExtensionConfig::Platform { name, .. } => {
            crate::agents::extension::PLATFORM_EXTENSIONS.contains_key(name_to_key(name).as_str())
        }
        _ => true,
    }
}

fn inject_name_if_missing(key: &str, value: serde_yaml::Value) -> serde_yaml::Value {
    let name_key = serde_yaml::Value::String("name".to_string());
    if let serde_yaml::Value::Mapping(mut map) = value {
        if !map.contains_key(&name_key) {
            map.insert(name_key, serde_yaml::Value::String(key.to_string()));
        }
        serde_yaml::Value::Mapping(map)
    } else {
        value
    }
}

fn invalid_extension_config(message: impl Into<String>) -> ConfigError {
    ConfigError::DeserializeError(message.into())
}

static SECRET_REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\$(?:\{([A-Za-z_][A-Za-z0-9_]*)\}|([A-Za-z_][A-Za-z0-9_]*))")
        .expect("valid extension secret reference regex")
});

fn exact_secret_reference(value: &str) -> Option<&str> {
    let captures = SECRET_REFERENCE.captures(value)?;
    let whole = captures.get(0)?;
    if whole.as_str().len() != value.len() {
        return None;
    }
    captures
        .get(1)
        .or_else(|| captures.get(2))
        .map(|key| key.as_str())
}

fn validate_secret_references(value: &str, declared: &HashSet<&str>) -> Result<(), ConfigError> {
    let mut remaining = value;
    while let Some(offset) = remaining.find('$') {
        remaining = remaining.get(offset..).ok_or_else(|| {
            invalid_extension_config("extension contains an invalid secret reference")
        })?;
        let captures = SECRET_REFERENCE.captures(remaining).ok_or_else(|| {
            invalid_extension_config("extension contains an invalid secret reference")
        })?;
        let whole = captures.get(0).ok_or_else(|| {
            invalid_extension_config("extension contains an invalid secret reference")
        })?;
        let key = captures
            .get(1)
            .or_else(|| captures.get(2))
            .map(|key| key.as_str())
            .ok_or_else(|| {
                invalid_extension_config("extension contains an invalid secret reference")
            })?;
        if !declared.contains(key) {
            return Err(invalid_extension_config(format!(
                "extension references undeclared secret '{key}'"
            )));
        }
        remaining = remaining.get(whole.end()..).ok_or_else(|| {
            invalid_extension_config("extension contains an invalid secret reference")
        })?;
    }
    Ok(())
}

fn validate_extension_name(name: &str) -> Result<(), ConfigError> {
    if name.trim().is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return Err(invalid_extension_config("extension name is invalid"));
    }
    Ok(())
}

fn validate_env_keys(env_keys: &[String]) -> Result<HashSet<&str>, ConfigError> {
    let mut declared = HashSet::with_capacity(env_keys.len());
    let mut case_folded = HashSet::with_capacity(env_keys.len());
    for key in env_keys {
        Envs::validate_key(key).map_err(|error| invalid_extension_config(error.to_string()))?;
        if !declared.insert(key.as_str()) || !case_folded.insert(key.to_ascii_uppercase()) {
            return Err(invalid_extension_config(format!(
                "extension secret key '{key}' is duplicated"
            )));
        }
    }
    Ok(declared)
}

fn validate_env_templates(envs: &Envs, declared: &HashSet<&str>) -> Result<(), ConfigError> {
    for value in envs.get_env().values() {
        if exact_secret_reference(value).is_none_or(|key| !declared.contains(key)) {
            return Err(invalid_extension_config(
                "extension environment values must be exact declared secret references",
            ));
        }
    }
    Ok(())
}

fn is_loopback_url(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn contains_sensitive_process_argument(argument: &str) -> bool {
    let normalized = argument.to_ascii_lowercase().replace('_', "-");
    let option = normalized
        .split_once('=')
        .map(|(name, _)| name)
        .unwrap_or(&normalized);
    matches!(
        option.trim_start_matches('-'),
        "access-key"
            | "api-key"
            | "apikey"
            | "auth-token"
            | "authorization"
            | "client-secret"
            | "credential"
            | "password"
            | "private-key"
            | "secret"
            | "token"
    ) || [
        "authorization:",
        "access-key=",
        "api-key=",
        "apikey=",
        "client-secret=",
        "credential=",
        "password=",
        "private-key=",
        "secret=",
        "token=",
    ]
    .iter()
    .any(|marker| normalized.contains(marker))
}

fn validate_available_tools(tools: &[String]) -> Result<(), ConfigError> {
    let mut unique = HashSet::with_capacity(tools.len());
    for tool in tools {
        if tool.trim().is_empty()
            || tool.len() > 256
            || tool.chars().any(char::is_control)
            || !unique.insert(tool)
        {
            return Err(invalid_extension_config(
                "extension tool allowlist is invalid",
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_persisted_extension_config(
    config: &ExtensionConfig,
) -> Result<(), ConfigError> {
    validate_extension_name(&config.name())?;
    match config {
        ExtensionConfig::Builtin {
            available_tools, ..
        }
        | ExtensionConfig::Platform {
            available_tools, ..
        } => validate_available_tools(available_tools),
        ExtensionConfig::External(TransportConfig::Stdio {
            cmd,
            args,
            envs,
            env_keys,
            cwd,
            available_tools,
            ..
        }) => {
            if cmd.trim().is_empty() || cmd.contains('\0') {
                return Err(invalid_extension_config("extension command is invalid"));
            }
            if cwd.as_ref().is_some_and(|cwd| cwd.contains('\0')) {
                return Err(invalid_extension_config(
                    "extension process working directory is invalid",
                ));
            }
            let declared = validate_env_keys(env_keys)?;
            validate_env_templates(envs, &declared)?;
            if args.iter().any(|argument| {
                argument.contains('\0') || contains_sensitive_process_argument(argument)
            }) {
                return Err(invalid_extension_config(
                    "extension process arguments are invalid or contain credential-bearing options",
                ));
            }
            validate_available_tools(available_tools)
        }
        ExtensionConfig::External(TransportConfig::StreamableHttp {
            uri,
            envs,
            env_keys,
            headers,
            socket,
            client_id,
            client_secret_key,
            scopes,
            available_tools,
            ..
        }) => {
            let declared = validate_env_keys(env_keys)?;
            validate_env_templates(envs, &declared)?;
            let parsed = url::Url::parse(uri)
                .map_err(|_| invalid_extension_config("extension HTTP URI is invalid"))?;
            if parsed.host().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.fragment().is_some()
                || !(parsed.scheme() == "https"
                    || parsed.scheme() == "http" && is_loopback_url(&parsed))
            {
                return Err(invalid_extension_config(
                    "extension HTTP URI must use HTTPS or literal loopback HTTP without credentials or fragments",
                ));
            }
            validate_secret_references(uri, &declared)?;
            for (name, value) in parsed.query_pairs() {
                if name.is_empty()
                    || !value.is_empty()
                        && exact_secret_reference(&value).is_none_or(|key| !declared.contains(key))
                {
                    return Err(invalid_extension_config(
                        "extension HTTP query values must be empty or exact declared secret references",
                    ));
                }
            }
            let mut header_names = HashSet::with_capacity(headers.len());
            for (name, value) in headers {
                let header = HeaderName::from_str(name).map_err(|_| {
                    invalid_extension_config("extension HTTP header name is invalid")
                })?;
                if !header_names.insert(header.as_str().to_string()) {
                    return Err(invalid_extension_config(
                        "extension HTTP header name is duplicated",
                    ));
                }
                if exact_secret_reference(value).is_none_or(|key| !declared.contains(key)) {
                    return Err(invalid_extension_config(
                        "extension HTTP header values must be exact declared secret references",
                    ));
                }
            }
            if socket
                .as_ref()
                .is_some_and(|socket| socket.trim().is_empty() || socket.contains('\0'))
            {
                return Err(invalid_extension_config("extension socket is invalid"));
            }
            if let Some(client_id) = client_id {
                if client_id.trim().is_empty() || client_id.contains('\0') {
                    return Err(invalid_extension_config(
                        "extension OAuth client ID is invalid",
                    ));
                }
                validate_secret_references(client_id, &declared)?;
            }
            if let Some(key) = client_secret_key {
                Envs::validate_key(key)
                    .map_err(|error| invalid_extension_config(error.to_string()))?;
            }
            if scopes.iter().any(|scope| {
                scope.trim().is_empty() || scope.len() > 256 || scope.chars().any(char::is_control)
            }) {
                return Err(invalid_extension_config("extension OAuth scope is invalid"));
            }
            validate_available_tools(available_tools)
        }
    }
}

pub struct PreparedExtension {
    pub config: ExtensionConfig,
    pub secret_updates: Vec<(String, serde_json::Value)>,
}

impl std::fmt::Debug for PreparedExtension {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedExtension")
            .field("extension_key", &self.config.key())
            .field("secret_updates", &"[REDACTED]")
            .field("secret_update_count", &self.secret_updates.len())
            .finish()
    }
}

fn scoped_extension_secret_key(extension_key: &str, kind: &str, field: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(extension_key.as_bytes());
    hasher.update([0]);
    hasher.update(kind.as_bytes());
    hasher.update([0]);
    hasher.update(field.as_bytes());
    let digest = hasher.finalize();
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    format!("{PERSISTED_EXTENSION_SECRET_PREFIX}{encoded}")
}

fn is_persisted_extension_secret(key: &str) -> bool {
    key.strip_prefix(PERSISTED_EXTENSION_SECRET_PREFIX)
        .is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

fn persisted_extension_secret_keys(config: &ExtensionConfig) -> HashSet<String> {
    match config {
        ExtensionConfig::External(TransportConfig::Stdio { env_keys, .. })
        | ExtensionConfig::External(TransportConfig::StreamableHttp { env_keys, .. }) => env_keys
            .iter()
            .filter(|key| is_persisted_extension_secret(key))
            .cloned()
            .collect(),
        ExtensionConfig::Builtin { .. } | ExtensionConfig::Platform { .. } => HashSet::new(),
    }
}

fn prepare_env_values(
    extension_key: &str,
    envs: &mut Envs,
    env_keys: &mut Vec<String>,
    secret_updates: &mut Vec<(String, serde_json::Value)>,
) -> Result<(), ConfigError> {
    let mut values = envs.get_env().into_iter().collect::<Vec<_>>();
    values.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let mut templates = std::collections::HashMap::with_capacity(values.len());
    let mut declared = env_keys.iter().cloned().collect::<HashSet<_>>();
    for (name, value) in values {
        Envs::validate_key(&name).map_err(|error| invalid_extension_config(error.to_string()))?;
        if value.contains('\0') {
            return Err(invalid_extension_config(
                "extension environment value is invalid",
            ));
        }
        let secret_key = match exact_secret_reference(&value) {
            Some(key) if declared.contains(key) => key.to_string(),
            Some(_) => {
                return Err(invalid_extension_config(
                    "extension environment references an undeclared secret",
                ))
            }
            None => {
                if declared.remove(&name) {
                    env_keys.retain(|key| key != &name);
                }
                let key = scoped_extension_secret_key(extension_key, "env", &name);
                if declared.insert(key.clone()) {
                    env_keys.push(key.clone());
                }
                secret_updates.push((key.clone(), serde_json::Value::String(value)));
                key
            }
        };
        templates.insert(name, format!("${{{secret_key}}}"));
    }
    *envs =
        Envs::try_new(templates).map_err(|error| invalid_extension_config(error.to_string()))?;
    Ok(())
}

fn prepare_header_values(
    extension_key: &str,
    headers: &mut std::collections::HashMap<String, String>,
    env_keys: &mut Vec<String>,
    secret_updates: &mut Vec<(String, serde_json::Value)>,
) -> Result<(), ConfigError> {
    let mut values = std::mem::take(headers).into_iter().collect::<Vec<_>>();
    values.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let mut prepared = std::collections::HashMap::with_capacity(values.len());
    let mut declared = env_keys.iter().cloned().collect::<HashSet<_>>();
    let mut normalized_names = HashSet::with_capacity(values.len());
    for (name, value) in values {
        let header = HeaderName::from_str(&name)
            .map_err(|_| invalid_extension_config("extension HTTP header name is invalid"))?;
        if !normalized_names.insert(header.as_str().to_string()) {
            return Err(invalid_extension_config(
                "extension HTTP header name is duplicated",
            ));
        }
        HeaderValue::from_str(&value)
            .map_err(|_| invalid_extension_config("extension HTTP header value is invalid"))?;
        let secret_key = match exact_secret_reference(&value) {
            Some(key) if declared.contains(key) => key.to_string(),
            Some(_) => {
                return Err(invalid_extension_config(
                    "extension HTTP header references an undeclared secret",
                ))
            }
            None => {
                let key = scoped_extension_secret_key(extension_key, "header", header.as_str());
                if declared.insert(key.clone()) {
                    env_keys.push(key.clone());
                }
                secret_updates.push((key.clone(), serde_json::Value::String(value)));
                key
            }
        };
        prepared.insert(name, format!("${{{secret_key}}}"));
    }
    *headers = prepared;
    Ok(())
}

pub fn prepare_extension_for_persistence(
    mut config: ExtensionConfig,
) -> Result<PreparedExtension, ConfigError> {
    let extension_key = config.key();
    let mut secret_updates = Vec::new();
    match &mut config {
        ExtensionConfig::External(TransportConfig::Stdio { envs, env_keys, .. }) => {
            prepare_env_values(&extension_key, envs, env_keys, &mut secret_updates)?
        }
        ExtensionConfig::External(TransportConfig::StreamableHttp {
            envs,
            env_keys,
            headers,
            ..
        }) => {
            prepare_env_values(&extension_key, envs, env_keys, &mut secret_updates)?;
            prepare_header_values(&extension_key, headers, env_keys, &mut secret_updates)?;
        }
        ExtensionConfig::Builtin { .. } | ExtensionConfig::Platform { .. } => {}
    }
    validate_persisted_extension_config(&config)?;
    Ok(PreparedExtension {
        config,
        secret_updates,
    })
}

fn persisted_extension_entry_with_config(
    config: &Config,
    key: &str,
) -> Result<Option<ExtensionEntry>, ConfigError> {
    let raw: Mapping = config
        .get_optional_param(EXTENSIONS_CONFIG_KEY)?
        .unwrap_or_default();
    Ok(parse_extensions_map(&raw)?.shift_remove(&name_to_key(key)))
}

pub fn set_prepared_extension(
    enabled: bool,
    prepared: PreparedExtension,
) -> Result<(), ConfigError> {
    set_prepared_extension_with_config(Config::global(), enabled, prepared)
}

fn set_prepared_extension_with_config(
    config: &Config,
    enabled: bool,
    prepared: PreparedExtension,
) -> Result<(), ConfigError> {
    validate_persisted_extension_config(&prepared.config)?;
    let key = prepared.config.key();
    let old_keys = persisted_extension_entry_with_config(config, &key)?
        .as_ref()
        .map(|entry| persisted_extension_secret_keys(&entry.config))
        .unwrap_or_default();
    let new_keys = persisted_extension_secret_keys(&prepared.config);
    let mut deletes = old_keys.difference(&new_keys).cloned().collect::<Vec<_>>();
    deletes.sort_unstable();

    set_extension_with_config(
        config,
        ExtensionEntry {
            enabled: false,
            config: prepared.config,
        },
    )?;
    config.replace_secret_values(&prepared.secret_updates, &deletes)?;

    if enabled && !set_extension_enabled_with_config(config, &key, true)? {
        return Err(invalid_extension_config(
            "saved extension could not be enabled",
        ));
    }
    Ok(())
}

fn parse_extensions_map(raw: &Mapping) -> Result<IndexMap<String, ExtensionEntry>, ConfigError> {
    let mut extensions_map = IndexMap::with_capacity(raw.len());
    for (k, v) in raw {
        let key = k
            .as_str()
            .ok_or_else(|| invalid_extension_config("extension keys must be strings"))?;

        let v = inject_name_if_missing(key, v.clone());
        let entry = serde_yaml::from_value::<ExtensionEntry>(v)
            .map_err(|_| invalid_extension_config(format!("extension entry '{key}' is invalid")))?;
        validate_persisted_extension_config(&entry.config)?;
        if !is_extension_available(&entry.config) {
            return Err(invalid_extension_config(format!(
                "extension entry '{key}' is unavailable"
            )));
        }
        let canonical_key = entry.config.key();
        if name_to_key(key) != canonical_key || extensions_map.contains_key(&canonical_key) {
            return Err(invalid_extension_config(format!(
                "extension entry '{key}' does not have a unique canonical key"
            )));
        }
        extensions_map.insert(canonical_key, entry);
    }

    Ok(extensions_map)
}

fn code_owned_platform_entry(
    definition: &PlatformExtensionDef,
    selection: Option<PlatformExtensionSelection>,
) -> ExtensionEntry {
    let (enabled, available_tools) = selection
        .map(|selection| (selection.enabled, selection.available_tools))
        .unwrap_or_else(|| (definition.default_enabled, Vec::new()));

    ExtensionEntry {
        enabled,
        config: ExtensionConfig::Platform {
            name: definition.name.to_string(),
            description: definition.description.to_string(),
            display_name: Some(definition.display_name.to_string()),
            bundled: Some(true),
            available_tools,
        },
    }
}

fn resolve_code_owned_platform_extensions(
    mut extensions: IndexMap<String, ExtensionEntry>,
    mut selections: IndexMap<String, PlatformExtensionSelection>,
) -> IndexMap<String, ExtensionEntry> {
    extensions.retain(|_, entry| !matches!(&entry.config, ExtensionConfig::Platform { .. }));
    let mut definitions = PLATFORM_EXTENSIONS.values().collect::<Vec<_>>();
    definitions.sort_unstable_by_key(|definition| name_to_key(definition.name));

    for definition in definitions {
        let key = name_to_key(definition.name);
        extensions.shift_remove(&key);
        let selection = selections.shift_remove(&key);
        extensions.insert(key, code_owned_platform_entry(definition, selection));
    }

    extensions
}

fn platform_extension_selections_with_config(
    config: &Config,
) -> Result<IndexMap<String, PlatformExtensionSelection>, ConfigError> {
    let raw: Mapping = config
        .get_optional_param(PLATFORM_EXTENSIONS_CONFIG_KEY)?
        .unwrap_or_default();
    parse_platform_extension_selections(&raw)
}

fn parse_platform_extension_selections(
    raw: &Mapping,
) -> Result<IndexMap<String, PlatformExtensionSelection>, ConfigError> {
    let mut selections = IndexMap::new();
    for (key, value) in raw {
        let key = key
            .as_str()
            .map(name_to_key)
            .ok_or_else(|| invalid_extension_config("platform extension keys must be strings"))?;
        if !PLATFORM_EXTENSIONS.contains_key(key.as_str()) {
            return Err(invalid_extension_config(format!(
                "platform extension selection '{key}' is unavailable"
            )));
        }
        let selection = serde_yaml::from_value(value.clone()).map_err(|_| {
            invalid_extension_config(format!("platform extension selection '{key}' is invalid"))
        })?;
        selections.insert(key, selection);
    }
    Ok(selections)
}

fn get_extensions_map_with_config(
    config: &Config,
) -> Result<IndexMap<String, ExtensionEntry>, ConfigError> {
    let raw: Mapping = config
        .get_optional_param(EXTENSIONS_CONFIG_KEY)?
        .unwrap_or_default();

    Ok(resolve_code_owned_platform_extensions(
        parse_extensions_map(&raw)?,
        platform_extension_selections_with_config(config)?,
    ))
}

fn get_extensions_map() -> Result<IndexMap<String, ExtensionEntry>, ConfigError> {
    get_extensions_map_with_config(Config::global())
}

fn set_platform_extension_selection_with_config(
    config: &Config,
    key: &str,
    selection: PlatformExtensionSelection,
) -> Result<bool, ConfigError> {
    let key = name_to_key(key);
    if !PLATFORM_EXTENSIONS.contains_key(key.as_str()) {
        return Ok(false);
    }
    let value = serde_yaml::to_value(selection)?;
    config.update_param::<Mapping, Mapping, _>(
        PLATFORM_EXTENSIONS_CONFIG_KEY,
        |mut selections| {
            parse_platform_extension_selections(&selections)?;
            selections.insert(serde_yaml::Value::String(key), value);
            parse_platform_extension_selections(&selections)?;
            Ok(selections)
        },
    )?;
    Ok(true)
}

fn remove_platform_extension_selection_with_config(
    config: &Config,
    key: &str,
) -> Result<bool, ConfigError> {
    let key = name_to_key(key);
    if !PLATFORM_EXTENSIONS.contains_key(key.as_str()) {
        return Ok(false);
    }
    config.update_param::<Mapping, Mapping, _>(
        PLATFORM_EXTENSIONS_CONFIG_KEY,
        |mut selections| {
            parse_platform_extension_selections(&selections)?;
            selections.shift_remove(serde_yaml::Value::String(key));
            parse_platform_extension_selections(&selections)?;
            Ok(selections)
        },
    )?;
    Ok(true)
}

enum ExtensionMutation {
    Upsert(String, Box<ExtensionEntry>),
    Remove(String),
    Noop,
}

fn with_raw_extensions_mapping<F>(config: &Config, mutate: F) -> Result<(), ConfigError>
where
    F: FnOnce(&mut IndexMap<String, ExtensionEntry>) -> ExtensionMutation,
{
    config.update_param::<Mapping, Mapping, _>(EXTENSIONS_CONFIG_KEY, |mut raw| {
        let mut extensions = parse_extensions_map(&raw)?;

        match mutate(&mut extensions) {
            ExtensionMutation::Upsert(key, entry) => {
                raw.insert(serde_yaml::Value::String(key), serde_yaml::to_value(entry)?);
            }
            ExtensionMutation::Remove(key) => {
                raw.shift_remove(key.as_str());
            }
            ExtensionMutation::Noop => {}
        }

        parse_extensions_map(&raw)?;
        Ok(raw)
    })
}

pub fn get_extension_by_name(name: &str) -> Result<Option<ExtensionConfig>, ConfigError> {
    get_extension_by_name_with_config(Config::global(), name)
}

fn get_extension_by_name_with_config(
    config: &Config,
    name: &str,
) -> Result<Option<ExtensionConfig>, ConfigError> {
    let extensions = get_extensions_map_with_config(config)?;
    let key = name_to_key(name);

    if let Some(entry) = extensions
        .values()
        .find(|entry| entry.config.name() == name)
        .or_else(|| extensions.get(&key))
    {
        return Ok(Some(entry.config.clone()));
    }

    Ok(get_available_extensions()
        .into_iter()
        .find(|config| config.name() == name || config.key() == key))
}

pub fn set_extension(entry: ExtensionEntry) -> Result<(), ConfigError> {
    let enabled = entry.enabled;
    let prepared = prepare_extension_for_persistence(entry.config)?;
    set_prepared_extension_with_config(Config::global(), enabled, prepared)
}

fn set_extension_with_config(config: &Config, entry: ExtensionEntry) -> Result<(), ConfigError> {
    if let ExtensionConfig::Platform {
        available_tools, ..
    } = &entry.config
    {
        let updated = set_platform_extension_selection_with_config(
            config,
            &entry.config.key(),
            PlatformExtensionSelection {
                enabled: entry.enabled,
                available_tools: available_tools.clone(),
            },
        )?;
        if !updated {
            return Err(invalid_extension_config(format!(
                "platform extension '{}' is unavailable",
                entry.config.name()
            )));
        }
        return Ok(());
    }
    let key = entry.config.key();
    with_raw_extensions_mapping(config, |_| ExtensionMutation::Upsert(key, Box::new(entry)))
}

pub(crate) fn add_extensions(config: &Config, entries: &[ExtensionEntry]) -> anyhow::Result<()> {
    anyhow::ensure!(
        std::env::var_os("EXTENSIONS").is_none(),
        "cannot import while the EXTENSIONS environment override is set"
    );
    config.update_write_config(|values| {
        let mut occupied: std::collections::HashSet<_> = get_available_extensions()
            .into_iter()
            .map(|extension| extension.key())
            .chain(PLATFORM_EXTENSIONS.keys().map(|name| name_to_key(name)))
            .collect();
        for source in config.get_param_source_values::<Mapping>(EXTENSIONS_CONFIG_KEY)? {
            for (key, entry) in parse_extensions_map(&source)? {
                occupied.insert(name_to_key(&key));
                occupied.insert(entry.config.key());
            }
        }
        let extension_key = serde_yaml::Value::String(EXTENSIONS_CONFIG_KEY.into());
        let extensions = values
            .entry(extension_key)
            .or_insert_with(|| serde_yaml::Value::Mapping(Mapping::new()));
        let extensions = extensions
            .as_mapping_mut()
            .ok_or_else(|| anyhow::anyhow!("invalid extensions mapping"))?;
        parse_extensions_map(extensions)?;
        for entry in entries {
            let key = entry.config.key();
            anyhow::ensure!(
                occupied.insert(key.clone()),
                "extension '{}' already exists",
                entry.config.name()
            );
            extensions.insert(key.into(), serde_yaml::to_value(entry)?);
        }
        parse_extensions_map(extensions)?;
        Ok(())
    })
}

pub fn remove_extension(key: &str) -> Result<(), ConfigError> {
    remove_extension_with_config(Config::global(), key)
}

fn remove_extension_with_config(config: &Config, key: &str) -> Result<(), ConfigError> {
    if remove_platform_extension_selection_with_config(config, key)? {
        return Ok(());
    }

    let key = name_to_key(key);
    let Some(mut existing) = persisted_extension_entry_with_config(config, &key)? else {
        return with_raw_extensions_mapping(config, |_| ExtensionMutation::Remove(key));
    };
    let mut secrets = persisted_extension_secret_keys(&existing.config)
        .into_iter()
        .collect::<Vec<_>>();
    secrets.sort_unstable();
    if !secrets.is_empty() {
        if existing.enabled {
            existing.enabled = false;
            with_raw_extensions_mapping(config, |_| {
                ExtensionMutation::Upsert(key.clone(), Box::new(existing))
            })?;
        }
        config.replace_secret_values(&[], &secrets)?;
    }
    with_raw_extensions_mapping(config, |_| ExtensionMutation::Remove(key))
}

/// Returns true when an existing extension was updated, false when the key was missing.
pub fn set_extension_enabled(key: &str, enabled: bool) -> Result<bool, ConfigError> {
    set_extension_enabled_with_config(Config::global(), key, enabled)
}

pub(crate) fn set_extension_enabled_with_config(
    config: &Config,
    key: &str,
    enabled: bool,
) -> Result<bool, ConfigError> {
    let key = name_to_key(key);
    if PLATFORM_EXTENSIONS.contains_key(key.as_str()) {
        let mut selection = platform_extension_selections_with_config(config)?
            .shift_remove(&key)
            .unwrap_or_default();
        selection.enabled = enabled;
        return set_platform_extension_selection_with_config(config, &key, selection);
    }

    let mut updated = false;
    with_raw_extensions_mapping(config, |extensions| {
        if let Some(entry) = extensions.get_mut(&key) {
            entry.enabled = enabled;
            updated = true;
            return ExtensionMutation::Upsert(key.clone(), Box::new(entry.clone()));
        }

        ExtensionMutation::Noop
    })?;

    Ok(updated)
}

pub fn get_all_extensions() -> Result<Vec<ExtensionEntry>, ConfigError> {
    Ok(get_extensions_map()?.into_values().collect())
}

pub fn get_all_extension_names() -> Result<Vec<String>, ConfigError> {
    Ok(get_extensions_map()?.keys().cloned().collect())
}

pub fn is_extension_enabled(key: &str) -> Result<bool, ConfigError> {
    let extensions = get_extensions_map()?;
    Ok(extensions.get(key).map(|e| e.enabled).unwrap_or(false))
}

/// Returns the configured enabled state for an extension, or `None` when it has no entry.
pub fn configured_enabled_state(config: &Config, name: &str) -> Result<Option<bool>, ConfigError> {
    let extensions = get_extensions_map_with_config(config)?;
    let key = name_to_key(name);
    Ok(extensions
        .values()
        .find(|entry| entry.config.name() == name)
        .or_else(|| extensions.get(&key))
        .map(|entry| entry.enabled))
}

pub fn get_enabled_extensions() -> Result<Vec<ExtensionConfig>, ConfigError> {
    Ok(get_all_extensions()?
        .into_iter()
        .filter(|ext| ext.enabled)
        .map(|ext| ext.config)
        .collect())
}

pub fn get_enabled_extensions_with_config(
    config: &Config,
) -> Result<Vec<ExtensionConfig>, ConfigError> {
    Ok(get_extensions_map_with_config(config)?
        .into_values()
        .filter(|ext| ext.enabled)
        .map(|ext| ext.config)
        .collect())
}

pub fn get_available_extensions() -> Vec<ExtensionConfig> {
    let mut builtin_names = crate::builtin_extension::get_builtin_extension_names();
    builtin_names.sort_unstable();

    let mut platform_definitions = PLATFORM_EXTENSIONS
        .values()
        .filter(|definition| !definition.hidden)
        .collect::<Vec<_>>();
    platform_definitions.sort_unstable_by_key(|definition| definition.name);

    builtin_names
        .into_iter()
        .map(|name| ExtensionConfig::Builtin {
            name: name.to_string(),
            description: String::new(),
            display_name: Some(name.to_string()),
            timeout: None,
            bundled: Some(true),
            available_tools: Vec::new(),
        })
        .chain(
            platform_definitions
                .into_iter()
                .map(|definition| ExtensionConfig::Platform {
                    name: definition.name.to_string(),
                    description: definition.description.to_string(),
                    display_name: Some(definition.display_name.to_string()),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                }),
        )
        .collect()
}

pub fn resolve_extensions_for_new_session(
    recipe_extensions: Option<&[ExtensionConfig]>,
    override_extensions: Option<Vec<ExtensionConfig>>,
) -> anyhow::Result<Vec<ExtensionConfig>> {
    let extensions = if let Some(exts) = recipe_extensions {
        exts.to_vec()
    } else if let Some(exts) = override_extensions {
        exts
    } else {
        get_enabled_extensions()?
    };

    if let Some(unavailable) = extensions
        .iter()
        .find(|extension| !is_extension_available(extension))
    {
        anyhow::bail!("Extension '{}' is unavailable", unavailable.name());
    }
    for extension in &extensions {
        validate_persisted_extension_config(extension)?;
    }
    crate::agents::extension_config::check_unique_keys(&extensions)?;
    Ok(extensions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    #[test]
    fn extension_names_have_stable_keys() {
        assert_eq!(name_to_key("Test Client"), "testclient");
        assert_eq!(name_to_key("__cli__ent__"), "__cli__ent__");
        assert_eq!(name_to_key("client 🚀"), "client_");
    }

    fn test_config(content: &str) -> (Config, NamedTempFile, NamedTempFile) {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        std::fs::write(config_file.path(), content).unwrap();
        let config =
            Config::new_with_file_secrets(config_file.path(), secrets_file.path()).unwrap();
        (config, config_file, secrets_file)
    }

    #[test]
    fn import_collision_rejects_the_whole_batch() {
        let original = "extensions:\n  io_example_weather: {type: stdio, enabled: false, cmd: weather, args: []}\n";
        let (config, file, _) = test_config(original);
        let entries = [
            builtin_entry("io.other/weather", true),
            builtin_entry("io.example/weather", true),
        ];
        let error = add_extensions(&config, &entries).unwrap_err();
        assert!(error.to_string().contains("already exists"));
        assert_eq!(std::fs::read_to_string(file.path()).unwrap(), original);
    }

    #[test]
    fn import_propagates_write_failure_without_replacing_config() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.yaml");
        let original = "extensions: {}\n";
        std::fs::write(&file, original).unwrap();
        let config = Config::new_with_file_secrets(&file, dir.path().join("secrets.yaml")).unwrap();
        std::fs::create_dir(file.with_extension("tmp")).unwrap();
        let entries = [
            builtin_entry("io.example/weather", true),
            builtin_entry("io.other/weather", true),
        ];
        assert!(add_extensions(&config, &entries).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    }

    fn read_extensions(config: &Config) -> Mapping {
        let content = std::fs::read_to_string(config.path()).unwrap();
        let values: Mapping = serde_yaml::from_str(&content).unwrap();
        values
            .get(EXTENSIONS_CONFIG_KEY)
            .unwrap()
            .as_mapping()
            .unwrap()
            .clone()
    }

    fn builtin_entry(name: &str, enabled: bool) -> ExtensionEntry {
        ExtensionEntry {
            enabled,
            config: ExtensionConfig::Builtin {
                name: name.to_string(),
                description: format!("{name} description"),
                display_name: Some(name.to_string()),
                timeout: None,
                bundled: None,
                available_tools: Vec::new(),
            },
        }
    }

    #[test]
    fn test_is_extension_available_filters_unknown_platform() {
        let unknown_platform = ExtensionConfig::Platform {
            name: "definitely_not_real_platform_extension".to_string(),
            description: "unknown".to_string(),
            display_name: None,
            bundled: None,
            available_tools: Vec::new(),
        };

        let builtin = ExtensionConfig::Builtin {
            name: "developer".to_string(),
            description: "".to_string(),
            display_name: Some("Developer".to_string()),
            timeout: None,
            bundled: None,
            available_tools: Vec::new(),
        };

        assert!(!is_extension_available(&unknown_platform));
        assert!(is_extension_available(&builtin));
    }

    #[test]
    fn test_set_extension_enabled_preserves_clean_siblings() {
        let (config, _config_file, _secrets_file) = test_config(
            r#"
extensions:
  first:
    enabled: true
    type: builtin
    name: first
    description: first description
    display_name: First
  second:
    enabled: true
    type: builtin
    name: second
    description: second description
    display_name: Second
    extra_field: preserved
"#,
        );
        let before = read_extensions(&config);
        let second_before = before.get("second").unwrap().clone();

        set_extension_enabled_with_config(&config, "first", false).unwrap();

        let extensions = read_extensions(&config);
        assert_eq!(
            extensions
                .get("first")
                .unwrap()
                .as_mapping()
                .unwrap()
                .get("enabled")
                .unwrap()
                .as_bool(),
            Some(false)
        );
        assert_eq!(extensions.get("second").unwrap(), &second_before);
    }

    #[test]
    fn set_extension_enabled_rejects_unparseable_sibling() {
        let (config, _config_file, _secrets_file) = test_config(
            r#"
extensions:
  valid:
    enabled: true
    type: builtin
    name: valid
    description: valid description
    display_name: Valid
  broken:
    enabled: true
    type: stdio
    name: Broken
    description: missing cmd
    args: []
"#,
        );
        let before = read_extensions(&config);
        assert!(set_extension_enabled_with_config(&config, "valid", false).is_err());

        let extensions = read_extensions(&config);
        assert_eq!(extensions, before);
    }

    #[test]
    fn set_extension_rejects_unparseable_existing_entry() {
        let (config, _config_file, _secrets_file) = test_config(
            r#"
extensions:
  broken:
    enabled: true
    type: stdio
    name: Broken
    description: missing cmd
    args: []
"#,
        );
        let before = read_extensions(&config);
        assert!(set_extension_with_config(&config, builtin_entry("new extension", true)).is_err());

        let extensions = read_extensions(&config);
        assert_eq!(extensions, before);
    }

    #[test]
    fn test_get_extension_by_name_falls_back_to_available_builtin() {
        fn spawn_builtin(_: tokio::io::DuplexStream, _: tokio::io::DuplexStream) {}
        crate::builtin_extension::register_builtin_extension("memory", spawn_builtin);

        let extension = get_extension_by_name("memory").unwrap().unwrap();

        assert!(matches!(
            extension,
            ExtensionConfig::Builtin { ref name, .. } if name == "memory"
        ));
    }

    #[test]
    fn test_get_extension_by_name_resolves_saved_entry_by_key() {
        let saved = ExtensionEntry {
            enabled: true,
            config: ExtensionConfig::External(oi_kit_agent::extension::ExtensionConfig::Stdio {
                name: "My Tool".to_string(),
                description: "saved description".to_string(),
                cmd: "my-tool".to_string(),
                args: Vec::new(),
                envs: Default::default(),
                env_keys: Vec::new(),
                timeout: Some(120),
                cwd: None,
                bundled: None,
                available_tools: vec!["run".to_string()],
            }),
        };
        let key = saved.config.key();
        assert_ne!(key, saved.config.name());

        let (config, _config_file, _secrets_file) = test_config("");
        set_extension_with_config(&config, saved).unwrap();

        let resolved = get_extension_by_name_with_config(&config, &key)
            .unwrap()
            .unwrap();

        match resolved {
            ExtensionConfig::External(oi_kit_agent::extension::ExtensionConfig::Stdio {
                timeout,
                available_tools,
                ..
            }) => {
                assert_eq!(timeout, Some(120));
                assert_eq!(available_tools, vec!["run".to_string()]);
            }
            other => panic!("expected stdio, got {other:?}"),
        }
    }

    #[test]
    fn remove_extension_rejects_unparseable_sibling() {
        let (config, _config_file, _secrets_file) = test_config(
            r#"
extensions:
  valid:
    enabled: true
    type: builtin
    name: valid
    description: valid description
    display_name: Valid
  broken:
    enabled: true
    type: stdio
    name: Broken
    description: missing cmd
    args: []
"#,
        );
        let before = read_extensions(&config);
        assert!(remove_extension_with_config(&config, "valid").is_err());

        let extensions = read_extensions(&config);
        assert_eq!(extensions, before);
    }

    #[test]
    fn test_stdio_without_name_uses_map_key() {
        let (config, _config_file, _secrets_file) = test_config(
            r#"
extensions:
  firecrawl:
    enabled: true
    type: stdio
    cmd: npx
    args: ["-y", "firecrawl-mcp"]
    env_keys:
      - FIRECRAWL_API_KEY
"#,
        );

        let extensions = get_extensions_map_with_config(&config).unwrap();
        let entry = extensions
            .get("firecrawl")
            .expect("firecrawl extension should parse");
        assert_eq!(entry.config.name(), "firecrawl");
        assert!(entry.enabled);
    }

    #[test]
    fn inline_stdio_environment_value_is_rejected() {
        let (config, _config_file, _secrets_file) = test_config(
            r#"
extensions:
  brave-search:
    enabled: true
    type: stdio
    name: brave-search
    cmd: npx
    args: ["-y", "@modelcontextprotocol/server-brave-search"]
    env:
      BRAVE_API_KEY: test-key
"#,
        );

        assert!(get_extensions_map_with_config(&config).is_err());
    }

    #[test]
    fn secret_backed_stdio_environment_without_name_uses_map_key() {
        let (config, _config_file, _secrets_file) = test_config(
            r#"
extensions:
  brave-search:
    enabled: true
    type: stdio
    cmd: npx
    args: ["-y", "@modelcontextprotocol/server-brave-search"]
    env_keys: [BRAVE_API_SECRET]
    env:
      BRAVE_API_KEY: ${BRAVE_API_SECRET}
"#,
        );

        let extensions = get_extensions_map_with_config(&config).unwrap();
        let entry = extensions
            .get("brave-search")
            .expect("brave-search extension should parse when name is missing and env: is used");
        assert_eq!(entry.config.name(), "brave-search");
        match &entry.config {
            ExtensionConfig::External(oi_kit_agent::extension::ExtensionConfig::Stdio {
                envs,
                ..
            }) => {
                assert_eq!(
                    envs.get_env().get("BRAVE_API_KEY"),
                    Some(&"${BRAVE_API_SECRET}".to_string())
                );
            }
            other => panic!("expected Stdio, got {other:?}"),
        }
    }

    #[test]
    fn preparing_http_extension_extracts_header_secret_from_persisted_config() {
        let secret = "Bearer extension-secret-sentinel";
        let prepared = prepare_extension_for_persistence(ExtensionConfig::External(
            TransportConfig::StreamableHttp {
                name: "remote".to_string(),
                description: String::new(),
                uri: "https://example.com/mcp".to_string(),
                envs: Envs::default(),
                env_keys: Vec::new(),
                headers: std::collections::HashMap::from([(
                    "Authorization".to_string(),
                    secret.to_string(),
                )]),
                timeout: Some(300),
                socket: None,
                client_id: None,
                client_secret_key: None,
                scopes: Vec::new(),
                bundled: None,
                available_tools: Vec::new(),
            },
        ))
        .unwrap();

        assert_eq!(prepared.secret_updates.len(), 1);
        assert_eq!(
            prepared.secret_updates[0].1,
            serde_json::Value::String(secret.to_string())
        );
        let serialized = serde_yaml::to_string(&prepared.config).unwrap();
        assert!(!serialized.contains(secret));
        assert!(serialized.contains("${GOOSE_MCP_SECRET_"));
        validate_persisted_extension_config(&prepared.config).unwrap();
        assert!(!format!("{prepared:?}").contains(secret));
    }

    #[test]
    fn persisted_extension_replacement_revokes_removed_scoped_secret() {
        let (config, config_file, _secrets_file) = test_config("");
        let prepared = prepare_extension_for_persistence(ExtensionConfig::External(
            TransportConfig::StreamableHttp {
                name: "remote".to_string(),
                description: String::new(),
                uri: "https://example.com/mcp".to_string(),
                envs: Envs::default(),
                env_keys: Vec::new(),
                headers: std::collections::HashMap::from([(
                    "Authorization".to_string(),
                    "Bearer token-123".to_string(),
                )]),
                timeout: Some(300),
                socket: None,
                client_id: None,
                client_secret_key: None,
                scopes: Vec::new(),
                bundled: None,
                available_tools: Vec::new(),
            },
        ))
        .unwrap();
        let secret_key = prepared.secret_updates[0].0.clone();
        set_prepared_extension_with_config(&config, true, prepared).unwrap();

        assert_eq!(
            config.get_secret::<String>(&secret_key).unwrap(),
            "Bearer token-123"
        );
        assert!(configured_enabled_state(&config, "remote").unwrap() == Some(true));
        assert!(!std::fs::read_to_string(config_file.path())
            .unwrap()
            .contains("token-123"));

        let replacement = prepare_extension_for_persistence(ExtensionConfig::External(
            TransportConfig::StreamableHttp {
                name: "remote".to_string(),
                description: String::new(),
                uri: "https://example.com/mcp".to_string(),
                envs: Envs::default(),
                env_keys: Vec::new(),
                headers: std::collections::HashMap::new(),
                timeout: Some(300),
                socket: None,
                client_id: None,
                client_secret_key: None,
                scopes: Vec::new(),
                bundled: None,
                available_tools: Vec::new(),
            },
        ))
        .unwrap();
        set_prepared_extension_with_config(&config, true, replacement).unwrap();

        assert!(matches!(
            config.get_secret::<String>(&secret_key),
            Err(ConfigError::NotFound(_))
        ));
        assert!(configured_enabled_state(&config, "remote").unwrap() == Some(true));
    }

    #[test]
    fn removing_extension_revokes_scoped_secret_before_deleting_config() {
        let (config, _config_file, _secrets_file) = test_config("");
        let prepared =
            prepare_extension_for_persistence(ExtensionConfig::External(TransportConfig::Stdio {
                name: "local".to_string(),
                description: String::new(),
                cmd: "server".to_string(),
                args: Vec::new(),
                envs: Envs::try_new(std::collections::HashMap::from([(
                    "TOKEN".to_string(),
                    "token-123".to_string(),
                )]))
                .unwrap(),
                env_keys: Vec::new(),
                timeout: Some(300),
                cwd: None,
                bundled: None,
                available_tools: Vec::new(),
            }))
            .unwrap();
        let secret_key = prepared.secret_updates[0].0.clone();
        set_prepared_extension_with_config(&config, true, prepared).unwrap();

        remove_extension_with_config(&config, "local").unwrap();

        assert!(matches!(
            config.get_secret::<String>(&secret_key),
            Err(ConfigError::NotFound(_))
        ));
        assert!(persisted_extension_entry_with_config(&config, "local")
            .unwrap()
            .is_none());
    }

    #[test]
    fn http_query_values_require_secret_references() {
        let literal = ExtensionConfig::External(TransportConfig::StreamableHttp {
            name: "remote".to_string(),
            description: String::new(),
            uri: "https://example.com/mcp?key=literal".to_string(),
            envs: Envs::default(),
            env_keys: Vec::new(),
            headers: std::collections::HashMap::new(),
            timeout: Some(300),
            socket: None,
            client_id: None,
            client_secret_key: None,
            scopes: Vec::new(),
            bundled: None,
            available_tools: Vec::new(),
        });
        assert!(validate_persisted_extension_config(&literal).is_err());

        let referenced = ExtensionConfig::External(TransportConfig::StreamableHttp {
            name: "remote".to_string(),
            description: String::new(),
            uri: "https://example.com/mcp?key=${REMOTE_KEY}".to_string(),
            envs: Envs::default(),
            env_keys: vec!["REMOTE_KEY".to_string()],
            headers: std::collections::HashMap::new(),
            timeout: Some(300),
            socket: None,
            client_id: None,
            client_secret_key: None,
            scopes: Vec::new(),
            bundled: None,
            available_tools: Vec::new(),
        });
        validate_persisted_extension_config(&referenced).unwrap();
    }

    #[test]
    fn credential_bearing_stdio_argument_is_rejected() {
        let config = ExtensionConfig::External(TransportConfig::Stdio {
            name: "unsafe".to_string(),
            description: String::new(),
            cmd: "server".to_string(),
            args: vec!["--token=literal".to_string()],
            envs: Envs::default(),
            env_keys: Vec::new(),
            timeout: Some(300),
            cwd: None,
            bundled: None,
            available_tools: Vec::new(),
        });
        assert!(validate_persisted_extension_config(&config).is_err());
    }

    #[test]
    fn malformed_extension_entry_fails_closed() {
        let (config, _config_file, _secrets_file) = test_config(
            r#"
extensions:
  valid:
    enabled: true
    type: builtin
    name: valid
    description: valid description
    display_name: Valid
  broken:
    enabled: true
    type: stdio
    name: Broken
    description: missing cmd
    args: []
"#,
        );
        assert!(get_enabled_extensions_with_config(&config).is_err());
    }

    #[test]
    fn test_configured_enabled_state_unknown_extension_is_none() {
        let (config, _config_file, _secrets_file) = test_config("");

        assert_eq!(
            configured_enabled_state(&config, "not_a_real_extension").unwrap(),
            None
        );
    }

    #[test]
    fn test_default_on_extension_enabled_when_config_empty() {
        let (config, _config_file, _secrets_file) = test_config("");

        assert_eq!(
            configured_enabled_state(&config, "developer").unwrap(),
            Some(true)
        );
    }

    #[test]
    fn test_configured_enabled_state_tracks_changes() {
        let (config, _config_file, _secrets_file) = test_config("");
        assert!(set_extension_enabled_with_config(&config, "developer", false).unwrap());

        assert_eq!(
            configured_enabled_state(&config, "developer").unwrap(),
            Some(false)
        );

        set_extension_enabled_with_config(&config, "developer", true).unwrap();
        assert_eq!(
            configured_enabled_state(&config, "developer").unwrap(),
            Some(true)
        );
    }

    #[cfg(feature = "chat-recall")]
    #[test]
    fn test_default_off_extension_disabled_when_config_empty() {
        let (config, _config_file, _secrets_file) = test_config("");

        assert_eq!(
            configured_enabled_state(&config, "chatrecall").unwrap(),
            Some(false)
        );
    }

    #[test]
    fn platform_metadata_is_projected_from_code_without_rewriting_config() {
        let original = r#"platform_extensions:
  developer:
    enabled: false
    available_tools: [shell]
extensions:
  developer:
    enabled: true
    type: platform
    name: developer
    description: untrusted stale description
    display_name: Untrusted Name
"#;
        let (config, config_file, _secrets_file) = test_config(original);

        let extensions = get_extensions_map_with_config(&config).unwrap();
        let entry = extensions.get("developer").unwrap();
        let definition = PLATFORM_EXTENSIONS.get("developer").unwrap();
        assert!(!entry.enabled);
        assert!(matches!(
            &entry.config,
            ExtensionConfig::Platform {
                name,
                description,
                display_name,
                available_tools,
                ..
            } if name == definition.name
                && description == definition.description
                && display_name.as_deref() == Some(definition.display_name)
                && available_tools.len() == 1
                && available_tools[0] == "shell"
        ));
        assert_eq!(
            std::fs::read_to_string(config_file.path()).unwrap(),
            original
        );
    }

    #[test]
    fn platform_toggle_persists_only_mutable_selection() {
        let (config, config_file, _secrets_file) = test_config("");

        assert!(set_extension_enabled_with_config(&config, "developer", false).unwrap());

        let values: Mapping =
            serde_yaml::from_str(&std::fs::read_to_string(config_file.path()).unwrap()).unwrap();
        assert!(values.get(EXTENSIONS_CONFIG_KEY).is_none());
        let selections = values
            .get(PLATFORM_EXTENSIONS_CONFIG_KEY)
            .unwrap()
            .as_mapping()
            .unwrap();
        let selection = selections.get("developer").unwrap().as_mapping().unwrap();
        assert_eq!(selection.len(), 1);
        assert_eq!(
            selection.get("enabled").and_then(|value| value.as_bool()),
            Some(false)
        );
    }

    #[test]
    fn retired_builtin_representation_cannot_override_platform_definition() {
        let (config, _config_file, _secrets_file) = test_config(
            r#"extensions:
  developer:
    enabled: false
    type: builtin
    name: developer
    description: stale
    display_name: Stale
    available_tools: [shell]
"#,
        );

        let extensions = get_extensions_map_with_config(&config).unwrap();
        let entry = extensions.get("developer").unwrap();
        assert!(entry.enabled);
        assert!(matches!(
            &entry.config,
            ExtensionConfig::Platform {
                name,
                available_tools,
                ..
            } if name == "developer" && available_tools.is_empty()
        ));
    }
}
