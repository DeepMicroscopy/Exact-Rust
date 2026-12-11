//! Tables: spreadsheets that belong to an image set (the `tables` app of the old EXACT; the same database tables, so tables made there
//! are served here and the other way round).
//!
//! A table is a CSV text with a header row. Every save is a new version: the newest one holds the whole text (zlib), an older one only
//! the patch that turns the next version back into it (zlib of a JSON list of `{t, i1, i2, r}` that replace the lines `i1..i2` of the newer
//! text by the lines `r`), which is what Django's `difflib` patches look like.
//!
//! - `GET` / `POST /api/v2/image-sets/{id}/tables` (read / annotate permission of the set)
//! - `GET` / `PATCH` / `DELETE /api/v2/tables/{id}`
//! - `PUT /api/v2/tables/{id}/data` `{csv, comment}` -> the new version
//! - `GET /api/v2/tables/{id}/versions`, `GET /api/v2/tables/{id}/versions/{n}` -> the text of an old version
//! - `GET` / `PUT /api/v2/tables/{id}/settings` -> display preferences of the signed-in user (column widths, hidden columns and rows)
//! - `GET /api/v2/tables/{id}/export.csv`, `export.xlsx`
//! - `GET /api/v2/table-refs/resolve?path=` -> the name behind a reference cell (`/images/imageset/N/`, `/annotations/N/`)

use crate::{
    auth::{authenticate, authenticate_account, require_user, Principal},
    compat::{engine::db_err, writes::set_perms},
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use serde_json::{json, Value};
use sqlx::Row;
use std::io::{Read, Write};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v2/image-sets/{id}/tables", get(list).post(create))
        .route(
            "/api/v2/tables/{id}",
            get(detail).patch(patch).delete(remove),
        )
        .route("/api/v2/tables/{id}/data", axum::routing::put(save))
        .route("/api/v2/tables/{id}/versions", get(versions))
        .route("/api/v2/tables/{id}/versions/{n}", get(version_data))
        .route(
            "/api/v2/tables/{id}/settings",
            get(settings_get).put(settings_put),
        )
        .route("/api/v2/tables/{id}/export.csv", get(export_csv))
        .route("/api/v2/tables/{id}/export.xlsx", get(export_xlsx))
        .route("/api/v2/table-refs/resolve", get(resolve))
}

/// A table may hold some millions of cells, not hundreds of megabytes.
const MAX_CSV_BYTES: usize = 64 * 1024 * 1024;

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError::detail(StatusCode::BAD_REQUEST, msg.into())
}
fn not_found() -> ApiError {
    ApiError::not_found("Not found.")
}

// ---------------------------------------------------------------------------------------------------------
// storage: zlib and line patches
// ---------------------------------------------------------------------------------------------------------

fn compress(text: &str) -> Vec<u8> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::new(6));
    e.write_all(text.as_bytes()).expect("memory");
    e.finish().expect("memory")
}

/// The first `max` bytes of the text of a (possibly cut off) zlib stream: enough for a preview without reading a big table.
fn head_text(blob: &[u8], max: usize) -> String {
    let mut buf = vec![0u8; max];
    let mut got = 0;
    let mut d = ZlibDecoder::new(blob);
    while got < max {
        match d.read(&mut buf[got..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    buf.truncate(got);
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if got == max {
        // the last line may be cut off
        if let Some(i) = text.rfind('\n') {
            text.truncate(i + 1);
        }
    }
    text
}

fn decompress(blob: &[u8]) -> ApiResult<String> {
    let mut out = String::new();
    ZlibDecoder::new(blob)
        .read_to_string(&mut out)
        .map_err(|e| {
            ApiError::detail(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Table data is damaged: {e}"),
            )
        })?;
    Ok(out)
}

/// Python's `str.splitlines(keepends=True)`: also `\r`, `\r\n`, `\x0b`, `\x0c`, `\x1c`-`\x1e`, `\x85`, ` ` and ` ` end a line.
pub(crate) fn split_lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let mut end = None;
        match c {
            '\r' => {
                end = Some(if matches!(chars.peek(), Some((_, '\n'))) {
                    chars.next();
                    i + 2
                } else {
                    i + 1
                })
            }
            '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}'
            | '\u{2029}' => end = Some(i + c.len_utf8()),
            _ => {}
        }
        if let Some(e) = end {
            out.push(&text[start..e]);
            start = e;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// The patch that turns `new` into `old`: the lines the two have in common stay, the rest is listed. (The common start and end are
/// cut off first; in between a longest common subsequence is found while that is small enough, otherwise the whole middle is replaced.)
fn make_patch(new: &[&str], old: &[&str]) -> Value {
    let mut pre = 0;
    while pre < new.len() && pre < old.len() && new[pre] == old[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < new.len() - pre
        && suf < old.len() - pre
        && new[new.len() - 1 - suf] == old[old.len() - 1 - suf]
    {
        suf += 1;
    }
    let (n, o) = (&new[pre..new.len() - suf], &old[pre..old.len() - suf]);
    let mut ops: Vec<Value> = Vec::new();
    let mut push = |tag: &str, i1: usize, i2: usize, r: &[&str]| {
        ops.push(json!({"t": tag, "i1": pre + i1, "i2": pre + i2, "r": r}));
    };
    if n.is_empty() && o.is_empty() {
        return Value::Array(ops);
    }
    if n.len().saturating_mul(o.len()) > 16_000_000 {
        push("replace", 0, n.len(), o);
        return Value::Array(ops);
    }
    // lcs[i][j]: length of the common subsequence of n[i..] and o[j..]
    let w = o.len() + 1;
    let mut lcs = vec![0u32; (n.len() + 1) * w];
    for i in (0..n.len()).rev() {
        for j in (0..o.len()).rev() {
            lcs[i * w + j] = if n[i] == o[j] {
                lcs[(i + 1) * w + j + 1] + 1
            } else {
                lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let (mut gi, mut gj) = (0, 0); // start of the open difference
    while i < n.len() || j < o.len() {
        if i < n.len() && j < o.len() && n[i] == o[j] {
            if gi != i || gj != j {
                let tag = if gi == i {
                    "insert"
                } else if gj == j {
                    "delete"
                } else {
                    "replace"
                };
                push(tag, gi, i, &o[gj..j]);
            }
            i += 1;
            j += 1;
            gi = i;
            gj = j;
        } else if j < o.len() && (i == n.len() || lcs[i * w + j + 1] >= lcs[(i + 1) * w + j]) {
            j += 1;
        } else {
            i += 1;
        }
    }
    if gi != i || gj != j {
        let tag = if gi == i {
            "insert"
        } else if gj == j {
            "delete"
        } else {
            "replace"
        };
        push(tag, gi, i, &o[gj..j]);
    }
    Value::Array(ops)
}

fn apply_patch(source: &[String], patch: &Value) -> ApiResult<Vec<String>> {
    let broken = || {
        ApiError::detail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "A table version is damaged.",
        )
    };
    let ops = patch.as_array().ok_or_else(broken)?;
    let mut out: Vec<String> = Vec::new();
    let mut pos = 0usize;
    for op in ops {
        let i1 = op.get("i1").and_then(Value::as_u64).ok_or_else(broken)? as usize;
        let i2 = op.get("i2").and_then(Value::as_u64).ok_or_else(broken)? as usize;
        if i1 < pos || i2 < i1 || i2 > source.len() {
            return Err(broken());
        }
        out.extend(source[pos..i1].iter().cloned());
        for l in op.get("r").and_then(Value::as_array).ok_or_else(broken)? {
            out.push(l.as_str().ok_or_else(broken)?.to_string());
        }
        pos = i2;
    }
    out.extend(source[pos..].iter().cloned());
    Ok(out)
}

/// Rows without the header and the widest row.
pub(crate) fn dimensions(rows: &[Vec<String>]) -> (i32, i32) {
    (
        rows.len().saturating_sub(1) as i32,
        rows.iter().map(Vec::len).max().unwrap_or(0) as i32,
    )
}

/// RFC 4180: quoted fields with doubled quotes and line breaks inside; blank lines are skipped.
pub(crate) fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let (mut row, mut field, mut quoted, mut was_quoted) =
        (Vec::new(), String::new(), false, false);
    let mut chars = text.chars().peekable();
    let flush = |row: &mut Vec<String>,
                 field: &mut String,
                 was_quoted: &mut bool,
                 rows: &mut Vec<Vec<String>>| {
        row.push(std::mem::take(field));
        if row.len() > 1 || !row[0].is_empty() || *was_quoted {
            rows.push(std::mem::take(row));
        } else {
            row.clear();
        }
        *was_quoted = false;
    };
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
        } else {
            match c {
                '"' => {
                    quoted = true;
                    was_quoted = true;
                }
                ',' => row.push(std::mem::take(&mut field)),
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    flush(&mut row, &mut field, &mut was_quoted, &mut rows);
                }
                '\n' => flush(&mut row, &mut field, &mut was_quoted, &mut rows),
                _ => field.push(c),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() || was_quoted {
        flush(&mut row, &mut field, &mut was_quoted, &mut rows);
    }
    rows
}

// ---------------------------------------------------------------------------------------------------------
// access
// ---------------------------------------------------------------------------------------------------------

struct Ds {
    id: i64,
    set: i64,
    name: String,
}

async fn dataset(s: &AppState, id: i64) -> ApiResult<Ds> {
    let r = sqlx::query("SELECT id, image_set_id, name FROM tables_tabledataset WHERE id = $1")
        .bind(id)
        .fetch_optional(&s.pool)
        .await
        .map_err(db_err)?
        .ok_or_else(not_found)?;
    Ok(Ds {
        id: r.get(0),
        set: r.get(1),
        name: r.get(2),
    })
}

/// The table, if the user may read its image set (and with it whether they may change it).
async fn readable(s: &AppState, p: &Principal, id: i64) -> ApiResult<(Ds, bool)> {
    let d = dataset(s, id).await?;
    let pm = set_perms(s, p, d.set).await?;
    if !pm.read {
        return Err(not_found());
    }
    Ok((d, pm.annotate))
}

async fn writable(s: &AppState, p: &Principal, id: i64) -> ApiResult<Ds> {
    let (d, can) = readable(s, p, id).await?;
    if !can {
        return Err(ApiError::detail(
            StatusCode::FORBIDDEN,
            "You may not change the tables of this image set.",
        ));
    }
    Ok(d)
}

async fn current_csv(s: &AppState, id: i64) -> ApiResult<(String, i32)> {
    let r = sqlx::query(
        "SELECT data, version_number FROM tables_tableversion WHERE dataset_id = $1 AND is_current",
    )
    .bind(id)
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?;
    match r {
        Some(r) => {
            let data: Option<Vec<u8>> = r.get(0);
            Ok((
                data.map(|d| decompress(&d))
                    .transpose()?
                    .unwrap_or_default(),
                r.get(1),
            ))
        }
        None => Ok((String::new(), 0)),
    }
}

fn meta(r: &sqlx::postgres::PgRow) -> Value {
    json!({
        "id": r.get::<i64, _>(0), "image_set": r.get::<i64, _>(1), "name": r.get::<String, _>(2), "description": r.get::<String, _>(3),
        "creator": r.get::<Option<i64>, _>(4), "creator_name": r.get::<Option<String>, _>(5),
        "created_at": r.get::<chrono::DateTime<chrono::Utc>, _>(6), "updated_at": r.get::<chrono::DateTime<chrono::Utc>, _>(7),
        "version": r.get::<Option<i32>, _>(8).unwrap_or(0), "rows": r.get::<Option<i32>, _>(9).unwrap_or(0), "cols": r.get::<Option<i32>, _>(10).unwrap_or(0),
    })
}

const META_SQL: &str = "SELECT d.id, d.image_set_id, d.name, d.description, d.creator_id, u.username, d.created_at, d.updated_at,
        v.version_number, v.row_count, v.col_count
    FROM tables_tabledataset d LEFT JOIN users_user u ON u.id = d.creator_id
    LEFT JOIN tables_tableversion v ON v.dataset_id = d.id AND v.is_current";

// ---------------------------------------------------------------------------------------------------------
// list, create, detail
// ---------------------------------------------------------------------------------------------------------

async fn list(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(set): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    let pm = set_perms(&s, &p, set).await?;
    if !pm.read {
        return Err(not_found());
    }
    let rows = sqlx::query(&format!(
        "{META_SQL} WHERE d.image_set_id = $1 ORDER BY d.name, d.id"
    ))
    .bind(set)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    // a few cells of every table for the preview icons (the start of the newest text only)
    let heads = sqlx::query(
        "SELECT dataset_id, substring(data FROM 1 FOR 32768) FROM tables_tableversion WHERE is_current AND data IS NOT NULL
         AND dataset_id IN (SELECT id FROM tables_tabledataset WHERE image_set_id = $1)",
    )
    .bind(set)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    let mut previews: std::collections::HashMap<i64, Value> = std::collections::HashMap::new();
    for h in heads {
        let blob: Option<Vec<u8>> = h.get(1);
        let grid: Vec<Vec<String>> = parse_csv(&head_text(&blob.unwrap_or_default(), 8192))
            .into_iter()
            .take(6)
            .map(|r| {
                r.into_iter()
                    .take(5)
                    .map(|c| c.chars().take(24).collect())
                    .collect()
            })
            .collect();
        previews.insert(h.get(0), json!(grid));
    }
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            let mut m = meta(r);
            m["preview"] = previews
                .get(&r.get::<i64, _>(0))
                .cloned()
                .unwrap_or_else(|| json!([]));
            m
        })
        .collect();
    Ok(Json(json!({"items": items, "can_write": pm.annotate})))
}

async fn create(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(set): Path<i64>,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let p = require_user(authenticate(&s, &headers, &Method::POST).await?)?;
    let pm = set_perms(&s, &p, set).await?;
    if !pm.read {
        return Err(not_found());
    }
    if !pm.annotate {
        return Err(ApiError::detail(
            StatusCode::FORBIDDEN,
            "You may not add tables to this image set.",
        ));
    }
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.chars().count() <= 255)
        .ok_or_else(|| bad("A name of up to 255 characters is required."))?;
    let description = body
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO tables_tabledataset (image_set_id, name, description, creator_id, created_at, updated_at) VALUES ($1, $2, $3, $4, now(), now()) RETURNING id",
    )
    .bind(set)
    .bind(name)
    .bind(description)
    .bind(p.user.id)
    .fetch_one(&s.pool)
    .await
    .map_err(db_err)?;
    let r = sqlx::query(&format!("{META_SQL} WHERE d.id = $1"))
        .bind(id)
        .fetch_one(&s.pool)
        .await
        .map_err(db_err)?;
    Ok((StatusCode::CREATED, Json(meta(&r))))
}

async fn detail(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    let (d, can) = readable(&s, &p, id).await?;
    let r = sqlx::query(&format!("{META_SQL} WHERE d.id = $1"))
        .bind(d.id)
        .fetch_one(&s.pool)
        .await
        .map_err(db_err)?;
    let (csv, version) = current_csv(&s, id).await?;
    let mut v = meta(&r);
    v["csv"] = json!(csv);
    v["version"] = json!(version);
    v["can_write"] = json!(can);
    let set_name: Option<String> =
        sqlx::query_scalar("SELECT name FROM images_imageset WHERE id = $1")
            .bind(d.set)
            .fetch_optional(&s.pool)
            .await
            .map_err(db_err)?;
    v["image_set_name"] = json!(set_name);
    Ok(Json(v))
}

async fn patch(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::PATCH).await?)?;
    writable(&s, &p, id).await?;
    let name = match body.get("name") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .map(str::trim)
                .filter(|n| !n.is_empty() && n.chars().count() <= 255)
                .ok_or_else(|| bad("A name of up to 255 characters is required."))?,
        ),
    };
    let description = body
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim);
    sqlx::query("UPDATE tables_tabledataset SET name = COALESCE($2, name), description = COALESCE($3, description), updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(name)
        .bind(description)
        .execute(&s.pool)
        .await
        .map_err(db_err)?;
    let r = sqlx::query(&format!("{META_SQL} WHERE d.id = $1"))
        .bind(id)
        .fetch_one(&s.pool)
        .await
        .map_err(db_err)?;
    Ok(Json(meta(&r)))
}

async fn remove(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let p = require_user(authenticate(&s, &headers, &Method::DELETE).await?)?;
    writable(&s, &p, id).await?;
    let mut tx = s.pool.begin().await.map_err(db_err)?;
    crate::cascade::delete_rows(&mut tx, "tables_tabledataset", &[id]).await?;
    tx.commit().await.map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------------------------
// versions
// ---------------------------------------------------------------------------------------------------------

async fn save(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::PUT).await?)?;
    writable(&s, &p, id).await?;
    let csv = body.get("csv").and_then(Value::as_str).unwrap_or("");
    if csv.trim().is_empty() {
        return Err(bad("Empty data."));
    }
    if csv.len() > MAX_CSV_BYTES {
        return Err(bad("The table is too large."));
    }
    let comment: String = body
        .get("comment")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .chars()
        .take(500)
        .collect();
    let (rows, cols) = dimensions(&parse_csv(csv));
    let mut tx = s.pool.begin().await.map_err(db_err)?;
    // two saves at the same time: the second waits for the first
    sqlx::query("SELECT id FROM tables_tabledataset WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
    let cur = sqlx::query("SELECT id, data, version_number FROM tables_tableversion WHERE dataset_id = $1 AND is_current")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;
    let mut next = 1;
    if let Some(c) = cur {
        let old_text = decompress(&c.get::<Option<Vec<u8>>, _>(1).unwrap_or_default())?;
        let patch = make_patch(&split_lines(csv), &split_lines(&old_text));
        let blob = compress(&patch.to_string());
        sqlx::query("UPDATE tables_tableversion SET data = NULL, patch = $2, is_current = false WHERE id = $1")
            .bind(c.get::<i64, _>(0))
            .bind(blob)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        next = c.get::<i32, _>(2) + 1;
    }
    sqlx::query(
        "INSERT INTO tables_tableversion (dataset_id, version_number, created_at, created_by_id, comment, data, patch, row_count, col_count, is_current)
         VALUES ($1, $2, now(), $3, $4, $5, NULL, $6, $7, true)",
    )
    .bind(id)
    .bind(next)
    .bind(p.user.id)
    .bind(&comment)
    .bind(compress(csv))
    .bind(rows)
    .bind(cols)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    sqlx::query("UPDATE tables_tabledataset SET updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(
        json!({"ok": true, "version": next, "row_count": rows, "col_count": cols}),
    ))
}

async fn versions(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    readable(&s, &p, id).await?;
    let rows = sqlx::query(
        "SELECT v.version_number, v.created_at, u.username, v.comment, v.row_count, v.col_count, v.is_current
         FROM tables_tableversion v LEFT JOIN users_user u ON u.id = v.created_by_id WHERE v.dataset_id = $1 ORDER BY v.version_number DESC",
    )
    .bind(id)
    .fetch_all(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(Json(json!({"versions": rows.iter().map(|r| json!({
        "version": r.get::<i32, _>(0), "created_at": r.get::<chrono::DateTime<chrono::Utc>, _>(1), "created_by": r.get::<Option<String>, _>(2),
        "comment": r.get::<String, _>(3), "row_count": r.get::<i32, _>(4), "col_count": r.get::<i32, _>(5), "is_current": r.get::<bool, _>(6),
    })).collect::<Vec<_>>()})))
}

/// The text of version `n`: from the newest text back through the patches.
async fn version_text(s: &AppState, id: i64, n: i32) -> ApiResult<String> {
    let (current, cur_n) = current_csv(s, id).await?;
    if n == cur_n {
        return Ok(current);
    }
    if n < 1 || n > cur_n {
        return Err(bad("No such version."));
    }
    let rows = sqlx::query("SELECT version_number, patch FROM tables_tableversion WHERE dataset_id = $1 AND NOT is_current AND version_number >= $2 ORDER BY version_number DESC")
        .bind(id)
        .bind(n)
        .fetch_all(&s.pool)
        .await
        .map_err(db_err)?;
    let mut lines: Vec<String> = split_lines(&current)
        .into_iter()
        .map(str::to_string)
        .collect();
    for r in rows {
        let blob: Option<Vec<u8>> = r.get(1);
        let patch: Value =
            serde_json::from_str(&decompress(&blob.unwrap_or_default())?).map_err(|_| {
                ApiError::detail(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "A table version is damaged.",
                )
            })?;
        lines = apply_patch(&lines, &patch)?;
        if r.get::<i32, _>(0) == n {
            break;
        }
    }
    Ok(lines.concat())
}

async fn version_data(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((id, n)): Path<(i64, i32)>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    readable(&s, &p, id).await?;
    Ok(Json(
        json!({"csv": version_text(&s, id, n).await?, "version": n}),
    ))
}

// ---------------------------------------------------------------------------------------------------------
// display settings
// ---------------------------------------------------------------------------------------------------------

async fn settings_get(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate_account(&s, &headers, &Method::GET).await?)?;
    readable(&s, &p, id).await?;
    let v: Option<Value> = sqlx::query_scalar(
        "SELECT settings_json FROM tables_tableviewsettings WHERE dataset_id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(p.user.id)
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?;
    Ok(Json(v.unwrap_or_else(|| json!({}))))
}

async fn settings_put(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate_account(&s, &headers, &Method::PUT).await?)?;
    readable(&s, &p, id).await?;
    if !body.is_object() || body.to_string().len() > 1_000_000 {
        return Err(bad("Settings: a JSON object (up to 1 MB)."));
    }
    let n = sqlx::query("UPDATE tables_tableviewsettings SET settings_json = $3 WHERE dataset_id = $1 AND user_id = $2")
        .bind(id)
        .bind(p.user.id)
        .bind(&body)
        .execute(&s.pool)
        .await
        .map_err(db_err)?
        .rows_affected();
    if n == 0 {
        sqlx::query("INSERT INTO tables_tableviewsettings (dataset_id, user_id, settings_json) VALUES ($1, $2, $3)")
            .bind(id)
            .bind(p.user.id)
            .bind(&body)
            .execute(&s.pool)
            .await
            .map_err(db_err)?;
    }
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------------------------------------
// export
// ---------------------------------------------------------------------------------------------------------

fn file_name(name: &str, ext: &str) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{base}.{ext}")
}

async fn export_csv(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    let (d, _) = readable(&s, &p, id).await?;
    let (csv, _) = current_csv(&s, id).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", file_name(&d.name, "csv")),
            ),
        ],
        csv,
    )
        .into_response())
}

fn xml(t: &str) -> String {
    t.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            c => c.to_string(),
        })
        .collect()
}

fn column_letters(mut i: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (i % 26) as u8) as char);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s
}

/// The reference cells of EXACT (`/images/imageset/7/`, `/annotations/9/`, with or without the host) become links.
fn exact_ref(v: &str) -> Option<&str> {
    let path = match v.find("://") {
        Some(i) => &v[v[i + 3..].find('/').map(|k| i + 3 + k)?..],
        None => v,
    };
    let rest = path
        .strip_prefix("/images/imageset/")
        .or_else(|| path.strip_prefix("/annotations/"))?;
    let digits = rest.strip_suffix('/')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(path)
}

/// A workbook with one sheet: bold white header on purple, column widths of the user, links for reference cells.
pub(crate) fn xlsx(
    title: &str,
    rows: &[Vec<String>],
    widths: &Value,
    base_url: &str,
) -> Result<Vec<u8>, std::io::Error> {
    let mut links: Vec<(String, String)> = Vec::new(); // (cell, url)
    let mut sheet = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
    );
    let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut cols = String::new();
    for c in 0..ncols {
        if let Some(px) = widths.get(c.to_string()).and_then(Value::as_f64) {
            cols += &format!(
                r#"<col min="{0}" max="{0}" width="{1}" customWidth="1"/>"#,
                c + 1,
                (px / 7.0).max(8.0).floor()
            );
        }
    }
    if !cols.is_empty() {
        sheet += &format!("<cols>{cols}</cols>");
    }
    sheet += "<sheetData>";
    for (r, row) in rows.iter().enumerate() {
        sheet += &format!(r#"<row r="{}">"#, r + 1);
        for (c, v) in row.iter().enumerate() {
            let cell = format!("{}{}", column_letters(c), r + 1);
            let (style, text) = if r == 0 {
                (1, v.clone())
            } else if let Some(path) = exact_ref(v) {
                let url = format!("{}{}", base_url.trim_end_matches('/'), path);
                links.push((cell.clone(), url.clone()));
                (2, url)
            } else {
                (0, v.clone())
            };
            sheet += &format!(
                r#"<c r="{cell}" s="{style}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
                xml(&text)
            );
        }
        sheet += "</row>";
    }
    sheet += "</sheetData>";
    if !links.is_empty() {
        sheet += "<hyperlinks>";
        for (i, (cell, _)) in links.iter().enumerate() {
            sheet += &format!(r#"<hyperlink ref="{cell}" r:id="rId{}"/>"#, i + 1);
        }
        sheet += "</hyperlinks>";
    }
    sheet += "</worksheet>";
    let name: String = title
        .chars()
        .filter(|c| !"[]:*?/\\".contains(*c))
        .take(31)
        .collect();
    let name = if name.trim().is_empty() {
        "Table".to_string()
    } else {
        name
    };
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut put = |path: &str, data: &str| -> Result<(), std::io::Error> {
        zip.start_file(path, opt).map_err(std::io::Error::other)?;
        zip.write_all(data.as_bytes())
    };
    put(
        "[Content_Types].xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#,
    )?;
    put(
        "_rels/.rels",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
    )?;
    put(
        "xl/workbook.xml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="{}" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            xml(&name)
        ),
    )?;
    put(
        "xl/_rels/workbook.xml.rels",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#,
    )?;
    put(
        "xl/styles.xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="3"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><color rgb="FFFFFFFF"/><name val="Calibri"/></font><font><u/><sz val="11"/><color rgb="FF8B5CF6"/><name val="Calibri"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FF2D0A3E"/></patternFill></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="3"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1" applyAlignment="1"><alignment horizontal="center"/></xf><xf numFmtId="0" fontId="2" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#,
    )?;
    put("xl/worksheets/sheet1.xml", &sheet)?;
    if !links.is_empty() {
        let mut rels = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        );
        for (i, (_, url)) in links.iter().enumerate() {
            rels += &format!(
                r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="{}" TargetMode="External"/>"#,
                i + 1,
                xml(url)
            );
        }
        rels += "</Relationships>";
        put("xl/worksheets/_rels/sheet1.xml.rels", &rels)?;
    }
    Ok(zip.finish().map_err(std::io::Error::other)?.into_inner())
}

async fn export_xlsx(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    let (d, _) = readable(&s, &p, id).await?;
    let (csv, _) = current_csv(&s, id).await?;
    let widths: Option<Value> = sqlx::query_scalar(
        "SELECT settings_json FROM tables_tableviewsettings WHERE dataset_id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(p.user.id)
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?;
    let widths = widths
        .and_then(|v| v.get("col_widths").cloned())
        .unwrap_or(Value::Null);
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("localhost")
        .to_string();
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|h| h.to_str().ok())
        .unwrap_or(if s.cookie_secure { "https" } else { "http" })
        .to_string();
    let rows = parse_csv(&csv);
    let bytes = tokio::task::spawn_blocking(move || {
        xlsx(&d.name, &rows, &widths, &format!("{scheme}://{host}")).map(|b| (b, d.name))
    })
    .await
    .map_err(|e| ApiError::detail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| ApiError::detail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", file_name(&bytes.1, "xlsx")),
            ),
        ],
        bytes.0,
    )
        .into_response())
}

// ---------------------------------------------------------------------------------------------------------
// reference cells
// ---------------------------------------------------------------------------------------------------------

#[derive(serde::Deserialize)]
struct PathQuery {
    path: String,
}

/// The name behind a reference cell, if the user may see it.
async fn resolve(
    State(s): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<Value>> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    let path = q.path.trim().trim_end_matches('/').trim_start_matches('/');
    let parse = |prefix: &str| {
        path.strip_prefix(prefix)
            .and_then(|n| n.parse::<i64>().ok())
    };
    if let Some(set) = parse("images/imageset/") {
        let pm = set_perms(&s, &p, set).await?;
        if !pm.read {
            return Err(not_found());
        }
        let r = sqlx::query("SELECT st.name, coalesce(t.name, '') FROM images_imageset st LEFT JOIN users_team t ON t.id = st.team_id WHERE st.id = $1")
            .bind(set)
            .fetch_optional(&s.pool)
            .await
            .map_err(db_err)?
            .ok_or_else(not_found)?;
        return Ok(Json(
            json!({"type": "imageset", "id": set, "name": r.get::<String, _>(0), "detail": r.get::<String, _>(1)}),
        ));
    }
    if let Some(img) = parse("annotations/") {
        let r = sqlx::query("SELECT i.name, st.name, i.image_set_id FROM images_image i JOIN images_imageset st ON st.id = i.image_set_id WHERE i.id = $1")
            .bind(img)
            .fetch_optional(&s.pool)
            .await
            .map_err(db_err)?
            .ok_or_else(not_found)?;
        if !set_perms(&s, &p, r.get(2)).await?.read {
            return Err(not_found());
        }
        return Ok(Json(
            json!({"type": "image", "id": img, "name": r.get::<String, _>(0), "detail": r.get::<String, _>(1)}),
        ));
    }
    Err(bad("Not an EXACT reference."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(old: &str, new: &str) {
        let (o, n) = (split_lines(old), split_lines(new));
        let patch = make_patch(&n, &o);
        let back =
            apply_patch(&n.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &patch).unwrap();
        assert_eq!(back.concat(), old, "old {old:?} new {new:?}");
    }

    #[test]
    fn patches_turn_the_new_text_back_into_the_old() {
        roundtrip("a,b\n1,2\n3,4\n", "a,b\n1,2\n3,5\n6,7\n");
        roundtrip("a,b\n1,2\n", "a,b\n");
        roundtrip("a,b\n", "a,b\n1,2\n3,4\n");
        roundtrip("x\ny\nz\n", "x\nq\ny\nr\nz\n");
        roundtrip("same\n", "same\n");
        roundtrip("a\n", "completely\ndifferent\n");
    }

    #[test]
    fn lines_split_like_python() {
        assert_eq!(
            split_lines("a\r\nb\rc\nd"),
            vec!["a\r\n", "b\r", "c\n", "d"]
        );
        assert_eq!(
            split_lines("a\u{2028}b\x0cc"),
            vec!["a\u{2028}", "b\x0c", "c"]
        );
        assert!(split_lines("").is_empty());
    }

    #[test]
    fn a_patch_of_the_old_exact_is_applied() {
        // what Django's save_new_version stores: new = "a\nB\nc\n", old = "a\nb\nc\n"
        let patch = serde_json::json!([{"t": "replace", "i1": 1, "i2": 2, "r": ["b\n"]}]);
        let new: Vec<String> = ["a\n", "B\n", "c\n"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(apply_patch(&new, &patch).unwrap().concat(), "a\nb\nc\n");
    }

    #[test]
    fn csv_with_quotes_and_line_breaks() {
        let rows = parse_csv("name,note\n\"a, b\",\"he said \"\"hi\"\"\nand left\"\n\n3,\n");
        assert_eq!(
            rows,
            vec![
                vec!["name", "note"],
                vec!["a, b", "he said \"hi\"\nand left"],
                vec!["3", ""]
            ]
        );
        assert_eq!(dimensions(&rows), (2, 2));
    }

    #[test]
    fn references_become_links_in_the_workbook() {
        assert_eq!(
            exact_ref("/images/imageset/12/"),
            Some("/images/imageset/12/")
        );
        assert_eq!(
            exact_ref("https://exact.example/annotations/5/"),
            Some("/annotations/5/")
        );
        assert_eq!(exact_ref("/annotations/5"), None);
        assert_eq!(exact_ref("hello"), None);
        let bytes = xlsx(
            "T",
            &[
                vec!["a".into(), "b".into()],
                vec!["1".into(), "/annotations/5/".into()],
            ],
            &json!({"0": 140}),
            "https://x.org",
        )
        .unwrap();
        assert_eq!(&bytes[..2], b"PK");
        assert_eq!(column_letters(27), "AB");
    }
}
