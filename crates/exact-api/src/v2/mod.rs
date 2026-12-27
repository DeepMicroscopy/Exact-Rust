//! `/api/v2`: the clean API. Phase 2 provides session authentication for the new UI;
//! resources follow in Phase 3.

pub mod access_tokens;
pub mod account;
pub mod admin;
pub mod admin_log;
pub mod analysis;
pub mod annotation_media;
pub mod annotation_writes;
pub mod catalog;
pub mod crop;
pub mod export;
pub mod export_seg;
pub mod image_sets;
mod invitations;
pub mod jobs;
pub mod linked;
pub mod move_image;
pub mod passkeys;
pub mod plugins;
pub mod preferences;
pub mod processing;
pub mod registration;
pub mod related;
pub mod rename_image;
pub mod render3d;
pub mod resources;
pub mod screening;
pub mod seg3d;
pub mod seg_jobs;
pub mod segmentation;
pub mod statistics;
pub mod studies;
pub mod tables;
pub mod ui_plugins;
pub mod volmask;
pub mod welcome;

use crate::{
    auth::{
        authenticate, authenticate_account, require_user, AuthKind, CSRF_HEADER, SESSION_COOKIE,
    },
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use exact_auth::tokens;
use exact_db::{sessions, users};
use serde::Deserialize;
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(passkeys::routes())
        .merge(access_tokens::routes())
        .merge(welcome::routes())
        .merge(preferences::routes())
        .merge(account::routes())
        .merge(admin_log::routes())
        .merge(invitations::routes())
        .merge(resources::routes())
        .merge(annotation_writes::routes())
        .merge(annotation_media::v2_routes())
        .merge(admin::routes())
        .merge(move_image::v2_routes())
        .merge(rename_image::v2_routes())
        .merge(screening::v2_routes())
        .merge(studies::routes())
        .merge(tables::routes())
        .merge(ui_plugins::routes())
        .merge(crop::v2_routes())
        .merge(related::routes())
        .merge(linked::routes())
        .merge(export_seg::routes())
        .merge(image_sets::v2_routes())
        .merge(jobs::v2_routes())
        .merge(plugins::v2_routes())
        .merge(registration::v2_routes())
        .merge(export::v2_routes())
        .merge(segmentation::v2_routes())
        .merge(seg3d::v2_routes())
        .merge(seg_jobs::v2_routes())
        .merge(render3d::v2_routes())
        .merge(statistics::v2_routes())
        .merge(crate::health::routes())
        .merge(catalog::v2_routes())
        .route("/api/v2/auth/login", post(login))
        .route("/api/v2/auth/stop-impersonating", post(stop_impersonating))
        .route("/api/v2/admin/users/{id}/impersonate", post(impersonate))
        .route("/api/v2/auth/logout", post(logout))
        .route("/api/v2/auth/me", get(me))
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}

fn cookie_header(s: &AppState, value: &str, max_age: i64) -> HeaderValue {
    let secure = if s.cookie_secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
    ))
    .expect("ascii cookie")
}

pub(crate) fn user_json(u: &users::DbUser) -> Value {
    json!({"id": u.id, "username": u.username, "is_staff": u.is_staff, "is_superuser": u.is_superuser, "read_only": u.read_only})
}

async fn login(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> ApiResult<Response> {
    let bad = || ApiError::detail(StatusCode::UNAUTHORIZED, "Invalid username/password.");
    let client = crate::guard::client_of(&headers);
    if let Err(wait) = s.login_guard.check(&client) {
        return Err(ApiError::detail(
            StatusCode::TOO_MANY_REQUESTS,
            format!(
                "Too many failed sign-ins. Try again in {} minutes.",
                wait.div_ceil(60)
            ),
        ));
    }
    let user = users::user_by_username(&s.pool, &body.username).await?;
    // the same work for every answer (unknown name, inactive account, wrong password): the time says nothing
    let hash = user
        .as_ref()
        .map_or(crate::auth::DUMMY_HASH, |u| u.password.as_str());
    let hash_ok = crate::guard::verify(&body.password, hash).await;
    let ok = hash_ok && user.as_ref().is_some_and(|u| u.is_active);
    let Some(user) = user.filter(|_| ok) else {
        s.login_guard.failed(&client);
        return Err(bad());
    };
    s.login_guard.succeeded(&client);
    let (key, csrf) = (tokens::random_token(40), tokens::random_token(40));
    sessions::create(
        &s.pool,
        &key,
        &csrf,
        user.id,
        None,
        chrono::Utc::now() + chrono::Duration::seconds(s.session_seconds),
    )
    .await?;
    users::touch_last_login(&s.pool, user.id).await?;
    let mut r = Json(json!({"user": user_json(&user), "csrf_token": csrf})).into_response();
    r.headers_mut().insert(
        header::SET_COOKIE,
        cookie_header(&s, &key, s.session_seconds),
    );
    Ok(r)
}

async fn logout(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    require_user(authenticate_account(&s, &headers, &Method::POST).await?)?;
    if let Some(key) = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';')
                .find_map(|kv| kv.trim().strip_prefix(&format!("{SESSION_COOKIE}=")))
        })
    {
        sessions::delete(&s.pool, key).await?;
    }
    let mut r = StatusCode::NO_CONTENT.into_response();
    r.headers_mut()
        .insert(header::SET_COOKIE, cookie_header(&s, "", 0));
    Ok(r)
}

async fn me(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let p = authenticate(&s, &headers, &Method::GET)
        .await?
        .ok_or_else(|| ApiError::detail(StatusCode::UNAUTHORIZED, "Not authenticated."))?;
    let mut v = user_json(&p.user);
    if let AuthKind::Session { csrf, impersonator } = &p.kind {
        v["csrf_token"] = json!(csrf);
        v["csrf_header"] = json!(CSRF_HEADER);
        v["impersonating_real_user_id"] = json!(impersonator);
        if let Some(real) = impersonator {
            v["impersonating_real_username"] =
                json!(users::user_by_id(&s.pool, *real).await?.map(|u| u.username));
        }
    }
    Ok(Json(v))
}

/// Start a new session for `user`, replacing the current one (Django's `login()` flushes the session).
pub(crate) async fn switch_session(
    s: &AppState,
    old_key: Option<&str>,
    user: &users::DbUser,
    impersonator: Option<i64>,
) -> ApiResult<Response> {
    let (key, csrf) = (tokens::random_token(40), tokens::random_token(40));
    sessions::create(
        &s.pool,
        &key,
        &csrf,
        user.id,
        impersonator,
        chrono::Utc::now() + chrono::Duration::seconds(s.session_seconds),
    )
    .await?;
    if let Some(old) = old_key {
        sessions::delete(&s.pool, old).await?;
    }
    let mut r = Json(json!({"user": user_json(user), "csrf_token": csrf, "impersonating_real_user_id": impersonator})).into_response();
    r.headers_mut().insert(
        header::SET_COOKIE,
        cookie_header(s, &key, s.session_seconds),
    );
    Ok(r)
}

fn session_key(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';')
                .find_map(|kv| kv.trim().strip_prefix(&format!("{SESSION_COOKIE}=")))
        })
}

/// Same rules as Django's `user_impersonate_api`: site admins only, not yourself, no nesting,
/// and only superusers may impersonate superusers. Session authentication only.
async fn impersonate(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let p = require_user(authenticate(&s, &headers, &Method::POST).await?)?;
    let AuthKind::Session { impersonator, .. } = &p.kind else {
        return Err(ApiError::auth_failed(
            "Impersonation requires an interactive session.",
        ));
    };
    if !users::is_site_admin(&s.pool, p.user.id).await? {
        return Err(ApiError::auth_failed("Site admin permission required."));
    }
    let target = users::user_by_id(&s.pool, id)
        .await?
        .ok_or_else(|| ApiError::not_found("Not found."))?;
    if target.id == p.user.id {
        return Err(ApiError::detail(
            StatusCode::BAD_REQUEST,
            "Cannot impersonate yourself.",
        ));
    }
    if impersonator.is_some() {
        return Err(ApiError::detail(
            StatusCode::BAD_REQUEST,
            "Already impersonating a user. Stop the current session first.",
        ));
    }
    if target.is_superuser && !p.user.is_superuser {
        return Err(ApiError::auth_failed(
            "Only superusers may impersonate superusers.",
        ));
    }
    tracing::warn!(
        real_user = p.user.id,
        target_user = target.id,
        "impersonation started"
    );
    switch_session(&s, session_key(&headers), &target, Some(p.user.id)).await
}

async fn stop_impersonating(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    let p = require_user(authenticate_account(&s, &headers, &Method::POST).await?)?;
    let AuthKind::Session {
        impersonator: Some(real),
        ..
    } = &p.kind
    else {
        return Err(ApiError::detail(
            StatusCode::BAD_REQUEST,
            "Not impersonating.",
        ));
    };
    let real_user = users::user_by_id(&s.pool, *real)
        .await?
        .filter(|u| u.is_active)
        .ok_or_else(|| ApiError::auth_failed("User inactive or deleted."))?;
    tracing::warn!(
        real_user = real_user.id,
        target_user = p.user.id,
        "impersonation stopped"
    );
    switch_session(&s, session_key(&headers), &real_user, None).await
}
