use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderName, StatusCode},
    middleware::Next,
    response::Response,
};
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

const TEMPORARY_TOKEN_VERSION: &str = "v1";
const TEMPORARY_TOKEN_CONTEXT: &str = "praxis-runtime-access-v1";
const ACTIVITY_TOKEN_CONTEXT: &str = "praxis-runtime-activity-v1";
const CONTROL_TOKEN_CONTEXT: &str = "praxis-runtime-control-v1";

fn unique_header<'a>(
    headers: &'a HeaderMap,
    name: &'static HeaderName,
) -> Result<Option<&'a str>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    value.to_str().map(Some).map_err(|_| ())
}

pub fn token_matches(candidate: Option<&str>, expected: &str) -> bool {
    candidate
        .map(|key| {
            bool::from(key.as_bytes().ct_eq(expected.as_bytes()))
                || temporary_token_matches(key, expected, TEMPORARY_TOKEN_CONTEXT)
        })
        .unwrap_or(false)
}

fn temporary_token_matches(candidate: &str, secret_key: &str, context: &str) -> bool {
    let mut parts = candidate.split('.');
    let (Some(version), Some(expires_at), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if version != TEMPORARY_TOKEN_VERSION {
        return false;
    }
    let Ok(expires_at_millis) = expires_at.parse::<u64>() else {
        return false;
    };
    let now_millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if expires_at_millis <= now_millis {
        return false;
    }
    let Ok(signature) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(signature) else {
        return false;
    };
    let message = format!("{context}:{version}:{expires_at}");
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret_key.as_bytes()) else {
        return false;
    };
    mac.update(message.as_bytes());
    mac.verify_slice(&signature).is_ok()
}

pub async fn check_activity_token(
    State(state): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    static ACTIVITY_TOKEN_HEADER: HeaderName = HeaderName::from_static("x-praxis-activity-token");
    let token = unique_header(request.headers(), &ACTIVITY_TOKEN_HEADER)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    if token.is_some_and(|token| temporary_token_matches(token, &state, ACTIVITY_TOKEN_CONTEXT)) {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

pub async fn check_acp_token(
    State(state): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    static SECRET_KEY_HEADER: HeaderName = HeaderName::from_static("x-secret-key");
    let header_token = unique_header(request.headers(), &SECRET_KEY_HEADER)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    let query_tokens = request
        .uri()
        .query()
        .into_iter()
        .flat_map(|query| url::form_urlencoded::parse(query.as_bytes()))
        .filter_map(|(key, value)| (key == "token").then(|| value.into_owned()))
        .collect::<Vec<_>>();
    let query_token = match query_tokens.as_slice() {
        [] => None,
        [token] => Some(token.as_str()),
        _ => return Err(StatusCode::UNAUTHORIZED),
    };
    if header_token.is_some() && query_token.is_some() {
        return Err(StatusCode::UNAUTHORIZED);
    }

    if token_matches(header_token.or(query_token), &state) {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

pub async fn check_praxis_token(
    State(state): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    static SECRET_KEY_HEADER: HeaderName = HeaderName::from_static("x-secret-key");
    let header_token = unique_header(request.headers(), &SECRET_KEY_HEADER)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    if token_matches(header_token, &state) {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

pub async fn check_control_token(
    State(state): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    static CONTROL_TOKEN_HEADER: HeaderName = HeaderName::from_static("x-praxis-control-token");
    let control_token = unique_header(request.headers(), &CONTROL_TOKEN_HEADER)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    if control_token
        .is_some_and(|token| temporary_token_matches(token, &state, CONTROL_TOKEN_CONTEXT))
    {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}
