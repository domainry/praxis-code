use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderName, StatusCode},
    middleware::Next,
    response::Response,
};
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::sync::Arc;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const TEMPORARY_TOKEN_VERSION: &str = "v1";
const TEMPORARY_TOKEN_CONTEXT: &str = "praxis-runtime-access-v1";
const ACTIVITY_TOKEN_CONTEXT: &str = "praxis-runtime-activity-v1";
const CONTROL_TOKEN_CONTEXT: &str = "praxis-runtime-control-v1";

#[derive(Clone)]
pub(super) struct PraxisRuntimeSecret(Arc<Zeroizing<String>>);

impl PraxisRuntimeSecret {
    fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl From<String> for PraxisRuntimeSecret {
    fn from(value: String) -> Self {
        Self(Arc::new(Zeroizing::new(value)))
    }
}

impl std::fmt::Debug for PraxisRuntimeSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PraxisRuntimeSecret([REDACTED])")
    }
}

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

fn query_contains_credential(request: &Request) -> bool {
    request
        .uri()
        .query()
        .into_iter()
        .flat_map(|query| url::form_urlencoded::parse(query.as_bytes()))
        .any(|(key, _)| {
            matches!(
                key.to_ascii_lowercase().as_str(),
                "token"
                    | "access_token"
                    | "secret"
                    | "secret_key"
                    | "x-secret-key"
                    | "x-praxis-control-token"
                    | "x-praxis-activity-token"
            )
        })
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
    let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
        return false;
    };
    let Ok(now_millis) = u64::try_from(now.as_millis()) else {
        return false;
    };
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

pub(super) async fn check_activity_token(
    State(state): State<PraxisRuntimeSecret>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let authorized = activity_or_control_token_matches(request.headers(), state.expose())
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    if !query_contains_credential(&request) && authorized {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

fn activity_or_control_token_matches(headers: &HeaderMap, secret: &str) -> Result<bool, ()> {
    static ACTIVITY_TOKEN_HEADER: HeaderName = HeaderName::from_static("x-praxis-activity-token");
    static CONTROL_TOKEN_HEADER: HeaderName = HeaderName::from_static("x-praxis-control-token");
    let activity_token = unique_header(headers, &ACTIVITY_TOKEN_HEADER)?;
    let control_token = unique_header(headers, &CONTROL_TOKEN_HEADER)?;
    Ok(match (activity_token, control_token) {
        (Some(token), None) => temporary_token_matches(token, secret, ACTIVITY_TOKEN_CONTEXT),
        (None, Some(token)) => temporary_token_matches(token, secret, CONTROL_TOKEN_CONTEXT),
        _ => false,
    })
}

pub async fn check_acp_token(
    State(state): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    static SECRET_KEY_HEADER: HeaderName = HeaderName::from_static("x-secret-key");
    let header_token = unique_header(request.headers(), &SECRET_KEY_HEADER)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    if query_contains_credential(&request) {
        return Err(StatusCode::UNAUTHORIZED);
    }

    if token_matches(header_token, &state) {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

pub(super) async fn check_praxis_token(
    State(state): State<PraxisRuntimeSecret>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    static SECRET_KEY_HEADER: HeaderName = HeaderName::from_static("x-secret-key");
    let header_token = unique_header(request.headers(), &SECRET_KEY_HEADER)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    if !query_contains_credential(&request)
        && header_token.is_some_and(|token| {
            temporary_token_matches(token, state.expose(), TEMPORARY_TOKEN_CONTEXT)
        })
    {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

pub(super) async fn check_control_token(
    State(state): State<PraxisRuntimeSecret>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    static CONTROL_TOKEN_HEADER: HeaderName = HeaderName::from_static("x-praxis-control-token");
    let control_token = unique_header(request.headers(), &CONTROL_TOKEN_HEADER)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    if !query_contains_credential(&request)
        && control_token.is_some_and(|token| {
            temporary_token_matches(token, state.expose(), CONTROL_TOKEN_CONTEXT)
        })
    {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        activity_or_control_token_matches, query_contains_credential, temporary_token_matches,
        PraxisRuntimeSecret, ACTIVITY_TOKEN_CONTEXT, CONTROL_TOKEN_CONTEXT,
        TEMPORARY_TOKEN_CONTEXT,
    };
    use axum::body::Body;
    use axum::extract::Request;
    use axum::http::{HeaderMap, HeaderValue};
    use base64::Engine;
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;

    #[test]
    fn runtime_secret_debug_is_redacted() {
        let secret = PraxisRuntimeSecret::from("runtime-root-secret".to_owned());

        assert_eq!(format!("{secret:?}"), "PraxisRuntimeSecret([REDACTED])");
        assert!(!format!("{secret:?}").contains(secret.expose()));
    }

    #[test]
    fn runtime_root_secret_is_not_a_temporary_access_token() {
        let secret = "runtime-root-secret";

        assert!(!temporary_token_matches(
            secret,
            secret,
            TEMPORARY_TOKEN_CONTEXT
        ));
    }

    #[test]
    fn temporary_access_token_is_context_and_expiry_bound() {
        let secret = "runtime-root-secret";
        let token = temporary_token(secret, TEMPORARY_TOKEN_CONTEXT);

        assert!(temporary_token_matches(
            &token,
            secret,
            TEMPORARY_TOKEN_CONTEXT
        ));
        assert!(!temporary_token_matches(&token, secret, "wrong-context"));
    }

    #[test]
    fn activity_route_accepts_exact_activity_or_control_authority_only() {
        let secret = "runtime-root-secret";
        let activity = temporary_token(secret, ACTIVITY_TOKEN_CONTEXT);
        let control = temporary_token(secret, CONTROL_TOKEN_CONTEXT);
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-praxis-activity-token",
            HeaderValue::from_str(&activity).unwrap(),
        );
        assert_eq!(
            activity_or_control_token_matches(&headers, secret),
            Ok(true)
        );
        headers.clear();
        headers.insert(
            "x-praxis-control-token",
            HeaderValue::from_str(&control).unwrap(),
        );
        assert_eq!(
            activity_or_control_token_matches(&headers, secret),
            Ok(true)
        );
        headers.insert(
            "x-praxis-activity-token",
            HeaderValue::from_str(&activity).unwrap(),
        );
        assert_eq!(
            activity_or_control_token_matches(&headers, secret),
            Ok(false)
        );
    }

    fn temporary_token(secret: &str, context: &str) -> String {
        let expires_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
            + 60_000;
        let message = format!("{context}:v1:{expires_at}");
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(message.as_bytes());
        let signature =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        format!("v1.{expires_at}.{signature}")
    }

    #[test]
    fn credential_query_keys_are_rejected_after_percent_decoding() {
        for target in [
            "/praxis/v1/runtime/identity?token=leak",
            "/praxis/v1/runtime/identity?%61ccess_token=leak",
            "/praxis/v1/runtime/identity?X-Secret-Key=leak",
        ] {
            let request = Request::builder().uri(target).body(Body::empty()).unwrap();
            assert!(query_contains_credential(&request), "accepted {target}");
        }
        let request = Request::builder()
            .uri("/praxis/v1/workspaces/workspace-1/file?path=token.txt")
            .body(Body::empty())
            .unwrap();
        assert!(!query_contains_credential(&request));
    }
}
