use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::Response,
};
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

const TEMPORARY_TOKEN_VERSION: &str = "v1";
const TEMPORARY_TOKEN_CONTEXT: &str = "domainry-runtime-access";
const ACTIVITY_TOKEN_CONTEXT: &str = "domainry-runtime-activity";
const CONTROL_TOKEN_CONTEXT: &str = "domainry-runtime-control";

#[derive(Debug, Clone, Copy)]
pub struct ApprovalTrust(pub bool);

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
    let token = request
        .headers()
        .get("X-Domainry-Activity-Token")
        .and_then(|value| value.to_str().ok());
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
    let header_token = request
        .headers()
        .get("X-Secret-Key")
        .and_then(|value| value.to_str().ok());

    let query_token = request.uri().query().and_then(|query| {
        url::form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == "token")
            .map(|(_, value)| value.into_owned())
    });

    if token_matches(header_token, &state) || token_matches(query_token.as_deref(), &state) {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

pub async fn check_domainry_token(
    State(state): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let header_token = request
        .headers()
        .get("X-Secret-Key")
        .and_then(|value| value.to_str().ok());

    if token_matches(header_token, &state) {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

pub async fn check_approval_token(
    State(state): State<String>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let control_token = request
        .headers()
        .get("X-Domainry-Control-Token")
        .and_then(|value| value.to_str().ok());
    let trusted_control = control_token
        .is_some_and(|token| temporary_token_matches(token, &state, CONTROL_TOKEN_CONTEXT));
    if trusted_control {
        request.extensions_mut().insert(ApprovalTrust(true));
        return Ok(next.run(request).await);
    }

    let header_token = request
        .headers()
        .get("X-Secret-Key")
        .and_then(|value| value.to_str().ok());
    if token_matches(header_token, &state) {
        request.extensions_mut().insert(ApprovalTrust(false));
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}
