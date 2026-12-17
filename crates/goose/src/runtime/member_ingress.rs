//! The isolated process connects back to the Node. Only start this after
//! identity exchange and binding Goose's own loopback HTTP listener.
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UnixStream},
    task::{JoinHandle, JoinSet},
};

pub(super) struct Bridge(JoinHandle<()>);
impl Drop for Bridge {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn reserve(key: &Hmac<Sha256>) -> std::io::Result<UnixStream> {
    let mut channel = UnixStream::connect("/run/praxis-egress/ingress.sock").await?;
    let mut nonce = [0; 32];
    channel.read_exact(&mut nonce).await?;
    let mut mac = key.clone();
    mac.update(b"praxis-member-ingress-v1\0");
    mac.update(&nonce);
    channel.write_all(&mac.finalize().into_bytes()).await?;
    if channel.read_u8().await? != 1 {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
    }
    Ok(channel)
}

pub(super) fn start(key: Hmac<Sha256>, port: u16) -> Bridge {
    Bridge(tokio::spawn(async move {
        let mut requests = JoinSet::new();
        loop {
            while requests.try_join_next().is_some() {}
            if requests.len() >= 64 {
                requests.join_next().await;
            }
            match reserve(&key).await {
                Ok(mut channel) => {
                    requests.spawn(async move {
                        if let Ok(mut server) = TcpStream::connect(("127.0.0.1", port)).await {
                            let _ = tokio::io::copy_bidirectional(&mut channel, &mut server).await;
                        }
                    });
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
    }))
}

pub(super) fn derive_key(secret: &str) -> Result<Hmac<Sha256>, hmac::digest::InvalidLength> {
    Hmac::<Sha256>::new_from_slice(secret.as_bytes())
}
