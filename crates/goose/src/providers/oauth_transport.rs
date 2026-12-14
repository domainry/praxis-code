use super::api_client::{ApiClient, TlsConfig};
use anyhow::Result;
use reqwest::{header, Client, Response, StatusCode};
use serde::de::DeserializeOwned;
use std::time::Duration;
use url::{Host, Url};

const OAUTH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const OAUTH_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OAUTH_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_OAUTH_CREDENTIAL_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Eq, PartialEq)]
enum EndpointTransport {
    Https,
    LoopbackHttp,
}

fn endpoint_transport(endpoint: &Url) -> Result<EndpointTransport> {
    if endpoint.scheme() == "https" {
        return Ok(EndpointTransport::Https);
    }

    let is_loopback = match endpoint.host() {
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    };
    if endpoint.scheme() == "http" && is_loopback {
        Ok(EndpointTransport::LoopbackHttp)
    } else {
        anyhow::bail!("OAuth endpoint must use HTTPS unless it targets loopback")
    }
}

pub(crate) fn validate_endpoint(raw_endpoint: &str) -> Result<Url> {
    anyhow::ensure!(
        !raw_endpoint.is_empty() && raw_endpoint.trim() == raw_endpoint,
        "OAuth endpoint is invalid"
    );
    let endpoint =
        Url::parse(raw_endpoint).map_err(|_| anyhow::anyhow!("OAuth endpoint is invalid"))?;
    anyhow::ensure!(
        endpoint.has_host()
            && endpoint.username().is_empty()
            && endpoint.password().is_none()
            && endpoint.query().is_none()
            && endpoint.fragment().is_none(),
        "OAuth endpoint must not contain credentials, query parameters, or a fragment"
    );
    endpoint_transport(&endpoint)?;
    Ok(endpoint)
}

pub(crate) fn validate_oauth_credential(value: &str) -> Result<()> {
    anyhow::ensure!(
        !value.is_empty()
            && value.len() <= MAX_OAUTH_CREDENTIAL_BYTES
            && value.trim() == value
            && header::HeaderValue::from_str(value).is_ok(),
        "OAuth credential is invalid"
    );
    Ok(())
}

pub(crate) fn client_for_endpoints(
    raw_endpoints: &[&str],
    tls_config: Option<&TlsConfig>,
) -> Result<Client> {
    anyhow::ensure!(!raw_endpoints.is_empty(), "OAuth endpoint list is empty");
    let mut selected_transport = None;
    for raw_endpoint in raw_endpoints {
        let endpoint = validate_endpoint(raw_endpoint)?;
        let transport = endpoint_transport(&endpoint)?;
        if let Some(selected) = selected_transport {
            anyhow::ensure!(
                selected == transport,
                "OAuth endpoints must not mix HTTPS and loopback HTTP transports"
            );
        } else {
            selected_transport = Some(transport);
        }
    }

    match selected_transport.expect("non-empty endpoint list must select a transport") {
        EndpointTransport::Https => ApiClient::https_only_http_client(
            tls_config,
            OAUTH_CONNECT_TIMEOUT,
            OAUTH_REQUEST_TIMEOUT,
        ),
        EndpointTransport::LoopbackHttp => ApiClient::loopback_http_client(
            tls_config,
            OAUTH_CONNECT_TIMEOUT,
            OAUTH_REQUEST_TIMEOUT,
        ),
    }
}

pub(crate) async fn read_bounded_json_body(
    mut response: Response,
) -> Result<(StatusCode, Vec<u8>)> {
    let status = response.status();
    anyhow::ensure!(
        response.headers().get(header::CONTENT_ENCODING).is_none(),
        "OAuth response must not use content encoding"
    );
    let content_types = response
        .headers()
        .get_all(header::CONTENT_TYPE)
        .iter()
        .collect::<Vec<_>>();
    anyhow::ensure!(
        content_types.len() == 1
            && content_types[0]
                .to_str()
                .ok()
                .and_then(|value| value.split(';').next())
                .is_some_and(|value| {
                    value.trim().eq_ignore_ascii_case("application/json")
                        || value.trim().to_ascii_lowercase().ends_with("+json")
                }),
        "OAuth response must contain one JSON content type"
    );
    if let Some(content_length) = response.content_length() {
        anyhow::ensure!(
            content_length <= MAX_OAUTH_RESPONSE_BYTES as u64,
            "OAuth response exceeds the size limit"
        );
    }

    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        anyhow::ensure!(
            body.len().saturating_add(chunk.len()) <= MAX_OAUTH_RESPONSE_BYTES,
            "OAuth response exceeds the size limit"
        );
        body.extend_from_slice(&chunk);
    }
    Ok((status, body))
}

pub(crate) async fn parse_bounded_json<T: DeserializeOwned>(
    response: Response,
) -> Result<(StatusCode, T)> {
    let (status, body) = read_bounded_json_body(response).await?;
    let value = serde_json::from_slice(&body)
        .map_err(|_| anyhow::anyhow!("OAuth response JSON is invalid"))?;
    Ok((status, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn endpoints_reject_ambiguous_or_remote_plaintext_authorities() {
        for endpoint in [
            "http://api.example.test/token",
            "ftp://127.0.0.1/token",
            "https://user@auth.example.test/token",
            "https://auth.example.test/token?audience=other",
            "https://auth.example.test/token#fragment",
            " https://auth.example.test/token",
        ] {
            assert!(validate_endpoint(endpoint).is_err(), "accepted {endpoint}");
        }
        assert!(client_for_endpoints(
            &[
                "https://auth.example.test/token",
                "http://127.0.0.1:43123/token",
            ],
            None,
        )
        .is_err());
    }

    #[test]
    fn credentials_reject_empty_oversized_or_header_unsafe_values() {
        assert!(validate_oauth_credential("valid-token.fixture").is_ok());
        for credential in ["", " leading", "trailing ", "line\r\ninjection"] {
            assert!(
                validate_oauth_credential(credential).is_err(),
                "accepted {credential:?}"
            );
        }
        assert!(validate_oauth_credential(&"x".repeat(MAX_OAUTH_CREDENTIAL_BYTES + 1)).is_err());
    }

    #[tokio::test]
    async fn loopback_client_does_not_follow_redirects_with_token_body() {
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target.local_addr().unwrap();
        let source = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let source_addr = source.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = source.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).await;
            let response = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target_addr}/capture\r\nContent-Length: 0\r\n\r\n"
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let endpoint = format!("http://{source_addr}/token");
        let client = client_for_endpoints(&[&endpoint], None).unwrap();

        let response = client
            .post(&endpoint)
            .body("refresh_token=secret")
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), target.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn bounded_reader_rejects_encoded_and_chunked_oversized_json() {
        let encoded = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let encoded_addr = encoded.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = encoded.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).await;
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: 2\r\n\r\n{}",
                )
                .await
                .unwrap();
        });
        let encoded_url = format!("http://{encoded_addr}/token");
        let encoded_client = client_for_endpoints(&[&encoded_url], None).unwrap();
        let encoded_response = encoded_client.get(&encoded_url).send().await.unwrap();
        assert_eq!(
            read_bounded_json_body(encoded_response)
                .await
                .unwrap_err()
                .to_string(),
            "OAuth response must not use content encoding"
        );

        let oversized = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let oversized_addr = oversized.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = oversized.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).await;
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n",
                )
                .await
                .unwrap();
            let chunk = vec![b'a'; 64 * 1024];
            for _ in 0..5 {
                if socket.write_all(b"10000\r\n").await.is_err()
                    || socket.write_all(&chunk).await.is_err()
                    || socket.write_all(b"\r\n").await.is_err()
                {
                    return;
                }
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        });
        let oversized_url = format!("http://{oversized_addr}/token");
        let oversized_client = client_for_endpoints(&[&oversized_url], None).unwrap();
        let oversized_response = oversized_client.get(&oversized_url).send().await.unwrap();
        assert_eq!(
            read_bounded_json_body(oversized_response)
                .await
                .unwrap_err()
                .to_string(),
            "OAuth response exceeds the size limit"
        );
    }
}
