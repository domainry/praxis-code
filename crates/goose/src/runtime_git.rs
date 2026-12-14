use crate::runtime_gateway::RuntimeIdentityPrincipal;
use anyhow::{ensure, Result};
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, Request, Response, StatusCode};
use axum::routing::{get, post};
use axum::Router;
use praxis_protocol::{RuntimeRepositoryAccess, RuntimeRepositoryRoute, WorkspaceId};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use url::Url;

const BROKER_AUDIENCE: &str = "praxis-git-broker";
const BROKER_REQUEST_TIMEOUT: Duration = Duration::from_secs(900);

pub(crate) struct RuntimeGitProxy {
    origin: String,
    task: JoinHandle<()>,
}

#[derive(Clone)]
struct GitProxyState {
    broker_origin: String,
    repository_binding_id: String,
    binding_revision: String,
    workspace_id: String,
    access: RuntimeRepositoryAccess,
    identity: Arc<RuntimeIdentityPrincipal>,
    client: reqwest::Client,
}

impl RuntimeGitProxy {
    pub(crate) async fn start(
        route: &RuntimeRepositoryRoute,
        workspace_id: &WorkspaceId,
        identity: Arc<RuntimeIdentityPrincipal>,
        development_broker_host: Option<&str>,
    ) -> Result<Self> {
        let broker_origin = validate_route(route, development_broker_host)?;
        ensure!(
            valid_identifier(&workspace_id.0),
            "Runtime Workspace identity is invalid"
        );
        identity.exchange(BROKER_AUDIENCE).await?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(BROKER_REQUEST_TIMEOUT);
        let client = if broker_origin.starts_with("http://") {
            client.no_proxy()
        } else {
            client.https_only(true)
        }
        .build()?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let state = GitProxyState {
            broker_origin,
            repository_binding_id: route.repository_binding_id.0.clone(),
            binding_revision: route.binding_revision.clone(),
            workspace_id: workspace_id.0.clone(),
            access: route.access.clone(),
            identity,
            client,
        };
        let router = Router::new()
            .route("/repository.git/info/refs", get(proxy_git))
            .route("/repository.git/git-upload-pack", post(proxy_git))
            .route("/repository.git/git-receive-pack", post(proxy_git))
            .with_state(state);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            origin: format!("http://{address}/repository.git"),
            task,
        })
    }

    pub(crate) fn origin(&self) -> &str {
        &self.origin
    }
}

impl Drop for RuntimeGitProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn proxy_git(State(state): State<GitProxyState>, request: Request<Body>) -> Response<Body> {
    match forward_git(state, request).await {
        Ok(response) => response,
        Err(_) => low_sensitivity_error(StatusCode::BAD_GATEWAY),
    }
}

async fn forward_git(state: GitProxyState, request: Request<Body>) -> Result<Response<Body>> {
    ensure!(
        request.headers().get(header::AUTHORIZATION).is_none()
            && request.headers().get(header::COOKIE).is_none()
            && request.headers().get("DPoP").is_none()
            && request.headers().get("Forwarded").is_none()
            && request.headers().get("X-Forwarded-For").is_none(),
        "Runtime Git proxy credential headers are forbidden"
    );
    let suffix = request
        .uri()
        .path()
        .strip_prefix("/repository.git/")
        .ok_or_else(|| anyhow::anyhow!("Runtime Git proxy path is invalid"))?;
    let method = request.method().clone();
    let query = request.uri().query().map(str::to_string);
    let (service_path, response_content_type) = match (method.as_str(), suffix, query.as_deref()) {
        ("GET", "info/refs", Some("service=git-upload-pack")) => {
            ("info/refs", "application/x-git-upload-pack-advertisement")
        }
        ("GET", "info/refs", Some("service=git-receive-pack"))
            if state.access == RuntimeRepositoryAccess::ReadWrite =>
        {
            ("info/refs", "application/x-git-receive-pack-advertisement")
        }
        ("POST", "git-upload-pack", None) => {
            ("git-upload-pack", "application/x-git-upload-pack-result")
        }
        ("POST", "git-receive-pack", None)
            if state.access == RuntimeRepositoryAccess::ReadWrite =>
        {
            ("git-receive-pack", "application/x-git-receive-pack-result")
        }
        _ => return Ok(low_sensitivity_error(StatusCode::FORBIDDEN)),
    };
    let proof_uri = format!(
        "{}/api/git/v1/repositories/{}/{}",
        state.broker_origin, state.repository_binding_id, service_path
    );
    let request_uri = match query {
        Some(query) => format!("{proof_uri}?{query}"),
        None => proof_uri.clone(),
    };
    let principal = state.identity.exchange(BROKER_AUDIENCE).await?;
    let (parts, body) = request.into_parts();
    let mut outbound = state
        .client
        .request(
            reqwest::Method::from_bytes(method.as_str().as_bytes())?,
            &request_uri,
        )
        .header("X-Praxis-Workspace-ID", &state.workspace_id)
        .header("X-Praxis-Repository-Revision", &state.binding_revision)
        .body(reqwest::Body::wrap_stream(body.into_data_stream()));
    for name in [header::ACCEPT, header::CONTENT_TYPE] {
        if let Some(value) = parts.headers.get(&name) {
            outbound = outbound.header(name.as_str(), value.as_bytes());
        }
    }
    if let Some(value) = parts.headers.get("Git-Protocol") {
        outbound = outbound.header("Git-Protocol", value.as_bytes());
    }
    outbound = principal.decorate_exact_request(
        outbound,
        reqwest::Method::from_bytes(method.as_str().as_bytes())?,
        &request_uri,
        &proof_uri,
    )?;
    let upstream = outbound.send().await?;
    let status = StatusCode::from_u16(upstream.status().as_u16())?;
    if status != StatusCode::OK
        || !has_exact_content_type(upstream.headers(), response_content_type)
    {
        return Ok(low_sensitivity_error(StatusCode::BAD_GATEWAY));
    }
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_TYPE, response_content_type)
        .body(Body::from_stream(upstream.bytes_stream()))?)
}

fn has_exact_content_type(headers: &reqwest::header::HeaderMap, expected: &str) -> bool {
    let mut values = headers.get_all(reqwest::header::CONTENT_TYPE).iter();
    let value = values.next().and_then(|value| value.to_str().ok());
    values.next().is_none()
        && value.is_some_and(|value| value.trim().eq_ignore_ascii_case(expected))
}

fn low_sensitivity_error(status: StatusCode) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{\"error\":\"repository_unavailable\"}"))
        .expect("static Runtime Git proxy response")
}

fn validate_route(
    route: &RuntimeRepositoryRoute,
    development_host: Option<&str>,
) -> Result<String> {
    let origin = Url::parse(route.broker_origin.trim())?;
    ensure!(
        origin.username().is_empty()
            && origin.password().is_none()
            && origin.query().is_none()
            && origin.fragment().is_none()
            && (origin.path().is_empty() || origin.path() == "/")
            && origin.host_str().is_some()
            && valid_identifier(&route.repository_binding_id.0)
            && valid_revision(&route.binding_revision)
            && route
                .checkout_revision
                .as_deref()
                .is_none_or(valid_revision),
        "Runtime Git Broker route is invalid"
    );
    match origin.scheme() {
        "https" => {}
        "http" => {
            let expected = development_host
                .map(normalize_development_git_broker_host)
                .transpose()?
                .ok_or_else(|| {
                    anyhow::anyhow!("Runtime Git Broker HTTP is disabled outside development")
                })?;
            ensure!(
                origin.host_str() == Some(expected.as_str())
                    && origin.port().is_some()
                    && origin.port() != Some(80),
                "Runtime Git Broker HTTP origin is not the configured development service"
            );
        }
        _ => anyhow::bail!("Runtime Git Broker origin must use HTTPS"),
    }
    Ok(route.broker_origin.trim_end_matches('/').to_string())
}

pub(crate) fn normalize_development_git_broker_host(value: &str) -> Result<String> {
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
        "Development Git Broker host must be an exact DNS hostname"
    );
    Ok(host)
}

pub(crate) fn is_runtime_git_proxy_origin(value: &str) -> bool {
    let Ok(origin) = Url::parse(value.trim()) else {
        return false;
    };
    let segments = origin
        .path_segments()
        .map(Iterator::collect::<Vec<_>>)
        .unwrap_or_default();
    origin.scheme() == "http"
        && origin.host_str() == Some("127.0.0.1")
        && origin.port().is_some()
        && origin.username().is_empty()
        && origin.password().is_none()
        && origin.query().is_none()
        && origin.fragment().is_none()
        && segments == ["repository.git"]
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

fn valid_revision(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-' | b'/')
        })
}

#[cfg(test)]
mod tests {
    use super::{has_exact_content_type, is_runtime_git_proxy_origin, validate_route};
    use praxis_protocol::{RepositoryBindingId, RuntimeRepositoryAccess, RuntimeRepositoryRoute};
    use reqwest::header::{HeaderMap, HeaderValue, CONTENT_TYPE};

    fn route(origin: &str) -> RuntimeRepositoryRoute {
        RuntimeRepositoryRoute {
            broker_origin: origin.to_string(),
            repository_binding_id: RepositoryBindingId("repository-a".to_string()),
            binding_revision: "revision-a".to_string(),
            checkout_revision: Some("main".to_string()),
            access: RuntimeRepositoryAccess::ReadOnly,
        }
    }

    #[test]
    fn broker_origin_is_exact_and_credential_free() {
        assert_eq!(
            validate_route(&route("https://git.example.test"), None).unwrap(),
            "https://git.example.test"
        );
        assert_eq!(
            validate_route(
                &route("http://praxis-git-broker:31950"),
                Some("praxis-git-broker")
            )
            .unwrap(),
            "http://praxis-git-broker:31950"
        );
        for origin in [
            "http://praxis-git-broker:31950",
            "https://user:token@git.example.test",
            "https://git.example.test/path",
            "https://git.example.test?repository=other",
        ] {
            assert!(validate_route(&route(origin), None).is_err(), "{origin}");
        }
    }

    #[test]
    fn only_credential_free_runtime_loopback_origins_can_be_refreshed() {
        assert!(is_runtime_git_proxy_origin(
            "http://127.0.0.1:43123/repository.git"
        ));
        for origin in [
            "https://example.test/repository.git",
            "http://localhost:43123/repository.git",
            "http://127.0.0.1:43123/token/repository.git",
            "http://127.0.0.1:43123/other.git",
            "http://user@127.0.0.1:43123/repository.git",
        ] {
            assert!(!is_runtime_git_proxy_origin(origin), "{origin}");
        }
    }

    #[test]
    fn broker_response_requires_one_exact_git_content_type() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-git-upload-pack-result"),
        );
        assert!(has_exact_content_type(
            &headers,
            "application/x-git-upload-pack-result"
        ));

        headers.append(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        assert!(!has_exact_content_type(
            &headers,
            "application/x-git-upload-pack-result"
        ));

        headers.clear();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        assert!(!has_exact_content_type(
            &headers,
            "application/x-git-upload-pack-result"
        ));
    }
}
