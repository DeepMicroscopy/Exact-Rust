//! Request body limits before the handlers run.
//!
//! Many handlers take the body (`Bytes`, JSON, multipart) as an argument and authenticate only inside, so axum has read the body (up to
//! the global limit of 256 MiB) before a request is known to come from somebody. A request that carries no credentials a server can
//! recognise at a glance (no session of this server, no known token prefix, no known user name) therefore gets a small limit: what a
//! sign-in, an invitation or a token request needs, and nothing else.

use crate::{auth, AppState};
use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use exact_auth::tokens;
use exact_db::users;

/// What a request without credentials may send.
pub const ANONYMOUS_MAX: usize = 1 << 20;

/// Whether the request carries credentials that exist: a live session, a token with a known prefix, an active user name. Not whether
/// they are right (a password is not checked here), only that a stranger cannot get past the limit by writing any header.
async fn known_credentials(s: &AppState, headers: &HeaderMap) -> bool {
    let auth_header = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let mut parts = auth_header.split_whitespace();
    match (parts.next().map(str::to_ascii_lowercase), parts.next()) {
        (Some(kind), Some(value)) if kind == "bearer" => {
            if let Some(prefix) = tokens::pat_prefix(value) {
                return sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM users_personalaccesstoken WHERE prefix = $1",
                )
                .bind(prefix)
                .fetch_one(&s.pool)
                .await
                .is_ok_and(|n| n > 0);
            }
            return false;
        }
        (Some(kind), Some(value)) if kind == "basic" => {
            let user = STANDARD
                .decode(value)
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
                .map(|d| d.split_once(':').map_or(d.clone(), |(u, _)| u.to_string()));
            return match user {
                Some(u) => users::user_by_username(&s.pool, &u)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|u| u.is_active),
                None => false,
            };
        }
        _ => {}
    }
    match auth::cookie(headers, auth::SESSION_COOKIE) {
        Some(key) => exact_db::sessions::lookup(&s.pool, key)
            .await
            .ok()
            .flatten()
            .is_some(),
        None => false,
    }
}

pub async fn anonymous_body(State(s): State<AppState>, req: Request, next: Next) -> Response {
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(req).await;
    }
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    // nothing to read, or small: no need to know who it is
    if declared.is_some_and(|n| n <= ANONYMOUS_MAX)
        && !req.headers().contains_key(header::TRANSFER_ENCODING)
    {
        return next.run(req).await;
    }
    if known_credentials(&s, req.headers()).await {
        return next.run(req).await;
    }
    if declared.is_some_and(|n| n > ANONYMOUS_MAX) {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    // no Content-Length (chunked): the body is cut off when it grows beyond the limit
    let (parts, body) = req.into_parts();
    let body = axum::body::Body::new(http_body_util::Limited::new(body, ANONYMOUS_MAX));
    next.run(Request::from_parts(parts, body)).await
}
