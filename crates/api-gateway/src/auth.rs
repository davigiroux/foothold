//! JWT auth for the gateway.
//!
//! Flow: POST /auth/token exchanges a user_id for a signed JWT (dev-only —
//! there is no password check because there is no user store yet; a real
//! login lands with the Postgres rung). Every protected handler then takes
//! an `AuthUser` extractor argument, which validates the token and yields
//! the caller's user_id — handlers never trust an id from the request body.
//!
//! Token transport: `Authorization: Bearer <jwt>` header, or a `?token=<jwt>`
//! query param as a fallback for WebSocket clients (browsers can't set
//! headers on a WS handshake).

use axum::{
    async_trait,
    extract::FromRequestParts,
    http::{request::Parts, StatusCode},
    response::{IntoResponse, Response},
};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const TOKEN_TTL_SECS: u64 = 60 * 60 * 24;

/// Signing secret. Read from JWT_SECRET so deployments can rotate it;
/// the fallback keeps local dev zero-config.
fn secret() -> Vec<u8> {
    std::env::var("JWT_SECRET")
        .unwrap_or_else(|_| "foothold-dev-secret".into())
        .into_bytes()
}

/// The JWT payload. `sub` (subject) is the standard claim for "who this
/// token is about"; `exp` is validated automatically by jsonwebtoken.
#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: Uuid,
    exp: u64,
}

/// Sign a token for `user_id`, valid for 24h.
pub fn issue_token(user_id: Uuid) -> String {
    let exp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + TOKEN_TTL_SECS;
    let claims = Claims { sub: user_id, exp };
    encode(
        &Header::default(), // HS256
        &claims,
        &EncodingKey::from_secret(&secret()),
    )
    .expect("HS256 signing cannot fail")
}

fn verify_token(token: &str) -> Option<Uuid> {
    decode::<Claims>(
        token,
        &DecodingKey::from_secret(&secret()),
        &Validation::default(),
    )
    .ok()
    .map(|data| data.claims.sub)
}

/// Extractor: the authenticated caller.
///
/// Adding `user: AuthUser` to a handler's arguments makes axum run this
/// validation before the handler body executes; an invalid or missing
/// token short-circuits into a 401 and the handler never runs.
pub struct AuthUser(pub Uuid);

/// Rejection type — what the client sees when extraction fails.
pub struct AuthError;

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        (StatusCode::UNAUTHORIZED, "invalid or missing token").into_response()
    }
}

#[async_trait]
impl<S: Send + Sync> FromRequestParts<S> for AuthUser {
    type Rejection = AuthError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        bearer_token(parts)
            .or_else(|| query_token(parts))
            .as_deref()
            .and_then(verify_token)
            .map(AuthUser)
            .ok_or(AuthError)
    }
}

fn bearer_token(parts: &Parts) -> Option<String> {
    parts
        .headers
        .get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::to_string)
}

/// Query-param tokens are accepted ONLY on WebSocket routes — REST clients
/// can set headers, and tokens in URLs leak into logs and browser history.
fn query_token(parts: &Parts) -> Option<String> {
    if !parts.uri.path().starts_with("/ws/") {
        return None;
    }
    parts
        .uri
        .query()?
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
        .map(str::to_string)
}
