//! Viewer plugins: JavaScript that the admins of a team provide and that runs, sandboxed, next to the image in the viewer
//! (concept, security and authoring: `docs/ui-plugins.md`).
//!
//! Switched on by the site with `EXACT_UI_PLUGINS=1` (off: nothing can be uploaded, listed or served).
//!
//! - `GET  /api/v2/images/{id}/ui-plugins` -> the plugins of the team of the image's set, with the caller's state
//!   (`enabled`, merged `settings`, `consented`); no code
//! - `PUT  /api/v2/ui-plugins/{id}/me` `{enabled?, settings?, consent?: sha256}` -> the caller's own choices
//! - `GET  /api/v2/teams/{id}/ui-plugins` / `PUT` `{manifest, code}` (a new plugin, or a new version of the one with the same key)
//! - `PATCH /api/v2/ui-plugins/{id}` `{enabled?, team_settings?}`, `DELETE`, `GET /api/v2/ui-plugins/{id}/code` (team admins)
//! - `GET /plugin-frame/{id}?image=N&surface=s` -> the page of one surface, served with a CSP that gives it no network at all
//! - `GET /plugin-sdk/v1.js`, `/plugin-sdk/v1.d.ts` -> the library for plugin authors (also built into every frame)

use crate::{
    auth::{authenticate, refuse_token, require_user, Principal},
    compat::{engine::db_err, perms::set_perms_of_image},
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, put},
    Json, Router,
};
use exact_db::users;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::collections::HashMap;

const SDK_JS: &str = include_str!("../../assets/plugin-sdk.js");
const SDK_DTS: &str = include_str!("../../assets/plugin-sdk.d.ts");
const MAX_CODE: usize = 1 << 20;
/// What a plugin can be allowed to do; everything else is refused when the plugin is uploaded.
const PERMISSIONS: [&str; 2] = ["tables.read", "viewer.control"];
const FIELD_TYPES: [&str; 7] = [
    "boolean", "number", "string", "select", "color", "table", "column",
];

pub fn enabled() -> bool {
    static E: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *E.get_or_init(|| std::env::var("EXACT_UI_PLUGINS").is_ok_and(|v| v == "1" || v == "true"))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v2/images/{id}/ui-plugins", get(for_image))
        .route("/api/v2/ui-plugins/{id}/me", put(me))
        .route(
            "/api/v2/teams/{id}/ui-plugins",
            get(team_list).put(team_put),
        )
        .route(
            "/api/v2/ui-plugins/{id}",
            axum::routing::patch(patch).delete(remove),
        )
        .route("/api/v2/ui-plugins/{id}/code", get(code))
        .route("/plugin-frame/{id}", get(frame))
        .route(
            "/plugin-sdk/v1.js",
            get(|| async { asset(SDK_JS, "text/javascript") }),
        )
        .route(
            "/plugin-sdk/v1.d.ts",
            get(|| async { asset(SDK_DTS, "text/plain") }),
        )
}

fn asset(body: &'static str, kind: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, format!("{kind}; charset=utf-8")),
            (header::CACHE_CONTROL, "public, max-age=300".to_string()),
        ],
        body,
    )
        .into_response()
}

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError::detail(StatusCode::BAD_REQUEST, msg.into())
}

fn off() -> ApiError {
    ApiError::detail(
        StatusCode::NOT_FOUND,
        "Viewer plugins are not switched on on this server (EXACT_UI_PLUGINS=1).",
    )
}

fn digest(code: &str, manifest: &Value) -> String {
    let mut h = Sha256::new();
    h.update(code.as_bytes());
    h.update([0]);
    h.update(manifest.to_string().as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn short(v: &Value, key: &str, max: usize) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= max)
        .map(str::to_string)
}

/// Checks a manifest and returns it in a normal form (only the known keys; the rest is dropped).
pub(crate) fn clean_manifest(m: &Value) -> ApiResult<Value> {
    let key = short(m, "key", 40)
        .ok_or_else(|| bad("manifest.key is required (at most 40 characters)"))?;
    if !key
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        || !key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(bad("manifest.key: lower-case letters, digits and '-' only"));
    }
    let name = short(m, "name", 60).ok_or_else(|| bad("manifest.name is required"))?;
    let version = short(m, "version", 20).ok_or_else(|| bad("manifest.version is required"))?;
    let description = short(m, "description", 400).unwrap_or_default();
    let mut permissions = vec![];
    for p in m
        .get("permissions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let p = p.as_str().unwrap_or_default();
        if !PERMISSIONS.contains(&p) {
            return Err(bad(format!(
                "manifest.permissions: '{p}' is not known (known: {})",
                PERMISSIONS.join(", ")
            )));
        }
        if !permissions.contains(&json!(p)) {
            permissions.push(json!(p));
        }
    }
    let mut surfaces = vec![];
    for s in m
        .get("surfaces")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = short(s, "id", 30).ok_or_else(|| bad("a surface needs an id"))?;
        if !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(bad("surface id: letters, digits, '-' and '_' only"));
        }
        let kind = s.get("kind").and_then(Value::as_str).unwrap_or("panel");
        if kind != "panel" {
            return Err(bad("surface kind: only 'panel' exists so far"));
        }
        let dim = |k: &str, d: i64| {
            s.get(k)
                .and_then(Value::as_i64)
                .unwrap_or(d)
                .clamp(160, 1200)
        };
        surfaces.push(json!({"id": id, "kind": kind, "title": short(s, "title", 60).unwrap_or_else(|| name.clone()),
            "width": dim("width", 360), "height": dim("height", 300)}));
    }
    if surfaces.is_empty() || surfaces.len() > 4 {
        return Err(bad("manifest.surfaces: one to four surfaces"));
    }
    let mut fields: Vec<Value> = vec![];
    for f in m
        .get("settings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let fkey = short(f, "key", 40).ok_or_else(|| bad("a setting needs a key"))?;
        let ty = f.get("type").and_then(Value::as_str).unwrap_or("");
        if !FIELD_TYPES.contains(&ty) {
            return Err(bad(format!(
                "setting '{fkey}': type must be one of {}",
                FIELD_TYPES.join(", ")
            )));
        }
        if fields.iter().any(|x| x["key"] == json!(fkey)) {
            return Err(bad(format!("setting '{fkey}' is there twice")));
        }
        let mut o = Map::new();
        o.insert("key".into(), json!(fkey));
        o.insert("type".into(), json!(ty));
        o.insert(
            "label".into(),
            json!(short(f, "label", 80).unwrap_or_else(|| fkey.clone())),
        );
        if let Some(h) = short(f, "help", 300) {
            o.insert("help".into(), json!(h));
        }
        if let Some(d) = f.get("default") {
            o.insert("default".into(), d.clone());
        }
        for k in ["min", "max", "step"] {
            if let Some(n) = f.get(k).and_then(Value::as_f64) {
                o.insert(k.into(), json!(n));
            }
        }
        if ty == "select" {
            let opts: Vec<Value> = f
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| match v {
                    Value::String(s) => Some(json!({"value": s, "label": s})),
                    Value::Object(_) => short(v, "value", 80)
                        .map(|val| json!({"value": val, "label": short(v, "label", 80).unwrap_or_else(|| val.clone())})),
                    _ => None,
                })
                .collect();
            if opts.is_empty() {
                return Err(bad(format!("setting '{fkey}': a select needs options")));
            }
            o.insert("options".into(), json!(opts));
        }
        if ty == "column" {
            o.insert(
                "table".into(),
                json!(short(f, "table", 40).unwrap_or_default()),
            );
        }
        let v = Value::Object(o);
        if let Some(d) = v.get("default") {
            if coerce(&v, d).is_none() {
                return Err(bad(format!(
                    "setting '{fkey}': the default does not fit the type"
                )));
            }
        }
        fields.push(v);
    }
    if fields.len() > 40 {
        return Err(bad("manifest.settings: at most 40 settings"));
    }
    let mut out = json!({"key": key, "name": name, "version": version, "description": description,
        "permissions": permissions, "surfaces": surfaces, "settings": fields});
    if let Some(n) = m
        .get("when")
        .and_then(|w| w.get("min_frames"))
        .and_then(Value::as_i64)
    {
        out["when"] = json!({"min_frames": n.clamp(1, 1_000_000)});
    }
    Ok(out)
}

/// A value of the type the setting says, or None.
fn coerce(field: &Value, v: &Value) -> Option<Value> {
    match field["type"].as_str()? {
        "boolean" => v.as_bool().map(Value::Bool),
        "number" => {
            let n = v.as_f64()?;
            let n = n.clamp(
                field.get("min").and_then(Value::as_f64).unwrap_or(f64::MIN),
                field.get("max").and_then(Value::as_f64).unwrap_or(f64::MAX),
            );
            n.is_finite().then(|| json!(n))
        }
        "string" | "table" | "column" => v
            .as_str()
            .filter(|s| s.chars().count() <= 200)
            .map(|s| json!(s)),
        "color" => v
            .as_str()
            .filter(|s| {
                s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
            })
            .map(|s| json!(s)),
        "select" => {
            let s = v.as_str()?;
            field["options"]
                .as_array()?
                .iter()
                .any(|o| o["value"] == json!(s))
                .then(|| json!(s))
        }
        _ => None,
    }
}

/// The settings of an object, cut to the known keys and types.
fn clean_settings(manifest: &Value, given: &Value) -> Value {
    let mut out = Map::new();
    if let Some(g) = given.as_object() {
        for f in manifest["settings"].as_array().into_iter().flatten() {
            if let Some(v) = f["key"]
                .as_str()
                .and_then(|k| g.get(k))
                .and_then(|v| coerce(f, v))
            {
                out.insert(f["key"].as_str().unwrap_or_default().to_string(), v);
            }
        }
    }
    Value::Object(out)
}

fn merged(manifest: &Value, team: &Value, user: &Value) -> Value {
    let mut out = Map::new();
    for f in manifest["settings"].as_array().into_iter().flatten() {
        let k = f["key"].as_str().unwrap_or_default();
        if let Some(v) = user
            .get(k)
            .or_else(|| team.get(k))
            .or_else(|| f.get("default"))
        {
            out.insert(k.to_string(), v.clone());
        }
    }
    Value::Object(out)
}

async fn may_administer(s: &AppState, p: &Principal, team: i64) -> ApiResult<bool> {
    if users::is_site_admin(&s.pool, p.user.id).await? {
        return Ok(true);
    }
    Ok(users::admin_team_ids(&s.pool, p.user.id)
        .await?
        .contains(&team))
}

async fn admin_of_team(s: &AppState, p: &Principal, team: i64) -> ApiResult<()> {
    if may_administer(s, p, team).await? {
        Ok(())
    } else {
        Err(ApiError::detail(
            StatusCode::FORBIDDEN,
            "Only team admins can manage the viewer plugins of a team.",
        ))
    }
}

struct Plug {
    id: i64,
    team: i64,
    manifest: Value,
    sha: String,
    enabled: bool,
    team_settings: Value,
}

const COLS: &str = "id, team_id, manifest, sha256, enabled, team_settings";

fn row(r: &sqlx::postgres::PgRow) -> Plug {
    Plug {
        id: r.get(0),
        team: r.get(1),
        manifest: r.get(2),
        sha: r.get(3),
        enabled: r.get(4),
        team_settings: r.get(5),
    }
}

async fn by_id(s: &AppState, id: i64) -> ApiResult<Plug> {
    sqlx::query(&format!(
        "SELECT {COLS} FROM exact_rust_ui_plugin WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?
    .map(|r| row(&r))
    .ok_or_else(|| ApiError::not_found("Not found."))
}

fn admin_json(r: &Plug, extra: Value) -> Value {
    let mut v = json!({"id": r.id, "team": r.team, "key": r.manifest["key"], "name": r.manifest["name"],
        "version": r.manifest["version"], "description": r.manifest["description"], "manifest": r.manifest,
        "sha256": r.sha, "enabled": r.enabled, "team_settings": r.team_settings});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    v
}

async fn for_image(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(image): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    if !enabled() {
        return Ok(Json(json!({"enabled": false, "plugins": []})));
    }
    if !set_perms_of_image(&s, &p, image).await?.read {
        return Err(ApiError::not_found("Not found."));
    }
    let team: Option<i64> = sqlx::query_scalar(
        "SELECT st.team_id FROM images_image i JOIN images_imageset st ON st.id = i.image_set_id WHERE i.id = $1",
    )
    .bind(image)
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?
    .flatten();
    let Some(team) = team else {
        return Ok(Json(json!({"enabled": true, "plugins": []})));
    };
    let can_admin = may_administer(&s, &p, team).await?;
    let rows = sqlx::query(
        "SELECT p.id, p.team_id, p.manifest, p.sha256, p.enabled, p.team_settings, u.enabled, u.settings, u.consent_sha \
         FROM exact_rust_ui_plugin p LEFT JOIN exact_rust_ui_plugin_user u ON u.plugin_id = p.id AND u.user_id = $2 \
         WHERE p.team_id = $1 AND p.enabled ORDER BY p.name",
    )
    .bind(team)
    .bind(p.user.id)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    let plugins: Vec<Value> = rows
        .iter()
        .map(|r| {
            let pr = row(r);
            let (on, user_settings, consent): (Option<bool>, Option<Value>, Option<String>) = (r.get(6), r.get(7), r.get(8));
            let user_settings = user_settings.unwrap_or_else(|| json!({}));
            let settings = merged(&pr.manifest, &pr.team_settings, &user_settings);
            let mut v = admin_json(&pr, json!({"user_enabled": on.unwrap_or(true), "settings": settings,
                "user_settings": user_settings, "consented": consent.as_deref() == Some(pr.sha.as_str())}));
            v["can_admin"] = json!(can_admin);
            v
        })
        .collect();
    Ok(Json(
        json!({"enabled": true, "team": team, "plugins": plugins}),
    ))
}

#[derive(Deserialize)]
struct Me {
    enabled: Option<bool>,
    settings: Option<Value>,
    consent: Option<String>,
}

async fn me(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Me>,
) -> ApiResult<Json<Value>> {
    let p = refuse_token(require_user(
        authenticate(&s, &headers, &Method::PUT).await?,
    )?)?;
    if !enabled() {
        return Err(off());
    }
    let pl = by_id(&s, id).await?;
    let member: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users_teammembership WHERE team_id = $1 AND user_id = $2)",
    )
    .bind(pl.team)
    .bind(p.user.id)
    .fetch_one(&s.pool)
    .await
    .map_err(db_err)?;
    // someone who sees a set of the team only as a guest may switch plugins on too; they run with the viewer's own rights
    if !member && !users::is_site_admin(&s.pool, p.user.id).await? {
        let guest: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM images_imageset WHERE team_id = $1 AND public)",
        )
        .bind(pl.team)
        .fetch_one(&s.pool)
        .await
        .map_err(db_err)?;
        if !guest {
            return Err(ApiError::not_found("Not found."));
        }
    }
    let settings = b.settings.as_ref().map(|v| clean_settings(&pl.manifest, v));
    let consent = match b.consent.as_deref() {
        Some(c) if c == pl.sha => Some(c.to_string()),
        Some(_) => return Err(bad("The plugin changed: reload and look at it again.")),
        None => None,
    };
    sqlx::query(
        "INSERT INTO exact_rust_ui_plugin_user (plugin_id, user_id, enabled, settings, consent_sha) \
         VALUES ($1, $2, COALESCE($3, true), COALESCE($4, '{}'::jsonb), $5) \
         ON CONFLICT (plugin_id, user_id) DO UPDATE SET enabled = COALESCE($3, exact_rust_ui_plugin_user.enabled), \
         settings = COALESCE($4, exact_rust_ui_plugin_user.settings), consent_sha = COALESCE($5, exact_rust_ui_plugin_user.consent_sha)",
    )
    .bind(id)
    .bind(p.user.id)
    .bind(b.enabled)
    .bind(settings)
    .bind(consent)
    .execute(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(Json(json!({"ok": true})))
}

async fn team_list(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(team): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    admin_of_team(&s, &p, team).await?;
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM exact_rust_ui_plugin WHERE team_id = $1 ORDER BY name"
    ))
    .bind(team)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| admin_json(&row(r), json!({})))
        .collect();
    Ok(Json(json!({"enabled": enabled(), "items": items})))
}

#[derive(Deserialize)]
struct Upload {
    manifest: Value,
    code: String,
}

async fn team_put(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(team): Path<i64>,
    Json(b): Json<Upload>,
) -> ApiResult<Json<Value>> {
    let p = refuse_token(require_user(
        authenticate(&s, &headers, &Method::PUT).await?,
    )?)?;
    admin_of_team(&s, &p, team).await?;
    if !enabled() {
        return Err(off());
    }
    if b.code.len() > MAX_CODE {
        return Err(bad(
            "The plugin is larger than 1 MiB: bundle and minify it.",
        ));
    }
    let manifest = clean_manifest(&b.manifest)?;
    let sha = digest(&b.code, &manifest);
    let r = sqlx::query(&format!(
        "INSERT INTO exact_rust_ui_plugin (team_id, key, name, version, description, manifest, code, sha256, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT (team_id, key) DO UPDATE SET name = $3, version = $4, description = $5, manifest = $6, code = $7, sha256 = $8, \
         created_by = $9, updated_at = now() RETURNING {COLS}"
    ))
    .bind(team)
    .bind(manifest["key"].as_str())
    .bind(manifest["name"].as_str())
    .bind(manifest["version"].as_str())
    .bind(manifest["description"].as_str())
    .bind(&manifest)
    .bind(&b.code)
    .bind(&sha)
    .bind(p.user.id)
    .fetch_one(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(Json(admin_json(&row(&r), json!({}))))
}

async fn plugin_admin(s: &AppState, p: &Principal, id: i64) -> ApiResult<Plug> {
    let r = by_id(s, id).await?;
    admin_of_team(s, p, r.team).await?;
    Ok(r)
}

#[derive(Deserialize)]
struct Patch {
    enabled: Option<bool>,
    team_settings: Option<Value>,
}

async fn patch(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Patch>,
) -> ApiResult<Json<Value>> {
    let p = refuse_token(require_user(
        authenticate(&s, &headers, &Method::PATCH).await?,
    )?)?;
    let pl = plugin_admin(&s, &p, id).await?;
    let settings = b
        .team_settings
        .as_ref()
        .map(|v| clean_settings(&pl.manifest, v));
    let r = sqlx::query(&format!(
        "UPDATE exact_rust_ui_plugin SET enabled = COALESCE($2, enabled), team_settings = COALESCE($3, team_settings), updated_at = now() \
         WHERE id = $1 RETURNING {COLS}"
    ))
    .bind(id)
    .bind(b.enabled)
    .bind(settings)
    .fetch_one(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(Json(admin_json(&row(&r), json!({}))))
}

async fn remove(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let p = refuse_token(require_user(
        authenticate(&s, &headers, &Method::DELETE).await?,
    )?)?;
    plugin_admin(&s, &p, id).await?;
    sqlx::query("DELETE FROM exact_rust_ui_plugin WHERE id = $1")
        .bind(id)
        .execute(&s.pool)
        .await
        .map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn code(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    plugin_admin(&s, &p, id).await?;
    let c: String = sqlx::query_scalar("SELECT code FROM exact_rust_ui_plugin WHERE id = $1")
        .bind(id)
        .fetch_one(&s.pool)
        .await
        .map_err(db_err)?;
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], c).into_response())
}

/// Script text inside an inline `<script>`: the two sequences that could end or confuse the element are broken up (inside a
/// string or a comment, which is the only place they can be, `<\/` and `<\!` mean the same).
fn script_safe(code: &str) -> String {
    code.replace("</", "<\\/").replace("<!--", "<\\!--")
}

fn nonce() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[derive(Deserialize)]
struct FrameQuery {
    image: i64,
    surface: Option<String>,
}

/// The page of one surface. It carries a CSP that no script in it can loosen: no network of any kind (`connect-src`, `img-src`, forms,
/// frames, workers all closed), only inline script with this response's nonce, and `sandbox` without `allow-same-origin`, so the page
/// has an opaque origin: it cannot read the cookies, storage or DOM of Exact, nor call its API. Its only way out is `postMessage`.
async fn frame(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<FrameQuery>,
) -> ApiResult<Response> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    if !enabled() {
        return Err(off());
    }
    let pl = by_id(&s, id).await?;
    if !pl.enabled || !set_perms_of_image(&s, &p, q.image).await?.read {
        return Err(ApiError::not_found("Not found."));
    }
    let team: Option<i64> = sqlx::query_scalar(
        "SELECT st.team_id FROM images_image i JOIN images_imageset st ON st.id = i.image_set_id WHERE i.id = $1",
    )
    .bind(q.image)
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?
    .flatten();
    if team != Some(pl.team) {
        return Err(ApiError::not_found("Not found."));
    }
    let surface = q.surface.unwrap_or_default();
    if !surface
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ApiError::not_found("Not found."));
    }
    let c: String = sqlx::query_scalar("SELECT code FROM exact_rust_ui_plugin WHERE id = $1")
        .bind(id)
        .fetch_one(&s.pool)
        .await
        .map_err(db_err)?;
    let n = nonce();
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>plugin</title></head><body data-surface=\"{surface}\"><script nonce=\"{n}\">{sdk}</script><script nonce=\"{n}\">{code}</script></body></html>",
        sdk = script_safe(SDK_JS),
        code = script_safe(&c),
    );
    let mut h = HeaderMap::new();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&format!(
            "sandbox allow-scripts; default-src 'none'; script-src 'nonce-{n}'; style-src 'unsafe-inline'; img-src data: blob:; \
             font-src data:; media-src data: blob:; connect-src 'none'; frame-src 'none'; worker-src 'none'; form-action 'none'; \
             base-uri 'none'; object-src 'none'"
        ))
        .expect("ascii"),
    );
    Ok((h, html).into_response())
}

/// Plugin settings by key, for tests and callers that only need the merged view.
#[allow(dead_code)]
pub(crate) fn merged_for(manifest: &Value, team: &Value, user: &Value) -> HashMap<String, Value> {
    merged(manifest, team, user)
        .as_object()
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Value {
        json!({"key": "arrow", "name": "Arrow", "version": "1.0.0", "permissions": ["tables.read"],
            "surfaces": [{"id": "main", "title": "Motion"}],
            "settings": [{"key": "scale", "type": "number", "min": 0.1, "max": 10, "default": 1},
                         {"key": "mode", "type": "select", "options": ["a", "b"], "default": "a"}]})
    }

    #[test]
    fn a_manifest_is_cleaned_and_checked() {
        let m = clean_manifest(&manifest()).unwrap();
        assert_eq!(m["surfaces"][0]["width"], 360);
        assert_eq!(m["settings"][1]["options"][0]["value"], "a");
        let mut bad = manifest();
        bad["permissions"] = json!(["network"]);
        assert!(clean_manifest(&bad).is_err());
        let mut bad = manifest();
        bad["key"] = json!("Has Space");
        assert!(clean_manifest(&bad).is_err());
        let mut bad = manifest();
        bad["surfaces"] = json!([]);
        assert!(clean_manifest(&bad).is_err());
        let mut bad = manifest();
        bad["settings"][0]["default"] = json!("text");
        assert!(clean_manifest(&bad).is_err());
    }

    #[test]
    fn settings_keep_known_keys_and_types_and_merge_in_order() {
        let m = clean_manifest(&manifest()).unwrap();
        let user = clean_settings(&m, &json!({"scale": 99, "mode": "zzz", "other": 1}));
        assert_eq!(user, json!({"scale": 10.0}));
        let merged = merged_for(&m, &json!({"mode": "b"}), &user);
        assert_eq!(merged["scale"], json!(10.0));
        assert_eq!(merged["mode"], json!("b"));
    }

    #[test]
    fn code_cannot_end_its_script_element() {
        let s = script_safe("var a = '</script><script>alert(1)</script>'; // <!--");
        assert!(!s.contains("</") && !s.contains("<!--"));
    }
}
