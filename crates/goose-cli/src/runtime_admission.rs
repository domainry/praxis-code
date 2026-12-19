use anyhow::{ensure, Context, Result};
use async_trait::async_trait;
use goose::message_admission::{
    canonical_message_digest, MessageAdmission, MessageAdmissionError, MessageAdmissionRequest,
    MessageAdmissionUse,
};
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;

struct SignedArtifactAdmission {
    tenant_id: String,
    user_id: String,
    verifier: praxis_llm_guard_admission::AdmissionVerifier,
    trust_path: std::path::PathBuf,
    loaded_bundle: Vec<u8>,
}

pub(crate) fn load_signed_artifact_admission(
    path: &Path,
) -> Result<goose::runtime::RuntimeAdmissionFactory> {
    let payload = read_admission_trust_bundle(path)?;
    let verifier = praxis_llm_guard_admission::AdmissionVerifier::from_trust_bundle_json(&payload)
        .context("Praxis Runtime Admission trust bundle is invalid")?;
    let trust_path = path.to_owned();
    Ok(Box::new(move |tenant_id, user_id| {
        Arc::new(SignedArtifactAdmission {
            tenant_id: tenant_id.to_owned(),
            user_id: user_id.to_owned(),
            verifier,
            trust_path,
            loaded_bundle: payload,
        })
    }))
}

#[async_trait]
impl MessageAdmission for SignedArtifactAdmission {
    fn probe_verifier(&self) -> Option<bool> {
        // A valid replacement bundle still requires reloading the in-memory verifier.
        Some(
            !self.tenant_id.is_empty()
                && !self.user_id.is_empty()
                && read_admission_trust_bundle(&self.trust_path).is_ok_and(|bytes| {
                    bytes == self.loaded_bundle
                        && praxis_llm_guard_admission::AdmissionVerifier::from_trust_bundle_json(
                            &bytes,
                        )
                        .is_ok()
                }),
        )
    }

    async fn admit(
        &self,
        request: MessageAdmissionRequest<'_>,
    ) -> std::result::Result<(), MessageAdmissionError> {
        let computed_digest = canonical_message_digest(&request.message).map_err(|error| {
            MessageAdmissionError::Internal {
                status: Some("canonical_digest_failed".to_string()),
                source: error,
            }
        })?;
        if computed_digest != request.message_digest {
            return Err(MessageAdmissionError::Internal {
                status: Some("canonical_digest_mismatch".to_string()),
                source: anyhow::anyhow!("Runtime canonical message digest changed internally"),
            });
        }
        let message_use = match request.use_kind {
            MessageAdmissionUse::Prompt => praxis_llm_guard_admission::MessageUse::Prompt,
            MessageAdmissionUse::Steer => praxis_llm_guard_admission::MessageUse::Steer,
        };
        let conversation_revision = request.conversation_revision.to_string();
        self.verifier
            .verify_runtime_binding(
                request.admission_artifact,
                praxis_llm_guard_admission::RuntimeAdmissionBinding {
                    workspace_id: request.workspace_id,
                    session_id: request.session_id,
                    conversation_revision: &conversation_revision,
                    message_id: request.message_id,
                    message_use,
                    run_id: request.proposed_run_id,
                    canonical_message_digest: request.message_digest,
                },
                chrono::Utc::now().timestamp_millis(),
            )
            .and_then(|claims| {
                ensure!(
                    claims.tenant_id == self.tenant_id && claims.user_id == self.user_id,
                    "Admission principal does not match Runtime owner"
                );
                Ok(())
            })
            .map_err(|error| MessageAdmissionError::Rejected {
                status: Some("artifact_rejected".to_string()),
                source: error.context("signed Admission artifact did not match Runtime facts"),
            })
    }
}

fn read_admission_trust_bundle(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        path.is_absolute(),
        "Praxis Runtime Admission trust bundle path must be absolute"
    );
    let path_metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        path_metadata.file_type().is_file() && !path_metadata.file_type().is_symlink(),
        "Praxis Runtime Admission trust bundle must be a regular file"
    );
    #[cfg(unix)]
    {
        ensure!(
            path_metadata.permissions().mode() & 0o022 == 0 && path_metadata.nlink() == 1,
            "Praxis Runtime Admission trust bundle permissions are unsafe"
        );
    }
    ensure!(
        path_metadata.len() > 0 && path_metadata.len() <= 1 << 20,
        "Praxis Runtime Admission trust bundle size is invalid"
    );
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let file = options.open(path)?;
    let opened = file.metadata()?;
    ensure!(
        opened.file_type().is_file() && opened.len() == path_metadata.len(),
        "Praxis Runtime Admission trust bundle changed while opening"
    );
    #[cfg(unix)]
    ensure!(
        opened.dev() == path_metadata.dev() && opened.ino() == path_metadata.ino(),
        "Praxis Runtime Admission trust bundle changed while opening"
    );
    let mut payload = Vec::with_capacity(opened.len() as usize);
    file.take((1 << 20) + 1).read_to_end(&mut payload)?;
    ensure!(
        !payload.is_empty() && payload.len() <= 1 << 20,
        "Praxis Runtime Admission trust bundle size is invalid"
    );
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use goose::message_admission::{CanonicalMessage, MessageAdmissionRequest};
    use praxis_llm_guard_admission::{
        AdmissionClaims, AdmissionKind, AdmissionPublicKey, AdmissionTrustBundle, MessageSource,
        Verdict, ADMISSION_AUDIENCE, ADMISSION_ISSUER, ADMISSION_TRUST_BUNDLE_VERSION,
        CONTRACT_VERSION,
    };
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };
    use sha2::{Digest, Sha256};

    fn digest_bytes(value: &[u8]) -> String {
        Sha256::digest(value)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    #[tokio::test]
    async fn signed_admission_rejects_any_runtime_binding_change() {
        let key_document = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let signing_key = Ed25519KeyPair::from_pkcs8(key_document.as_ref()).unwrap();
        let key_id = digest_bytes(signing_key.public_key().as_ref())[..32].to_owned();
        let directory = tempfile::tempdir().unwrap();
        let trust_bundle_path = directory.path().join("admission-trust-bundle.json");
        let trust_bundle = AdmissionTrustBundle {
            contract_version: ADMISSION_TRUST_BUNDLE_VERSION.to_owned(),
            issuer: ADMISSION_ISSUER.to_owned(),
            audience: ADMISSION_AUDIENCE.to_owned(),
            keys: vec![AdmissionPublicKey {
                algorithm: "Ed25519".to_owned(),
                key_id: key_id.clone(),
                public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .encode(signing_key.public_key().as_ref()),
            }],
        };
        std::fs::write(
            &trust_bundle_path,
            serde_json::to_vec(&trust_bundle).unwrap(),
        )
        .unwrap();
        let bind = |tenant: &str, user: &str| {
            load_signed_artifact_admission(&trust_bundle_path).unwrap()(tenant, user)
        };
        let admission = bind("tenant-1", "user-1");
        assert_eq!(admission.probe_verifier(), Some(true));
        let original = std::fs::read(&trust_bundle_path).unwrap();
        std::fs::write(&trust_bundle_path, b"{}").unwrap();
        assert_eq!(admission.probe_verifier(), Some(false));
        std::fs::write(&trust_bundle_path, original).unwrap();
        let message = CanonicalMessage {
            content: "implement the requested change".to_owned(),
            attachments: Vec::new(),
        };
        let message_digest = canonical_message_digest(&message).unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let claims = AdmissionClaims {
            contract_version: CONTRACT_VERSION.to_owned(),
            issuer: ADMISSION_ISSUER.to_owned(),
            audience: ADMISSION_AUDIENCE.to_owned(),
            decision_id: "decision-1".to_owned(),
            admission_kind: AdmissionKind::Automatic,
            review_id: String::new(),
            tenant_id: "tenant-1".to_owned(),
            organization_id: "organization-1".to_owned(),
            user_id: "user-1".to_owned(),
            role_key: "member".to_owned(),
            device_id: "device-1".to_owned(),
            source: MessageSource::Desktop,
            workspace_id: "workspace-1".to_owned(),
            session_id: "session-1".to_owned(),
            conversation_revision: "7".to_owned(),
            message_id: "message-1".to_owned(),
            message_use: praxis_llm_guard_admission::MessageUse::Prompt,
            run_id: "run-1".to_owned(),
            message_digest: message_digest.clone(),
            canonical_message_digest: message_digest.clone(),
            attachment_digest: digest_bytes(b"[]"),
            context_digest: digest_bytes(b"[]"),
            verdict: Verdict::Allow,
            policy_revision: "policy-1".to_owned(),
            detector_release: "detector-1".to_owned(),
            nonce: "nonce-1".to_owned(),
            issued_at: now,
            expires_at: now + 60_000,
        };
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&claims).unwrap());
        let signed = format!("{key_id}.{payload}");
        let artifact = format!(
            "{signed}.{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(signing_key.sign(signed.as_bytes()).as_ref())
        );

        let request = |workspace_id| MessageAdmissionRequest {
            workspace_id,
            session_id: "session-1",
            conversation_revision: 7,
            message_id: "message-1",
            admission_artifact: &artifact,
            message: message.clone(),
            message_digest: &message_digest,
            use_kind: MessageAdmissionUse::Prompt,
            proposed_run_id: "run-1",
        };
        admission.admit(request("workspace-1")).await.unwrap();

        for (validator, workspace_id) in [
            (admission, "workspace-2"),
            (bind("tenant-2", "user-1"), "workspace-1"),
            (bind("tenant-1", "user-2"), "workspace-1"),
        ] {
            let error = validator.admit(request(workspace_id)).await.unwrap_err();
            assert_eq!(error.code(), "message_not_admitted");
            assert!(!error.to_string().contains(&artifact));
        }
    }
}

#[cfg(test)]
#[tokio::test]
#[ignore = "requires signed fixtures from praxis-llm-guard"]
async fn guard_member_wire() -> Result<()> {
    use goose::message_admission::{stable_run_id, CanonicalMessage};
    #[derive(serde::Deserialize)]
    struct Input {
        bundle: serde_json::Value,
        artifacts: Vec<String>,
    }
    let input: Input = serde_json::from_reader(std::io::stdin())?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("trust.json");
    std::fs::write(&path, serde_json::to_vec(&input.bundle)?)?;
    let admission = load_signed_artifact_admission(&path)?("tenant-1", "user-1");

    let message = CanonicalMessage {
        content: "Explain this local function".into(),
        attachments: vec![],
    };
    let digest = canonical_message_digest(&message)?;
    assert_eq!(input.artifacts.len(), 4);
    for (i, artifact) in input.artifacts.iter().enumerate() {
        let message_id = ["message-1", "message-1", "message-2", "message-3"][i];
        let run = stable_run_id("workspace-1", "session-1", message_id)?;
        let result = admission
            .admit(MessageAdmissionRequest {
                workspace_id: "workspace-1",
                session_id: "session-1",
                conversation_revision: 7,
                message_id,
                admission_artifact: artifact,
                message: message.clone(),
                message_digest: &digest,
                use_kind: MessageAdmissionUse::Prompt,
                proposed_run_id: &run,
            })
            .await;
        if i == 0 {
            result?;
        } else {
            assert_eq!(result.unwrap_err().code(), "message_not_admitted");
        }
    }
    println!("Guard signed member admission verified");
    Ok(())
}
