//! Loopback bridge for the network-isolated member container. No destination
//! is resolved here. The host validates every CONNECT using the peer UID.
use std::{io, os::unix::fs::FileTypeExt, path::Path};
use tokio::{
    net::{TcpListener, UnixStream},
    task::{JoinHandle, JoinSet},
};

pub(super) const URL: &str = "http://127.0.0.1:32100";
const SOCKET: &str = "/run/praxis-egress/proxy.sock";

pub(super) struct Bridge(JoinHandle<()>);
impl Drop for Bridge {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) async fn start() -> io::Result<Option<Bridge>> {
    if !["HTTPS_PROXY", "https_proxy"]
        .iter()
        .any(|name| std::env::var(name).as_deref() == Ok(URL))
    {
        return Ok(None);
    }
    let path = Path::new(SOCKET);
    if !path.symlink_metadata()?.file_type().is_socket() || path.canonicalize()? != path {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid member proxy socket",
        ));
    }
    let listener = TcpListener::bind(("127.0.0.1", 32100)).await?;
    Ok(Some(bridge(listener, path.to_owned())))
}

pub(super) fn bridge(listener: TcpListener, path: std::path::PathBuf) -> Bridge {
    Bridge(tokio::spawn(async move {
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                Some(_)=tasks.join_next(), if !tasks.is_empty()=>{},
                result=listener.accept(), if tasks.len()<64=>{
                    let Ok((mut client,_))=result else {break};
                    let path = path.clone();
                    tasks.spawn(async move {
                        if let Ok(mut proxy)=UnixStream::connect(path).await {
                            let _=tokio::io::copy_bidirectional(&mut client,&mut proxy).await;
                        }
                    });
                }
            }
        }
    }))
}
