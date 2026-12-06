use crate::conversation_guard_api::{
    AdmissionVerifier, AdmittedConversationMessage, Attachment, Error as GuardError,
    EvaluateConversationMessageRequest, GuardClient, MessageSource, RecentMessage, Verdict,
    CONTRACT_VERSION,
};
use crate::session::SessionStorage;
use anyhow::{bail, ensure, Context, Result};
use base64::Engine;
use domainry_code_protocol::{
    RuntimeConversationContextClaims, RuntimeConversationScope, RuntimeConversationSource,
    RUNTIME_CONVERSATION_CONTEXT_AUDIENCE, RUNTIME_CONVERSATION_CONTEXT_VERSION,
};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::sync::Arc;
use tokio::sync::RwLock;

const RECENT_MESSAGE_LIMIT: i64 = 10;
const MAX_ATTACHMENT_COUNT: usize = 16;
const MAX_ATTACHMENT_TEXT_BYTES: usize = 256 * 1024;
const MAX_ATTACHMENT_BINARY_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone)]
pub struct ConversationGuard {
    client: GuardClient,
    verifier: Arc<RwLock<AdmissionVerifier>>,
    context_public_key: VerifyingKey,
    scope: RuntimeConversationScope,
}

pub struct AdmittedMessage {
    pub message_id: String,
    pub run_id: String,
    pub already_processed: bool,
}

pub struct GuardMessage {
    pub content: String,
    pub attachments: Vec<Attachment>,
}

pub struct MessageAdmissionRequest<'a> {
    pub session_id: &'a str,
    pub message_id: &'a str,
    pub conversation_context: &'a str,
    pub guard_content: &'a str,
    pub guard_attachments: Vec<Attachment>,
    pub use_kind: &'a str,
    pub proposed_run_id: &'a str,
}

impl ConversationGuard {
    pub async fn connect(
        endpoint: String,
        service_token: String,
        conversation_context_public_key: String,
        scope: RuntimeConversationScope,
    ) -> Result<Arc<Self>> {
        ensure!(
            !scope.tenant_id.trim().is_empty()
                && !scope.user_id.trim().is_empty()
                && !scope.role_key.trim().is_empty()
                && !scope.workspace_id.0.trim().is_empty(),
            "Conversation Guard requires a trusted Runtime identity scope"
        );
        let context_public_key = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(conversation_context_public_key.trim())
            .context("Runtime Conversation public key must be base64url without padding")?;
        let context_public_key: [u8; 32] = context_public_key.try_into().map_err(|_| {
            anyhow::anyhow!("Runtime Conversation public key must contain 32 bytes")
        })?;
        let context_public_key = VerifyingKey::from_bytes(&context_public_key)
            .context("Runtime Conversation public key is invalid")?;
        let client = GuardClient::new(endpoint, service_token)?;
        let verifier = AdmissionVerifier::from_current_key(&client.current_key().await?)?;
        Ok(Arc::new(Self {
            client,
            verifier: Arc::new(RwLock::new(verifier)),
            context_public_key,
            scope,
        }))
    }

    pub async fn admit_message(
        &self,
        storage: &SessionStorage,
        request: MessageAdmissionRequest<'_>,
    ) -> Result<AdmittedMessage> {
        let MessageAdmissionRequest {
            session_id,
            message_id,
            conversation_context,
            guard_content,
            guard_attachments,
            use_kind,
            proposed_run_id,
        } = request;
        ensure!(
            matches!(use_kind, "prompt" | "steer"),
            "invalid Guard admission use"
        );
        ensure!(
            !guard_content.trim().is_empty(),
            "Guard admission content cannot be empty"
        );
        ensure!(
            !message_id.trim().is_empty() && message_id.len() <= 256,
            "Guard message_id is invalid"
        );
        let principal = self.verify_conversation_context(conversation_context)?;
        let capabilities_json = serde_json::to_string(&principal.capabilities)?;
        let guard_attachments_json = serde_json::to_string(&guard_attachments)?;
        ensure!(
            self.scope.workspace_id == *storage.workspace_id(),
            "Conversation Guard scope belongs to another Workspace"
        );

        let pool = storage.pool().await?;
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        ensure!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sessions WHERE id = ?")
                .bind(session_id)
                .fetch_one(&mut *tx)
                .await?
                == 1,
            "Guard admission Session does not exist"
        );
        let consumed_context = sqlx::query(
            "INSERT OR IGNORE INTO conversation_context_consumptions (context_id, message_id, consumed_at) VALUES (?, ?, ?)",
        )
        .bind(&principal.context_id)
        .bind(message_id)
        .bind(now_millis())
        .execute(&mut *tx)
        .await?;
        if consumed_context.rows_affected() == 0 {
            let bound_message_id = sqlx::query_scalar::<_, String>(
                "SELECT message_id FROM conversation_context_consumptions WHERE context_id = ?",
            )
            .bind(&principal.context_id)
            .fetch_one(&mut *tx)
            .await?;
            ensure!(
                bound_message_id == message_id,
                "Runtime Conversation context was already used for another message"
            );
        }

        if let Some(row) = sqlx::query(
            r#"
            SELECT session_id, conversation_revision, tenant_id, organization_id,
                   user_id, role_key, authorization_revision, capabilities_json,
                   device_id, source, message_digest,
                   attachment_digest, context_digest, guard_content, use_kind,
                   guard_attachments, run_id, status
            FROM conversation_message_admissions
            WHERE message_id = ?
            "#,
        )
        .bind(message_id)
        .fetch_optional(&mut *tx)
        .await?
        {
            ensure!(
                row.get::<String, _>("session_id") == session_id
                    && row.get::<String, _>("guard_content") == guard_content
                    && row.get::<String, _>("guard_attachments") == guard_attachments_json
                    && row.get::<String, _>("use_kind") == use_kind,
                "Guard message_id conflicts with an existing Envelope"
            );
            ensure!(
                row.get::<String, _>("tenant_id") == principal.tenant_id
                    && row.get::<String, _>("organization_id") == principal.organization_id
                    && row.get::<String, _>("user_id") == principal.user_id
                    && row.get::<String, _>("role_key") == principal.role_key
                    && row.get::<String, _>("authorization_revision")
                        == principal.authorization_revision
                    && row.get::<String, _>("capabilities_json") == capabilities_json
                    && row.get::<String, _>("device_id") == principal.device_id
                    && serde_json::from_str::<MessageSource>(&row.get::<String, _>("source"))?
                        == guard_source(principal.source),
                "Guard message_id conflicts with another authenticated principal"
            );
            let status = row.get::<String, _>("status");
            let run_id = row.get::<String, _>("run_id");
            if matches!(status.as_str(), "admitted" | "processed") {
                tx.commit().await?;
                return Ok(AdmittedMessage {
                    message_id: message_id.to_owned(),
                    run_id,
                    already_processed: status == "processed",
                });
            }
            if !matches!(status.as_str(), "pending" | "approval_required") {
                bail!(
                    "Guard Envelope {} is {} and cannot enter the Conversation",
                    message_id,
                    status
                );
            }
            let source_json = row.get::<String, _>("source");
            let revision = row.get::<i64, _>("conversation_revision");
            let request = build_request(
                &mut tx,
                storage,
                session_id,
                message_id,
                guard_content,
                revision,
                row.get("tenant_id"),
                row.get("organization_id"),
                row.get("user_id"),
                row.get("role_key"),
                row.get("device_id"),
                serde_json::from_str(&source_json)?,
                serde_json::from_str(&row.get::<String, _>("capabilities_json"))?,
                serde_json::from_str(&guard_attachments_json)?,
            )
            .await?;
            ensure!(
                row.get::<String, _>("message_digest") == request.message_digest()
                    && row.get::<String, _>("attachment_digest") == request.attachment_digest()
                    && row.get::<String, _>("context_digest") == request.context_digest(),
                "pending Guard Envelope no longer matches the Session context"
            );
            tx.commit().await?;
            return self
                .evaluate_consume_and_admit(storage, request, run_id)
                .await;
        }

        ensure!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM conversation_message_admissions WHERE session_id = ? AND status IN ('pending', 'approval_required')",
            )
            .bind(session_id)
            .fetch_one(&mut *tx)
            .await?
                == 0,
            "Session has a pending Guard Envelope"
        );
        let current_revision = sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(MAX(conversation_revision), 0) FROM conversation_message_admissions WHERE session_id = ? AND status IN ('admitted', 'processed')",
        )
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await?;
        let revision = current_revision + 1;
        let conversation_context_id = principal.context_id.clone();
        let authorization_revision = principal.authorization_revision.clone();
        let request = build_request(
            &mut tx,
            storage,
            session_id,
            message_id,
            guard_content,
            revision,
            principal.tenant_id,
            principal.organization_id,
            principal.user_id,
            principal.role_key,
            principal.device_id,
            guard_source(principal.source),
            principal.capabilities,
            guard_attachments,
        )
        .await?;
        let run_id = proposed_run_id.to_owned();
        sqlx::query(
            r#"
            INSERT INTO conversation_message_admissions (
                message_id, session_id, conversation_revision, consumption_id,
                conversation_context_id,
                decision_id, finding_id, tenant_id, organization_id, user_id,
                role_key, authorization_revision, capabilities_json, device_id, source,
                message_digest, attachment_digest,
                context_digest, policy_revision, detector_release, admission_kind,
                review_id, admission_token_digest, guard_content, guard_attachments,
                use_kind, run_id,
                status, created_at
            ) VALUES (?, ?, ?, ?, ?, '', '', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, '', '', '', '', '', ?, ?, ?, ?, 'pending', ?)
            "#,
        )
        .bind(message_id)
        .bind(session_id)
        .bind(revision)
        .bind(consumption_id(storage, session_id, message_id))
        .bind(&conversation_context_id)
        .bind(&request.tenant_id)
        .bind(&request.organization_id)
        .bind(&request.user_id)
        .bind(&request.role_key)
        .bind(&authorization_revision)
        .bind(&capabilities_json)
        .bind(&request.device_id)
        .bind(serde_json::to_string(&request.source)?)
        .bind(request.message_digest())
        .bind(request.attachment_digest())
        .bind(request.context_digest())
        .bind(guard_content)
        .bind(&guard_attachments_json)
        .bind(use_kind)
        .bind(&run_id)
        .bind(now_millis())
        .execute(&mut *tx)
        .await
        .context("Guard Envelope conflicts with another submitted message")?;
        tx.commit().await?;

        self.evaluate_consume_and_admit(storage, request, run_id)
            .await
    }

    pub async fn admission_status(
        &self,
        storage: &SessionStorage,
        message_id: &str,
    ) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT status FROM conversation_message_admissions WHERE message_id = ?",
        )
        .bind(message_id)
        .fetch_optional(storage.pool().await?)
        .await?)
    }

    fn verify_conversation_context(&self, token: &str) -> Result<RuntimeConversationContextClaims> {
        let (payload, signature) = token
            .trim()
            .split_once('.')
            .context("Runtime Conversation context is malformed")?;
        ensure!(
            !payload.is_empty() && !signature.is_empty() && !signature.contains('.'),
            "Runtime Conversation context is malformed"
        );
        let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(signature)
            .context("Runtime Conversation context signature is not base64url")?;
        let signature = Signature::from_slice(&signature)
            .context("Runtime Conversation context signature has an invalid length")?;
        self.context_public_key
            .verify(payload.as_bytes(), &signature)
            .context("Runtime Conversation context signature is invalid")?;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .context("Runtime Conversation context payload is not base64url")?;
        let claims: RuntimeConversationContextClaims = serde_json::from_slice(&payload)
            .context("Runtime Conversation context payload is invalid")?;
        let observed_at = now_millis();
        ensure!(
            claims.contract_version == RUNTIME_CONVERSATION_CONTEXT_VERSION
                && claims.audience == RUNTIME_CONVERSATION_CONTEXT_AUDIENCE,
            "Runtime Conversation context contract or audience is invalid"
        );
        ensure!(
            claims.issued_at.0 <= observed_at + 30_000
                && claims.expires_at.0 > observed_at
                && claims.expires_at.0 - claims.issued_at.0 <= 120_000,
            "Runtime Conversation context is expired or outside its allowed lifetime"
        );
        ensure!(
            claims.tenant_id == self.scope.tenant_id
                && claims.organization_id == self.scope.organization_id
                && claims.workspace_id == self.scope.workspace_id
                && !claims.context_id.trim().is_empty()
                && claims.context_id.len() <= 256
                && !claims.user_id.trim().is_empty()
                && !claims.role_key.trim().is_empty()
                && !claims.authorization_revision.trim().is_empty()
                && !claims.device_id.trim().is_empty(),
            "Runtime Conversation context does not match the Workspace identity scope"
        );
        ensure!(
            claims.capabilities.len() <= 512
                && claims
                    .capabilities
                    .iter()
                    .all(|value| !value.trim().is_empty() && value.len() <= 256)
                && claims
                    .capabilities
                    .iter()
                    .any(|value| value == "code.agent.prompt"),
            "Runtime Conversation context Capability snapshot is invalid"
        );
        Ok(claims)
    }

    async fn evaluate_consume_and_admit(
        &self,
        storage: &SessionStorage,
        request: EvaluateConversationMessageRequest,
        run_id: String,
    ) -> Result<AdmittedMessage> {
        let admitted = match self.evaluate_and_verify(&request).await {
            Ok(admitted) => admitted,
            Err(GuardError::Rejected {
                decision_id,
                finding_id,
                verdict,
                risk_level,
                reason_codes,
            }) => {
                sqlx::query(
                    "UPDATE conversation_message_admissions SET status = ?, decision_id = ?, finding_id = ?, decided_at = ? WHERE message_id = ? AND status = 'pending'",
                )
                .bind(rejection_status(verdict))
                .bind(&decision_id)
                .bind(&finding_id)
                .bind(now_millis())
                .bind(&request.message_id)
                .execute(storage.pool().await?)
                .await?;
                bail!(
                    "Guard rejected message {} with {:?}/{:?}: {}",
                    request.message_id,
                    verdict,
                    risk_level,
                    reason_codes.join(",")
                );
            }
            Err(error) => return Err(error).context("Guard evaluation failed closed"),
        };
        if admitted.decision.verdict != Verdict::Allow {
            sqlx::query(
                "UPDATE conversation_message_admissions SET status = 'blocked', decision_id = ?, policy_revision = ?, detector_release = ?, decided_at = ? WHERE message_id = ? AND status = 'pending'",
            )
            .bind(&admitted.decision.decision_id)
            .bind(&admitted.decision.policy_revision)
            .bind(&admitted.decision.detector_release)
            .bind(now_millis())
            .bind(&request.message_id)
            .execute(storage.pool().await?)
            .await?;
            bail!("Guard sanitize verdict is not executable until sanitized content is signed");
        }
        self.consume_and_commit(storage, &request, &admitted)
            .await?;
        Ok(AdmittedMessage {
            message_id: request.message_id,
            run_id,
            already_processed: false,
        })
    }

    async fn evaluate_and_verify(
        &self,
        request: &EvaluateConversationMessageRequest,
    ) -> std::result::Result<AdmittedConversationMessage, GuardError> {
        let verifier = self.verifier.read().await.clone();
        match self
            .client
            .evaluate_and_verify(request, &verifier, now_millis())
            .await
        {
            Err(GuardError::UnknownPublicKey(key_id)) => {
                let key = self.client.admission_key(&key_id).await?;
                let mut verifier = self.verifier.write().await;
                verifier.add_key(&key)?;
                let refreshed = verifier.clone();
                drop(verifier);
                self.client
                    .evaluate_and_verify(request, &refreshed, now_millis())
                    .await
            }
            result => result,
        }
    }

    async fn consume_and_commit(
        &self,
        storage: &SessionStorage,
        request: &EvaluateConversationMessageRequest,
        admitted: &AdmittedConversationMessage,
    ) -> Result<()> {
        let consumption_id = consumption_id(storage, &request.session_id, &request.message_id);
        let consumed = self
            .client
            .consume_admission(&admitted.decision.admission_token, &consumption_id)
            .await
            .context("Guard admission could not be consumed")?;
        ensure!(
            consumed.decision_id == admitted.claims.decision_id
                && consumed.nonce == admitted.claims.nonce
                && consumed.consumption_id == consumption_id,
            "Guard consumption receipt does not match AdmissionToken"
        );
        let result = sqlx::query(
            r#"
            UPDATE conversation_message_admissions
            SET status = 'admitted', decision_id = ?, policy_revision = ?,
                detector_release = ?, admission_kind = ?, review_id = ?,
                admission_token_digest = ?, decided_at = ?, admitted_at = ?
			WHERE message_id = ? AND status IN ('pending', 'approval_required')
            "#,
        )
        .bind(&admitted.claims.decision_id)
        .bind(&admitted.claims.policy_revision)
        .bind(&admitted.claims.detector_release)
        .bind(serde_json::to_string(&admitted.claims.admission_kind)?)
        .bind(&admitted.claims.review_id)
        .bind(digest(&admitted.decision.admission_token))
        .bind(admitted.decision.decided_at)
        .bind(consumed.consumed_at)
        .bind(&request.message_id)
        .execute(storage.pool().await?)
        .await?;
        if result.rows_affected() == 0 {
            let status = sqlx::query_scalar::<_, String>(
                "SELECT status FROM conversation_message_admissions WHERE message_id = ?",
            )
            .bind(&request.message_id)
            .fetch_optional(storage.pool().await?)
            .await?;
            ensure!(
                matches!(status.as_deref(), Some("admitted" | "processed")),
                "Guard Envelope disappeared while consuming AdmissionToken"
            );
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
async fn build_request(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    storage: &SessionStorage,
    session_id: &str,
    message_id: &str,
    content: &str,
    revision: i64,
    tenant_id: String,
    organization_id: String,
    user_id: String,
    role_key: String,
    device_id: String,
    source: MessageSource,
    capabilities: Vec<String>,
    attachments: Vec<Attachment>,
) -> Result<EvaluateConversationMessageRequest> {
    let rows = sqlx::query(
        r#"
        SELECT message_id, guard_content, guard_attachments
        FROM conversation_message_admissions
        WHERE session_id = ? AND status IN ('admitted', 'processed')
        ORDER BY conversation_revision DESC
        LIMIT ?
        "#,
    )
    .bind(session_id)
    .bind(RECENT_MESSAGE_LIMIT)
    .fetch_all(&mut **tx)
    .await?;
    let recent_messages = rows
        .into_iter()
        .rev()
        .map(|row| {
            let mut content = row.get::<String, _>("guard_content");
            let attachments = serde_json::from_str::<Vec<Attachment>>(
                &row.get::<String, _>("guard_attachments"),
            )?;
            for attachment in attachments {
                if !attachment.text.is_empty() {
                    content.push('\n');
                    content.push_str(&attachment.text);
                }
            }
            Ok(RecentMessage {
                message_id: row.get("message_id"),
                content,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(EvaluateConversationMessageRequest {
        contract_version: CONTRACT_VERSION.to_owned(),
        idempotency_key: stable_id("evaluate", storage, session_id, message_id),
        tenant_id,
        organization_id,
        user_id,
        role_key,
        device_id,
        source,
        session_id: session_id.to_owned(),
        conversation_revision: revision.to_string(),
        message_id: message_id.to_owned(),
        content: content.to_owned(),
        attachments,
        capabilities,
        recent_messages,
    })
}

fn guard_source(source: RuntimeConversationSource) -> MessageSource {
    match source {
        RuntimeConversationSource::Desktop => MessageSource::Desktop,
        RuntimeConversationSource::Web => MessageSource::Web,
        RuntimeConversationSource::Mobile => MessageSource::Mobile,
        RuntimeConversationSource::Agent => MessageSource::Agent,
        RuntimeConversationSource::Automation => MessageSource::Automation,
        RuntimeConversationSource::Integration => MessageSource::Integration,
        RuntimeConversationSource::Api => MessageSource::Api,
    }
}

fn rejection_status(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Block => "blocked",
        Verdict::RequireApproval => "approval_required",
        Verdict::Quarantine => "quarantined",
        Verdict::Allow | Verdict::Sanitize => "blocked",
    }
}

fn consumption_id(storage: &SessionStorage, session_id: &str, message_id: &str) -> String {
    stable_id("consume", storage, session_id, message_id)
}

fn stable_id(
    purpose: &str,
    storage: &SessionStorage,
    session_id: &str,
    message_id: &str,
) -> String {
    let value = format!(
        "{purpose}\n{}\n{session_id}\n{message_id}",
        storage.workspace_id().0
    );
    format!("runtime.{purpose}.{}", digest(&value))
}

fn digest(value: &str) -> String {
    digest_bytes(value.as_bytes())
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as i64)
        .unwrap_or_default()
}

pub fn canonical_guard_message(
    prompt: &[agent_client_protocol::schema::v1::ContentBlock],
) -> Result<GuardMessage> {
    use agent_client_protocol::schema::v1::{ContentBlock, EmbeddedResourceResource};

    let mut parts = Vec::with_capacity(prompt.len());
    let mut attachments = Vec::new();
    let mut binary_bytes = 0usize;
    for block in prompt {
        if !agent_visible(block) {
            continue;
        }
        match block {
            ContentBlock::Text(text) => parts.push(text.text.clone()),
            ContentBlock::Image(image) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(image.data.as_bytes())
                    .context("Guard image attachment is not valid base64")?;
                binary_bytes = binary_bytes
                    .checked_add(bytes.len())
                    .context("Guard attachment size overflow")?;
                ensure!(
                    binary_bytes <= MAX_ATTACHMENT_BINARY_BYTES,
                    "Guard binary attachments exceed the size limit"
                );
                let id = format!("attachment-{}", attachments.len() + 1);
                let media_type = validated_media_type(&image.mime_type)?;
                parts.push(format!("[Explicit attachment: {id} ({media_type})]"));
                attachments.push(Attachment {
                    id,
                    media_type,
                    sha256: digest_bytes(&bytes),
                    text: String::new(),
                });
            }
            ContentBlock::Resource(resource) => match &resource.resource {
                EmbeddedResourceResource::TextResourceContents(text_resource) => {
                    ensure!(
                        text_resource.text.len() <= MAX_ATTACHMENT_TEXT_BYTES,
                        "Guard text attachment exceeds the size limit"
                    );
                    let id = format!("attachment-{}", attachments.len() + 1);
                    let media_type = validated_media_type(
                        text_resource
                            .mime_type
                            .as_deref()
                            .unwrap_or("text/plain; charset=utf-8"),
                    )?;
                    parts.push(format!("[Explicit attachment: {id} ({media_type})]"));
                    attachments.push(Attachment {
                        id,
                        media_type,
                        sha256: digest(&text_resource.text),
                        text: text_resource.text.clone(),
                    });
                }
                EmbeddedResourceResource::BlobResourceContents(_) => {
                    bail!("Guard does not admit embedded binary resources that Runtime cannot consume")
                }
                _ => bail!("Guard does not admit an unknown embedded resource type"),
            },
            ContentBlock::ResourceLink(link) => {
                parts.push(format!(
                    "[Explicit resource link: {}]",
                    serde_json::to_string(link)?
                ));
            }
            ContentBlock::Audio(_) => {
                bail!("Guard does not admit audio that Runtime cannot consume")
            }
            _ => bail!("Guard does not admit an unknown ACP content type"),
        }
        ensure!(
            attachments.len() <= MAX_ATTACHMENT_COUNT,
            "Guard message has too many attachments"
        );
    }
    let content = parts.join("\n");
    ensure!(!content.trim().is_empty(), "Guard message is empty");
    Ok(GuardMessage {
        content,
        attachments,
    })
}

pub fn canonical_domainry_message(
    content: &[domainry_code_protocol::ConversationContentBlock],
) -> Result<GuardMessage> {
    use domainry_code_protocol::ConversationContentBlock;

    let mut parts = Vec::with_capacity(content.len());
    let mut attachments = Vec::new();
    let mut binary_bytes = 0usize;
    for block in content {
        match block {
            ConversationContentBlock::Text { text } => parts.push(text.clone()),
            ConversationContentBlock::Image { mime_type, data } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data.as_bytes())
                    .context("Guard image attachment is not valid base64")?;
                binary_bytes = binary_bytes
                    .checked_add(bytes.len())
                    .context("Guard attachment size overflow")?;
                ensure!(
                    binary_bytes <= MAX_ATTACHMENT_BINARY_BYTES,
                    "Guard binary attachments exceed the size limit"
                );
                let id = format!("attachment-{}", attachments.len() + 1);
                let media_type = validated_media_type(mime_type)?;
                parts.push(format!("[Explicit attachment: {id} ({media_type})]"));
                attachments.push(Attachment {
                    id,
                    media_type,
                    sha256: digest_bytes(&bytes),
                    text: String::new(),
                });
            }
            ConversationContentBlock::Resource { resource } => {
                ensure!(
                    resource.text.len() <= MAX_ATTACHMENT_TEXT_BYTES,
                    "Guard text attachment exceeds the size limit"
                );
                let id = format!("attachment-{}", attachments.len() + 1);
                let media_type = validated_media_type(
                    resource
                        .mime_type
                        .as_deref()
                        .unwrap_or("text/plain; charset=utf-8"),
                )?;
                parts.push(format!("[Explicit attachment: {id} ({media_type})]"));
                attachments.push(Attachment {
                    id,
                    media_type,
                    sha256: digest(&resource.text),
                    text: resource.text.clone(),
                });
            }
            ConversationContentBlock::ResourceLink { name, uri } => {
                parts.push(format!(
                    "[Explicit resource link: {}]",
                    serde_json::json!({ "name": name, "uri": uri })
                ));
            }
        }
        ensure!(
            attachments.len() <= MAX_ATTACHMENT_COUNT,
            "Guard message has too many attachments"
        );
    }
    let content = parts.join("\n");
    ensure!(!content.trim().is_empty(), "Guard message is empty");
    Ok(GuardMessage {
        content,
        attachments,
    })
}

fn agent_visible(block: &agent_client_protocol::schema::v1::ContentBlock) -> bool {
    use agent_client_protocol::schema::v1::{ContentBlock, Role};

    let annotations = match block {
        ContentBlock::Text(content) => content.annotations.as_ref(),
        ContentBlock::Image(content) => content.annotations.as_ref(),
        ContentBlock::Audio(content) => content.annotations.as_ref(),
        ContentBlock::ResourceLink(content) => content.annotations.as_ref(),
        ContentBlock::Resource(content) => content.annotations.as_ref(),
        _ => return false,
    };
    annotations
        .and_then(|value| value.audience.as_ref())
        .is_none_or(|audience| audience.iter().any(|role| matches!(role, Role::Assistant)))
}

fn validated_media_type(value: &str) -> Result<String> {
    let value = value.trim();
    ensure!(
        !value.is_empty()
            && value.len() <= 160
            && !value
                .chars()
                .any(|character| matches!(character, '\r' | '\n')),
        "Guard attachment media type is invalid"
    );
    Ok(value.to_owned())
}

fn digest_bytes(value: &[u8]) -> String {
    Sha256::digest(value)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
