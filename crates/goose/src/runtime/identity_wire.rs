//! Invoked by praxis-identity's TestGooseMemberIdentityWire with a one-use
//! credential on stdin. All TLS traffic goes through the Unix socket bridge.
use super::{RuntimeIdentityBootstrap, exchange_with_client, identity_client, member_egress};
use praxis_protocol::{RuntimeId, UnixMillis};
use tokio::net::TcpListener;

#[tokio::test]
#[ignore = "requires the live SQLite Identity test server"]
async fn member_identity_wire() -> anyhow::Result<()> {
    #[derive(serde::Deserialize)]
    struct Input {
        id: String,
        secret: String,
        expires: i64,
        socket: std::path::PathBuf,
        cert: Vec<u8>,
    }
    let input: Input = serde_json::from_reader(std::io::stdin())?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let proxy = reqwest::Proxy::https(format!("http://{}", listener.local_addr()?))?;
    let _bridge = member_egress::bridge(listener, input.socket);
    let identity = RuntimeIdentityBootstrap {
        identity_endpoint: "https://example.com/praxis/public/runtime-principals/exchange".into(),
        bootstrap_id: input.id,
        bootstrap_secret: input.secret,
        expires_at: UnixMillis(input.expires),
        audience: "praxis-runtime".into(),
        execution_profile: "standard".into(),
    };
    let client = identity_client(&identity)?
        .tls_certs_only([reqwest::Certificate::from_der(&input.cert)?])
        .proxy(proxy)
        .build()?;
    let principal = exchange_with_client(RuntimeId("runtime-a".into()), identity, client).await?;
    let base = principal.identity.access().await?;
    assert_eq!(base.tenant_id, "tenant-a");
    assert_eq!(base.user_id, "user-a");
    assert_eq!(
        base.fencing_revision,
        "-p29ral-M4gSS3dw9LmQ3BcbnupDe1NkY9rgTyKg0G4"
    );
    principal.identity.exchange("praxis-llm-gateway").await?;
    assert!(
        principal
            .identity
            .exchange("praxis-git-broker")
            .await
            .is_err()
    );
    Ok(())
}

#[test]
fn fencing_revision_uses_digest_encoding() {
    use base64::Engine;
    for first in [0, 248, 252] {
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([first; 32]);
        assert!(super::valid_fencing_revision(&encoded));
        assert!(!super::valid_fencing_revision(&format!("{encoded}=")));
        assert!(!super::valid_fencing_revision(&encoded[1..]));
    }
    assert!(!super::valid_fencing_revision(&".".repeat(43)));
}
