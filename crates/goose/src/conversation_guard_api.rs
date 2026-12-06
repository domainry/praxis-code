use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, time::Duration};

pub const CONTRACT_VERSION: &str = "conversation-message-admission-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageSource {
    Desktop,
    Web,
    Mobile,
    Agent,
    Automation,
    Integration,
    Api,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Allow,
    Block,
    RequireApproval,
    Sanitize,
    Quarantine,
}

impl Verdict {
    fn admitted(self) -> bool {
        matches!(self, Self::Allow | Self::Sanitize)
    }

    fn allowed_actions(self) -> Vec<DispositionAction> {
        match self {
            Self::Allow => vec![DispositionAction::Admit],
            Self::Sanitize => vec![DispositionAction::AdmitSanitized],
            Self::RequireApproval => vec![
                DispositionAction::RequestApproval,
                DispositionAction::Reject,
            ],
            Self::Quarantine => vec![DispositionAction::Quarantine, DispositionAction::Reject],
            Self::Block => vec![DispositionAction::Reject],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispositionAction {
    Admit,
    AdmitSanitized,
    Reject,
    RequestApproval,
    Quarantine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdmissionKind {
    Automatic,
    HumanReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub media_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentMessage {
    pub message_id: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvaluateConversationMessageRequest {
    pub contract_version: String,
    pub idempotency_key: String,
    pub tenant_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub organization_id: String,
    pub user_id: String,
    pub role_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_id: String,
    pub source: MessageSource,
    pub session_id: String,
    pub conversation_revision: String,
    pub message_id: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_messages: Vec<RecentMessage>,
}

impl EvaluateConversationMessageRequest {
    pub fn message_digest(&self) -> String {
        digest(&self.content)
    }

    pub fn attachment_digest(&self) -> String {
        #[derive(Serialize)]
        struct AttachmentIdentity<'a> {
            id: &'a str,
            media_type: &'a str,
            sha256: String,
        }

        let attachments = self
            .attachments
            .iter()
            .map(|attachment| {
                let sha256 = if attachment.sha256.trim().is_empty() && !attachment.text.is_empty() {
                    digest(&attachment.text)
                } else {
                    attachment.sha256.trim().to_ascii_lowercase()
                };
                AttachmentIdentity {
                    id: attachment.id.trim(),
                    media_type: attachment.media_type.trim(),
                    sha256,
                }
            })
            .collect::<Vec<_>>();
        digest_json(&attachments)
    }

    pub fn context_digest(&self) -> String {
        #[derive(Serialize)]
        struct ContextIdentity<'a> {
            message_id: &'a str,
            digest: String,
        }

        let messages = self
            .recent_messages
            .iter()
            .map(|message| ContextIdentity {
                message_id: message.message_id.trim(),
                digest: digest(&message.content),
            })
            .collect::<Vec<_>>();
        digest_json(&messages)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvaluateConversationMessageResponse {
    pub contract_version: String,
    pub decision_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub finding_id: String,
    pub verdict: Verdict,
    pub risk_level: RiskLevel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reason_codes: Vec<String>,
    pub allowed_actions: Vec<DispositionAction>,
    pub message_digest: String,
    pub attachment_digest: String,
    pub context_digest: String,
    pub policy_revision: String,
    pub detector_release: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub admission_token: String,
    pub decided_at: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmissionClaims {
    pub contract_version: String,
    pub decision_id: String,
    pub admission_kind: AdmissionKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub review_id: String,
    pub tenant_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub organization_id: String,
    pub user_id: String,
    pub role_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_id: String,
    pub source: MessageSource,
    pub session_id: String,
    pub conversation_revision: String,
    pub message_id: String,
    pub message_digest: String,
    pub attachment_digest: String,
    pub context_digest: String,
    pub verdict: Verdict,
    pub policy_revision: String,
    pub detector_release: String,
    pub nonce: String,
    pub issued_at: i64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct ConsumeAdmissionRequest {
    admission_token: String,
    consumption_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AdmissionConsumption {
    pub decision_id: String,
    pub nonce: String,
    pub consumption_id: String,
    pub consumed_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CurrentKeyResponse {
    pub algorithm: String,
    pub key_id: String,
    pub public_key: String,
}

#[derive(Debug, Deserialize)]
struct ErrorResponse {
    code: String,
    message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Guard request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("Guard returned HTTP {status}: {code}: {message}")]
    Response {
        status: reqwest::StatusCode,
        code: String,
        message: String,
    },
    #[error("AdmissionToken is malformed")]
    MalformedToken,
    #[error("AdmissionToken signature is invalid")]
    InvalidSignature,
    #[error("AdmissionToken claims are invalid: {0}")]
    InvalidClaims(String),
    #[error("Guard public key is invalid")]
    InvalidPublicKey,
    #[error("Guard public key is unknown: {0}")]
    UnknownPublicKey(String),
    #[error("Guard rejected the message with verdict {verdict:?} ({decision_id})")]
    Rejected {
        decision_id: String,
        finding_id: String,
        verdict: Verdict,
        risk_level: RiskLevel,
        reason_codes: Vec<String>,
    },
    #[error("Guard response does not match the evaluated message: {0}")]
    ResponseMismatch(&'static str),
}

type Result<T> = std::result::Result<T, Error>;

pub struct AdmissionExpectation<'a> {
    tenant_id: &'a str,
    organization_id: &'a str,
    user_id: &'a str,
    role_key: &'a str,
    device_id: &'a str,
    source: MessageSource,
    session_id: &'a str,
    conversation_revision: &'a str,
    message_id: &'a str,
    message_digest: &'a str,
    attachment_digest: &'a str,
    context_digest: &'a str,
}

#[derive(Clone)]
pub struct AdmissionVerifier {
    public_keys: HashMap<String, VerifyingKey>,
}

impl AdmissionVerifier {
    pub fn from_current_key(key: &CurrentKeyResponse) -> Result<Self> {
        let mut verifier = Self {
            public_keys: HashMap::new(),
        };
        verifier.add_key(key)?;
        Ok(verifier)
    }

    pub fn add_key(&mut self, key: &CurrentKeyResponse) -> Result<()> {
        let public_key = parse_public_key(key)?;
        self.public_keys.insert(key.key_id.clone(), public_key);
        Ok(())
    }

    fn verify(
        &self,
        token: &str,
        expected: &AdmissionExpectation<'_>,
        now_millis: i64,
    ) -> Result<AdmissionClaims> {
        let claims = self.verify_claims(token, now_millis)?;
        validate_expectation(&claims, expected)?;
        Ok(claims)
    }

    fn verify_claims(&self, token: &str, now_millis: i64) -> Result<AdmissionClaims> {
        let mut parts = token.split('.');
        let (Some(key_id), Some(payload), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Error::MalformedToken);
        };
        let public_key = self
            .public_keys
            .get(key_id)
            .ok_or_else(|| Error::UnknownPublicKey(key_id.to_owned()))?;
        let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|_| Error::MalformedToken)?;
        let signature = Signature::from_slice(&signature).map_err(|_| Error::MalformedToken)?;
        let signed = format!("{key_id}.{payload}");
        public_key
            .verify(signed.as_bytes(), &signature)
            .map_err(|_| Error::InvalidSignature)?;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|_| Error::MalformedToken)?;
        let claims: AdmissionClaims =
            serde_json::from_slice(&payload).map_err(|_| Error::MalformedToken)?;
        validate_claims(&claims, now_millis)?;
        Ok(claims)
    }
}

fn parse_public_key(key: &CurrentKeyResponse) -> Result<VerifyingKey> {
    if key.algorithm != "Ed25519" || key.key_id.trim().is_empty() {
        return Err(Error::InvalidPublicKey);
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(&key.public_key)
        .map_err(|_| Error::InvalidPublicKey)?;
    let bytes: [u8; 32] = bytes.try_into().map_err(|_| Error::InvalidPublicKey)?;
    let derived_key_id = Sha256::digest(bytes)
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if derived_key_id != key.key_id {
        return Err(Error::InvalidPublicKey);
    }
    VerifyingKey::from_bytes(&bytes).map_err(|_| Error::InvalidPublicKey)
}

fn validate_claims(claims: &AdmissionClaims, now_millis: i64) -> Result<()> {
    if claims.contract_version != CONTRACT_VERSION {
        return invalid("contract version does not match");
    }
    if !matches!(claims.verdict, Verdict::Allow | Verdict::Sanitize) {
        return invalid("verdict does not admit the message");
    }
    match claims.admission_kind {
        AdmissionKind::Automatic if !claims.review_id.is_empty() => {
            return invalid("automatic admission has a review id");
        }
        AdmissionKind::HumanReview if claims.review_id.is_empty() => {
            return invalid("human review admission is missing its review id");
        }
        _ => {}
    }
    if claims.expires_at <= now_millis {
        return invalid("token is expired");
    }
    if claims.issued_at > now_millis.saturating_add(60_000) {
        return invalid("issued_at is in the future");
    }
    if claims.decision_id.is_empty()
        || claims.tenant_id.is_empty()
        || claims.user_id.is_empty()
        || claims.role_key.is_empty()
        || claims.session_id.is_empty()
        || claims.conversation_revision.is_empty()
        || claims.message_id.is_empty()
        || claims.message_digest.is_empty()
        || claims.attachment_digest.is_empty()
        || claims.context_digest.is_empty()
        || claims.policy_revision.is_empty()
        || claims.detector_release.is_empty()
        || claims.nonce.is_empty()
    {
        return invalid("required evidence is missing");
    }
    Ok(())
}

fn validate_expectation(
    claims: &AdmissionClaims,
    expected: &AdmissionExpectation<'_>,
) -> Result<()> {
    let matches = claims.tenant_id == expected.tenant_id
        && claims.organization_id == expected.organization_id
        && claims.user_id == expected.user_id
        && claims.role_key == expected.role_key
        && claims.device_id == expected.device_id
        && claims.source == expected.source
        && claims.session_id == expected.session_id
        && claims.conversation_revision == expected.conversation_revision
        && claims.message_id == expected.message_id
        && claims.message_digest == expected.message_digest
        && claims.attachment_digest == expected.attachment_digest
        && claims.context_digest == expected.context_digest;
    if !matches {
        return invalid("token is bound to different message facts");
    }
    Ok(())
}

fn invalid<T>(message: &str) -> Result<T> {
    Err(Error::InvalidClaims(message.to_owned()))
}

#[derive(Debug, Clone)]
pub struct AdmittedConversationMessage {
    pub decision: EvaluateConversationMessageResponse,
    pub claims: AdmissionClaims,
}

#[derive(Debug, Clone)]
pub struct GuardClient {
    endpoint: String,
    token: String,
    http: reqwest::Client,
}

impl GuardClient {
    pub fn new(endpoint: impl Into<String>, token: impl Into<String>) -> Result<Self> {
        let endpoint = endpoint.into().trim().trim_end_matches('/').to_owned();
        let token = token.into().trim().to_owned();
        if endpoint.is_empty() || token.is_empty() {
            return Err(Error::InvalidClaims(
                "Guard endpoint and service token are required".to_owned(),
            ));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5))
            .build()?;
        Ok(Self {
            endpoint,
            token,
            http,
        })
    }

    pub async fn current_key(&self) -> Result<CurrentKeyResponse> {
        self.send(
            self.http
                .get(format!("{}/v1/admission-keys/current", self.endpoint)),
        )
        .await
    }

    pub async fn admission_key(&self, key_id: &str) -> Result<CurrentKeyResponse> {
        self.send(self.http.get(format!(
            "{}/v1/admission-keys/{}",
            self.endpoint,
            encode_path_segment(key_id)
        )))
        .await
    }

    pub async fn consume_admission(
        &self,
        admission_token: &str,
        consumption_id: &str,
    ) -> Result<AdmissionConsumption> {
        self.send(
            self.http
                .post(format!("{}/v1/admissions/consume", self.endpoint))
                .json(&ConsumeAdmissionRequest {
                    admission_token: admission_token.to_owned(),
                    consumption_id: consumption_id.to_owned(),
                }),
        )
        .await
    }

    pub async fn evaluate_and_verify(
        &self,
        request: &EvaluateConversationMessageRequest,
        verifier: &AdmissionVerifier,
        now_millis: i64,
    ) -> Result<AdmittedConversationMessage> {
        let decision: EvaluateConversationMessageResponse = self
            .send(
                self.http
                    .post(format!(
                        "{}/v1/conversation-messages/evaluate",
                        self.endpoint
                    ))
                    .json(request),
            )
            .await?;
        if decision.contract_version != CONTRACT_VERSION {
            return Err(Error::ResponseMismatch("contract version"));
        }
        if decision.message_digest != request.message_digest() {
            return Err(Error::ResponseMismatch("message digest"));
        }
        if decision.attachment_digest != request.attachment_digest() {
            return Err(Error::ResponseMismatch("attachment digest"));
        }
        if decision.context_digest != request.context_digest() {
            return Err(Error::ResponseMismatch("context digest"));
        }
        if decision.allowed_actions != decision.verdict.allowed_actions() {
            return Err(Error::ResponseMismatch("allowed actions"));
        }
        if !decision.verdict.admitted() {
            return Err(Error::Rejected {
                decision_id: decision.decision_id,
                finding_id: decision.finding_id,
                verdict: decision.verdict,
                risk_level: decision.risk_level,
                reason_codes: decision.reason_codes,
            });
        }
        if decision.admission_token.is_empty() {
            return Err(Error::ResponseMismatch("admission token"));
        }
        let expected = AdmissionExpectation {
            tenant_id: &request.tenant_id,
            organization_id: &request.organization_id,
            user_id: &request.user_id,
            role_key: &request.role_key,
            device_id: &request.device_id,
            source: request.source,
            session_id: &request.session_id,
            conversation_revision: &request.conversation_revision,
            message_id: &request.message_id,
            message_digest: &decision.message_digest,
            attachment_digest: &decision.attachment_digest,
            context_digest: &decision.context_digest,
        };
        let claims = verifier.verify(&decision.admission_token, &expected, now_millis)?;
        if claims.decision_id != decision.decision_id {
            return Err(Error::ResponseMismatch("decision id"));
        }
        if claims.verdict != decision.verdict {
            return Err(Error::ResponseMismatch("verdict"));
        }
        if claims.policy_revision != decision.policy_revision {
            return Err(Error::ResponseMismatch("policy revision"));
        }
        if claims.detector_release != decision.detector_release {
            return Err(Error::ResponseMismatch("detector release"));
        }
        if claims.expires_at != decision.expires_at {
            return Err(Error::ResponseMismatch("expiration"));
        }
        Ok(AdmittedConversationMessage { decision, claims })
    }

    async fn send<T: serde::de::DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T> {
        let response = request.bearer_auth(&self.token).send().await?;
        let status = response.status();
        if status.is_success() {
            return Ok(response.json().await?);
        }
        let failure = response
            .json::<ErrorResponse>()
            .await
            .unwrap_or(ErrorResponse {
                code: "guard.response_invalid".to_owned(),
                message: "Guard returned an unreadable error response".to_owned(),
            });
        Err(Error::Response {
            status,
            code: failure.code,
            message: failure.message,
        })
    }
}

fn encode_path_segment(value: &str) -> String {
    value
        .bytes()
        .flat_map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                vec![char::from(byte)]
            } else {
                format!("%{byte:02X}").chars().collect()
            }
        })
        .collect()
}

const fn is_zero(value: &i64) -> bool {
    *value == 0
}

fn digest(value: &str) -> String {
    digest_bytes(value.as_bytes())
}

fn digest_json<T: Serialize>(value: &T) -> String {
    let encoded = serde_json::to_vec(value).expect("digest identity is always serializable");
    digest_bytes(&encoded)
}

fn digest_bytes(value: &[u8]) -> String {
    Sha256::digest(value)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
