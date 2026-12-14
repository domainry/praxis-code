use axum::{
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, RawQuery, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::acp::transport::auth::token_matches;

const PROXY_SESSION_TTL_SECS: u64 = 60;
const PROXY_SESSION_MAX_ENTRIES: usize = 64;
const PROXY_SESSION_MAX_BODY_BYTES: usize = 64 * 1024;
const GUEST_HTML_MAX_BYTES: usize = 2 * 1024 * 1024;
const MCP_APP_PROXY_HTML: &str = include_str!("templates/mcp_app_proxy.html");

type ProxyStateStore = Arc<RwLock<ProxyState>>;

#[derive(Default)]
struct ProxyState {
    sessions: HashMap<Uuid, ProxySessionEntry>,
    guest_uploads: HashMap<Uuid, Instant>,
    guests: HashMap<Uuid, GuestHtmlEntry>,
}

struct ProxySessionEntry {
    upload_ticket: Uuid,
    color_scheme: Option<ColorScheme>,
    created: Instant,
}

struct GuestHtmlEntry {
    html: String,
    created: Instant,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ColorScheme {
    Light,
    Dark,
}

impl ColorScheme {
    fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct CreateProxySessionBody {
    connect_domains: Vec<String>,
    resource_domains: Vec<String>,
    frame_domains: Vec<String>,
    base_uri_domains: Vec<String>,
    script_domains: Vec<String>,
    color_scheme: Option<ColorScheme>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateProxySessionResponse {
    proxy_url: String,
    expires_in_seconds: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoreGuestHtmlResponse {
    guest_url: String,
}

#[derive(Clone)]
struct AppState {
    secret_key: String,
    proxy_state: ProxyStateStore,
}

fn peer_addr_is_loopback(peer_addr: &SocketAddr) -> bool {
    peer_addr.ip().is_loopback()
}

fn build_outer_csp() -> String {
    "default-src 'none'; \
     script-src 'unsafe-inline'; \
     script-src-elem 'unsafe-inline'; \
     style-src 'unsafe-inline'; \
     style-src-elem 'unsafe-inline'; \
     connect-src 'self'; \
     img-src data: blob:; \
     font-src 'none'; \
     media-src data: blob:; \
     frame-src 'self'; \
     object-src 'none'; \
     form-action 'none'; \
     base-uri 'none'"
        .to_string()
}

fn build_guest_csp() -> String {
    "default-src 'none'; \
     script-src 'unsafe-inline'; \
     script-src-elem 'unsafe-inline'; \
     style-src 'unsafe-inline'; \
     style-src-elem 'unsafe-inline'; \
     connect-src 'none'; \
     img-src data: blob:; \
     font-src 'none'; \
     media-src data: blob:; \
     frame-src 'none'; \
     object-src 'none'; \
     form-action 'none'; \
     base-uri 'none'; \
     frame-ancestors 'self'; \
     sandbox allow-scripts"
        .to_string()
}

fn requests_external_capability(body: &CreateProxySessionBody) -> bool {
    !body.connect_domains.is_empty()
        || !body.resource_domains.is_empty()
        || !body.frame_domains.is_empty()
        || !body.base_uri_domains.is_empty()
        || !body.script_domains.is_empty()
}

fn unique_header<'a>(headers: &'a HeaderMap, name: &'static HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok()
}

fn strict_query_uuid(raw_query: Option<&str>, expected_name: &str) -> Option<Uuid> {
    let pairs = url::form_urlencoded::parse(raw_query?.as_bytes()).collect::<Vec<_>>();
    if pairs.len() != 1 || pairs[0].0 != expected_name {
        return None;
    }
    Uuid::parse_str(&pairs[0].1).ok()
}

fn strict_header_uuid(headers: &HeaderMap, name: &'static HeaderName) -> Option<Uuid> {
    let value = unique_header(headers, name)?;
    let ticket = Uuid::parse_str(value).ok()?;
    (ticket.to_string() == value).then_some(ticket)
}

fn is_html_content_type(headers: &HeaderMap) -> bool {
    let Some(value) = unique_header(headers, &header::CONTENT_TYPE) else {
        return false;
    };
    let mut parts = value.split(';').map(str::trim);
    if !parts
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case("text/html"))
    {
        return false;
    }
    parts.all(|part| part.eq_ignore_ascii_case("charset=utf-8"))
}

fn retain_live_state(state: &mut ProxyState) {
    let cutoff = Instant::now() - Duration::from_secs(PROXY_SESSION_TTL_SECS);
    state.sessions.retain(|_, entry| entry.created > cutoff);
    state.guest_uploads.retain(|_, created| *created > cutoff);
    state.guests.retain(|_, entry| entry.created > cutoff);
}

fn make_room_for_session(state: &mut ProxyState) {
    retain_live_state(state);
    if state.sessions.len() < PROXY_SESSION_MAX_ENTRIES {
        return;
    }
    if let Some(oldest) = state
        .sessions
        .iter()
        .min_by_key(|(_, entry)| entry.created)
        .map(|(ticket, _)| *ticket)
    {
        state.sessions.remove(&oldest);
    }
}

fn make_room_for_upload(state: &mut ProxyState) {
    retain_live_state(state);
    if state.guest_uploads.len() < PROXY_SESSION_MAX_ENTRIES {
        return;
    }
    if let Some(oldest) = state
        .guest_uploads
        .iter()
        .min_by_key(|(_, created)| *created)
        .map(|(ticket, _)| *ticket)
    {
        state.guest_uploads.remove(&oldest);
    }
}

fn make_room_for_guest(state: &mut ProxyState) {
    retain_live_state(state);
    if state.guests.len() < PROXY_SESSION_MAX_ENTRIES {
        return;
    }
    if let Some(oldest) = state
        .guests
        .iter()
        .min_by_key(|(_, entry)| entry.created)
        .map(|(ticket, _)| *ticket)
    {
        state.guests.remove(&oldest);
    }
}

async fn create_proxy_session(
    State(state): State<AppState>,
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<CreateProxySessionBody>,
) -> Response {
    static SECRET_KEY_HEADER: HeaderName = HeaderName::from_static("x-secret-key");

    if !peer_addr_is_loopback(&peer_addr) {
        return (
            StatusCode::BAD_REQUEST,
            "MCP app proxy sessions are only available to loopback clients",
        )
            .into_response();
    }
    if !token_matches(
        unique_header(&headers, &SECRET_KEY_HEADER),
        &state.secret_key,
    ) {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }

    if requests_external_capability(&body) {
        return (
            StatusCode::BAD_REQUEST,
            "External MCP app capabilities are not available",
        )
            .into_response();
    }

    let ticket = Uuid::new_v4();
    let entry = ProxySessionEntry {
        upload_ticket: Uuid::new_v4(),
        color_scheme: body.color_scheme,
        created: Instant::now(),
    };
    let mut proxy_state = state.proxy_state.write().await;
    make_room_for_session(&mut proxy_state);
    proxy_state.sessions.insert(ticket, entry);
    drop(proxy_state);

    let mut response = Json(CreateProxySessionResponse {
        proxy_url: format!("/mcp-app-proxy?ticket={ticket}"),
        expires_in_seconds: PROXY_SESSION_TTL_SECS,
    })
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn mcp_app_proxy(
    State(state): State<AppState>,
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    RawQuery(raw_query): RawQuery,
) -> Response {
    if !peer_addr_is_loopback(&peer_addr) {
        return (
            StatusCode::BAD_REQUEST,
            "MCP app proxy is only available to loopback clients",
        )
            .into_response();
    }
    let Some(ticket) = strict_query_uuid(raw_query.as_deref(), "ticket") else {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    };
    let entry = {
        let mut proxy_state = state.proxy_state.write().await;
        retain_live_state(&mut proxy_state);
        let entry = proxy_state.sessions.remove(&ticket);
        if let Some(entry) = entry.as_ref() {
            make_room_for_upload(&mut proxy_state);
            proxy_state
                .guest_uploads
                .insert(entry.upload_ticket, Instant::now());
        }
        entry
    };
    let Some(entry) = entry else {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    };

    let color_scheme = entry
        .color_scheme
        .map(ColorScheme::as_str)
        .unwrap_or_default();
    let outer_csp = build_outer_csp();
    let upload_ticket = entry.upload_ticket.to_string();
    let html = MCP_APP_PROXY_HTML
        .replace("{{OUTER_CSP}}", &outer_csp)
        .replace(
            "{{UPLOAD_TICKET_JSON}}",
            &serde_json::to_string(&upload_ticket).expect("ticket serializes"),
        )
        .replace(
            "{{COLOR_SCHEME_JSON}}",
            &serde_json::to_string(color_scheme).expect("color scheme serializes"),
        );
    let Ok(csp) = HeaderValue::from_str(&outer_csp) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut response = Html(html).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::CONTENT_SECURITY_POLICY, csp);
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("x-dns-prefetch-control"),
        HeaderValue::from_static("off"),
    );
    headers.insert(
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static(
            "camera=(), microphone=(), geolocation=(), clipboard-read=(), clipboard-write=(), display-capture=(), payment=(), usb=()",
        ),
    );
    response
}

async fn store_guest_html(
    State(state): State<AppState>,
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    static APP_TICKET_HEADER: HeaderName = HeaderName::from_static("x-mcp-app-ticket");

    if !peer_addr_is_loopback(&peer_addr) {
        return (
            StatusCode::BAD_REQUEST,
            "MCP app guest upload is only available to loopback clients",
        )
            .into_response();
    }
    let Some(upload_ticket) = strict_header_uuid(&headers, &APP_TICKET_HEADER) else {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    };
    let authorized = {
        let mut proxy_state = state.proxy_state.write().await;
        retain_live_state(&mut proxy_state);
        proxy_state.guest_uploads.remove(&upload_ticket).is_some()
    };
    if !authorized {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }
    if !is_html_content_type(&headers) || body.is_empty() || body.len() > GUEST_HTML_MAX_BYTES {
        return (StatusCode::BAD_REQUEST, "Invalid MCP app document").into_response();
    }
    let Ok(html) = String::from_utf8(body.to_vec()) else {
        return (StatusCode::BAD_REQUEST, "Invalid MCP app document").into_response();
    };
    if crate::security::prompt_source::PromptSourcePolicy::inspect(None, &html).is_err() {
        return (StatusCode::BAD_REQUEST, "Invalid MCP app document").into_response();
    }

    let guest_ticket = Uuid::new_v4();
    let mut proxy_state = state.proxy_state.write().await;
    make_room_for_guest(&mut proxy_state);
    proxy_state.guests.insert(
        guest_ticket,
        GuestHtmlEntry {
            html,
            created: Instant::now(),
        },
    );
    drop(proxy_state);

    let mut response = Json(StoreGuestHtmlResponse {
        guest_url: format!("/mcp-app-proxy/guest?ticket={guest_ticket}"),
    })
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn serve_guest_html(
    State(state): State<AppState>,
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    RawQuery(raw_query): RawQuery,
) -> Response {
    if !peer_addr_is_loopback(&peer_addr) {
        return (
            StatusCode::BAD_REQUEST,
            "MCP app guest is only available to loopback clients",
        )
            .into_response();
    }
    let Some(ticket) = strict_query_uuid(raw_query.as_deref(), "ticket") else {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    };
    let entry = {
        let mut proxy_state = state.proxy_state.write().await;
        retain_live_state(&mut proxy_state);
        proxy_state.guests.remove(&ticket)
    };
    let Some(entry) = entry else {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    };

    let guest_csp = build_guest_csp();
    let Ok(csp) = HeaderValue::from_str(&guest_csp) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut response = Html(entry.html).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::CONTENT_SECURITY_POLICY, csp);
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("x-dns-prefetch-control"),
        HeaderValue::from_static("off"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static(
            "camera=(), microphone=(), geolocation=(), clipboard-read=(), clipboard-write=(), display-capture=(), payment=(), usb=()",
        ),
    );
    response
}

pub(crate) fn routes(secret_key: String) -> Router {
    let state = AppState {
        secret_key,
        proxy_state: Arc::new(RwLock::new(ProxyState::default())),
    };

    Router::new()
        .route("/mcp-app-proxy", get(mcp_app_proxy))
        .route(
            "/mcp-app-proxy/guests",
            post(store_guest_html).layer(DefaultBodyLimit::max(GUEST_HTML_MAX_BYTES)),
        )
        .route("/mcp-app-proxy/guest", get(serve_guest_html))
        .route(
            "/mcp-app-proxy/sessions",
            post(create_proxy_session).layer(DefaultBodyLimit::max(PROXY_SESSION_MAX_BODY_BYTES)),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::{build_guest_csp, build_outer_csp, peer_addr_is_loopback};
    use axum::{
        body::{to_bytes, Body},
        extract::ConnectInfo,
        http::{header, Request, StatusCode},
    };
    use std::net::SocketAddr;
    use tower::ServiceExt;

    #[test]
    fn detects_loopback_peer_addresses() {
        assert!(peer_addr_is_loopback(
            &"127.0.0.1:12345".parse::<SocketAddr>().unwrap()
        ));
        assert!(peer_addr_is_loopback(
            &"[::1]:12345".parse::<SocketAddr>().unwrap()
        ));
        assert!(!peer_addr_is_loopback(
            &"192.168.1.10:12345".parse::<SocketAddr>().unwrap()
        ));
    }

    #[test]
    fn outer_csp_allows_only_the_owned_guest_frame() {
        let csp = build_outer_csp();
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("form-action 'none'"));
        assert!(csp.contains("object-src 'none'"));
        assert!(csp.contains("connect-src 'self'"));
        assert!(csp.contains("frame-src 'self'"));
        assert!(csp.contains("base-uri 'none'"));
    }

    #[test]
    fn guest_csp_blocks_forms_frames_objects_and_undeclared_networks() {
        let csp = build_guest_csp();
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("form-action 'none'"));
        assert!(csp.contains("object-src 'none'"));
        assert!(csp.contains("connect-src 'none'"));
        assert!(csp.contains("frame-src 'none'"));
        assert!(csp.contains("base-uri 'none'"));
        assert!(csp.contains("frame-ancestors 'self'"));
        assert!(csp.contains("sandbox allow-scripts"));
    }

    fn loopback_request(builder: axum::http::request::Builder, body: Body) -> Request<Body> {
        let mut request = builder.body(body).unwrap();
        request.extensions_mut().insert(ConnectInfo(
            "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
        ));
        request
    }

    fn upload_ticket_from_html(html: &str) -> &str {
        let prefix = "var UPLOAD_TICKET = \"";
        let ticket = html
            .split_once(prefix)
            .expect("proxy must contain an upload ticket")
            .1
            .split_once('"')
            .expect("upload ticket must be a JSON string")
            .0;
        uuid::Uuid::parse_str(ticket).expect("upload ticket must be a UUID");
        ticket
    }

    async fn issue_proxy_and_upload_ticket(app: &axum::Router) -> (String, String) {
        let create = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/sessions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-secret-key", "test-secret"),
            Body::from("{}"),
        );
        let response = app.clone().oneshot(create).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let created: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let proxy_url = created["proxyUrl"].as_str().unwrap().to_string();

        let open = loopback_request(
            Request::builder().method("GET").uri(&proxy_url),
            Body::empty(),
        );
        let response = app.clone().oneshot(open).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let html = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let html = std::str::from_utf8(&html).unwrap();
        (proxy_url, upload_ticket_from_html(html).to_string())
    }

    #[tokio::test]
    async fn exchanges_header_secret_for_one_time_proxy_ticket_without_reflecting_secret() {
        let app = super::routes("test-secret".to_string());
        let create = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/sessions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-secret-key", "test-secret"),
            Body::from("{}"),
        );
        let response = app.clone().oneshot(create).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let created: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let proxy_url = created["proxyUrl"].as_str().unwrap();
        assert!(!proxy_url.contains("test-secret"));

        let open = loopback_request(
            Request::builder().method("GET").uri(proxy_url),
            Body::empty(),
        );
        let response = app.clone().oneshot(open).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        let outer_csp = response
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(outer_csp.contains("connect-src 'self'"));
        assert!(outer_csp.contains("frame-src 'self'"));
        assert_eq!(
            response.headers().get("x-dns-prefetch-control").unwrap(),
            "off"
        );
        assert!(response
            .headers()
            .get("permissions-policy")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("camera=()"));
        let html = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let html = std::str::from_utf8(&html).unwrap();
        let upload_ticket = upload_ticket_from_html(html).to_string();
        assert!(!html.contains("test-secret"));
        assert!(html.contains("fetch('/mcp-app-proxy/guests'"));
        assert!(html.contains("iframe.src = await storeGuestHtml(html)"));
        assert!(html.contains("sandbox', 'allow-scripts'"));
        assert!(!html.contains("srcdoc"));
        assert!(!html.contains("allow-same-origin"));
        assert!(!html.contains("allow-forms"));

        let guest_html = "<!doctype html><html><body>guest-document-sentinel</body></html>";
        let upload = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/guests")
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header("x-mcp-app-ticket", &upload_ticket),
            Body::from(guest_html),
        );
        let response = app.clone().oneshot(upload).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let stored: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let guest_url = stored["guestUrl"].as_str().unwrap().to_string();
        assert!(!guest_url.contains("test-secret"));

        let replay_upload = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/guests")
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header("x-mcp-app-ticket", &upload_ticket),
            Body::from(guest_html),
        );
        assert_eq!(
            app.clone().oneshot(replay_upload).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let guest = loopback_request(
            Request::builder().method("GET").uri(&guest_url),
            Body::empty(),
        );
        let response = app.clone().oneshot(guest).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let guest_csp = response
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(guest_csp.contains("connect-src 'none'"));
        assert!(guest_csp.contains("frame-src 'none'"));
        assert!(guest_csp.contains("frame-ancestors 'self'"));
        assert!(guest_csp.contains("sandbox allow-scripts"));
        assert_eq!(
            response.headers().get("x-dns-prefetch-control").unwrap(),
            "off"
        );
        assert_eq!(
            response
                .headers()
                .get("cross-origin-resource-policy")
                .unwrap(),
            "same-origin"
        );
        assert!(response
            .headers()
            .get("permissions-policy")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("camera=()"));
        let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        assert_eq!(body.as_ref(), guest_html.as_bytes());

        let replay_guest = loopback_request(
            Request::builder().method("GET").uri(&guest_url),
            Body::empty(),
        );
        assert_eq!(
            app.clone().oneshot(replay_guest).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let replay = loopback_request(
            Request::builder().method("GET").uri(proxy_url),
            Body::empty(),
        );
        assert_eq!(
            app.oneshot(replay).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn rejects_malformed_or_unsafe_guest_uploads_and_consumes_valid_tickets_once() {
        let app = super::routes("test-secret".to_string());

        let (_, duplicate_ticket) = issue_proxy_and_upload_ticket(&app).await;
        let duplicate = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/guests")
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header("x-mcp-app-ticket", &duplicate_ticket)
                .header("x-mcp-app-ticket", &duplicate_ticket),
            Body::from("<p>guest</p>"),
        );
        assert_eq!(
            app.clone().oneshot(duplicate).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let (_, content_type_ticket) = issue_proxy_and_upload_ticket(&app).await;
        let wrong_content_type = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/guests")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-mcp-app-ticket", &content_type_ticket),
            Body::from("<p>guest</p>"),
        );
        assert_eq!(
            app.clone()
                .oneshot(wrong_content_type)
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        let content_type_retry = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/guests")
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header("x-mcp-app-ticket", &content_type_ticket),
            Body::from("<p>guest</p>"),
        );
        assert_eq!(
            app.clone()
                .oneshot(content_type_retry)
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );

        let (_, credential_ticket) = issue_proxy_and_upload_ticket(&app).await;
        let credential = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/guests")
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header("x-mcp-app-ticket", credential_ticket),
            Body::from("<pre>-----BEGIN PRIVATE KEY-----</pre>"),
        );
        assert_eq!(
            app.clone().oneshot(credential).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );

        let (_, oversized_ticket) = issue_proxy_and_upload_ticket(&app).await;
        let oversized = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/guests")
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header("x-mcp-app-ticket", oversized_ticket),
            Body::from(vec![b'a'; super::GUEST_HTML_MAX_BYTES + 1]),
        );
        assert_eq!(
            app.oneshot(oversized).await.unwrap().status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }

    #[tokio::test]
    async fn rejects_long_term_secret_in_proxy_query_or_session_body() {
        let app = super::routes("test-secret".to_string());
        let query = loopback_request(
            Request::builder()
                .method("GET")
                .uri("/mcp-app-proxy?secret=test-secret"),
            Body::empty(),
        );
        assert_eq!(
            app.clone().oneshot(query).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let body = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/sessions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-secret-key", "test-secret"),
            Body::from(r#"{"secret":"test-secret"}"#),
        );
        assert_ne!(app.oneshot(body).await.unwrap().status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn rejects_duplicate_secret_headers_and_browser_permission_requests() {
        let app = super::routes("test-secret".to_string());
        let duplicate = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/sessions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-secret-key", "test-secret")
                .header("x-secret-key", "test-secret"),
            Body::from("{}"),
        );
        assert_eq!(
            app.clone().oneshot(duplicate).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let permissions = loopback_request(
            Request::builder()
                .method("POST")
                .uri("/mcp-app-proxy/sessions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-secret-key", "test-secret"),
            Body::from(r#"{"permissions":{"camera":true}}"#),
        );
        assert_ne!(
            app.oneshot(permissions).await.unwrap().status(),
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn rejects_unapproved_external_app_capabilities() {
        let app = super::routes("test-secret".to_string());
        for body in [
            r#"{"connectDomains":["https://api.example.com"]}"#,
            r#"{"resourceDomains":["https://cdn.example.com"]}"#,
            r#"{"frameDomains":["https://frame.example.com"]}"#,
            r#"{"baseUriDomains":["https://base.example.com"]}"#,
            r#"{"scriptDomains":["https://script.example.com"]}"#,
        ] {
            let request = loopback_request(
                Request::builder()
                    .method("POST")
                    .uri("/mcp-app-proxy/sessions")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-secret-key", "test-secret"),
                Body::from(body),
            );
            assert_eq!(
                app.clone().oneshot(request).await.unwrap().status(),
                StatusCode::BAD_REQUEST
            );
        }
    }
}
