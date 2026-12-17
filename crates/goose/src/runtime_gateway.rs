use crate::conversation::message::Message;
use crate::providers::base::{MessageStream, Provider};
use anyhow::{ensure, Result};
use async_trait::async_trait;
use base64::Engine;
use oi_kit_providers::anthropic::AnthropicProviderBuilder;
use oi_kit_providers::api_client::{ApiClient, AuthMethod, RequestBuilderDecorator};
use oi_kit_providers::errors::ProviderError;
use oi_kit_providers::model::ModelConfig;
use oi_kit_providers::openai::OpenAiProviderBuilder;
use oi_kit_providers::openai_compatible::OpenAiCompatibleProvider;
use praxis_protocol::{
    RuntimeModelCapability, RuntimeModelInvocationProtocol, RuntimeNativeModelRoute,
    RuntimePrincipalAccess,
};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use rmcp::model::Tool;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use url::Url;
use zeroize::Zeroizing;

const GATEWAY_PROVIDER_NAME: &str = "praxis-gateway";
const GATEWAY_REQUEST_TIMEOUT: Duration = Duration::from_secs(600);
const DEFAULT_GATEWAY_MAX_OUTPUT_TOKENS: i32 = 2048;
const MODEL_GATEWAY_AUDIENCE: &str = "praxis-llm-gateway";
const RUNTIME_AUDIENCE: &str = "praxis-runtime";
const RUNTIME_CONTROL_CAPABILITY: &str = "code.runtime.execute";
const BASE_RENEWAL_MARGIN_MILLIS: i64 = 300_000;
const TARGET_RENEWAL_MARGIN_MILLIS: i64 = 30_000;
const BASE_RENEWAL_POLL: Duration = Duration::from_secs(30);
const MAX_RUNTIME_DPOP_ACCESS_TOKEN_BYTES: usize = 16 * 1024;
const MAX_RUNTIME_IDENTITY_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy)]
enum GatewayTransport {
    Https,
    DevelopmentHttp,
}

struct RuntimeProofKey {
    signing_key: Ed25519KeyPair,
    public_key: String,
}

pub(crate) struct RuntimeIdentityPrincipal {
    proof_key: Arc<RuntimeProofKey>,
    audience_exchange_endpoint: String,
    client: reqwest::Client,
    state: Mutex<RuntimeIdentityState>,
}

struct RuntimeIdentityState {
    base: RuntimePrincipalAccess,
    audiences: HashMap<String, Arc<RuntimeGatewayPrincipal>>,
}

pub(crate) struct RuntimeGatewayPrincipal {
    access: RuntimePrincipalAccess,
    proof_key: Arc<RuntimeProofKey>,
    access_token_hash: String,
}

#[derive(serde::Serialize)]
struct AudienceExchangeRequest<'a> {
    audience: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AudienceExchangeResponse {
    access_token: String,
    token_type: String,
    expires_at: chrono::DateTime<chrono::Utc>,
    tenant_id: String,
    user_id: String,
    runtime_id: String,
    execution_profile: String,
    audience: String,
    fencing_revision: String,
    authorization_revision: String,
    public_key_thumbprint: String,
    capability_grants: Vec<AudienceCapabilityGrant>,
    #[serde(default)]
    org_id: String,
    #[serde(default)]
    org_scope_ids: Vec<String>,
    #[serde(default)]
    support_org_id: String,
    #[serde(default)]
    support_org_scope_ids: Vec<String>,
    #[serde(default)]
    reporting_scope_user_ids: Vec<String>,
    assurance: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AudienceCapabilityGrant {
    capability: String,
    data_scopes: Vec<String>,
}

impl RuntimeIdentityPrincipal {
    pub(crate) fn new(
        access: RuntimePrincipalAccess,
        signing_key: Ed25519KeyPair,
        bootstrap_exchange_endpoint: &str,
        client: reqwest::Client,
    ) -> Result<Self> {
        validate_runtime_dpop_access_token(&access.dpop_access_token)?;
        ensure!(
            access.audience == RUNTIME_AUDIENCE,
            "Runtime base principal audience is invalid"
        );
        let endpoint = Url::parse(bootstrap_exchange_endpoint.trim())?;
        ensure!(
            endpoint.path() == "/praxis/public/runtime-principals/exchange"
                && endpoint.query().is_none()
                && endpoint.fragment().is_none()
                && endpoint.username().is_empty()
                && endpoint.password().is_none(),
            "Runtime Identity exchange endpoint is invalid"
        );
        let mut audience_endpoint = endpoint.clone();
        audience_endpoint.set_path("/praxis/public/runtime-principals/exchange-audience");
        let public_key = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(signing_key.public_key().as_ref());
        Ok(Self {
            proof_key: Arc::new(RuntimeProofKey {
                signing_key,
                public_key,
            }),
            audience_exchange_endpoint: audience_endpoint.to_string(),
            client,
            state: Mutex::new(RuntimeIdentityState {
                base: access,
                audiences: HashMap::new(),
            }),
        })
    }

    pub(crate) async fn exchange(&self, audience: &str) -> Result<Arc<RuntimeGatewayPrincipal>> {
        ensure!(
            matches!(audience, MODEL_GATEWAY_AUDIENCE | "praxis-git-broker"),
            "Runtime audience is not exchangeable"
        );
        self.refresh_base_if_needed().await?;
        let mut state = self.state.lock().await;
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(principal) = state.audiences.get(audience) {
            if principal.access.expires_at.0 > now + TARGET_RENEWAL_MARGIN_MILLIS {
                return Ok(Arc::clone(principal));
            }
        }
        let expected_capability = if audience == MODEL_GATEWAY_AUDIENCE {
            "model.invoke"
        } else {
            "git_repository.proxy"
        };
        let principal = self
            .request_exchange(&state.base, audience, expected_capability, false)
            .await?;
        state
            .audiences
            .insert(audience.to_string(), Arc::clone(&principal));
        Ok(principal)
    }

    pub(crate) fn start_renewal(self: &Arc<Self>) {
        let identity = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(BASE_RENEWAL_POLL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                let Some(identity) = identity.upgrade() else {
                    break;
                };
                let _ = identity.refresh_base_if_needed().await;
            }
        });
    }

    async fn refresh_base_if_needed(&self) -> Result<()> {
        let mut state = self.state.lock().await;
        let now = chrono::Utc::now().timestamp_millis();
        if state.base.expires_at.0 > now + BASE_RENEWAL_MARGIN_MILLIS {
            return Ok(());
        }
        ensure!(
            state.base.expires_at.0 > now,
            "Runtime base principal expired before renewal"
        );
        let renewed = self
            .request_exchange(
                &state.base,
                RUNTIME_AUDIENCE,
                RUNTIME_CONTROL_CAPABILITY,
                true,
            )
            .await?;
        state.base = renewed.access.clone();
        state.audiences.clear();
        Ok(())
    }

    async fn request_exchange(
        &self,
        base_access: &RuntimePrincipalAccess,
        audience: &str,
        expected_capability: &str,
        allow_expiry_extension: bool,
    ) -> Result<Arc<RuntimeGatewayPrincipal>> {
        let base =
            RuntimeGatewayPrincipal::from_parts(base_access.clone(), Arc::clone(&self.proof_key));
        let request = self
            .client
            .post(&self.audience_exchange_endpoint)
            .header(reqwest::header::CACHE_CONTROL, "no-store")
            .json(&AudienceExchangeRequest { audience });
        let request = base.decorate_request(request, &self.audience_exchange_endpoint)?;
        let response = request.send().await?;
        ensure!(
            response.status() == reqwest::StatusCode::CREATED,
            "Runtime audience exchange was rejected"
        );
        let body = read_bounded_runtime_identity_json(response).await?;
        let exchanged: AudienceExchangeResponse = serde_json::from_slice(&body)?;
        validate_runtime_dpop_access_token(&exchanged.access_token)?;
        let now = chrono::Utc::now().timestamp_millis();
        let expires_at = exchanged.expires_at.timestamp_millis();
        ensure!(
            exchanged.token_type.eq_ignore_ascii_case("dpop")
                && exchanged.audience == audience
                && exchanged.tenant_id == base_access.tenant_id
                && exchanged.user_id == base_access.user_id
                && exchanged.runtime_id == base_access.runtime_id.0
                && exchanged.execution_profile == base_access.execution_profile
                && exchanged.fencing_revision == base_access.fencing_revision
                && exchanged.authorization_revision == base_access.authorization_revision
                && exchanged.public_key_thumbprint == base_access.public_key_thumbprint
                && exchanged.assurance == "urn:praxis:assurance:runtime-key-possession"
                && expires_at > now
                && expires_at
                    <= if allow_expiry_extension {
                        now + 60 * 60 * 1000
                    } else {
                        base_access.expires_at.0
                    }
                && exchanged.capability_grants.len() == 1
                && exchanged.capability_grants[0].capability == expected_capability
                && exchanged.capability_grants[0].data_scopes == ["owner"]
                && exchanged.org_id.len() <= 128
                && exchanged.org_scope_ids.len() <= 128
                && exchanged.support_org_id.len() <= 128
                && exchanged.support_org_scope_ids.len() <= 128
                && exchanged.reporting_scope_user_ids.len() <= 128
                && !exchanged.access_token.is_empty(),
            "Runtime audience response does not match the principal binding"
        );
        let principal = Arc::new(RuntimeGatewayPrincipal::from_parts(
            RuntimePrincipalAccess {
                dpop_access_token: exchanged.access_token,
                expires_at: praxis_protocol::UnixMillis(expires_at),
                tenant_id: exchanged.tenant_id,
                user_id: exchanged.user_id,
                runtime_id: base_access.runtime_id.clone(),
                execution_profile: exchanged.execution_profile,
                audience: exchanged.audience,
                fencing_revision: exchanged.fencing_revision,
                authorization_revision: exchanged.authorization_revision,
                public_key_thumbprint: exchanged.public_key_thumbprint,
            },
            Arc::clone(&self.proof_key),
        ));
        Ok(principal)
    }

    pub(crate) async fn access(&self) -> Result<RuntimePrincipalAccess> {
        self.refresh_base_if_needed().await?;
        Ok(self.state.lock().await.base.clone())
    }
}

fn inspect_request_target(
    request: reqwest::RequestBuilder,
    expected_method: reqwest::Method,
    expected_request_uri: &str,
) -> Result<reqwest::RequestBuilder> {
    // Git requests carry a single-use stream. Inspect the actual request without
    // cloning or buffering its body, then return it with the original client.
    let (client, built) = request.build_split();
    let inspected = built?;
    ensure!(
        inspected.method() == expected_method
            && inspected.url().as_str() == expected_request_uri
            && !inspected
                .headers()
                .contains_key(reqwest::header::AUTHORIZATION)
            && !inspected.headers().contains_key("dpop"),
        "Gateway request target or credential headers are invalid"
    );

    Ok(reqwest::RequestBuilder::from_parts(client, inspected))
}

impl RuntimeGatewayPrincipal {
    fn from_parts(access: RuntimePrincipalAccess, proof_key: Arc<RuntimeProofKey>) -> Self {
        let public_key = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(proof_key.signing_key.public_key().as_ref());
        let access_token_hash = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(access.dpop_access_token.as_bytes()));
        debug_assert_eq!(public_key, proof_key.public_key);
        Self {
            access,
            proof_key,
            access_token_hash,
        }
    }

    fn request_id(&self) -> Result<String> {
        random_identifier(24)
    }

    fn decorate_request(
        &self,
        request: reqwest::RequestBuilder,
        expected_uri: &str,
    ) -> Result<reqwest::RequestBuilder> {
        self.decorate_exact_request(request, reqwest::Method::POST, expected_uri, expected_uri)
    }

    pub(crate) fn decorate_exact_request(
        &self,
        request: reqwest::RequestBuilder,
        expected_method: reqwest::Method,
        expected_request_uri: &str,
        proof_uri: &str,
    ) -> Result<reqwest::RequestBuilder> {
        let request =
            inspect_request_target(request, expected_method.clone(), expected_request_uri)?;
        let proof = self.proof(expected_method.as_str(), proof_uri)?;
        Ok(request
            .header(
                reqwest::header::AUTHORIZATION,
                format!("DPoP {}", self.access.dpop_access_token),
            )
            .header("DPoP", proof))
    }

    fn proof(&self, method: &str, target_uri: &str) -> Result<String> {
        let header = json!({
            "alg": "EdDSA",
            "typ": "dpop+jwt",
            "jwk": {
                "kty": "OKP",
                "crv": "Ed25519",
                "x": self.proof_key.public_key,
            }
        });
        let payload = json!({
            "jti": random_identifier(24)?,
            "htm": method,
            "htu": target_uri,
            "iat": chrono::Utc::now().timestamp(),
            "ath": self.access_token_hash,
        });
        let header =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header)?);
        let payload =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload)?);
        let signing_input = format!("{header}.{payload}");
        let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
            self.proof_key
                .signing_key
                .sign(signing_input.as_bytes())
                .as_ref(),
        );
        Ok(format!("{signing_input}.{signature}"))
    }
}

impl std::fmt::Debug for RuntimeGatewayPrincipal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RuntimeGatewayPrincipal([REDACTED])")
    }
}

struct PraxisGatewayProvider {
    inner: Arc<dyn Provider>,
    identity: Arc<RuntimeIdentityPrincipal>,
    principal: Arc<std::sync::RwLock<Arc<RuntimeGatewayPrincipal>>>,
    route_revision: String,
    workspace_id: String,
    supports_vision: bool,
    supports_reasoning: bool,
}

#[async_trait]
impl Provider for PraxisGatewayProvider {
    fn get_name(&self) -> &str {
        GATEWAY_PROVIDER_NAME
    }

    async fn stream(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        let principal = self
            .identity
            .exchange(MODEL_GATEWAY_AUDIENCE)
            .await
            .map_err(|_| {
                ProviderError::ExecutionError("Gateway request identity is unavailable".to_string())
            })?;
        *self.principal.write().map_err(|_| {
            ProviderError::ExecutionError("Gateway request identity is unavailable".to_string())
        })? = Arc::clone(&principal);
        let mut request_config = model_config.clone();
        request_config.supports_vision = Some(self.supports_vision);
        request_config.reasoning = Some(self.supports_reasoning);
        if request_config.max_tokens.is_none() {
            request_config.max_tokens = Some(DEFAULT_GATEWAY_MAX_OUTPUT_TOKENS);
        }
        request_config.request_headers = Some(HashMap::from([
            (
                "X-Praxis-Request-ID".to_string(),
                principal.request_id().map_err(|_| {
                    ProviderError::ExecutionError(
                        "Gateway request identity is unavailable".to_string(),
                    )
                })?,
            ),
            (
                "X-Praxis-Route-Revision".to_string(),
                self.route_revision.clone(),
            ),
            (
                "X-Praxis-Workspace-ID".to_string(),
                self.workspace_id.clone(),
            ),
        ]));
        self.inner
            .stream(&request_config, system, messages, tools)
            .await
    }
}

pub(crate) fn create_provider(
    identity: Arc<RuntimeIdentityPrincipal>,
    initial_principal: Arc<RuntimeGatewayPrincipal>,
    route: &RuntimeNativeModelRoute,
    development_gateway_host: Option<&str>,
    workspace_id: &str,
) -> Result<(Arc<dyn Provider>, ModelConfig)> {
    let transport = validate_route(route, development_gateway_host)?;
    ensure!(
        valid_identifier(workspace_id),
        "Runtime Workspace identity is invalid"
    );
    let origin = route.gateway_origin.trim_end_matches('/');
    let route_prefix = format!("api/llm/routes/{}", route.route_key);
    let expected_path = match route.invocation_protocol {
        RuntimeModelInvocationProtocol::OpenAiResponses => "v1/responses",
        RuntimeModelInvocationProtocol::OpenAiChatCompletions => "v1/chat/completions",
        RuntimeModelInvocationProtocol::AnthropicMessages => "v1/messages",
    };
    let expected_uri = format!("{origin}/{route_prefix}/{expected_path}");
    let principal = Arc::new(std::sync::RwLock::new(initial_principal));
    let signer = Arc::clone(&principal);
    let request_decorator: RequestBuilderDecorator = Arc::new(move |request| {
        signer
            .read()
            .map_err(|_| anyhow::anyhow!("Gateway request identity is unavailable"))?
            .decorate_request(request, &expected_uri)
    });

    let api_client = |host: String| -> Result<ApiClient> {
        let client = ApiClient::with_timeout_and_tls(
            host,
            AuthMethod::NoAuth,
            GATEWAY_REQUEST_TIMEOUT,
            None,
        )?;
        let client = match transport {
            GatewayTransport::Https => client.with_https_only_no_redirects()?,
            GatewayTransport::DevelopmentHttp => client.with_http_development_host_no_redirects(
                development_gateway_host.expect("validated development Gateway host"),
            )?,
        };
        Ok(client.with_request_builder(Arc::clone(&request_decorator)))
    };

    let inner: Arc<dyn Provider> = match route.invocation_protocol {
        RuntimeModelInvocationProtocol::OpenAiResponses => Arc::new(
            OpenAiProviderBuilder::new(api_client(origin.to_string())?)
                .base_path(format!("{route_prefix}/v1/responses"))
                .name(GATEWAY_PROVIDER_NAME)
                .supports_streaming(true)
                .skip_canonical_filtering(true)
                .build(),
        ),
        RuntimeModelInvocationProtocol::OpenAiChatCompletions => Arc::new(
            OpenAiCompatibleProvider::new(
                GATEWAY_PROVIDER_NAME.to_string(),
                api_client(format!("{origin}/{route_prefix}"))?,
                "v1/".to_string(),
            )
            .with_supports_streaming(true),
        ),
        RuntimeModelInvocationProtocol::AnthropicMessages => Arc::new(
            AnthropicProviderBuilder::new(api_client(format!("{origin}/{route_prefix}"))?)
                .name(GATEWAY_PROVIDER_NAME)
                .supports_streaming(true)
                .skip_canonical_filtering(true)
                .build(),
        ),
    };
    let capabilities = route.capabilities.iter().copied().collect::<BTreeSet<_>>();
    let supports_vision = capabilities.contains(&RuntimeModelCapability::Vision);
    let supports_reasoning = capabilities.contains(&RuntimeModelCapability::Reasoning);
    let provider = PraxisGatewayProvider {
        inner,
        identity,
        principal,
        route_revision: route.route_revision.clone(),
        workspace_id: workspace_id.to_string(),
        supports_vision,
        supports_reasoning,
    };
    let mut model = ModelConfig::new(route.route_key.trim());
    model.supports_vision = Some(supports_vision);
    model.reasoning = Some(supports_reasoning);
    model.max_tokens = Some(DEFAULT_GATEWAY_MAX_OUTPUT_TOKENS);
    Ok((Arc::new(provider), model))
}

fn validate_route(
    route: &RuntimeNativeModelRoute,
    development_gateway_host: Option<&str>,
) -> Result<GatewayTransport> {
    let origin = Url::parse(route.gateway_origin.trim())?;
    ensure!(
        origin.username().is_empty()
            && origin.password().is_none()
            && origin.query().is_none()
            && origin.fragment().is_none()
            && (origin.path().is_empty() || origin.path() == "/")
            && origin.host_str().is_some(),
        "Native Model Gateway origin is invalid"
    );
    let transport = match origin.scheme() {
        "https" => GatewayTransport::Https,
        "http" => {
            let expected_host = development_gateway_host
                .map(normalize_development_gateway_host)
                .transpose()?
                .ok_or_else(|| {
                    anyhow::anyhow!("Native Model Gateway HTTP is disabled outside development")
                })?;
            ensure!(
                origin.host_str() == Some(expected_host.as_str())
                    && origin.port().is_some()
                    && origin.port() != Some(80),
                "Native Model Gateway HTTP must use the exact configured development host and a non-default port"
            );
            GatewayTransport::DevelopmentHttp
        }
        _ => anyhow::bail!("Native Model Gateway origin must use HTTPS"),
    };
    ensure!(
        valid_identifier(&route.route_key)
            && valid_identifier(&route.route_revision)
            && !route.capabilities.is_empty(),
        "Native Model Gateway route is incomplete"
    );
    let capabilities = route.capabilities.iter().copied().collect::<BTreeSet<_>>();
    ensure!(
        capabilities.len() == route.capabilities.len()
            && capabilities.contains(&RuntimeModelCapability::ToolCalling),
        "Native Model Gateway capabilities are invalid"
    );
    Ok(transport)
}

pub(crate) fn normalize_development_gateway_host(value: &str) -> Result<String> {
    let host = value.trim().to_ascii_lowercase();
    ensure!(
        !host.is_empty()
            && host.len() <= 253
            && host != "localhost"
            && host.parse::<std::net::IpAddr>().is_err()
            && host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label.as_bytes()[0].is_ascii_alphanumeric()
                    && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            }),
        "Development Gateway host must be an exact DNS hostname"
    );
    Ok(host)
}

fn valid_identifier(value: &str) -> bool {
    let value = value.as_bytes();
    !value.is_empty()
        && value.len() <= 200
        && value[0].is_ascii_alphanumeric()
        && value
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub(crate) fn validate_runtime_dpop_access_token(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= MAX_RUNTIME_DPOP_ACCESS_TOKEN_BYTES
            && value.trim() == value
            && value.bytes().all(|byte| byte.is_ascii_graphic())
            && reqwest::header::HeaderValue::try_from(format!("DPoP {value}")).is_ok(),
        "Runtime DPoP access credential is invalid"
    );
    Ok(())
}

pub(crate) async fn read_bounded_runtime_identity_json(
    mut response: reqwest::Response,
) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        has_exact_runtime_identity_json_headers(response.headers()),
        "Runtime Identity response metadata is invalid"
    );
    if let Some(length) = response.content_length() {
        ensure!(
            length <= MAX_RUNTIME_IDENTITY_RESPONSE_BYTES as u64,
            "Runtime Identity response is too large"
        );
    }
    let mut body = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await? {
        let next_length = body
            .len()
            .checked_add(chunk.len())
            .ok_or_else(|| anyhow::anyhow!("Runtime Identity response is too large"))?;
        ensure!(
            next_length <= MAX_RUNTIME_IDENTITY_RESPONSE_BYTES,
            "Runtime Identity response is too large"
        );
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn has_exact_runtime_identity_json_headers(headers: &reqwest::header::HeaderMap) -> bool {
    let mut content_types = headers.get_all(reqwest::header::CONTENT_TYPE).iter();
    let content_type = content_types.next().and_then(|value| value.to_str().ok());
    content_types.next().is_none()
        && content_type == Some("application/json")
        && headers
            .get_all(reqwest::header::CONTENT_ENCODING)
            .iter()
            .next()
            .is_none()
}

fn random_identifier(length: usize) -> Result<String> {
    let mut value = vec![0u8; length];
    SystemRandom::new()
        .fill(&mut value)
        .map_err(|_| anyhow::anyhow!("Secure randomness is unavailable"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value))
}

#[cfg(test)]
mod tests {
    use super::{
        normalize_development_gateway_host, validate_route, validate_runtime_dpop_access_token,
        GatewayTransport, MAX_RUNTIME_DPOP_ACCESS_TOKEN_BYTES,
    };
    use praxis_protocol::{
        CodingAgentMode, RuntimeModelCapability, RuntimeModelInvocationProtocol,
        RuntimeNativeModelRoute,
    };

    #[tokio::test]
    async fn git_stream_inspection_preserves_body_and_checks_target() {
        use reqwest::{Body, Client, Method};
        let client = Client::new();
        let url = "https://git.example.test/api/git/v1/repositories/a/git-upload-pack";
        let streamed = || {
            client.post(url).body(Body::wrap_stream(
                axum::body::Body::from("git payload").into_data_stream(),
            ))
        };
        let mut request = super::inspect_request_target(streamed(), Method::POST, url)
            .unwrap()
            .build()
            .unwrap();
        let bytes = axum::body::to_bytes(
            axum::body::Body::new(request.body_mut().take().unwrap()),
            64,
        )
        .await
        .unwrap();
        assert_eq!(&bytes[..], b"git payload");
        assert!(super::inspect_request_target(streamed(), Method::GET, url).is_err());
        assert!(super::inspect_request_target(
            streamed(),
            Method::POST,
            "https://git.example.test/other"
        )
        .is_err());
        for header in ["Authorization", "DPoP"] {
            assert!(super::inspect_request_target(
                streamed().header(header, "unexpected"),
                Method::POST,
                url
            )
            .is_err());
        }
    }

    fn route(origin: &str) -> RuntimeNativeModelRoute {
        RuntimeNativeModelRoute {
            gateway_origin: origin.to_string(),
            route_key: "coding-primary".to_string(),
            route_revision: "revision-1".to_string(),
            invocation_protocol: RuntimeModelInvocationProtocol::OpenAiResponses,
            capabilities: vec![RuntimeModelCapability::ToolCalling],
            mode: CodingAgentMode::Auto,
        }
    }

    #[test]
    fn production_gateway_requires_https_and_rejects_ambiguous_origins() {
        assert!(matches!(
            validate_route(&route("https://gateway.example.test"), None).unwrap(),
            GatewayTransport::Https
        ));
        for origin in [
            "http://gateway.example.test:31940",
            "https://user@gateway.example.test",
            "https://gateway.example.test/path",
            "https://gateway.example.test?target=other",
        ] {
            assert!(validate_route(&route(origin), None).is_err(), "{origin}");
        }
    }

    #[test]
    fn development_http_is_exact_host_only() {
        assert!(matches!(
            validate_route(&route("http://praxis-model:31940"), Some("praxis-model")).unwrap(),
            GatewayTransport::DevelopmentHttp
        ));
        for origin in [
            "http://praxis-model",
            "http://praxis-model:80",
            "http://praxis-model.attacker.test:31940",
            "http://127.0.0.1:31940",
            "http://localhost:31940",
        ] {
            assert!(
                validate_route(&route(origin), Some("praxis-model")).is_err(),
                "{origin}"
            );
        }
    }

    #[test]
    fn development_host_is_a_safe_dns_name() {
        assert_eq!(
            normalize_development_gateway_host("Praxis-Model").unwrap(),
            "praxis-model"
        );
        for host in ["", "localhost", "127.0.0.1", "-gateway", "gateway-", "a..b"] {
            assert!(normalize_development_gateway_host(host).is_err(), "{host}");
        }
    }

    #[test]
    fn runtime_dpop_access_tokens_are_bounded_header_values() {
        assert!(
            validate_runtime_dpop_access_token("eyJhbGciOiJFZERTQSJ9.payload.signature").is_ok()
        );
        for value in ["", " token", "token ", "token\nsmuggled", "令牌"] {
            assert!(
                validate_runtime_dpop_access_token(value).is_err(),
                "{value:?}"
            );
        }
        assert!(validate_runtime_dpop_access_token(
            &"a".repeat(MAX_RUNTIME_DPOP_ACCESS_TOKEN_BYTES + 1)
        )
        .is_err());
    }

    #[test]
    fn runtime_identity_responses_require_one_unencoded_json_content_type() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        assert!(super::has_exact_runtime_identity_json_headers(&headers));

        headers.append(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        assert!(!super::has_exact_runtime_identity_json_headers(&headers));

        headers.clear();
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        headers.insert(
            reqwest::header::CONTENT_ENCODING,
            reqwest::header::HeaderValue::from_static("gzip"),
        );
        assert!(!super::has_exact_runtime_identity_json_headers(&headers));
    }
}
