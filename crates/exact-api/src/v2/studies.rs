//! Consensus studies: team admins bundle annotations into a study, participants review them blind and give each one a class.
//!
//! Admin (team admins of the study's team, site admins):
//! - `GET /api/v2/studies` -> the studies one administers, with counts
//! - `POST /api/v2/studies/preview` `{team, image_sets, annotation_types?, users?, sample?, merge_experts?, iou_threshold?}` -> how
//!   many annotations and items that selects
//! - `POST /api/v2/studies` `{team, name, description?, classes: [{name, color, type_id?}], context_factor?, min_view_px?, + the selection}`
//!   -> the study (a draft); the annotations are copied into it (geometry and original type), so later edits do not change it.
//!   `merge_experts` (default true) joins the annotations of different users on the same image and frame whose boxes overlap by an
//!   intersection over union of at least `iou_threshold` (default 0.5) into one item, which keeps all of them (`members`); the same
//!   finding is then reviewed once. Annotations of one user are never joined with each other; the type does not matter (experts
//!   disagreeing on the class is what a study is for). Points and lines count with the default size of their type.
//! - `GET` / `PATCH` / `DELETE /api/v2/studies/{id}` (`status`: draft, open, closed; `classes` only while a draft)
//! - `PUT` / `DELETE /api/v2/studies/{id}/participants/{user}` (members of the team)
//! - `GET /api/v2/studies/{id}/votes` -> every answer, per item and participant, and the annotations (expert, type) behind the item
//!
//! Participants (blind: an item is the image, the box around the annotation and the chosen class, nothing about the annotation):
//! - `GET /api/v2/study-runs` -> the open studies one takes part in, with progress
//! - `GET /api/v2/study-runs/{id}` -> classes, context and the answers so far, in the order of this participant
//! - `GET /api/v2/study-runs/{id}/items/{n}`, `PUT .../items/{n}/vote` `{class: key | null}`, `POST .../finish`
//!
//! Every participant sees the items in an order of their own (the seed of their row), so neighbours in the list are not neighbours in
//! the slide, and an answer can be changed as long as the study is open.

use crate::{
    auth::{authenticate, authenticate_account, require_user, AuthKind, Principal},
    compat::engine::db_err,
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode},
    routing::{get, post, put},
    Json, Router,
};
use exact_db::users;
use serde_json::{json, Map, Value};
use sqlx::Row;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v2/studies", get(list).post(create))
        .route("/api/v2/studies/preview", post(preview))
        .route(
            "/api/v2/studies/{id}",
            get(detail).patch(patch).delete(remove),
        )
        .route(
            "/api/v2/studies/{id}/participants/{user}",
            put(participant_put).delete(participant_delete),
        )
        .route("/api/v2/studies/{id}/votes", get(votes))
        .route("/api/v2/study-runs", get(runs))
        .route("/api/v2/study-runs/{id}", get(run))
        .route("/api/v2/study-runs/{id}/items/{n}", get(item))
        .route("/api/v2/study-runs/{id}/items/{n}/vote", put(vote))
        .route("/api/v2/study-runs/{id}/finish", post(finish))
}

const MAX_ITEMS: usize = 50_000;
const MAX_CLASSES: usize = 12;

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError::detail(StatusCode::BAD_REQUEST, msg.into())
}
fn not_found() -> ApiError {
    ApiError::not_found("Not found.")
}

fn body_object(v: Value) -> ApiResult<Map<String, Value>> {
    match v {
        Value::Object(m) => Ok(m),
        _ => Err(bad("Expected a JSON object.")),
    }
}

fn ids(d: &Map<String, Value>, key: &str) -> ApiResult<Vec<i64>> {
    match d.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                v.as_i64()
                    .ok_or_else(|| bad(format!("{key}: ids expected.")))
            })
            .collect(),
        Some(_) => Err(bad(format!("{key}: a list of ids expected."))),
    }
}

/// Intersection over union of two boxes `(x0, y0, x1, y1)`.
pub(crate) fn iou(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> f64 {
    let w = (a.2.min(b.2) - a.0.max(b.0)).max(0.0);
    let h = (a.3.min(b.3) - a.1.max(b.1)).max(0.0);
    let inter = w * h;
    let union = (a.2 - a.0) * (a.3 - a.1) + (b.2 - b.0) * (b.3 - b.1) - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// A box with no extent (a point, a straight line along an axis) is given the default size of its annotation type, centred.
fn match_box(b: (f64, f64, f64, f64), dw: f64, dh: f64) -> (f64, f64, f64, f64) {
    let grow = |lo: f64, hi: f64, d: f64| {
        if hi - lo < 1.0 {
            let c = (lo + hi) / 2.0;
            (c - d / 2.0, c + d / 2.0)
        } else {
            (lo, hi)
        }
    };
    let (x0, x1) = grow(b.0, b.2, if dw >= 1.0 { dw } else { 50.0 });
    let (y0, y1) = grow(b.1, b.3, if dh >= 1.0 { dh } else { 50.0 });
    (x0, y0, x1, y1)
}

/// Joins the annotations of different experts that mark the same thing: on the same image and frame, two annotations of different
/// users belong together when the intersection over union of their boxes reaches `threshold`. An annotation joins the cluster it
/// overlaps most (compared with the first annotation of the cluster); one user's annotations are never joined with each other.
/// The order of the items is the order of their first annotations.
fn join_experts(picked: Vec<Picked>, threshold: f64) -> Vec<Picked> {
    use std::collections::HashMap;
    let mut out: Vec<Picked> = Vec::new();
    // (image, frame) -> indices into `out`
    let mut by_place: HashMap<(i64, Option<i32>), Vec<usize>> = HashMap::new();
    let mut anon = 0i64;
    for p in picked {
        // an annotation without a user counts as an expert of its own
        let user = p.user.unwrap_or_else(|| {
            anon -= 1;
            anon
        });
        let best = by_place
            .get(&(p.image, p.frame))
            .into_iter()
            .flatten()
            .copied()
            .filter(|&i| {
                !out[i]
                    .members
                    .iter()
                    .any(|m| m.user.unwrap_or(i64::MIN) == user)
            })
            .map(|i| (i, iou(out[i].match_box, p.match_box)))
            .filter(|(_, v)| *v >= threshold)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((i, _)) => {
                let o = &mut out[i];
                o.bbox = (
                    o.bbox.0.min(p.bbox.0),
                    o.bbox.1.min(p.bbox.1),
                    o.bbox.2.max(p.bbox.2),
                    o.bbox.3.max(p.bbox.3),
                );
                o.members.extend(p.members);
            }
            None => {
                by_place
                    .entry((p.image, p.frame))
                    .or_default()
                    .push(out.len());
                out.push(p);
            }
        }
    }
    out
}

/// The box around an annotation: the extremes of its `x1, x2, ...` and `y1, y2, ...` coordinates.
pub(crate) fn bbox(vector: &Value) -> Option<(f64, f64, f64, f64)> {
    let o = vector.as_object()?;
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for (k, v) in o {
        let Some(n) = v.as_f64() else { continue };
        let (axis, rest) = k.split_at(1.min(k.len()));
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        match axis {
            "x" => xs.push(n),
            "y" => ys.push(n),
            _ => {}
        }
    }
    if xs.is_empty() || ys.is_empty() {
        return None;
    }
    let fold = |v: &[f64]| {
        v.iter()
            .fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)))
    };
    let ((x0, x1), (y0, y1)) = (fold(&xs), fold(&ys));
    Some((x0, y0, x1, y1))
}

async fn study_row(s: &AppState, id: i64) -> ApiResult<sqlx::postgres::PgRow> {
    sqlx::query("SELECT id, team_id, name, description, classes, context_factor, min_view_px, status, selection, created_at FROM exact_rust_study WHERE id = $1")
        .bind(id)
        .fetch_optional(&s.pool)
        .await
        .map_err(db_err)?
        .ok_or_else(not_found)
}

/// Site admins and the admins of the team.
async fn may_administer(s: &AppState, p: &Principal, team: i64) -> ApiResult<bool> {
    if users::is_site_admin(&s.pool, p.user.id).await? {
        return Ok(true);
    }
    Ok(users::admin_team_ids(&s.pool, p.user.id)
        .await?
        .contains(&team))
}

async fn admin_of(s: &AppState, p: &Principal, id: i64) -> ApiResult<sqlx::postgres::PgRow> {
    let row = study_row(s, id).await?;
    if !may_administer(s, p, row.get(1)).await? {
        return Err(not_found());
    }
    Ok(row)
}

fn not_impersonating(p: &Principal) -> ApiResult<()> {
    if matches!(
        p.kind,
        AuthKind::Session {
            impersonator: Some(_),
            ..
        }
    ) {
        return Err(ApiError::detail(
            StatusCode::FORBIDDEN,
            "Not available while impersonating.",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------
// selection
// ---------------------------------------------------------------------------------------------------------

struct Picked {
    id: i64,
    image: i64,
    type_id: i64,
    user: Option<i64>,
    vector_type: i32,
    vector: Value,
    frame: Option<i32>,
    bbox: (f64, f64, f64, f64),
    /// the box used to match annotations of different experts (a point or a line gets the default size of its type)
    match_box: (f64, f64, f64, f64),
    /// the annotations this item stands for: itself, and (when experts are joined) those of other experts that match it
    members: Vec<Member>,
}

#[derive(Clone)]
struct Member {
    annotation: i64,
    user: Option<i64>,
    type_id: i64,
}

struct Selection {
    picked: Vec<Picked>,
    /// annotations before experts were joined
    annotations: usize,
    /// items that stand for the annotations of more than one expert
    matched: usize,
    /// items before a random sample was taken
    items: usize,
    /// experts (users) whose annotations are among the selected ones
    experts: usize,
    /// without a box (segmentations, empty vectors): not part of a study
    skipped: usize,
    by_type: Vec<(i64, String, String, usize)>,
}

async fn select(s: &AppState, team: i64, d: &Map<String, Value>) -> ApiResult<Selection> {
    let sets = ids(d, "image_sets")?;
    if sets.is_empty() {
        return Err(bad("Choose at least one image set."));
    }
    let own: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM images_imageset WHERE id = ANY($1) AND team_id = $2",
    )
    .bind(&sets)
    .bind(team)
    .fetch_one(&s.pool)
    .await
    .map_err(db_err)?;
    if own != sets.len() as i64 {
        return Err(bad("The image sets have to belong to the team."));
    }
    let types = ids(d, "annotation_types")?;
    let creators = ids(d, "users")?;
    let sample = d.get("sample").and_then(Value::as_u64).map(|n| n as usize);
    let (merge, threshold) = merge_params(d)?;
    let rows = sqlx::query(
        "SELECT a.id, a.image_id, a.annotation_type_id, a.user_id, t.vector_type, a.vector, t.name, t.color_code,
                coalesce(t.default_width, 0)::float8, coalesce(t.default_height, 0)::float8
         FROM annotations_annotation a
         JOIN images_image i ON i.id = a.image_id
         JOIN annotations_annotationtype t ON t.id = a.annotation_type_id
         WHERE NOT a.deleted AND i.image_set_id = ANY($1)
           AND (cardinality($2::bigint[]) = 0 OR a.annotation_type_id = ANY($2))
           AND (cardinality($3::bigint[]) = 0 OR a.user_id = ANY($3))
         ORDER BY md5(a.id::text || $4), a.id",
    )
    .bind(&sets)
    .bind(&types)
    .bind(&creators)
    .bind(d.get("seed").and_then(Value::as_str).unwrap_or("study"))
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    let mut picked = Vec::new();
    let mut skipped = 0;
    let mut names: Vec<(i64, String, String, usize)> = Vec::new();
    for r in rows {
        let vector: Option<Value> = r.get(5);
        let vt: i32 = r.get(4);
        let b = vector.as_ref().filter(|_| vt != 8).and_then(bbox);
        let Some(b) = b else {
            skipped += 1;
            continue;
        };
        let type_id: i64 = r.get(2);
        match names.iter_mut().find(|n| n.0 == type_id) {
            Some(n) => n.3 += 1,
            None => names.push((type_id, r.get(6), r.get(7), 1)),
        }
        let vector = vector.unwrap_or(Value::Null);
        let frame = vector
            .get("frame")
            .and_then(Value::as_i64)
            .map(|f| f as i32);
        let (id, user): (i64, Option<i64>) = (r.get(0), r.get(3));
        picked.push(Picked {
            id,
            image: r.get(1),
            type_id,
            user,
            vector_type: vt,
            vector,
            frame,
            bbox: b,
            match_box: match_box(b, r.get(8), r.get(9)),
            members: vec![Member {
                annotation: id,
                user,
                type_id,
            }],
        });
    }
    let annotations = picked.len();
    let experts = picked
        .iter()
        .filter_map(|p| p.user)
        .collect::<std::collections::HashSet<_>>()
        .len();
    if merge {
        picked = join_experts(picked, threshold);
    }
    let matched = picked.iter().filter(|p| p.members.len() > 1).count();
    let items = picked.len();
    if let Some(n) = sample {
        picked.truncate(n);
    }
    if picked.len() > MAX_ITEMS {
        return Err(bad(format!(
            "At most {MAX_ITEMS} annotations per study: narrow the selection or take a sample."
        )));
    }
    Ok(Selection {
        picked,
        annotations,
        matched,
        items,
        experts,
        skipped,
        by_type: names,
    })
}

/// `merge_experts` (default on) and `iou_threshold` (default 0.5, above 0 up to 1).
fn merge_params(d: &Map<String, Value>) -> ApiResult<(bool, f64)> {
    let merge = match d.get("merge_experts") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad("merge_experts: true or false.")),
    };
    let t = match d.get("iou_threshold") {
        None | Some(Value::Null) => 0.5,
        Some(v) => v
            .as_f64()
            .filter(|t| *t > 0.0 && *t <= 1.0)
            .ok_or_else(|| bad("iou_threshold: above 0 and up to 1."))?,
    };
    Ok((merge, t))
}

async fn preview(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::POST).await?)?;
    let d = body_object(body)?;
    let team = d
        .get("team")
        .and_then(Value::as_i64)
        .ok_or_else(|| bad("team is required."))?;
    if !may_administer(&s, &p, team).await? {
        return Err(ApiError::detail(
            StatusCode::FORBIDDEN,
            "Only team admins can prepare a study.",
        ));
    }
    let sel = select(&s, team, &d).await?;
    // the list of types to choose from does not depend on the choice
    let all_types = if ["annotation_types", "users"]
        .iter()
        .any(|k| d.get(*k).is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty())))
    {
        let mut all = d.clone();
        all.remove("annotation_types");
        all.remove("users");
        all.remove("sample");
        select(&s, team, &all).await?.by_type
    } else {
        sel.by_type.clone()
    };
    Ok(Json(json!({
        "count": sel.picked.len(), "skipped": sel.skipped,
        "annotations": sel.annotations, "experts": sel.experts, "matched": sel.matched, "items": sel.items,
        "by_type": all_types.iter().map(|(id, name, color, n)| json!({"id": id, "name": name, "color": color, "count": n})).collect::<Vec<_>>(),
    })))
}

// ---------------------------------------------------------------------------------------------------------
// admin
// ---------------------------------------------------------------------------------------------------------

fn clean_classes(v: Option<&Value>) -> ApiResult<Value> {
    let a = v
        .and_then(Value::as_array)
        .ok_or_else(|| bad("classes: a list is required."))?;
    if !(2..=MAX_CLASSES).contains(&a.len()) {
        return Err(bad(format!(
            "Between 2 and {MAX_CLASSES} classes are needed."
        )));
    }
    let mut out = Vec::new();
    for (i, c) in a.iter().enumerate() {
        let name = c.get("name").and_then(Value::as_str).unwrap_or("").trim();
        if name.is_empty() || name.chars().count() > 60 {
            return Err(bad("Every class needs a name of up to 60 characters."));
        }
        let color = c.get("color").and_then(Value::as_str).unwrap_or("#888888");
        let color = if color.len() == 7
            && color.starts_with('#')
            && color[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            color
        } else {
            "#888888"
        };
        out.push(json!({"key": format!("c{}", i + 1), "name": name, "color": color, "type_id": c.get("type_id").and_then(Value::as_i64)}));
    }
    Ok(Value::Array(out))
}

fn context(d: &Map<String, Value>) -> ApiResult<(Option<f64>, Option<i32>)> {
    let f = match d.get("context_factor") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_f64()
                .filter(|f| (1.2..=50.0).contains(f))
                .ok_or_else(|| bad("context_factor: between 1.2 and 50."))?,
        ),
    };
    let m = match d.get("min_view_px") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .filter(|m| (16..=20_000).contains(m))
                .ok_or_else(|| bad("min_view_px: between 16 and 20000."))? as i32,
        ),
    };
    Ok((f, m))
}

async fn create(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let p = require_user(authenticate(&s, &headers, &Method::POST).await?)?;
    let d = body_object(body)?;
    let team = d
        .get("team")
        .and_then(Value::as_i64)
        .ok_or_else(|| bad("team is required."))?;
    if !may_administer(&s, &p, team).await? {
        return Err(ApiError::detail(
            StatusCode::FORBIDDEN,
            "Only team admins can prepare a study.",
        ));
    }
    let name = d
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.chars().count() <= 120)
        .ok_or_else(|| bad("A name of up to 120 characters is required."))?
        .to_string();
    let description = d
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let classes = clean_classes(d.get("classes"))?;
    let (factor, min_px) = context(&d)?;
    let (merge, threshold) = merge_params(&d)?;
    let sel = select(&s, team, &d).await?;
    if sel.picked.is_empty() {
        return Err(bad("The selection contains no annotation."));
    }
    let selection = json!({
        "image_sets": d.get("image_sets"), "annotation_types": d.get("annotation_types"),
        "users": d.get("users"), "sample": d.get("sample"), "skipped": sel.skipped,
        "merge_experts": merge, "iou_threshold": threshold,
        "annotations": sel.annotations, "experts": sel.experts, "matched": sel.matched,
    });
    let mut tx = s.pool.begin().await.map_err(db_err)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO exact_rust_study (team_id, name, description, classes, context_factor, min_view_px, selection, creator_id)
         VALUES ($1, $2, $3, $4, COALESCE($5, 4), COALESCE($6, 200), $7, $8) RETURNING id",
    )
    .bind(team)
    .bind(&name)
    .bind(&description)
    .bind(&classes)
    .bind(factor)
    .bind(min_px)
    .bind(&selection)
    .bind(p.user.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    for chunk in sel.picked.chunks(2000) {
        sqlx::query(
            "INSERT INTO exact_rust_study_item (study_id, annotation_id, image_id, frame, original_type_id, original_user_id, vector_type, vector, x_min, y_min, x_max, y_max, members)
             SELECT $1, u.a, u.i, u.f, u.t, u.u, u.vt, u.v, u.x0, u.y0, u.x1, u.y1, u.m
             FROM unnest($2::bigint[], $3::bigint[], $4::int[], $5::bigint[], $6::bigint[], $7::int[], $8::jsonb[], $9::float8[], $10::float8[], $11::float8[], $12::float8[], $13::jsonb[])
                  AS u(a, i, f, t, u, vt, v, x0, y0, x1, y1, m)",
        )
        .bind(id)
        .bind(chunk.iter().map(|c| c.id).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.image).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.frame).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.type_id).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.user).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.vector_type).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.vector.clone()).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.bbox.0).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.bbox.1).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.bbox.2).collect::<Vec<_>>())
        .bind(chunk.iter().map(|c| c.bbox.3).collect::<Vec<_>>())
        .bind(
            chunk
                .iter()
                .map(|c| {
                    Value::Array(
                        c.members
                            .iter()
                            .map(|m| json!({"annotation": m.annotation, "user": m.user, "type": m.type_id}))
                            .collect(),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    }
    tx.commit().await.map_err(db_err)?;
    tracing::info!(
        by = p.user.id,
        study = id,
        items = sel.picked.len(),
        "study created"
    );
    Ok((StatusCode::CREATED, Json(detail_json(&s, id).await?)))
}

async fn detail_json(s: &AppState, id: i64) -> ApiResult<Value> {
    let r = study_row(s, id).await?;
    let team: i64 = r.get(1);
    let team_name: Option<String> = sqlx::query_scalar("SELECT name FROM users_team WHERE id = $1")
        .bind(team)
        .fetch_optional(&s.pool)
        .await
        .map_err(db_err)?;
    let items: i64 =
        sqlx::query_scalar("SELECT count(*) FROM exact_rust_study_item WHERE study_id = $1")
            .bind(id)
            .fetch_one(&s.pool)
            .await
            .map_err(db_err)?;
    let merged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM exact_rust_study_item WHERE study_id = $1 AND jsonb_array_length(members) > 1",
    )
    .bind(id)
    .fetch_one(&s.pool)
    .await
    .map_err(db_err)?;
    let by_type = sqlx::query(
        "SELECT i.original_type_id, coalesce(t.name, '?'), count(*) FROM exact_rust_study_item i
         LEFT JOIN annotations_annotationtype t ON t.id = i.original_type_id WHERE i.study_id = $1 GROUP BY 1, 2 ORDER BY 1",
    )
    .bind(id)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    let parts = sqlx::query(
        "SELECT p.user_id, u.username, p.finished_at, (SELECT count(*) FROM exact_rust_study_vote v JOIN exact_rust_study_item i ON i.id = v.item_id
                                                       WHERE i.study_id = p.study_id AND v.user_id = p.user_id)
         FROM exact_rust_study_participant p JOIN users_user u ON u.id = p.user_id WHERE p.study_id = $1 ORDER BY u.username",
    )
    .bind(id)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(json!({
        "id": id, "team": team, "team_name": team_name, "name": r.get::<String, _>(2), "description": r.get::<String, _>(3),
        "classes": r.get::<Value, _>(4), "context_factor": r.get::<f64, _>(5), "min_view_px": r.get::<i32, _>(6),
        "status": r.get::<String, _>(7), "selection": r.get::<Value, _>(8),
        "created_at": r.get::<chrono::DateTime<chrono::Utc>, _>(9), "items": items, "merged_items": merged,
        "by_type": by_type.iter().map(|t| json!({"id": t.get::<Option<i64>, _>(0), "name": t.get::<String, _>(1), "count": t.get::<i64, _>(2)})).collect::<Vec<_>>(),
        "participants": parts.iter().map(|t| json!({"user": t.get::<i64, _>(0), "username": t.get::<String, _>(1),
            "finished_at": t.get::<Option<chrono::DateTime<chrono::Utc>>, _>(2), "answered": t.get::<i64, _>(3)})).collect::<Vec<_>>(),
    }))
}

async fn list(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    let site = users::is_site_admin(&s.pool, p.user.id).await?;
    let teams = users::admin_team_ids(&s.pool, p.user.id).await?;
    let rows = sqlx::query(
        "SELECT st.id, st.name, st.team_id, t.name, st.status, st.created_at,
                (SELECT count(*) FROM exact_rust_study_item WHERE study_id = st.id),
                (SELECT count(*) FROM exact_rust_study_participant WHERE study_id = st.id),
                (SELECT count(*) FROM exact_rust_study_participant WHERE study_id = st.id AND finished_at IS NOT NULL)
         FROM exact_rust_study st JOIN users_team t ON t.id = st.team_id
         WHERE $1 OR st.team_id = ANY($2) ORDER BY st.id DESC",
    )
    .bind(site)
    .bind(&teams)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(Json(Value::Array(
        rows.iter()
            .map(|r| {
                json!({"id": r.get::<i64, _>(0), "name": r.get::<String, _>(1), "team": r.get::<i64, _>(2), "team_name": r.get::<String, _>(3),
                       "status": r.get::<String, _>(4), "created_at": r.get::<chrono::DateTime<chrono::Utc>, _>(5),
                       "items": r.get::<i64, _>(6), "participants": r.get::<i64, _>(7), "finished": r.get::<i64, _>(8)})
            })
            .collect(),
    )))
}

async fn detail(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    admin_of(&s, &p, id).await?;
    Ok(Json(detail_json(&s, id).await?))
}

async fn patch(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::PATCH).await?)?;
    let row = admin_of(&s, &p, id).await?;
    let d = body_object(body)?;
    let status: String = row.get(7);
    let (factor, min_px) = context(&d)?;
    let name = match d.get("name") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .map(str::trim)
                .filter(|n| !n.is_empty() && n.chars().count() <= 120)
                .ok_or_else(|| bad("A name of up to 120 characters is required."))?
                .to_string(),
        ),
    };
    let description = d.get("description").and_then(Value::as_str);
    let classes = match d.get("classes") {
        None => None,
        Some(c) => {
            if status != "draft" {
                return Err(bad(
                    "The classes can only be changed while the study is a draft.",
                ));
            }
            Some(clean_classes(Some(c))?)
        }
    };
    let votes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM exact_rust_study_vote v JOIN exact_rust_study_item i ON i.id = v.item_id WHERE i.study_id = $1",
    )
    .bind(id)
    .fetch_one(&s.pool)
    .await
    .map_err(db_err)?;
    let new_status = match d.get("status").and_then(Value::as_str) {
        None => None,
        Some(t @ ("draft" | "open" | "closed")) => Some(t.to_string()),
        Some(_) => return Err(bad("status: draft, open or closed.")),
    };
    if let Some(t) = &new_status {
        if t == "open" && status == "draft" {
            let n: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM exact_rust_study_participant WHERE study_id = $1",
            )
            .bind(id)
            .fetch_one(&s.pool)
            .await
            .map_err(db_err)?;
            if n == 0 {
                return Err(bad(
                    "Add at least one participant before opening the study.",
                ));
            }
        }
        if t == "draft" && votes > 0 {
            return Err(bad("A study with answers cannot go back to a draft."));
        }
    }
    sqlx::query(
        "UPDATE exact_rust_study SET name = COALESCE($2, name), description = COALESCE($3, description), classes = COALESCE($4, classes),
                context_factor = COALESCE($5, context_factor), min_view_px = COALESCE($6, min_view_px), status = COALESCE($7, status) WHERE id = $1",
    )
    .bind(id)
    .bind(name)
    .bind(description)
    .bind(classes)
    .bind(factor)
    .bind(min_px)
    .bind(new_status)
    .execute(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(Json(detail_json(&s, id).await?))
}

async fn remove(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let p = require_user(authenticate(&s, &headers, &Method::DELETE).await?)?;
    admin_of(&s, &p, id).await?;
    sqlx::query("DELETE FROM exact_rust_study WHERE id = $1")
        .bind(id)
        .execute(&s.pool)
        .await
        .map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn participant_put(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((id, user)): Path<(i64, i64)>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let p = require_user(authenticate(&s, &headers, &Method::PUT).await?)?;
    let row = admin_of(&s, &p, id).await?;
    let team: i64 = row.get(1);
    let member: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users_teammembership WHERE team_id = $1 AND user_id = $2)",
    )
    .bind(team)
    .bind(user)
    .fetch_one(&s.pool)
    .await
    .map_err(db_err)?;
    if !member {
        return Err(bad("Participants have to be members of the team."));
    }
    let n = sqlx::query(
        "INSERT INTO exact_rust_study_participant (study_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(user)
    .execute(&s.pool)
    .await
    .map_err(db_err)?
    .rows_affected();
    Ok((
        if n > 0 {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({"study": id, "user": user})),
    ))
}

async fn participant_delete(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((id, user)): Path<(i64, i64)>,
) -> ApiResult<StatusCode> {
    let p = require_user(authenticate(&s, &headers, &Method::DELETE).await?)?;
    admin_of(&s, &p, id).await?;
    let mut tx = s.pool.begin().await.map_err(db_err)?;
    sqlx::query(
        "DELETE FROM exact_rust_study_vote v USING exact_rust_study_item i WHERE v.item_id = i.id AND i.study_id = $1 AND v.user_id = $2",
    )
    .bind(id)
    .bind(user)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    sqlx::query("DELETE FROM exact_rust_study_participant WHERE study_id = $1 AND user_id = $2")
        .bind(id)
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn votes(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    let row = admin_of(&s, &p, id).await?;
    let items = sqlx::query(
        "SELECT i.id, i.annotation_id, i.image_id, i.original_type_id, coalesce(t.name, ''),
                (SELECT coalesce(jsonb_object_agg(u.username, v.class_key), '{}'::jsonb) FROM exact_rust_study_vote v JOIN users_user u ON u.id = v.user_id WHERE v.item_id = i.id),
                (SELECT coalesce(jsonb_agg(m || jsonb_build_object('username', mu.username, 'type_name', mt.name) ORDER BY ord), '[]'::jsonb)
                   FROM jsonb_array_elements(i.members) WITH ORDINALITY AS e(m, ord)
                   LEFT JOIN users_user mu ON mu.id = (m->>'user')::bigint
                   LEFT JOIN annotations_annotationtype mt ON mt.id = (m->>'type')::bigint)
         FROM exact_rust_study_item i LEFT JOIN annotations_annotationtype t ON t.id = i.original_type_id WHERE i.study_id = $1 ORDER BY i.id",
    )
    .bind(id)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(Json(json!({
        "classes": row.get::<Value, _>(4),
        "items": items.iter().map(|r| json!({"item": r.get::<i64, _>(0), "annotation": r.get::<Option<i64>, _>(1), "image": r.get::<i64, _>(2),
            "original_type": r.get::<Option<i64>, _>(3), "original_type_name": r.get::<String, _>(4), "votes": r.get::<Value, _>(5), "annotations": r.get::<Value, _>(6)})).collect::<Vec<_>>(),
    })))
}

// ---------------------------------------------------------------------------------------------------------
// participants
// ---------------------------------------------------------------------------------------------------------

struct Run {
    status: String,
    seed: i64,
    finished: bool,
    row: sqlx::postgres::PgRow,
}

async fn my_run(s: &AppState, p: &Principal, id: i64) -> ApiResult<Run> {
    let row = study_row(s, id).await?;
    let part: Option<(i64, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
        "SELECT seed, finished_at FROM exact_rust_study_participant WHERE study_id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(p.user.id)
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?;
    let (seed, fin) = part.ok_or_else(not_found)?;
    let status: String = row.get(7);
    if status == "draft" {
        return Err(not_found());
    }
    Ok(Run {
        status,
        seed,
        finished: fin.is_some(),
        row,
    })
}

async fn runs(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate_account(&s, &headers, &Method::GET).await?)?;
    let rows = sqlx::query(
        "SELECT st.id, st.name, st.description, pa.finished_at,
                (SELECT count(*) FROM exact_rust_study_item WHERE study_id = st.id),
                (SELECT count(*) FROM exact_rust_study_vote v JOIN exact_rust_study_item i ON i.id = v.item_id WHERE i.study_id = st.id AND v.user_id = pa.user_id)
         FROM exact_rust_study st JOIN exact_rust_study_participant pa ON pa.study_id = st.id
         WHERE pa.user_id = $1 AND st.status = 'open' ORDER BY st.id DESC",
    )
    .bind(p.user.id)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(Json(Value::Array(
        rows.iter()
            .map(|r| {
                json!({"id": r.get::<i64, _>(0), "name": r.get::<String, _>(1), "description": r.get::<String, _>(2),
                       "finished": r.get::<Option<chrono::DateTime<chrono::Utc>>, _>(3).is_some(),
                       "total": r.get::<i64, _>(4), "answered": r.get::<i64, _>(5)})
            })
            .collect(),
    )))
}

async fn run(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate_account(&s, &headers, &Method::GET).await?)?;
    let r = my_run(&s, &p, id).await?;
    let rows = sqlx::query(
        "SELECT v.class_key FROM exact_rust_study_item i
         LEFT JOIN exact_rust_study_vote v ON v.item_id = i.id AND v.user_id = $2
         WHERE i.study_id = $1 ORDER BY md5(i.id::text || $3::text), i.id",
    )
    .bind(id)
    .bind(p.user.id)
    .bind(r.seed)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    let answers: Vec<Option<String>> = rows.iter().map(|x| x.get(0)).collect();
    Ok(Json(json!({
        "id": id, "name": r.row.get::<String, _>(2), "description": r.row.get::<String, _>(3), "classes": r.row.get::<Value, _>(4),
        "context_factor": r.row.get::<f64, _>(5), "min_view_px": r.row.get::<i32, _>(6),
        "status": r.status, "finished": r.finished, "total": answers.len(), "answers": answers,
    })))
}

async fn item(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((id, n)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate_account(&s, &headers, &Method::GET).await?)?;
    let r = my_run(&s, &p, id).await?;
    let row = sqlx::query(
        "SELECT i.id, i.image_id, i.frame, i.vector_type, i.x_min, i.y_min, i.x_max, i.y_max, im.width, im.height, im.mpp, v.class_key
         FROM exact_rust_study_item i JOIN images_image im ON im.id = i.image_id
         LEFT JOIN exact_rust_study_vote v ON v.item_id = i.id AND v.user_id = $2
         WHERE i.study_id = $1 ORDER BY md5(i.id::text || $3::text), i.id OFFSET $4 LIMIT 1",
    )
    .bind(id)
    .bind(p.user.id)
    .bind(r.seed)
    .bind(n.max(0))
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?
    .ok_or_else(not_found)?;
    // nothing about the annotation but where it is: no class, no author, no id
    Ok(Json(json!({
        "n": n, "image": row.get::<i64, _>(1), "frame": row.get::<Option<i32>, _>(2).map(|f| (f - 1).max(0)),
        "point": row.get::<i32, _>(3) == 4,
        "box": {"x_min": row.get::<f64, _>(4), "y_min": row.get::<f64, _>(5), "x_max": row.get::<f64, _>(6), "y_max": row.get::<f64, _>(7)},
        "width": row.get::<i32, _>(8), "height": row.get::<i32, _>(9), "mpp": row.get::<f64, _>(10),
        "class": row.get::<Option<String>, _>(11),
    })))
}

async fn vote(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((id, n)): Path<(i64, i64)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate_account(&s, &headers, &Method::PUT).await?)?;
    not_impersonating(&p)?;
    let r = my_run(&s, &p, id).await?;
    if r.status != "open" {
        return Err(ApiError::detail(
            StatusCode::CONFLICT,
            "The study is closed.",
        ));
    }
    let class = match body.get("class") {
        None | Some(Value::Null) => None,
        Some(Value::String(k)) => {
            let known = r.row.get::<Value, _>(4).as_array().is_some_and(|a| {
                a.iter()
                    .any(|c| c.get("key").and_then(Value::as_str) == Some(k))
            });
            if !known {
                return Err(bad("Unknown class."));
            }
            Some(k.clone())
        }
        Some(_) => return Err(bad("class: a key or null.")),
    };
    let item: i64 = sqlx::query_scalar(
        "SELECT i.id FROM exact_rust_study_item i WHERE i.study_id = $1 ORDER BY md5(i.id::text || $2::text), i.id OFFSET $3 LIMIT 1",
    )
    .bind(id)
    .bind(r.seed)
    .bind(n.max(0))
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?
    .ok_or_else(not_found)?;
    match &class {
        Some(k) => {
            sqlx::query(
                "INSERT INTO exact_rust_study_vote (item_id, user_id, class_key) VALUES ($1, $2, $3)
                 ON CONFLICT (item_id, user_id) DO UPDATE SET class_key = EXCLUDED.class_key, answered_at = now()",
            )
            .bind(item)
            .bind(p.user.id)
            .bind(k)
            .execute(&s.pool)
            .await
            .map_err(db_err)?;
        }
        None => {
            sqlx::query("DELETE FROM exact_rust_study_vote WHERE item_id = $1 AND user_id = $2")
                .bind(item)
                .bind(p.user.id)
                .execute(&s.pool)
                .await
                .map_err(db_err)?;
        }
    }
    Ok(Json(json!({"n": n, "class": class})))
}

async fn finish(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate_account(&s, &headers, &Method::POST).await?)?;
    not_impersonating(&p)?;
    let r = my_run(&s, &p, id).await?;
    if r.status != "open" {
        return Err(ApiError::detail(
            StatusCode::CONFLICT,
            "The study is closed.",
        ));
    }
    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM exact_rust_study_item i WHERE i.study_id = $1
         AND NOT EXISTS (SELECT 1 FROM exact_rust_study_vote v WHERE v.item_id = i.id AND v.user_id = $2)",
    )
    .bind(id)
    .bind(p.user.id)
    .fetch_one(&s.pool)
    .await
    .map_err(db_err)?;
    sqlx::query("UPDATE exact_rust_study_participant SET finished_at = now() WHERE study_id = $1 AND user_id = $2")
        .bind(id)
        .bind(p.user.id)
        .execute(&s.pool)
        .await
        .map_err(db_err)?;
    Ok(Json(json!({"finished": true, "unanswered": open})))
}

#[cfg(test)]
mod tests {
    use super::bbox;
    use serde_json::json;

    #[test]
    fn the_box_of_a_polygon_a_box_and_a_point() {
        assert_eq!(
            bbox(&json!({"x1": 10, "y1": 20, "x2": 30, "y2": 5, "x3": 12, "y3": 40, "frame": 2})),
            Some((10.0, 5.0, 30.0, 40.0))
        );
        assert_eq!(bbox(&json!({"x1": 7, "y1": 9})), Some((7.0, 9.0, 7.0, 9.0)));
        assert_eq!(bbox(&json!({"frame": 1})), None);
        assert_eq!(bbox(&json!(null)), None);
        assert_eq!(bbox(&json!({"x1": 1})), None);
    }

    use super::{iou, join_experts, match_box, Member, Picked};

    fn pick(id: i64, user: i64, image: i64, b: (f64, f64, f64, f64)) -> Picked {
        Picked {
            id,
            image,
            type_id: 1,
            user: Some(user),
            vector_type: 1,
            vector: json!(null),
            frame: None,
            bbox: b,
            match_box: b,
            members: vec![Member { annotation: id, user: Some(user), type_id: 1 }],
        }
    }

    #[test]
    fn intersection_over_union() {
        assert_eq!(iou((0.0, 0.0, 10.0, 10.0), (0.0, 0.0, 10.0, 10.0)), 1.0);
        assert_eq!(iou((0.0, 0.0, 10.0, 10.0), (20.0, 0.0, 30.0, 10.0)), 0.0);
        // half of the width shared: 50 / 150
        assert!((iou((0.0, 0.0, 10.0, 10.0), (5.0, 0.0, 15.0, 10.0)) - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(iou((1.0, 1.0, 1.0, 1.0), (1.0, 1.0, 1.0, 1.0)), 0.0);
        // a point gets the default size of its type
        assert_eq!(match_box((10.0, 10.0, 10.0, 10.0), 50.0, 50.0), (-15.0, -15.0, 35.0, 35.0));
    }

    #[test]
    fn experts_are_joined_by_overlap_and_never_with_themselves() {
        let picked = vec![
            pick(1, 10, 5, (0.0, 0.0, 100.0, 100.0)),
            pick(2, 11, 5, (10.0, 0.0, 110.0, 100.0)), // ~0.82 with 1: joins
            pick(3, 12, 5, (300.0, 300.0, 400.0, 400.0)), // elsewhere: alone
            pick(4, 10, 5, (5.0, 0.0, 105.0, 100.0)), // user 10 again: never joins its own cluster
            pick(5, 11, 6, (0.0, 0.0, 100.0, 100.0)), // other image: alone
        ];
        let out = join_experts(picked, 0.5);
        let ids: Vec<Vec<i64>> = out.iter().map(|p| p.members.iter().map(|m| m.annotation).collect()).collect();
        assert_eq!(ids, vec![vec![1, 2], vec![3], vec![4], vec![5]]);
        assert_eq!(out[0].bbox, (0.0, 0.0, 110.0, 100.0), "the item frames all of its annotations");
        // a threshold of 0.9 keeps them apart
        let apart = join_experts(vec![pick(1, 10, 5, (0.0, 0.0, 100.0, 100.0)), pick(2, 11, 5, (10.0, 0.0, 110.0, 100.0))], 0.9);
        assert_eq!(apart.len(), 2);
    }
}
