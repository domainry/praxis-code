use crate::config::paths::Paths;
use crate::providers::private_file::write_private_file;
use anyhow::{bail, Context, Result};
use rcgen::{CertificateParams, DnType, KeyPair, SanType};
use std::path::Path;

#[cfg(feature = "rustls-tls")]
pub type TlsConfig = axum_server::tls_rustls::RustlsConfig;

#[cfg(feature = "native-tls")]
pub type TlsConfig = axum_server::tls_openssl::OpenSSLConfig;

pub struct TlsSetup {
    pub config: TlsConfig,
    pub fingerprint: String,
}

fn generate_self_signed_cert() -> Result<(rcgen::Certificate, KeyPair)> {
    let mut params = CertificateParams::default();
    params
        .distinguished_name
        .push(DnType::CommonName, "goosed localhost");
    params.subject_alt_names = vec![
        SanType::IpAddress(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        SanType::DnsName("localhost".try_into()?),
    ];

    let key_pair = KeyPair::generate()?;
    let cert = params.self_signed(&key_pair)?;
    Ok((cert, key_pair))
}

fn sha256_fingerprint(der: &[u8]) -> String {
    #[cfg(feature = "rustls-tls")]
    {
        let sha256 = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, der);
        sha256
            .as_ref()
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":")
    }

    #[cfg(feature = "native-tls")]
    {
        use openssl::hash::MessageDigest;
        let digest =
            openssl::hash::hash(MessageDigest::sha256(), der).expect("SHA-256 hash failed");
        digest
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":")
    }
}

pub async fn from_pem_files(cert_path: &Path, key_path: &Path) -> Result<TlsSetup> {
    let cert_pem = std::fs::read(cert_path)?;
    let key_pem = std::fs::read(key_path)?;

    let der = pem::parse(&cert_pem)?.into_contents();
    let fingerprint = sha256_fingerprint(&der);
    println!("GOOSED_CERT_FINGERPRINT={fingerprint}");

    #[cfg(feature = "rustls-tls")]
    let config = {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        axum_server::tls_rustls::RustlsConfig::from_pem(cert_pem, key_pem.clone()).await?
    };

    #[cfg(feature = "native-tls")]
    let config = axum_server::tls_openssl::OpenSSLConfig::from_pem(&cert_pem, &key_pem)?;

    Ok(TlsSetup {
        config,
        fingerprint,
    })
}

pub async fn setup_tls(cert_path: Option<&str>, key_path: Option<&str>) -> Result<TlsSetup> {
    match (cert_path, key_path) {
        (Some(cert), Some(key)) => from_pem_files(Path::new(cert), Path::new(key)).await,
        (None, None) => self_signed_config().await,
        _ => bail!("Both GOOSE_TLS_CERT_PATH and GOOSE_TLS_KEY_PATH must be set, or neither"),
    }
}

fn tls_cache_dir() -> std::path::PathBuf {
    Paths::config_dir().join("tls")
}

async fn load_cached_tls() -> Result<Option<TlsSetup>> {
    let dir = tls_cache_dir();
    let cert_path = dir.join("server.pem");
    let key_path = dir.join("server.key");
    let cert_exists = cert_path.try_exists()?;
    let key_exists = key_path.try_exists()?;
    match (cert_exists, key_exists) {
        (false, false) => return Ok(None),
        (true, true) => {}
        _ => bail!("TLS cache is incomplete; remove both cached TLS files before retrying"),
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&key_path)?.permissions().mode();
        if mode & 0o077 != 0 {
            bail!("TLS private key permissions are too broad");
        }
    }

    let cert_pem = std::fs::read(&cert_path).context("Failed to read cached TLS certificate")?;
    let key_pem = std::fs::read(&key_path).context("Failed to read cached TLS private key")?;
    if cert_pem.len() > 1024 * 1024 || key_pem.len() > 1024 * 1024 {
        bail!("Cached TLS material exceeds the size limit");
    }

    let der = pem::parse(&cert_pem)
        .context("Cached TLS certificate is invalid")?
        .into_contents();
    let fingerprint = sha256_fingerprint(&der);

    #[cfg(feature = "rustls-tls")]
    let config = axum_server::tls_rustls::RustlsConfig::from_pem(cert_pem, key_pem)
        .await
        .context("Cached TLS certificate and key are invalid")?;
    #[cfg(feature = "native-tls")]
    let config = axum_server::tls_openssl::OpenSSLConfig::from_pem(&cert_pem, &key_pem)
        .context("Cached TLS certificate and key are invalid")?;

    Ok(Some(TlsSetup {
        config,
        fingerprint,
    }))
}

fn save_tls_to_cache(cert_pem: &str, key_pem: &str) -> Result<()> {
    let dir = tls_cache_dir();
    std::fs::create_dir_all(&dir).context("Failed to create TLS cache directory")?;
    write_private_file(&dir.join("server.pem"), cert_pem)
        .context("Failed to save TLS certificate")?;
    write_private_file(&dir.join("server.key"), key_pem)
        .context("Failed to save TLS private key")?;
    Ok(())
}

pub async fn self_signed_config() -> Result<TlsSetup> {
    #[cfg(feature = "rustls-tls")]
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    if let Some(cached) = load_cached_tls().await? {
        println!("GOOSED_CERT_FINGERPRINT={}", cached.fingerprint);
        return Ok(cached);
    }

    let (cert, key_pair) = generate_self_signed_cert()?;

    let fingerprint = sha256_fingerprint(cert.der());
    println!("GOOSED_CERT_FINGERPRINT={fingerprint}");

    let cert_pem = cert.pem();
    let key_pem = key_pair.serialize_pem();

    save_tls_to_cache(&cert_pem, &key_pem)?;

    #[cfg(feature = "rustls-tls")]
    let config = axum_server::tls_rustls::RustlsConfig::from_pem(
        cert_pem.into_bytes(),
        key_pem.into_bytes(),
    )
    .await?;

    #[cfg(feature = "native-tls")]
    let config =
        axum_server::tls_openssl::OpenSSLConfig::from_pem(cert_pem.as_bytes(), key_pem.as_bytes())?;

    Ok(TlsSetup {
        config,
        fingerprint,
    })
}
