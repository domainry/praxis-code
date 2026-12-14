use crate::config::tls::provider_tls_config_from_config;
use crate::config::Config;
#[cfg(feature = "local-inference")]
use crate::dictation::whisper::LOCAL_WHISPER_MODEL_CONFIG_KEY;
use crate::providers::api_client::{ApiClient, AuthMethod};
use crate::providers::openai::parse_openai_base_url;
use crate::providers::openai_def::configured_openai_base_url;
use anyhow::Result;
use base64::{engine::general_purpose::STANDARD as BASE64_STD, Engine as _};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
#[cfg(feature = "local-inference")]
use std::sync::Mutex;
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TRANSCRIPTION_RESPONSE_BYTES: usize = 1024 * 1024;
const OPENAI_VERSIONLESS_TRANSCRIPTIONS_PATH: &str = "audio/transcriptions";
type OpenAiDictationTarget = (String, Vec<(String, String)>, String);

struct ModelNativeResolved {
    api_key: String,
    base_url: String,
    headers: Option<HashMap<String, String>>,
}

#[cfg(feature = "local-inference")]
static LOCAL_TRANSCRIBER: once_cell::sync::Lazy<
    Mutex<Option<(String, super::whisper::WhisperTranscriber)>>,
> = once_cell::sync::Lazy::new(|| Mutex::new(None));

#[cfg(feature = "local-inference")]
const WHISPER_TOKENIZER_JSON: &str = include_str!("whisper_data/tokens.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DictationProvider {
    OpenAI,
    ElevenLabs,
    Groq,
    #[serde(rename = "model")]
    ModelNative,
    #[cfg(feature = "local-inference")]
    Local,
}

pub struct DictationProviderDef {
    pub provider: DictationProvider,
    pub config_key: &'static str,
    pub default_base_url: &'static str,
    pub endpoint_path: &'static str,
    pub host_key: Option<&'static str>,
    pub description: &'static str,
    pub uses_provider_config: bool,
    pub settings_path: Option<&'static str>,
}

pub const PROVIDERS: &[DictationProviderDef] = &[
    DictationProviderDef {
        provider: DictationProvider::OpenAI,
        config_key: "OPENAI_API_KEY",
        default_base_url: "https://api.openai.com",
        endpoint_path: "v1/audio/transcriptions",
        host_key: Some("OPENAI_BASE_URL"),
        description: "Uses OpenAI Whisper API for high-quality transcription.",
        uses_provider_config: true,
        settings_path: Some("Settings > Models"),
    },
    DictationProviderDef {
        provider: DictationProvider::Groq,
        config_key: "GROQ_API_KEY",
        default_base_url: "https://api.groq.com/openai/v1",
        endpoint_path: "audio/transcriptions",
        host_key: None,
        description: "Uses Groq's ultra-fast Whisper implementation with LPU acceleration.",
        uses_provider_config: false,
        settings_path: None,
    },
    DictationProviderDef {
        provider: DictationProvider::ElevenLabs,
        config_key: "ELEVENLABS_API_KEY",
        default_base_url: "https://api.elevenlabs.io",
        endpoint_path: "v1/speech-to-text",
        host_key: None,
        description: "Uses ElevenLabs speech-to-text API for advanced voice processing.",
        uses_provider_config: false,
        settings_path: None,
    },
];

#[cfg(feature = "local-inference")]
pub const LOCAL_PROVIDER_DEF: DictationProviderDef = DictationProviderDef {
    provider: DictationProvider::Local,
    config_key: LOCAL_WHISPER_MODEL_CONFIG_KEY,
    default_base_url: "",
    endpoint_path: "",
    host_key: None,
    description: "Uses local Whisper model for transcription. No API key needed.",
    uses_provider_config: false,
    settings_path: None,
};

pub const MODEL_NATIVE_PROVIDER_DEF: DictationProviderDef = DictationProviderDef {
    provider: DictationProvider::ModelNative,
    config_key: "",
    default_base_url: "",
    endpoint_path: "",
    host_key: None,
    description: "Uses your active chat model for transcription. Supports models with native audio input (e.g. Gemini, GPT-4o-audio, Gemma4). No separate API key needed.",
    uses_provider_config: true,
    settings_path: Some("Settings > Models"),
};

/// Returns all provider definitions, including Local when the `local-inference` feature is enabled.
pub fn all_providers() -> Vec<&'static DictationProviderDef> {
    #[cfg(not(feature = "local-inference"))]
    {
        let mut all: Vec<&DictationProviderDef> = PROVIDERS.iter().collect();
        all.push(&MODEL_NATIVE_PROVIDER_DEF);
        all
    }
    #[cfg(feature = "local-inference")]
    {
        let mut all: Vec<&DictationProviderDef> = PROVIDERS.iter().collect();
        all.push(&LOCAL_PROVIDER_DEF);
        all.push(&MODEL_NATIVE_PROVIDER_DEF);
        all
    }
}

pub fn get_provider_def(provider: DictationProvider) -> &'static DictationProviderDef {
    #[cfg(feature = "local-inference")]
    if provider == DictationProvider::Local {
        return &LOCAL_PROVIDER_DEF;
    }
    if provider == DictationProvider::ModelNative {
        return &MODEL_NATIVE_PROVIDER_DEF;
    }
    PROVIDERS
        .iter()
        .find(|def| def.provider == provider)
        .unwrap()
}

pub fn is_configured(provider: DictationProvider) -> bool {
    let config = Config::global();

    match provider {
        #[cfg(feature = "local-inference")]
        DictationProvider::Local => {
            match config.get_optional_param::<String>(LOCAL_WHISPER_MODEL_CONFIG_KEY) {
                Ok(Some(id)) => super::whisper::get_model(&id).is_some_and(|m| m.is_downloaded()),
                Ok(None) | Err(_) => false,
            }
        }
        DictationProvider::ModelNative => {
            // Only configured if the active provider can be resolved for
            // model-native dictation (OpenAI-compatible endpoint required).
            if let Ok(Some(name)) = crate::config::providers::get_active_provider(config) {
                resolve_model_native_config(config, &name).is_ok()
            } else {
                false
            }
        }
        _ => {
            let def = get_provider_def(provider);
            matches!(
                config.get_optional_secret::<String>(def.config_key),
                Ok(Some(value)) if !value.trim().is_empty()
            )
        }
    }
}

#[cfg(feature = "local-inference")]
pub async fn transcribe_local(audio_bytes: Vec<u8>) -> Result<String> {
    tokio::task::spawn_blocking(move || {
        let config = Config::global();
        let model_id = config
            .get_optional_param::<String>(LOCAL_WHISPER_MODEL_CONFIG_KEY)?
            .ok_or_else(|| anyhow::anyhow!("Local Whisper model not configured"))?;

        let model = super::whisper::get_model(&model_id)
            .ok_or_else(|| anyhow::anyhow!("Unknown speech model"))?;
        let model_path = model.local_path();

        let mut transcriber_lock = LOCAL_TRANSCRIBER
            .lock()
            .map_err(|_| anyhow::anyhow!("Failed to access speech transcriber"))?;

        let model_path_str = model_path.to_string_lossy().to_string();
        let needs_reload = match transcriber_lock.as_ref() {
            None => true,
            Some((cached_path, _)) => cached_path != &model_path_str,
        };

        if needs_reload {
            tracing::info!("Loading local speech model");

            let transcriber = super::whisper::WhisperTranscriber::new_with_tokenizer(
                &model_id,
                &model_path,
                WHISPER_TOKENIZER_JSON,
            )?;

            *transcriber_lock = Some((model_path_str, transcriber));
        }

        let (_, transcriber) = transcriber_lock.as_mut().unwrap();
        let text = transcriber.transcribe(&audio_bytes).map_err(|_| {
            tracing::error!("Transcription failed");
            anyhow::anyhow!("Transcription failed")
        })?;

        Ok(text)
    })
    .await
    .map_err(|_| {
        tracing::error!("Transcription task failed");
        anyhow::anyhow!("Transcription task failed")
    })?
}

fn openai_dictation_target(raw_url: &str) -> Result<OpenAiDictationTarget> {
    let (host, query_params, has_v1) = parse_openai_base_url(raw_url)?;
    let endpoint_path = if has_v1 {
        "v1/audio/transcriptions".to_string()
    } else {
        OPENAI_VERSIONLESS_TRANSCRIPTIONS_PATH.to_string()
    };
    Ok((host, query_params, endpoint_path))
}

fn require_non_empty(value: String, key: &str) -> Result<String> {
    if value.trim().is_empty() {
        anyhow::bail!("{} must not be blank", key);
    }
    Ok(value)
}

fn required_secret(config: &Config, key: &str) -> Result<String> {
    let value = config.get_secret::<String>(key).map_err(|_| {
        tracing::error!(
            config_key = key,
            "Dictation provider credential is unavailable"
        );
        anyhow::anyhow!("Dictation provider credential is unavailable")
    })?;
    require_non_empty(value, key)
}

fn optional_secret(config: &Config, key: &str) -> Result<Option<String>> {
    config
        .get_optional_secret::<String>(key)?
        .map(|value| require_non_empty(value, key))
        .transpose()
}

fn optional_param(config: &Config, key: &str) -> Result<Option<String>> {
    config
        .get_optional_param::<String>(key)?
        .map(|value| require_non_empty(value, key))
        .transpose()
}

fn param_or(config: &Config, key: &str, default: &str) -> Result<String> {
    Ok(optional_param(config, key)?.unwrap_or_else(|| default.to_string()))
}

fn build_api_client(provider: DictationProvider) -> Result<(ApiClient, String)> {
    let config = Config::global();
    let def = get_provider_def(provider);

    let api_key = required_secret(config, def.config_key)?;

    let (base_url, query_params, endpoint_path) = if provider == DictationProvider::OpenAI {
        openai_dictation_target(&configured_openai_base_url(config)?)?
    } else if let Some(host_key) = def.host_key {
        let base_url = param_or(config, host_key, def.default_base_url)?;
        (base_url, vec![], def.endpoint_path.to_string())
    } else {
        (
            def.default_base_url.to_string(),
            vec![],
            def.endpoint_path.to_string(),
        )
    };

    let auth = match provider {
        DictationProvider::OpenAI => AuthMethod::BearerToken(api_key),
        DictationProvider::Groq => AuthMethod::BearerToken(api_key),
        DictationProvider::ElevenLabs => AuthMethod::ApiKey {
            header_name: "xi-api-key".to_string(),
            key: api_key,
        },
        DictationProvider::ModelNative => {
            anyhow::bail!("ModelNative does not use the dictation API client")
        }
        #[cfg(feature = "local-inference")]
        DictationProvider::Local => anyhow::bail!("Local provider should not use API client"),
    };

    let tls = provider_tls_config_from_config(config)?;
    let mut client = ApiClient::with_timeout_and_tls(base_url, auth, REQUEST_TIMEOUT, tls)
        .and_then(ApiClient::with_same_origin_redirects)
        .map_err(|_| {
            tracing::error!("Failed to create dictation API client");
            anyhow::anyhow!("Failed to create dictation API client")
        })?;
    if !query_params.is_empty() {
        client = client.with_query(query_params);
    }
    Ok((client, endpoint_path))
}

async fn read_transcription_response(mut response: reqwest::Response) -> Result<Vec<u8>> {
    let mut body = Vec::new();

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        if chunk.len() > MAX_TRANSCRIPTION_RESPONSE_BYTES - body.len() {
            anyhow::bail!(
                "Transcription response exceeds the {} byte limit",
                MAX_TRANSCRIPTION_RESPONSE_BYTES
            );
        }
        body.extend_from_slice(&chunk);
    }

    Ok(body)
}

async fn parse_transcription_response(response: reqwest::Response) -> Result<String> {
    let status = response.status();

    if status == 401 {
        anyhow::bail!("Invalid API key");
    } else if status == 429 {
        anyhow::bail!("Rate limit exceeded");
    }

    let body = read_transcription_response(response).await?;

    if !status.is_success() {
        let error_text = String::from_utf8_lossy(&body);

        if error_text.contains("Invalid API key") {
            anyhow::bail!("Invalid API key");
        } else if error_text.contains("quota") {
            anyhow::bail!("Rate limit exceeded");
        } else if error_text.contains("too short") {
            return Ok(String::new());
        } else {
            anyhow::bail!("Dictation provider rejected the request");
        }
    }

    let data: serde_json::Value = serde_json::from_slice(&body).map_err(|_| {
        tracing::error!("Failed to parse dictation response");
        anyhow::anyhow!("Failed to parse dictation response")
    })?;

    let text = data["text"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Missing 'text' field in response"))?
        .to_string();

    Ok(text)
}

async fn parse_model_transcription_response(response: reqwest::Response) -> Result<String> {
    let status = response.status();

    if status == 401 {
        anyhow::bail!("Invalid API key");
    }

    let body = read_transcription_response(response).await?;

    if !status.is_success() {
        anyhow::bail!("Model-native transcription request was rejected");
    }

    let data: serde_json::Value = serde_json::from_slice(&body).map_err(|_| {
        tracing::error!("Failed to parse model-native transcription response");
        anyhow::anyhow!("Failed to parse model-native transcription response")
    })?;

    let text = data["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("No content in chat completions response"))?
        .to_string();

    Ok(text)
}

pub async fn transcribe_with_provider(
    provider: DictationProvider,
    model_param: String,
    model_value: String,
    audio_bytes: Vec<u8>,
    extension: &str,
    mime_type: &str,
) -> Result<String> {
    let (client, endpoint_path) = build_api_client(provider)?;

    let part = reqwest::multipart::Part::bytes(audio_bytes)
        .file_name(format!("audio.{}", extension))
        .mime_str(mime_type)
        .map_err(|_| {
            tracing::error!("Failed to create dictation request");
            anyhow::anyhow!("Failed to create dictation request")
        })?;

    let form = reqwest::multipart::Form::new()
        .part("file", part)
        .text(model_param, model_value);

    let response = client
        .request(&endpoint_path)
        .multipart_post(form)
        .await
        .map_err(|_| {
            tracing::error!("Dictation request failed");
            anyhow::anyhow!("Dictation request failed")
        })?;

    parse_transcription_response(response).await
}

const MODEL_TRANSCRIPTION_TIMEOUT: Duration = Duration::from_secs(60);
const TRANSCRIPTION_SYSTEM_PROMPT: &str =
    "Transcribe the following audio exactly as spoken. Output only the transcription text, with no commentary, labels, formatting, or explanation.";

pub async fn transcribe_with_model(audio_bytes: Vec<u8>, audio_format: &str) -> Result<String> {
    let config = Config::global();

    let provider_name = crate::config::providers::get_active_provider(config)?
        .ok_or_else(|| anyhow::anyhow!("No active provider configured"))?;

    let model_name = crate::config::providers::get_active_model(config)?
        .ok_or_else(|| anyhow::anyhow!("No active model configured"))?;

    let resolved = resolve_model_native_config(config, &provider_name)?;
    let api_key = &resolved.api_key;
    let base_url = &resolved.base_url;
    let audio_base64 = BASE64_STD.encode(&audio_bytes);

    let request_body = serde_json::json!({
        "model": model_name,
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": TRANSCRIPTION_SYSTEM_PROMPT },
                {
                    "type": "input_audio",
                    "input_audio": {
                        "data": audio_base64,
                        "format": audio_format
                    }
                }
            ]
        }]
    });

    let tls = provider_tls_config_from_config(config)?;
    let auth = if api_key.is_empty() {
        AuthMethod::NoAuth
    } else {
        AuthMethod::BearerToken(resolved.api_key.clone())
    };

    let (host, query_params, has_v1) = parse_openai_base_url(base_url)?;
    let endpoint = if has_v1 {
        "v1/chat/completions"
    } else {
        "chat/completions"
    };

    let mut client = ApiClient::with_timeout_and_tls(host, auth, MODEL_TRANSCRIPTION_TIMEOUT, tls)?
        .with_same_origin_redirects()?;
    if !query_params.is_empty() {
        client = client.with_query(query_params);
    }
    if let Some(ref custom_headers) = resolved.headers {
        for (k, v) in custom_headers {
            client = client.with_header(k, v)?;
        }
    }

    let response = client
        .response_post(endpoint, &request_body)
        .await
        .map_err(|_| {
            tracing::error!("Model-native transcription request failed");
            anyhow::anyhow!("Transcription request failed")
        })?;

    parse_model_transcription_response(response).await
}

/// Normalize an OpenRouter base URL to ensure the `/api/v1` path is present.
///
/// OpenRouter's chat completions endpoint lives at `api/v1/chat/completions`.
/// Users may configure just the host, the host with `/api`, or the full
/// `/api/v1` path. This function ensures the URL always ends with `/api/v1`
/// so that `parse_openai_base_url` detects the `/v1` segment correctly.
fn normalize_openrouter_base_url(base_url: &str) -> String {
    if !base_url.contains("/api") {
        format!("{}/api/v1", base_url.trim_end_matches('/'))
    } else if base_url.ends_with("/api") {
        format!("{}/v1", base_url)
    } else {
        base_url.to_string()
    }
}

fn resolve_model_native_config(
    config: &Config,
    provider_name: &str,
) -> Result<ModelNativeResolved> {
    // Try loading the declarative/custom provider config first — this handles
    // custom_* providers whose base_url lives in a JSON file, not in env vars.
    match crate::config::declarative_providers::load_provider(provider_name) {
        Ok(loaded) => {
            let mut cfg = loaded.config;
            // Only OpenAI-compatible engines support the input_audio content type.
            // Anthropic uses a different API shape and does not accept input_audio.
            use oi_kit_providers::declarative::ProviderEngine;
            match cfg.engine {
                ProviderEngine::OpenAI | ProviderEngine::Ollama => {}
                ProviderEngine::Anthropic => {
                    anyhow::bail!(
                        "Provider '{}' uses the Anthropic engine which does not support \
                     the input_audio content type for model-native dictation",
                        provider_name
                    )
                }
            }
            // Resolve env var placeholders (e.g. ${LMSTUDIO_HOST}) in base_url
            if let Some(ref env_vars) = cfg.env_vars {
                cfg.base_url =
                    crate::config::declarative_providers::expand_env_vars(&cfg.base_url, env_vars)?;
            }
            let api_key = if cfg.api_key_env.is_empty() {
                String::new()
            } else if cfg.requires_auth {
                required_secret(config, &cfg.api_key_env)?
            } else {
                optional_secret(config, &cfg.api_key_env)?.unwrap_or_default()
            };
            let headers = cfg.headers.clone();
            return Ok(ModelNativeResolved {
                api_key,
                base_url: require_non_empty(cfg.base_url, "provider base_url")?,
                headers,
            });
        }
        Err(error)
            if error
                .downcast_ref::<crate::config::declarative_providers::ProviderNotFound>()
                .is_some() => {}
        Err(error) => return Err(error),
    }

    // Fallback: well-known providers resolved from their current configuration keys.
    match provider_name {
        "openai" => {
            let api_key = optional_secret(config, "OPENAI_API_KEY")?.unwrap_or_default();
            let base_url = configured_openai_base_url(config)?;
            // Forward OPENAI_CUSTOM_HEADERS, OPENAI_ORGANIZATION, and
            // OPENAI_PROJECT so that org/project-scoped and proxy setups
            // work identically to normal chat (see openai_def.rs).
            let mut headers: std::collections::HashMap<String, String> =
                optional_secret(config, "OPENAI_CUSTOM_HEADERS")?
                    .map(crate::providers::openai::parse_custom_headers)
                    .unwrap_or_default();
            if let Some(org) = optional_param(config, "OPENAI_ORGANIZATION")? {
                headers.insert("OpenAI-Organization".to_string(), org);
            }
            if let Some(project) = optional_param(config, "OPENAI_PROJECT")? {
                headers.insert("OpenAI-Project".to_string(), project);
            }
            let headers = if headers.is_empty() {
                None
            } else {
                Some(headers)
            };
            Ok(ModelNativeResolved {
                api_key,
                base_url,
                headers,
            })
        }
        "openrouter" => {
            let api_key = required_secret(config, "OPENROUTER_API_KEY")?;
            let base_url = normalize_openrouter_base_url(&param_or(
                config,
                "OPENROUTER_HOST",
                "https://openrouter.ai/api/v1",
            )?);
            Ok(ModelNativeResolved {
                api_key,
                base_url,
                headers: None,
            })
        }
        "groq" => {
            let api_key = required_secret(config, "GROQ_API_KEY")?;
            let base_url = param_or(config, "GROQ_HOST", "https://api.groq.com/openai")?;
            Ok(ModelNativeResolved {
                api_key,
                base_url,
                headers: None,
            })
        }
        "ollama" => {
            let base_url = param_or(config, "OLLAMA_HOST", "http://localhost:11434")?;
            Ok(ModelNativeResolved {
                api_key: String::new(),
                base_url,
                headers: None,
            })
        }
        "google" => {
            // Google Gemini OpenAI-compatible endpoint lives at /v1beta/openai.
            // The default includes this path so /chat/completions is appended
            // correctly by the caller.
            let custom_host = optional_param(config, "GOOGLE_HOST")?;
            let api_key = if custom_host.is_some() {
                // Custom host may not require auth (e.g. local proxy)
                optional_secret(config, "GOOGLE_API_KEY")?.unwrap_or_default()
            } else {
                required_secret(config, "GOOGLE_API_KEY")?
            };
            let base_url = custom_host.unwrap_or_else(|| {
                "https://generativelanguage.googleapis.com/v1beta/openai".to_string()
            });
            Ok(ModelNativeResolved {
                api_key,
                base_url,
                headers: None,
            })
        }
        other => {
            // Providers that reach this branch have no declarative config
            // (load_provider failed above) and are not in the known
            // OpenAI-compatible set. Reject rather than sending an
            // input_audio payload to an incompatible endpoint.
            anyhow::bail!(
                "Provider '{}' is not supported for model-native dictation. \
                 Use a provider with an OpenAI-compatible chat completions endpoint.",
                other
            )
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{
        all_providers, build_api_client, get_provider_def, normalize_openrouter_base_url,
        openai_dictation_target, parse_model_transcription_response, parse_transcription_response,
        DictationProvider, MAX_TRANSCRIPTION_RESPONSE_BYTES,
        OPENAI_VERSIONLESS_TRANSCRIPTIONS_PATH,
    };
    use test_case::test_case;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn mock_transcription_response(
        status: u16,
        body: String,
    ) -> (MockServer, reqwest::Response) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/transcription"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&server)
            .await;

        let response = reqwest::get(format!("{}/transcription", server.uri()))
            .await
            .unwrap();
        (server, response)
    }

    fn transcription_success_body(size: usize) -> String {
        let prefix = r#"{"text":""#;
        let suffix = r#""}"#;
        let text_len = size - prefix.len() - suffix.len();
        format!("{}{}{}", prefix, "A".repeat(text_len), suffix)
    }

    #[test]
    fn openai_dictation_target_preserves_prefix_and_query_params() {
        let (host, query_params, endpoint_path) =
            openai_dictation_target("https://gateway.example.com/openai/v1?api-version=2024-02-01")
                .unwrap();
        assert_eq!(host, "https://gateway.example.com/openai");
        assert_eq!(
            query_params,
            vec![("api-version".to_string(), "2024-02-01".to_string())]
        );
        assert_eq!(endpoint_path, "v1/audio/transcriptions");
    }

    #[test]
    fn openai_dictation_target_uses_versionless_endpoint_without_v1() {
        let (host, query_params, endpoint_path) =
            openai_dictation_target("https://gateway.example.com/custom/api").unwrap();
        assert_eq!(host, "https://gateway.example.com/custom/api");
        assert!(query_params.is_empty());
        assert_eq!(endpoint_path, OPENAI_VERSIONLESS_TRANSCRIPTIONS_PATH);
    }

    #[test]
    fn openai_dictation_target_keeps_v1_endpoint_for_bare_host() {
        let (host, query_params, endpoint_path) =
            openai_dictation_target("https://api.openai.com").unwrap();
        assert_eq!(host, "https://api.openai.com");
        assert!(query_params.is_empty());
        assert_eq!(endpoint_path, "v1/audio/transcriptions");
    }

    #[test]
    fn model_native_serde_roundtrip() {
        let json = r#""model""#;
        let p: DictationProvider = serde_json::from_str(json).unwrap();
        assert_eq!(p, DictationProvider::ModelNative);
        assert_eq!(serde_json::to_string(&p).unwrap(), r#""model""#);
    }

    #[test]
    fn model_native_provider_def_uses_provider_config() {
        let def = get_provider_def(DictationProvider::ModelNative);
        assert!(def.uses_provider_config);
        assert!(def.config_key.is_empty());
        assert_eq!(def.provider, DictationProvider::ModelNative);
    }

    #[test]
    fn all_providers_includes_model_native() {
        assert!(all_providers()
            .iter()
            .any(|d| d.provider == DictationProvider::ModelNative));
    }

    #[test]
    fn build_api_client_rejects_model_native() {
        assert!(build_api_client(DictationProvider::ModelNative).is_err());
    }

    #[test_case("https://openrouter.ai" => "https://openrouter.ai/api/v1" ; "bare host gets api v1")]
    #[test_case("https://openrouter.ai/api" => "https://openrouter.ai/api/v1" ; "api without v1")]
    #[test_case("https://openrouter.ai/api/v1" => "https://openrouter.ai/api/v1" ; "already correct")]
    #[test_case("https://custom.proxy/api/v1" => "https://custom.proxy/api/v1" ; "custom proxy already correct")]
    fn test_normalize_openrouter_base_url(input: &str) -> String {
        normalize_openrouter_base_url(input)
    }

    #[tokio::test]
    async fn transcription_accepts_legitimate_response() {
        let (_server, response) =
            mock_transcription_response(200, r#"{"text":"hello"}"#.to_string()).await;

        let result = parse_transcription_response(response).await.unwrap();

        assert_eq!(result, "hello");
    }

    #[tokio::test]
    async fn transcription_accepts_response_at_byte_limit() {
        let body = transcription_success_body(MAX_TRANSCRIPTION_RESPONSE_BYTES);
        let expected_text_len = body.len() - r#"{"text":""#.len() - r#""}"#.len();
        let (_server, response) = mock_transcription_response(200, body).await;

        let result = parse_transcription_response(response).await.unwrap();

        assert_eq!(result.len(), expected_text_len);
    }

    #[tokio::test]
    async fn transcription_rejects_oversized_success_response() {
        let (_server, response) = mock_transcription_response(
            200,
            transcription_success_body(MAX_TRANSCRIPTION_RESPONSE_BYTES + 1),
        )
        .await;

        let error = parse_transcription_response(response).await.unwrap_err();

        assert!(error.to_string().contains("exceeds the 1048576 byte limit"));
    }

    #[tokio::test]
    async fn transcription_rejects_oversized_error_response() {
        let (_server, response) =
            mock_transcription_response(500, "E".repeat(MAX_TRANSCRIPTION_RESPONSE_BYTES + 1))
                .await;

        let error = parse_transcription_response(response).await.unwrap_err();

        assert!(error.to_string().contains("exceeds the 1048576 byte limit"));
    }

    #[tokio::test]
    async fn transcription_accepts_error_at_byte_limit() {
        let (_server, response) =
            mock_transcription_response(500, "E".repeat(MAX_TRANSCRIPTION_RESPONSE_BYTES)).await;

        let message = parse_transcription_response(response)
            .await
            .unwrap_err()
            .to_string();

        assert_eq!(message, "Dictation provider rejected the request");
    }

    #[tokio::test]
    async fn transcription_preserves_too_short_response() {
        let (_server, response) =
            mock_transcription_response(400, "audio is too short".to_string()).await;

        let result = parse_transcription_response(response).await.unwrap();

        assert!(result.is_empty());
    }

    #[tokio::test]
    async fn transcription_does_not_expose_provider_error_body() {
        let omitted_detail = "not included in the diagnostic";
        let body = format!("provider unavailable: {omitted_detail}");
        let (_server, response) = mock_transcription_response(500, body).await;

        let error = parse_transcription_response(response).await.unwrap_err();
        let message = error.to_string();

        assert_eq!(message, "Dictation provider rejected the request");
        assert!(!message.contains(omitted_detail));
    }

    #[tokio::test]
    async fn model_transcription_accepts_legitimate_response() {
        let body = serde_json::json!({
            "choices": [{"message": {"content": "hello"}}],
        })
        .to_string();
        let (_server, response) = mock_transcription_response(200, body).await;

        let result = parse_model_transcription_response(response).await.unwrap();

        assert_eq!(result, "hello");
    }

    #[tokio::test]
    async fn model_transcription_rejects_oversized_success_response() {
        let body = serde_json::json!({
            "choices": [{
                "message": {"content": "A".repeat(MAX_TRANSCRIPTION_RESPONSE_BYTES)},
            }],
        })
        .to_string();
        let (_server, response) = mock_transcription_response(200, body).await;

        let error = parse_model_transcription_response(response)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("exceeds the 1048576 byte limit"));
    }

    #[tokio::test]
    async fn model_transcription_rejects_oversized_error_response() {
        let (_server, response) =
            mock_transcription_response(500, "E".repeat(MAX_TRANSCRIPTION_RESPONSE_BYTES + 1))
                .await;

        let error = parse_model_transcription_response(response)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("exceeds the 1048576 byte limit"));
    }

    #[tokio::test]
    async fn model_transcription_does_not_expose_provider_error_body() {
        let omitted_detail = "not included in the diagnostic";
        let body = format!("model provider unavailable: {omitted_detail}");
        let (_server, response) = mock_transcription_response(500, body).await;

        let message = parse_model_transcription_response(response)
            .await
            .unwrap_err()
            .to_string();

        assert_eq!(message, "Model-native transcription request was rejected");
        assert!(!message.contains(omitted_detail));
    }
}
