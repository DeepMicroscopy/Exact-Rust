//! Slide endpoints: slide information, thumbnails, patches, DeepZoom (DZI + tiles), tile pre-caching and download.
//! One implementation serves `/api/v1/images/images/{id}/...` (exact-sync, OpenSeadragon) and `/api/v2/images/{id}/...`.

use crate::{
    auth::{authenticate, require_model_perm, require_user, Principal},
    compat::engine::db_err,
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use exact_wsi::{formats::SlideCache, generator::DeepZoom, SlideExt};
use image::ImageEncoder;
use moka::sync::Cache;
use serde_json::{json, Value};
use sqlx::Row;
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Instant};

const IMAGE_CACHE_MAX_AGE: u32 = 24 * 60 * 60;
const MAX_PATCH: i64 = 2048;
/// Bump when slide reading or thumbnail rendering changes so that cached thumbnails are rendered again.
const THUMBNAIL_VERSION: u32 = 2;

#[derive(Clone)]
pub struct SlideState {
    root: PathBuf,
    cache_dir: PathBuf,
    slides: SlideCache,
    dz: Cache<String, Arc<DeepZoom>>,
    tiles: Cache<String, Bytes>,
    build_locks: Arc<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    /// Thumbnails being rendered at once: slide files are read from slow storage, and a burst of renderings of many different slides
    /// (the covers of a team's 200 image sets) is slower for everybody than the same work one after the other (`EXACT_THUMBNAIL_JOBS`).
    thumb_jobs: Arc<tokio::sync::Semaphore>,
    /// ...and of those that go through the Python helper (CZI, VSI, DICOM), which has few processes: a queue of its own, so that it does not
    /// hold up the other formats.
    thumb_jobs_helper: Arc<tokio::sync::Semaphore>,
    /// Thumbnails being rendered, by cache file: a second request for the same one waits for the first instead of rendering it again.
    thumb_flight: Arc<std::sync::Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>>,
    /// Files that could not be rendered, for a few minutes: a corrupt file is not opened again by every page view.
    thumb_failed: Cache<PathBuf, ()>,
}

fn env_count(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(default)
}

impl SlideState {
    pub fn new(root: PathBuf, cache_dir: PathBuf) -> Self {
        Self {
            root,
            cache_dir,
            slides: SlideCache::new(20),
            dz: Cache::new(20),
            build_locks: Default::default(),
            thumb_jobs: Arc::new(tokio::sync::Semaphore::new(env_count(
                "EXACT_THUMBNAIL_JOBS",
                4,
            ))),
            thumb_jobs_helper: Arc::new(tokio::sync::Semaphore::new(env_count(
                "SLIDEIO_WORKERS",
                4,
            ))),
            thumb_flight: Default::default(),
            thumb_failed: Cache::builder()
                .time_to_live(std::time::Duration::from_secs(300))
                .max_capacity(5000)
                .build(),
            tiles: Cache::builder()
                .weigher(|_, v: &Bytes| v.len().try_into().unwrap_or(u32::MAX))
                .max_capacity(512 * 1024 * 1024)
                .build(),
        }
    }

    /// The image folder (`IMAGE_PATH`).
    pub fn cache_dir(&self) -> &std::path::Path {
        &self.cache_dir
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// Opens (or fetches from the cache) the slide at `path`. Blocking.
    pub fn open_slide(&self, path: &str) -> exact_wsi::Result<Arc<dyn exact_wsi::Slide>> {
        self.slides.get(path)
    }

    /// Drops everything cached for a file that was replaced on disk.
    pub fn forget(&self, path: &str) {
        self.slides.invalidate(path);
        self.dz.invalidate_all();
        self.tiles.invalidate_all();
    }

    /// Tile geometry without registration offsets and without touching the generator cache (slide information only).
    fn plain_deepzoom(&self, path: &str) -> exact_wsi::Result<DeepZoom> {
        Ok(DeepZoom::for_plane(self.slides.get(path)?, 0))
    }

    fn dz_cached(&self, path: &str, plane: u32) -> Option<Arc<DeepZoom>> {
        self.dz.get(&format!("{path}#{plane}"))
    }

    fn dz_put(&self, path: &str, plane: u32, dz: Arc<DeepZoom>) {
        self.dz.insert(format!("{path}#{plane}"), dz);
    }

    /// One lock per file so that concurrent first requests measure the registration once.
    fn build_lock(&self, path: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut m = self.build_locks.lock().unwrap_or_else(|e| e.into_inner());
        m.entry(path.to_string()).or_default().clone()
    }
}

pub fn routes() -> Router<AppState> {
    let mut r = Router::new();
    for base in ["/api/v1/images/images", "/api/v2/images"] {
        let sep = if base.contains("v2") { "-" } else { "_" };
        r = r
            .route(
                &format!("{base}/{{pk}}/slide{sep}information{}", slash(base)),
                get(slide_information),
            )
            .route(
                &format!("{base}/{{pk}}/thumbnail{}", slash(base)),
                get(thumbnail),
            )
            .route(
                &format!("{base}/{{pk}}/get{sep}patch{}", slash(base)),
                get(get_patch),
            );
    }
    // v1 (exact-sync, OpenSeadragon on the old API): `z` selects a file of a multi-file z-stack
    {
        let base = "/api/v1/images/images";
        r = r
            .route(&format!("{base}/{{pk}}/{{z}}/{{frame}}/tile/"), get(dzi_v1))
            .route(
                &format!("{base}/{{pk}}/{{z}}/{{frame}}/tile_files/{{level}}/{{tile}}"),
                get(tile_v1),
            )
            .route(
                &format!("{base}/{{pk}}/{{z}}/{{frame}}/tile_files/{{level}}/{{tile}}/"),
                get(tile_v1),
            );
    }
    // viewer routes (old UI paths and v2): for single-file volumes `z` is the plane, 1 axial / 2 coronal / 3 sagittal
    for base in ["/images/image", "/api/v2/images"] {
        let slash = if base.contains("v2") { "" } else { "/" };
        r = r
            .route(
                &format!("{base}/{{pk}}/{{z}}/{{frame}}/tile{slash}"),
                get(dzi_viewer),
            )
            .route(
                &format!("{base}/{{pk}}/{{z}}/{{frame}}/tile_files/{{level}}/{{tile}}"),
                get(tile_viewer),
            );
    }
    r.route(
        "/api/v1/images/images/{pk}/update_image_cache/",
        axum::routing::patch(update_image_cache),
    )
    .route(
        "/images/image/centered_snapshot/{pk}/{cx}/{cy}/{w}/{h}/",
        get(centered_snapshot),
    )
    .route(
        "/images/image/centered_snapshot/{pk}/{cx}/{cy}/{w}/{h}",
        get(centered_snapshot),
    )
    .route("/api/v2/annotations/{id}/preview", get(annotation_preview))
    .route("/images/api/image/download/{pk}/", get(download))
    .route("/api/v2/images/{pk}/download", get(download))
    .route("/api/v2/images/download", get(download_many))
    .route("/api/v2/images/{pk}/metadata", get(metadata))
    .route("/api/v2/images/{pk}/video", get(video_stream))
    .route("/api/v2/images/{pk}/video-chunk/{k}", get(video_chunk))
    .route(
        "/api/v2/images/{pk}/associated-images/{name}",
        get(associated_image),
    )
}

fn slash(base: &str) -> &'static str {
    if base.contains("v2") {
        ""
    } else {
        "/"
    }
}

pub(crate) struct ImageRow {
    pub(crate) id: i64,
    name: String,
    filename: String,
    depth: i32,
    width: i64,
    height: i64,
    set_path: String,
    set_id: i64,
}

impl ImageRow {
    /// `Image.get_file_name(depth, frame)`
    fn file_name(&self, z: i64, frame: i64) -> String {
        if z > 1 || self.depth > 1 {
            let stem = std::path::Path::new(&self.name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            format!("{stem}/{z}_{frame}_{}", self.name)
        } else {
            self.filename.clone()
        }
    }

    pub(crate) fn path(&self, s: &AppState, z: i64, frame: i64) -> PathBuf {
        crate::links::resolve(
            &s.slides.root,
            s.slides
                .root
                .join(&self.set_path)
                .join(self.file_name(z, frame)),
        )
    }

    /// Server-owned thumbnail cache entry. Keyed by image id plus the source file's size and mtime, so a replaced
    /// file gets a new thumbnail. Django's `_thumbnail.png` files in the image folders are deliberately not used: some
    /// of them were rendered from corrupt pyramid levels and cached forever.
    fn thumbnail_path(&self, s: &AppState) -> PathBuf {
        let stamp = std::fs::metadata(self.path(s, 1, 1))
            .ok()
            .map(|m| {
                let t = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                format!("{t}-{}", m.len())
            })
            .unwrap_or_default();
        s.slides
            .cache_dir
            .join("thumbnails")
            .join(format!("{}-v{THUMBNAIL_VERSION}-{stamp}.png", self.id))
    }
}

async fn principal(s: &AppState, headers: &HeaderMap) -> ApiResult<Principal> {
    require_model_perm(
        s,
        authenticate(s, headers, &Method::GET).await?,
        &Method::GET,
        "images",
        "image",
    )
    .await
}

/// Image visible to the viewer through team membership (and token scope); 404 otherwise, as `get_object_or_404`
/// on the scoped queryset does in Django.
async fn image_of(s: &AppState, p: &Principal, id: &str) -> ApiResult<ImageRow> {
    let id: i64 = id.parse().map_err(|_| ApiError::not_found("Not found."))?;
    let v = p.viewer();
    let r = sqlx::query(
        "SELECT i.id, i.name, i.filename, i.depth, i.width, i.height, s.path, s.id FROM images_image i \
         JOIN images_imageset s ON s.id = i.image_set_id \
         WHERE i.id = $1 AND s.team_id IN (SELECT team_id FROM users_teammembership WHERE user_id = $2 \
           AND ($3::bigint[] IS NULL OR team_id = ANY($3))) \
         AND (   $4::bigint[] IS NULL OR EXISTS (SELECT 1 FROM administration_product_imagesets pi WHERE pi.imageset_id = s.id AND pi.product_id = ANY($4)))",
    )
    .bind(id)
    .bind(v.id)
    .bind(v.token_teams)
    .bind(v.token_products)
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?
    .ok_or_else(|| ApiError::not_found("No Image matches the given query."))?;
    Ok(ImageRow {
        id: r.get(0),
        name: r.get(1),
        filename: r.get(2),
        depth: r.get(3),
        width: r.get::<i32, _>(4).into(),
        height: r.get::<i32, _>(5).into(),
        set_path: r.get(6),
        set_id: r.get(7),
    })
}

fn blocking_err(e: tokio::task::JoinError) -> ApiError {
    exact_core::Error::Internal(e.to_string()).into()
}

fn slide_err(e: exact_wsi::WsiError) -> ApiError {
    tracing::warn!("slide error: {e}");
    ApiError::detail(StatusCode::BAD_REQUEST, "The slide cannot be read.")
}

/// [`slide_err`] with the cause an administrator can act on when the file system tells it: the file is gone, or a VSI / MRXS slide lacks
/// the data folder that holds the pixels (the index file alone opens as a slide without scenes). The answer still begins with
/// "The slide cannot be read", as before.
fn slide_err_at(image: i64, path: &str, e: exact_wsi::WsiError) -> ApiError {
    let file = std::path::Path::new(path);
    let ext = file
        .extension()
        .map(|x| x.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let stem = file
        .file_stem()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    let missing = if !file.is_file() {
        Some("the file of this image is missing on the server".to_string())
    } else if ext == "vsi"
        && !file
            .parent()
            .is_some_and(|d| d.join(format!("_{stem}_")).is_dir())
        && vsi_scanner_dir(file).is_none()
    {
        Some(format!("the data folder `_{stem}_` of this VSI slide is missing next to the file, so there are no pixels to show"))
    } else if ext == "mrxs" && !file.parent().is_some_and(|d| d.join(&stem).is_dir()) {
        Some(format!("the data folder `{stem}` of this MRXS slide is missing next to the file, so there are no pixels to show"))
    } else {
        None
    };
    // the log the site admins read says which image and which file
    match missing {
        Some(why) => {
            tracing::warn!("slide error, image {image} ({path}): {why}; reader said: {e}");
            ApiError::detail(
                StatusCode::BAD_REQUEST,
                format!("The slide cannot be read: {why}."),
            )
        }
        None => {
            tracing::warn!("slide error, image {image} ({path}): {e}");
            ApiError::detail(StatusCode::BAD_REQUEST, "The slide cannot be read.")
        }
    }
}

fn png(rgb: &image::RgbImage) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = image::codecs::png::PngEncoder::new(&mut out).write_image(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    );
    out
}

fn encode(rgb: &image::RgbImage, format: &str) -> Vec<u8> {
    if format == "png" {
        return png(rgb);
    }
    let mut out = Vec::new();
    let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).write_image(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    );
    out
}

fn browser_cached(content_type: &'static str, body: impl Into<Bytes>) -> Response {
    let mut r = (StatusCode::OK, body.into()).into_response();
    r.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_str(&format!("max-age={IMAGE_CACHE_MAX_AGE}, private")).expect("ascii"),
    );
    r
}

async fn slide_information(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(pk): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = principal(&s, &headers).await?;
    let img = image_of(&s, &p, &pk).await?;
    let path = img.path(&s, 1, 1).to_string_lossy().into_owned();
    let st = s.slides.clone();
    let info = tokio::task::spawn_blocking(move || {
        let dz = st.plain_deepzoom(&path)?;
        let slide = dz.slide();
        Ok::<_, exact_wsi::WsiError>(json!({
            "id": pk,
            "level_dimensions": slide.level_dimensions().iter().map(|&(w, h)| json!([w, h])).collect::<Vec<_>>(),
            "level_downsamples": slide.level_downsamples(),
            "level_tiles": dz.level_tiles().iter().map(|&(w, h)| json!([w, h])).collect::<Vec<_>>(),
            "levels": slide.level_count(),
        }))
    })
    .await
    .map_err(blocking_err)?
    .map_err(slide_err)?;
    Ok(Json(info))
}

async fn thumbnail(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(pk): Path<String>,
) -> ApiResult<Response> {
    let p = principal(&s, &headers).await?;
    let img = Arc::new(image_of(&s, &p, &pk).await?);
    let st = s.slides.clone();
    let path = img.path(&s, 1, 1);
    // everything that touches the file system runs off the async threads (the storage may be slow: even a stat can take a while)
    let (thumb_path, hit) = {
        let (s, img) = (s.clone(), img.clone());
        tokio::task::spawn_blocking(move || {
            let tp = img.thumbnail_path(&s);
            let hit = std::fs::read(&tp).ok();
            (tp, hit)
        })
        .await
        .map_err(blocking_err)?
    };
    if let Some(b) = hit {
        return Ok(browser_cached("image/png", b));
    }
    if st.thumb_failed.contains_key(&thumb_path) {
        return Err(slide_err_at(
            img.id,
            &path.to_string_lossy(),
            exact_wsi::WsiError("thumbnail failed before".into()),
        ));
    }
    // one rendering per thumbnail at a time, and a limited number of renderings altogether
    let flight = {
        let mut m = st.thumb_flight.lock().unwrap_or_else(|e| e.into_inner());
        m.entry(thumb_path.clone()).or_default().clone()
    };
    let _one = flight.lock().await;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let queue = if matches!(ext.as_str(), "czi" | "vsi" | "dcm") {
        st.thumb_jobs_helper.clone()
    } else {
        st.thumb_jobs.clone()
    };
    let _permit = queue
        .acquire_owned()
        .await
        .map_err(|e| ApiError::detail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let (slides, tp) = (st.clone(), thumb_path.clone());
    let file_for_log = path.to_string_lossy().into_owned();
    let result = tokio::task::spawn_blocking(move || -> exact_wsi::Result<Vec<u8>> {
        if let Ok(b) = std::fs::read(&tp) {
            return Ok(b); // another request finished it while this one waited
        }
        let slide = slides.slides.get_light(&path.to_string_lossy())?;
        let b = png(&slide.thumbnail((128, 128))?);
        if let Some(dir) = tp.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // best effort cache; written whole under another name, so that nobody reads half a file
        let tmp = tp.with_extension(format!("tmp{}", std::process::id()));
        if std::fs::write(&tmp, &b).is_ok() && std::fs::rename(&tmp, &tp).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(b)
    })
    .await
    .map_err(blocking_err)?;
    {
        let mut m = st.thumb_flight.lock().unwrap_or_else(|e| e.into_inner());
        if m.get(&thumb_path)
            .is_some_and(|f| Arc::strong_count(f) <= 2)
        {
            m.remove(&thumb_path); // nobody else waits for it
        }
    }
    match result {
        Ok(bytes) => Ok(browser_cached("image/png", bytes)),
        Err(e) => {
            st.thumb_failed.insert(thumb_path, ());
            Err(slide_err_at(img.id, &file_for_log, e))
        }
    }
}

/// Largest side and largest area of a centred snapshot (2048 x 2048 is the use case; a PNG of 16 MP is about 48 MB of pixels).
const MAX_SNAPSHOT_SIDE: i64 = 8192;
const MAX_SNAPSHOT_PIXELS: i64 = 16_000_000;

/// `GET /images/image/centered_snapshot/{id}/{cx}/{cy}/{w}/{h}/[?format=png|jpeg]`: the region of the slide at full resolution
/// (level 0, the image's default frame) centred on (cx, cy), exactly w x h pixels, white where it lies outside the slide.
/// The path is the one the Django EXACT has (there: PNG only). Authentication as everywhere in the API: Basic or token (a session
/// cookie works too, as elsewhere).
async fn centered_snapshot(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((pk, cx, cy, w, h)): Path<(String, i64, i64, i64, i64)>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let p = principal(&s, &headers).await?;
    let img = image_of(&s, &p, &pk).await?;
    let (w, h) = (w, h);
    if w < 1
        || h < 1
        || w > MAX_SNAPSHOT_SIDE
        || h > MAX_SNAPSHOT_SIDE
        || w * h > MAX_SNAPSHOT_PIXELS
    {
        return Err(ApiError::detail(
            StatusCode::BAD_REQUEST,
            format!(
                "The snapshot must be at least 1x1 and at most {MAX_SNAPSHOT_SIDE} pixels per side and {MAX_SNAPSHOT_PIXELS} pixels in all."
            ),
        ));
    }
    let jpeg = match q.get("format").map(|f| f.to_ascii_lowercase()).as_deref() {
        None | Some("png") => false,
        Some("jpeg") | Some("jpg") => true,
        Some(_) => {
            return Err(ApiError::detail(
                StatusCode::BAD_REQUEST,
                "format must be png or jpeg.",
            ))
        }
    };
    let default_frame: i32 =
        sqlx::query_scalar("SELECT \"defaultFrame\" FROM images_image WHERE id = $1")
            .bind(img.id)
            .fetch_optional(&s.pool)
            .await
            .map_err(db_err)?
            .unwrap_or(0);
    let path = img.path(&s, 1, 1).to_string_lossy().into_owned();
    let st = s.slides.clone();
    // the corner: Django's int(cx - w / 2)
    let (x0, y0) = (cx - w / 2, cy - h / 2);
    let bytes = tokio::task::spawn_blocking(move || -> exact_wsi::Result<Vec<u8>> {
        let slide = st.slides.get(&path)?;
        let (sw, sh) = slide.level_dimensions().first().copied().unwrap_or((0, 0));
        let (sw, sh) = (sw as i64, sh as i64);
        let mut canvas =
            image::RgbImage::from_pixel(w as u32, h as u32, image::Rgb([255, 255, 255]));
        // the part of the wanted region that lies inside the slide
        let (ix0, iy0) = (x0.max(0), y0.max(0));
        let (ix1, iy1) = ((x0 + w).min(sw), (y0 + h).min(sh));
        if ix1 > ix0 && iy1 > iy0 {
            let frame = if slide.frame_count() > 1 {
                (default_frame.max(0) as u32).min(slide.frame_count() - 1)
            } else {
                0
            };
            let part =
                slide.read_region(ix0, iy0, 0, (ix1 - ix0) as u32, (iy1 - iy0) as u32, frame)?;
            for (px, py, c) in part.enumerate_pixels() {
                // transparent pixels (a slide with no data there) are white, too
                let a = c[3] as u32;
                let mix = |v: u8| ((v as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
                canvas.put_pixel(
                    (ix0 - x0) as u32 + px,
                    (iy0 - y0) as u32 + py,
                    image::Rgb([mix(c[0]), mix(c[1]), mix(c[2])]),
                );
            }
        }
        Ok(encode(&canvas, if jpeg { "jpeg" } else { "png" }))
    })
    .await
    .map_err(blocking_err)?
    .map_err(slide_err)?;
    let mut r = (StatusCode::OK, Bytes::from(bytes)).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(if jpeg { "image/jpeg" } else { "image/png" }),
    );
    Ok(r)
}

/// The points `(x1, y1), (x2, y2), ...` of an annotation's vector.
fn vector_points(v: &Value) -> Vec<(f64, f64)> {
    let Some(o) = v.as_object() else {
        return vec![];
    };
    (1..)
        .map_while(|i| {
            Some((
                o.get(&format!("x{i}"))?.as_f64()?,
                o.get(&format!("y{i}"))?.as_f64()?,
            ))
        })
        .collect()
}

/// The square window (level 0 pixels: x, y, side) that shows an annotation with some of its surroundings: the box of its points
/// plus half of its larger side on every side, at least `min_side` wide.
fn preview_window(points: &[(f64, f64)], min_side: f64) -> Option<(f64, f64, f64)> {
    let first = points.first()?;
    let (mut x1, mut y1, mut x2, mut y2) = (first.0, first.1, first.0, first.1);
    for &(x, y) in points {
        (x1, y1, x2, y2) = (x1.min(x), y1.min(y), x2.max(x), y2.max(y));
    }
    let side = ((x2 - x1).max(y2 - y1) * 2.0).max(min_side);
    Some((
        (x1 + x2) / 2.0 - side / 2.0,
        (y1 + y2) / 2.0 - side / 2.0,
        side,
    ))
}

fn hex_colour(code: &str) -> image::Rgb<u8> {
    let c = code.trim_start_matches('#');
    let n = |i: usize| u8::from_str_radix(c.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255);
    image::Rgb([n(0), n(2), n(4)])
}

/// A line of about `width` pixels between two points of the image.
fn draw_line(
    img: &mut image::RgbImage,
    a: (f64, f64),
    b: (f64, f64),
    width: f64,
    c: image::Rgb<u8>,
) {
    let steps = ((b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil() as usize).max(1);
    let r = (width / 2.0).max(0.5);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let (cx, cy) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        for y in (cy - r).floor() as i64..=(cy + r).ceil() as i64 {
            for x in (cx - r).floor() as i64..=(cx + r).ceil() as i64 {
                if x >= 0
                    && y >= 0
                    && (x as u32) < img.width()
                    && (y as u32) < img.height()
                    && ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)) <= r * r
                {
                    img.put_pixel(x as u32, y as u32, c);
                }
            }
        }
    }
}

/// `GET /api/v2/annotations/{id}/preview[?size=256]`: a small JPEG of the place an annotation marks, with its outline in the
/// colour of its type (a box, the polygon or line, a ring for a point). 404 when the annotation has no position (outside of the
/// image, a label of the whole image) or the caller may not see the image.
async fn annotation_preview(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let p = principal(&s, &headers).await?;
    let row = sqlx::query(
        "SELECT a.image_id, a.vector, t.color_code, t.vector_type FROM annotations_annotation a \
         JOIN annotations_annotationtype t ON t.id = a.annotation_type_id WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(&s.pool)
    .await
    .map_err(db_err)?
    .ok_or_else(|| ApiError::not_found("No Annotation matches the given query."))?;
    let (image_id, vector, colour, vector_type): (i64, Option<Value>, String, i32) =
        (row.get(0), row.get(1), row.get(2), row.get(3));
    let img = image_of(&s, &p, &image_id.to_string()).await?;
    let points = vector.as_ref().map(vector_points).unwrap_or_default();
    // a global annotation (type 7) belongs to the whole image: there is no place to show
    let Some((wx, wy, side)) = (vector_type != 7)
        .then(|| preview_window(&points, 256.0))
        .flatten()
    else {
        return Err(ApiError::not_found("This annotation has no position."));
    };
    let size = q
        .get("size")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(256)
        .clamp(64, 512);
    let frame = vector
        .as_ref()
        .and_then(|v| v.get("frame"))
        .and_then(Value::as_i64)
        .filter(|f| *f >= 1)
        .map(|f| f as u32 - 1);
    let default_frame: i32 =
        sqlx::query_scalar("SELECT \"defaultFrame\" FROM images_image WHERE id = $1")
            .bind(img.id)
            .fetch_optional(&s.pool)
            .await
            .map_err(db_err)?
            .unwrap_or(0);
    let path = img.path(&s, 1, 1).to_string_lossy().into_owned();
    let st = s.slides.clone();
    let bytes = tokio::task::spawn_blocking(move || -> exact_wsi::Result<Vec<u8>> {
        let slide = st.slides.get(&path)?;
        let (sw, sh) = slide.level_dimensions().first().copied().unwrap_or((0, 0));
        let (sw, sh) = (sw as f64, sh as f64);
        let level = slide.best_level_for_downsample(side / size as f64);
        let ds = slide.level_downsamples().get(level).copied().unwrap_or(1.0);
        let canvas_side = (side / ds).ceil().max(1.0) as u32;
        let mut canvas =
            image::RgbImage::from_pixel(canvas_side, canvas_side, image::Rgb([255, 255, 255]));
        // the part of the window that lies inside the slide
        let (ix0, iy0) = (wx.max(0.0).floor(), wy.max(0.0).floor());
        let (ix1, iy1) = ((wx + side).min(sw).ceil(), (wy + side).min(sh).ceil());
        if ix1 > ix0 && iy1 > iy0 {
            let nframes = slide.frame_count();
            let f = if nframes > 1 {
                frame
                    .unwrap_or(default_frame.max(0) as u32)
                    .min(nframes - 1)
            } else {
                0
            };
            let (w, h) = (
                (((ix1 - ix0) / ds).ceil() as u32).max(1),
                (((iy1 - iy0) / ds).ceil() as u32).max(1),
            );
            let part = slide.read_region(ix0 as i64, iy0 as i64, level, w, h, f)?;
            for (px, py, c) in part.enumerate_pixels() {
                let (cx, cy) = (
                    ((ix0 - wx) / ds) as i64 + px as i64,
                    ((iy0 - wy) / ds) as i64 + py as i64,
                );
                if cx < 0 || cy < 0 || cx >= canvas_side as i64 || cy >= canvas_side as i64 {
                    continue;
                }
                // transparent pixels (a slide with no data there) are white
                let a = c[3] as u32;
                let mix = |v: u8| ((v as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
                canvas.put_pixel(
                    cx as u32,
                    cy as u32,
                    image::Rgb([mix(c[0]), mix(c[1]), mix(c[2])]),
                );
            }
        }
        let mut out =
            image::imageops::resize(&canvas, size, size, image::imageops::FilterType::Triangle);
        // the outline, in the pixels of the preview
        let k = size as f64 / side;
        let at = |(x, y): (f64, f64)| ((x - wx) * k, (y - wy) * k);
        let c = hex_colour(&colour);
        let pts: Vec<(f64, f64)> = points.iter().map(|&p| at(p)).collect();
        match vector_type {
            // a box: the four corners of x1..x2, y1..y2
            1 | 6 if pts.len() >= 2 => {
                let ((a, b), (d, e)) = (pts[0], pts[1]);
                for (u, v) in [
                    ((a, b), (d, b)),
                    ((d, b), (d, e)),
                    ((d, e), (a, e)),
                    ((a, e), (a, b)),
                ] {
                    draw_line(&mut out, u, v, 2.0, c);
                }
            }
            2 if !pts.is_empty() => {
                // a ring around the point
                let (cx, cy) = pts[0];
                let n = 48;
                for i in 0..n {
                    let (t0, t1) = (
                        i as f64 / n as f64 * std::f64::consts::TAU,
                        (i + 1) as f64 / n as f64 * std::f64::consts::TAU,
                    );
                    draw_line(
                        &mut out,
                        (cx + 12.0 * t0.cos(), cy + 12.0 * t0.sin()),
                        (cx + 12.0 * t1.cos(), cy + 12.0 * t1.sin()),
                        2.0,
                        c,
                    );
                }
            }
            _ => {
                for w in pts.windows(2) {
                    draw_line(&mut out, w[0], w[1], 2.0, c);
                }
                if vector_type == 5 && pts.len() > 2 {
                    draw_line(&mut out, pts[pts.len() - 1], pts[0], 2.0, c);
                }
            }
        }
        Ok(encode(&out, "jpeg"))
    })
    .await
    .map_err(blocking_err)?
    .map_err(slide_err)?;
    Ok(browser_cached("image/jpeg", bytes))
}

async fn get_patch(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(pk): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let p = principal(&s, &headers).await?;
    let img = image_of(&s, &p, &pk).await?;
    let num = |k: &str, d: i64| -> ApiResult<i64> {
        q.get(k).map_or(Ok(d), |v| {
            v.parse().map_err(|_| {
                ApiError::detail(StatusCode::BAD_REQUEST, format!("{k} must be an integer."))
            })
        })
    };
    let (x, y, level) = (num("x", 0)?, num("y", 0)?, num("level", 0)?);
    let mut width = num("width", img.width)?;
    if x + width > img.width {
        width = img.width - x;
    }
    let mut height = num("height", img.height)?;
    if y + height > img.height {
        height = img.height - y;
    }
    if !(width > 0 && height > 0 && width <= MAX_PATCH && height <= MAX_PATCH) || level < 0 {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"Error": "Image patch not valid max size 2048x2048 pixel or size negativ"}),
            ),
        )
            .into_response());
    }
    let path = img.path(&s, 1, 1).to_string_lossy().into_owned();
    let st = s.slides.clone();
    let bytes = tokio::task::spawn_blocking(move || -> exact_wsi::Result<Vec<u8>> {
        let slide = st.slides.get(&path)?;
        let region = slide.read_region(x, y, level as usize, width as u32, height as u32, 0)?;
        // Django drops the alpha channel without compositing
        let rgb = image::DynamicImage::ImageRgba8(region).to_rgb8();
        Ok(png(&rgb))
    })
    .await
    .map_err(blocking_err)?
    .map_err(slide_err)?;
    let mut r = (StatusCode::OK, Bytes::from(bytes)).into_response();
    r.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    Ok(r)
}

async fn dzi_v1(
    state: State<AppState>,
    headers: HeaderMap,
    Path((pk, z, frame)): Path<(String, i64, i64)>,
) -> ApiResult<Response> {
    let p = principal(&state.0, &headers).await?;
    let img = image_of(&state.0, &p, &pk).await?;
    dzi_for(&state.0, &img, z, frame, 0).await
}

/// Viewer access: the user must be able to read the image set (403 otherwise), like Django's `has_perm('read')`.
pub(crate) async fn viewer_image(
    s: &AppState,
    headers: &HeaderMap,
    pk: &str,
) -> ApiResult<ImageRow> {
    let p = require_user(authenticate(s, headers, &Method::GET).await?)?;
    let id: i64 = pk.parse().map_err(|_| ApiError::not_found("Not found."))?;
    let r = sqlx::query("SELECT i.id, i.name, i.filename, i.depth, i.width, i.height, s.path, s.id FROM images_image i JOIN images_imageset s ON s.id = i.image_set_id WHERE i.id = $1")
        .bind(id)
        .fetch_optional(&s.pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("No Image matches the given query."))?;
    let img = ImageRow {
        id: r.get(0),
        name: r.get(1),
        filename: r.get(2),
        depth: r.get(3),
        width: r.get::<i32, _>(4).into(),
        height: r.get::<i32, _>(5).into(),
        set_path: r.get(6),
        set_id: r.get(7),
    };
    if !crate::compat::legacy::can_read_set(s, &p, img.set_id).await? {
        return Err(ApiError::detail(
            StatusCode::FORBIDDEN,
            "permission for reading this image set missing.",
        ));
    }
    Ok(img)
}

/// `(plane, file selector)` of a viewer request, see `routes`.
fn plane_and_z(img: &ImageRow, z: i64) -> (u32, i64) {
    if img.depth == 1 {
        ((z - 1).max(0) as u32, 1)
    } else {
        (0, z)
    }
}

async fn dzi_viewer(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((pk, z, frame)): Path<(String, i64, i64)>,
) -> ApiResult<Response> {
    let img = viewer_image(&s, &headers, &pk).await?;
    let (plane, z) = plane_and_z(&img, z);
    dzi_for(&s, &img, z, frame, plane).await
}

/// Slide metadata for the viewer: size, levels, frames, resolution and the MPR planes of volumes.
async fn metadata(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(pk): Path<String>,
) -> ApiResult<Json<Value>> {
    let img = viewer_image(&s, &headers, &pk).await?;
    let path = img.path(&s, 1, 1).to_string_lossy().into_owned();
    let at = path.clone();
    let st = s.slides.clone();
    let out = tokio::task::spawn_blocking(move || -> exact_wsi::Result<Value> {
        let slide = st.slides.get(&path)?;
        let (w, h) = slide.dimensions();
        let props = slide.properties();
        let num = |k: &str| props.get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        let planes = if slide.plane_dimensions(0).is_some() {
            let names = ["axial", "coronal", "sagittal"];
            Some(
                (0..3u32)
                    .filter_map(|p| {
                        let (pw, ph) = slide.plane_dimensions(p)?;
                        Some(json!({"plane": p, "name": names[p as usize], "width": pw, "height": ph,
                            "frames": slide.plane_frames(p), "frame_descriptors": slide.plane_frame_descriptors(p)}))
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        Ok(json!({
            "level_count": slide.level_count(), "width": w, "height": h, "frames": slide.frame_count(),
            "mpp_x": num("openslide.mpp-x"), "mpp_y": num("openslide.mpp-y"), "mpp_z": num("openslide.mpp-z"),
            "objective_power": num("openslide.objective-power"), "planes": planes,
            "issues": slide.issues(),
            // everything the file says about itself (scanner, objective, vendor keys), for the information dialog; long values (XML) are cut
            "properties": props
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.chars().take(2000).collect())))
                .collect::<serde_json::Map<_, _>>(),
            "levels": slide.level_dimensions().iter().zip(slide.level_downsamples())
                .map(|(&(lw, lh), d)| json!({"width": lw, "height": lh, "downsample": d}))
                .collect::<Vec<_>>(),
            "file_size": std::fs::metadata(&path).map(|m| m.len()).ok(),
            "associated_images": slide.associated_images(),
            "frame_kind": slide.frame_kind().as_str(),
            "frame_labels": slide.frame_labels(),
            "frame_rate": slide.frame_rate(),
            // a movie the browser can play as it is: the viewer streams `/api/v2/images/{id}/video` instead of reading frame by frame
            "video_direct": slide.browser_playable(),
            // a gray time series (Cellvizio): the server encodes H.264 groups of `video_live_gop` frames on request (`video-chunk`)
            "video_live": exact_wsi::live_available(&*slide),
            "video_live_gop": exact_wsi::LIVE_GOP,
            "z_range": slide.z_positions().and_then(|(z, unit)| Some(json!({"start": z.first()?, "end": z.last()?, "positions": z, "unit": unit}))),
        }))
    })
    .await
    .map_err(blocking_err)?
    .map_err(|e| slide_err_at(img.id, &at, e))?;
    Ok(Json(out))
}

/// A picture the scanner stored in the slide file next to the pyramid (`label`, `macro`, ...), as PNG; the names are in `metadata`.
async fn associated_image(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((pk, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    let img = viewer_image(&s, &headers, &pk).await?;
    let path = img.path(&s, 1, 1).to_string_lossy().into_owned();
    let at = path.clone();
    let st = s.slides.clone();
    let png = tokio::task::spawn_blocking(move || -> exact_wsi::Result<Vec<u8>> {
        let slide = st.slides.get_light(&path)?;
        if !slide.associated_images().contains(&name) {
            return exact_wsi::err("no such associated image");
        }
        Ok(png(&slide.associated_image(&name)?))
    })
    .await
    .map_err(blocking_err)?
    .map_err(|e| match e.0.as_str() {
        "no such associated image" => {
            ApiError::not_found("This image has no such associated image.")
        }
        _ => slide_err_at(img.id, &at, e),
    })?;
    Ok(browser_cached("image/png", png))
}

/// (size, mtime in seconds) of a file: identifies the version of an image file stored offsets were measured on.
fn file_stamp(path: &str) -> Option<(i64, i64)> {
    let m = std::fs::metadata(path).ok()?;
    let t = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some((m.len() as i64, t as i64))
}

/// Tile generator of an image file. Pyramids whose levels are displaced against each other (slideio formats) need
/// registration offsets: they are measured once, stored in `images_pyramidregistration` (shared with EXACT) together with
/// the file's size and mtime, and read from there afterwards, so only the first opening of a file pays for the measurement.
/// Level 0, the full resolution, is never shifted.
pub(crate) async fn get_dz(
    s: &AppState,
    img: &ImageRow,
    z: i64,
    frame: i64,
    plane: u32,
) -> ApiResult<Arc<DeepZoom>> {
    let path = img.path(s, z, frame).to_string_lossy().into_owned();
    if let Some(d) = s.slides.dz_cached(&path, plane) {
        return Ok(d);
    }
    let lock = s.slides.build_lock(&path);
    let _guard = lock.lock().await;
    if let Some(d) = s.slides.dz_cached(&path, plane) {
        return Ok(d); // built while this request waited
    }
    // stored offsets are per image; the files of multi-file z-stacks (depth > 1) are measured without storing
    let stamp = file_stamp(&path).filter(|_| img.depth == 1);
    let stored = match stamp {
        Some((size, mtime)) => exact_db::registration::get(&s.pool, img.id)
            .await?
            .filter(|r| {
                r.algorithm == exact_wsi::registration::ALGORITHM
                    && r.file_size == size
                    && r.file_mtime == mtime
            })
            .map(|r| r.offsets),
        None => None,
    };
    let st = s.slides.clone();
    let at = path.clone();
    let (dz, measured) = tokio::task::spawn_blocking(move || -> exact_wsi::Result<_> {
        let slide = st.open_slide(&path)?;
        let (offsets, measured) = match stored {
            // offsets stored for a reader that needed them (slideio's) do not apply to one whose levels are exact
            _ if !slide.needs_registration() => (Vec::new(), None),
            Some(o) => (o, None),
            None if slide.needs_registration() => {
                let o = exact_wsi::registration::estimate_level_offsets(slide.as_ref());
                (o.clone(), Some(o))
            }
            None => (Vec::new(), None),
        };
        Ok((
            Arc::new(DeepZoom::build(slide, plane, offsets)),
            measured,
            path,
        ))
    })
    .await
    .map_err(blocking_err)?
    .map_err(|e| slide_err_at(img.id, &at, e))
    .map(|(dz, measured, path)| {
        s.slides.dz_put(&path, plane, dz.clone());
        (dz, measured)
    })?;
    if let (Some(offsets), Some((size, mtime))) = (measured, stamp) {
        if let Err(e) = exact_db::registration::put(
            &s.pool,
            img.id,
            &offsets,
            exact_wsi::registration::ALGORITHM,
            size,
            mtime,
        )
        .await
        {
            tracing::warn!(
                "cannot store the pyramid registration of image {}: {e}",
                img.id
            );
        }
    }
    Ok(dz)
}

async fn dzi_for(
    s: &AppState,
    img: &ImageRow,
    z: i64,
    frame: i64,
    plane: u32,
) -> ApiResult<Response> {
    let xml = get_dz(s, img, z, frame, plane).await?.dzi("jpeg");
    let mut r = (StatusCode::OK, xml).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml"),
    );
    Ok(r)
}

fn parse_tile(t: &str) -> Option<(u64, u64, &'static str)> {
    let (stem, ext) = t.rsplit_once('.')?;
    let (c, r) = stem.split_once('_')?;
    let fmt = match ext {
        "png" => "png",
        "jpeg" => "jpeg",
        _ => return None,
    };
    Some((c.parse().ok()?, r.parse().ok()?, fmt))
}

async fn tile_v1(
    state: State<AppState>,
    headers: HeaderMap,
    Path((pk, z, frame, level, tile)): Path<(String, i64, i64, usize, String)>,
) -> ApiResult<Response> {
    let p = principal(&state.0, &headers).await?;
    let img = image_of(&state.0, &p, &pk).await?;
    tile_for(&state.0, &img, z, frame, level, &tile, 0).await
}

async fn tile_viewer(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((pk, z, frame, level, tile)): Path<(String, i64, i64, usize, String)>,
) -> ApiResult<Response> {
    let img = viewer_image(&s, &headers, &pk).await?;
    let (plane, z) = plane_and_z(&img, z);
    tile_for(&s, &img, z, frame, level, &tile, plane).await
}

async fn tile_for(
    s: &AppState,
    img: &ImageRow,
    z: i64,
    frame: i64,
    level: usize,
    tile: &str,
    plane: u32,
) -> ApiResult<Response> {
    let Some((col, row, format)) = parse_tile(tile) else {
        return Err(ApiError::not_found_page());
    };
    let key = format!(
        "{}/{z}/{frame}/{plane}/{level}/{col}/{row}.{format}",
        img.id
    );
    let ctype = if format == "png" {
        "image/png"
    } else {
        "image/jpeg"
    };
    if let Some(b) = s.slides.tiles.get(&key) {
        return Ok(browser_cached(ctype, b));
    }
    let dz = get_dz(s, img, z, frame, plane).await?;
    let bytes = tokio::task::spawn_blocking(move || -> exact_wsi::Result<Bytes> {
        let n = dz.slide().frame_count().max(1);
        let t = dz.tile(level, (col, row), (frame.max(0) as u32).min(n - 1))?;
        Ok(Bytes::from(encode(&t, format)))
    })
    .await
    .map_err(blocking_err)?;
    // Django answers every failure here with a bare 400
    let Ok(bytes) = bytes else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    s.slides.tiles.insert(key, bytes.clone());
    Ok(browser_cached(ctype, bytes))
}

async fn update_image_cache(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(pk): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let p = require_model_perm(
        &s,
        authenticate(&s, &headers, &Method::PATCH).await?,
        &Method::PATCH,
        "images",
        "image",
    )
    .await?;
    let img = image_of(&s, &p, &pk).await?;
    let data: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let get = |k: &str, d: i64| {
        data.get(k)
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(d)
    };
    let (mem_mb, z, frame) = (
        get("mem_size_mb", 5) as f64,
        get("z_dimension", 1),
        get("frame", 1),
    );
    let id = img.id;
    let dz = get_dz(&s, &img, 1, 1, 0).await?;
    let st = s.slides.clone();
    let out = tokio::task::spawn_blocking(move || -> exact_wsi::Result<Value> {
        let (mut results, mut total, mut sum) = (serde_json::Map::new(), 0u64, 0f64);
        for (level, &(cols, rows)) in dz.level_tiles().iter().enumerate() {
            let t0 = Instant::now();
            'level: for col in 0..cols {
                for row in 0..rows {
                    let key = format!("{id}/{z}/{frame}/0/{level}/{col}/{row}.jpeg");
                    if st.tiles.get(&key).is_none() {
                        let t = dz.tile(level, (col, row), frame.max(0) as u32)?;
                        let b = Bytes::from(encode(&t, "jpeg"));
                        sum += b.len() as f64 / (1024.0 * 1024.0);
                        total += 1;
                        st.tiles.insert(key, b);
                    }
                    if sum > mem_mb {
                        break 'level;
                    }
                }
            }
            results.insert(
                level.to_string(),
                json!({"Level": level, "Size_MB": sum, "Tiles": [cols, rows], "Total": total, "Sec.": t0.elapsed().as_secs_f64()}),
            );
            if sum > mem_mb {
                break;
            }
        }
        Ok(Value::Object(results))
    })
    .await
    .map_err(blocking_err)?
    .map_err(slide_err)?;
    Ok(Json(out))
}

/// One group of frames of a gray time series as live H.264 (`exact_wsi::live`): `GET /api/v2/images/{id}/video-chunk/{k}` holds frames
/// `k * video_live_gop ..`, packed as the wire format of `live.rs`; the codec and the coded size are in the `x-video-*` headers.
/// The browser decodes the groups with WebCodecs and draws the frames itself.
async fn video_chunk(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path((pk, k)): Path<(String, u32)>,
) -> ApiResult<Response> {
    type Group = Arc<exact_wsi::LiveGroup>;
    static GROUPS: std::sync::OnceLock<Cache<(String, u64, u32), Option<Group>>> =
        std::sync::OnceLock::new();
    let img = viewer_image(&s, &headers, &pk).await?;
    let path = img.path(&s, 1, 1).to_string_lossy().into_owned();
    let mtime = std::fs::metadata(&path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let st = s.slides.clone();
    let group = tokio::task::spawn_blocking(move || -> exact_wsi::Result<Option<Group>> {
        let cache = GROUPS.get_or_init(|| {
            Cache::builder()
                .weigher(|_, v: &Option<Group>| {
                    v.as_ref()
                        .map_or(1, |g| g.body.len().min(u32::MAX as usize) as u32)
                })
                .max_capacity(128 << 20)
                .build()
        });
        // concurrent requests for the same group wait for one encoding
        cache
            .try_get_with(
                (path.clone(), mtime, k),
                || -> exact_wsi::Result<Option<Group>> {
                    let slide = st.slides.get(&path)?;
                    Ok(exact_wsi::live_group(&*slide, k)?.map(Arc::new))
                },
            )
            .map_err(|e| exact_wsi::WsiError(e.to_string()))
    })
    .await
    .map_err(blocking_err)?
    .map_err(slide_err)?;
    let Some(g) = group else {
        return Err(ApiError::not_found(
            "This file has no such group of frames.",
        ));
    };
    let mut res = Response::new(axum::body::Body::from(g.body.clone()));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(
        header::CONTENT_ENCODING,
        header::HeaderValue::from_static("identity"),
    );
    h.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, max-age=3600"),
    );
    for (name, value) in [
        ("x-video-codec", g.codec.clone()),
        ("x-video-coded-width", g.coded.0.to_string()),
        ("x-video-coded-height", g.coded.1.to_string()),
    ] {
        if let Ok(v) = header::HeaderValue::from_str(&value) {
            h.insert(header::HeaderName::from_static(name), v);
        }
    }
    Ok(res)
}

/// The movie file itself with `Range` support, for the `<video>` element of the viewer; only for files a browser can play as they are
/// (the probe is remembered per file and modification time).
async fn video_stream(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(pk): Path<String>,
    req: axum::extract::Request,
) -> ApiResult<Response> {
    use tower::ServiceExt;
    static PLAYABLE: std::sync::OnceLock<Cache<(String, u64), bool>> = std::sync::OnceLock::new();
    let img = viewer_image(&s, &headers, &pk).await?;
    let path = img.path(&s, 1, 1);
    let key = (
        path.to_string_lossy().into_owned(),
        std::fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0),
    );
    let cache = PLAYABLE.get_or_init(|| Cache::new(512));
    let ok = match cache.get(&key) {
        Some(v) => v,
        None => {
            let p = key.0.clone();
            let v = tokio::task::spawn_blocking(move || exact_wsi::browser_playable(&p))
                .await
                .map_err(blocking_err)?;
            cache.insert(key, v);
            v
        }
    };
    if !ok {
        return Err(ApiError::not_found(
            "This file is not a movie a browser can play as it is.",
        ));
    }
    let mut res = if exact_wsi::index_first(&path.to_string_lossy()) {
        tower_http::services::ServeFile::new(&path)
            .oneshot(req)
            .await
            .unwrap_or_else(|e| match e {}) // the error type is Infallible
            .map(axum::body::Body::new)
    } else {
        faststart_response(&path, req.headers()).await?
    };
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("video/mp4"),
    );
    // the file is not to be compressed on its way (the response layer would otherwise try for a full 200 answer)
    h.insert(
        header::CONTENT_ENCODING,
        header::HeaderValue::from_static("identity"),
    );
    h.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(res)
}

/// A movie with its index behind the media data, answered (also for `Range`) as if the index were in front (`exact_wsi::faststart`).
async fn faststart_response(
    path: &std::path::Path,
    req_headers: &HeaderMap,
) -> ApiResult<Response> {
    use exact_wsi::faststart::{Faststart, Piece};
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    static LAYOUTS: std::sync::OnceLock<Cache<(String, u64), std::sync::Arc<Faststart>>> =
        std::sync::OnceLock::new();
    let p = path.to_string_lossy().into_owned();
    let mtime = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let cache = LAYOUTS.get_or_init(|| Cache::new(64));
    let fs = match cache.get(&(p.clone(), mtime)) {
        Some(f) => f,
        None => {
            let q = p.clone();
            let f = tokio::task::spawn_blocking(move || Faststart::open(&q))
                .await
                .map_err(blocking_err)?
                .ok_or_else(|| {
                    ApiError::not_found("This file is not a movie a browser can play as it is.")
                })?;
            let f = std::sync::Arc::new(f);
            cache.insert((p.clone(), mtime), f.clone());
            f
        }
    };
    // a single byte range: bytes=a-b, bytes=a-, bytes=-n
    let total = fs.len;
    let range = req_headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .map(|v| v.split(',').next().unwrap_or("").trim().to_string());
    let (status, start, end) = match range {
        None => (StatusCode::OK, 0, total.saturating_sub(1)),
        Some(r) => {
            let (a, b) = r.split_once('-').unwrap_or(("", ""));
            let parsed = match (a.parse::<u64>().ok(), b.parse::<u64>().ok()) {
                (Some(a), Some(b)) if a <= b => Some((a, b.min(total.saturating_sub(1)))),
                (Some(_), None) if !b.is_empty() => None,
                (Some(a), None) => Some((a, total.saturating_sub(1))),
                (None, Some(n)) if n > 0 => {
                    Some((total.saturating_sub(n), total.saturating_sub(1)))
                }
                _ => None,
            };
            match parsed {
                Some((a, b)) if a < total => (StatusCode::PARTIAL_CONTENT, a, b),
                _ => {
                    let mut res = Response::new(axum::body::Body::empty());
                    *res.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
                    res.headers_mut().insert(
                        header::CONTENT_RANGE,
                        header::HeaderValue::from_str(&format!("bytes */{total}")).unwrap(),
                    );
                    return Ok(res);
                }
            }
        }
    };
    let path = path.to_path_buf();
    let body = futures_util::stream::iter(fs.pieces(start, end))
        .map(move |piece| match piece {
            Piece::Mem(b) => futures_util::stream::once(std::future::ready(
                Ok::<_, std::io::Error>(axum::body::Bytes::from(b)),
            ))
            .boxed(),
            Piece::File { off, len } => {
                let path = path.clone();
                futures_util::stream::once(async move {
                    let opened = async {
                        let mut f = tokio::fs::File::open(&path).await?;
                        f.seek(std::io::SeekFrom::Start(off)).await?;
                        Ok::<_, std::io::Error>(f)
                    }
                    .await;
                    match opened {
                        Ok(f) => {
                            tokio_util::io::ReaderStream::with_capacity(f.take(len), 256 * 1024)
                                .boxed()
                        }
                        Err(e) => futures_util::stream::once(std::future::ready(Err(e))).boxed(),
                    }
                })
                .flatten()
                .boxed()
            }
        })
        .flatten();
    let mut res = Response::new(axum::body::Body::from_stream(body));
    *res.status_mut() = status;
    let h = res.headers_mut();
    h.insert(
        header::ACCEPT_RANGES,
        header::HeaderValue::from_static("bytes"),
    );
    h.insert(
        header::CONTENT_LENGTH,
        header::HeaderValue::from(end - start + 1),
    );
    if status == StatusCode::PARTIAL_CONTENT {
        h.insert(
            header::CONTENT_RANGE,
            header::HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")).unwrap(),
        );
    }
    Ok(res)
}

async fn download(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(pk): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    let id: i64 = pk.parse().map_err(|_| ApiError::not_found("Not found."))?;
    let row = sqlx::query("SELECT i.id, i.name, i.filename, i.depth, i.width, i.height, s.path, s.id FROM images_image i JOIN images_imageset s ON s.id = i.image_set_id WHERE i.id = $1")
        .bind(id)
        .fetch_optional(&s.pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("No Image matches the given query."))?;
    let set_id: i64 = row.get(7);
    let img = ImageRow {
        id: row.get(0),
        name: row.get(1),
        filename: row.get(2),
        depth: row.get(3),
        width: row.get::<i32, _>(4).into(),
        height: row.get::<i32, _>(5).into(),
        set_path: row.get(6),
        set_id,
    };
    if !crate::compat::legacy::can_read_set(&s, &p, set_id).await? {
        return Ok((
            StatusCode::FORBIDDEN,
            Json(json!({"message": "you do not have the permission to access this imageset"})),
        )
            .into_response());
    }
    let file = if q.get("original_image").map(String::as_str) == Some("True") {
        // an image renamed after it was made has the original under the old name: the file of the viewers is the best there is
        let named = s.slides.root.join(&img.set_path).join(&img.name);
        if named.is_file() {
            named
        } else {
            img.path(&s, 1, 1)
        }
    } else {
        img.path(&s, 1, 1)
    };
    let ext = file
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_uppercase())
        .unwrap_or_default();
    if ext == "MRXS" || ext == "VSI" {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // written to a temporary file (slide folders are gigabytes) and streamed from there; the name goes at once
        let tmp_dir = s.slides.cache_dir.join("downloads");
        std::fs::create_dir_all(&tmp_dir)
            .map_err(|e| ApiError::from(exact_core::Error::Internal(e.to_string())))?;
        let tmp = tmp_dir.join(format!("{id}-{}.zip", uuid::Uuid::new_v4()));
        let t = tmp.clone();
        let made =
            tokio::task::spawn_blocking(move || crate::slides::zip_companions(&file, &ext, &t))
                .await
                .map_err(blocking_err)?;
        let opened = match made {
            Ok(()) => tokio::fs::File::open(&tmp).await,
            Err(e) => Err(e),
        };
        let _ = std::fs::remove_file(&tmp);
        let f = opened.map_err(|e| ApiError::from(exact_core::Error::Internal(e.to_string())))?;
        let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
        let mut r = Response::new(axum::body::Body::from_stream(
            tokio_util::io::ReaderStream::new(f),
        ));
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/zip"),
        );
        r.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        r.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-transform"),
        );
        r.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&format!("attachment; filename=\"{name}.zip\""))
                .map_err(|_| ApiError::not_found("Not found."))?,
        );
        return Ok(r);
    }
    let meta = tokio::fs::metadata(&file)
        .await
        .map_err(|_| ApiError::not_found("Not found."))?;
    let f = tokio::fs::File::open(&file)
        .await
        .map_err(|_| ApiError::not_found("Not found."))?;
    let mut r = Response::new(axum::body::Body::from_stream(
        tokio_util::io::ReaderStream::new(f),
    ));
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    r.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(meta.len()));
    // keeps the compression layer from re-encoding the stream, which would drop Content-Length
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-transform"),
    );
    r.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!(
            "attachment; filename=\"{}\"",
            name.replace(['\\', '"'], "_")
        ))
        .map_err(|_| ApiError::not_found("Not found."))?,
    );
    Ok(r)
}

/// The most images one bulk download takes (the ids travel in the address).
const MAX_BULK_DOWNLOAD: usize = 500;

/// `GET /api/v2/images/download?ids=1,2,3`: the original files of several images in one ZIP (slides with a folder are packed with it).
/// All images must be readable by the account; an image whose file is missing is left out and named in `NOT_INCLUDED.txt`.
async fn download_many(
    State(s): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let p = require_user(authenticate(&s, &headers, &Method::GET).await?)?;
    let mut ids: Vec<i64> = Vec::new();
    for t in q.get("ids").map(String::as_str).unwrap_or("").split(',') {
        let id: i64 = t.trim().parse().map_err(|_| {
            ApiError::detail(
                StatusCode::BAD_REQUEST,
                "ids must be a comma-separated list of image ids",
            )
        })?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err(ApiError::detail(StatusCode::BAD_REQUEST, "ids is required"));
    }
    if ids.len() > MAX_BULK_DOWNLOAD {
        return Err(ApiError::detail(
            StatusCode::BAD_REQUEST,
            format!("at most {MAX_BULK_DOWNLOAD} images can be downloaded at once"),
        ));
    }
    let rows = sqlx::query("SELECT i.id, i.name, i.filename, i.depth, i.width, i.height, s.path, s.id FROM images_image i JOIN images_imageset s ON s.id = i.image_set_id WHERE i.id = ANY($1)")
        .bind(&ids)
        .fetch_all(&s.pool)
        .await
        .map_err(db_err)?;
    if rows.len() != ids.len() {
        return Err(ApiError::not_found("No Image matches the given query."));
    }
    let mut allowed: HashMap<i64, bool> = HashMap::new();
    let mut files: Vec<(i64, String, PathBuf)> = Vec::new();
    for row in rows {
        let set_id: i64 = row.get(7);
        let ok = match allowed.get(&set_id) {
            Some(ok) => *ok,
            None => {
                let ok = crate::compat::legacy::can_read_set(&s, &p, set_id).await?;
                allowed.insert(set_id, ok);
                ok
            }
        };
        if !ok {
            return Err(ApiError::permission_denied_msg(
                "you do not have the permission to access one of these images",
            ));
        }
        let img = ImageRow {
            id: row.get(0),
            name: row.get(1),
            filename: row.get(2),
            depth: row.get(3),
            width: row.get::<i32, _>(4).into(),
            height: row.get::<i32, _>(5).into(),
            set_path: row.get(6),
            set_id,
        };
        files.push((img.id, img.name.clone(), img.path(&s, 1, 1)));
    }
    files.sort_by_key(|f| f.0);
    let tmp_dir = s.slides.cache_dir.join("downloads");
    std::fs::create_dir_all(&tmp_dir)
        .map_err(|e| ApiError::from(exact_core::Error::Internal(e.to_string())))?;
    let tmp = tmp_dir.join(format!("many-{}.zip", uuid::Uuid::new_v4()));
    let t = tmp.clone();
    let made = tokio::task::spawn_blocking(move || zip_files(&files, &t))
        .await
        .map_err(blocking_err)?;
    let opened = match made {
        Ok(()) => tokio::fs::File::open(&tmp).await,
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&tmp);
    let f = opened.map_err(|e| ApiError::from(exact_core::Error::Internal(e.to_string())))?;
    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let mut r = Response::new(axum::body::Body::from_stream(
        tokio_util::io::ReaderStream::new(f),
    ));
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-transform"),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"exact-images.zip\""),
    );
    Ok(r)
}

/// The files of several images into one ZIP: the name of each file as it is on disk (an image that repeats a name gets its id in front).
fn zip_files(files: &[(i64, String, PathBuf)], out: &std::path::Path) -> std::io::Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(out)?);
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut missing: Vec<&str> = Vec::new();
    for (id, name, file) in files {
        if !file.is_file() {
            missing.push(name);
            continue;
        }
        let ext = file
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_uppercase())
            .unwrap_or_default();
        if ext == "MRXS" || ext == "VSI" {
            add_companions(&mut zip, file, &ext)?;
            continue;
        }
        let mut entry = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.clone());
        if !used.insert(entry.clone()) {
            entry = format!("{id}_{entry}");
            used.insert(entry.clone());
        }
        zip.start_file(entry, stored())?;
        std::io::copy(&mut std::fs::File::open(file)?, &mut zip)?;
    }
    if !missing.is_empty() {
        zip.start_file("NOT_INCLUDED.txt", stored())?;
        use std::io::Write;
        writeln!(
            zip,
            "The files of these images were not found on the server:"
        )?;
        for n in missing {
            writeln!(zip, "{n}")?;
        }
    }
    zip.finish()?;
    Ok(())
}

/// The Olympus scanner names the data folder of `slide-1.vsi` `_slide_1_`: everything but letters and digits becomes `_`. Some exports
/// put an `Image_` in front of the name (`_Image_slide_1_`). The plainer spelling wins when both exist.
fn vsi_scanner_dir(file: &std::path::Path) -> Option<std::path::PathBuf> {
    let flat = |t: &str| -> String {
        t.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect()
    };
    let stem = flat(&file.file_stem()?.to_string_lossy());
    let image = format!("Image_{stem}");
    let rank = |p: &std::path::PathBuf| -> Option<u8> {
        let n = p.file_name()?.to_string_lossy().into_owned();
        if !p.is_dir() || n.len() <= 2 || !n.starts_with('_') || !n.ends_with('_') {
            return None;
        }
        let inner = flat(&n[1..n.len() - 1]);
        if inner == stem {
            Some(0)
        } else if inner == image {
            Some(1)
        } else {
            None
        }
    };
    std::fs::read_dir(file.parent()?)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter_map(|p| rank(&p).map(|r| (r, p)))
        .min()
        .map(|(_, p)| p)
}

/// MRXS / VSI slides consist of the index file plus a companion directory; they are downloaded as one zip.
pub fn zip_companions(
    file: &std::path::Path,
    ext: &str,
    out: &std::path::Path,
) -> std::io::Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(out)?);
    add_companions(&mut zip, file, ext)?;
    zip.finish()?;
    Ok(())
}

/// Slide data is compressed already: stored, not deflated; streamed, not read into memory.
fn stored() -> zip::write::SimpleFileOptions {
    zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(true)
}

/// The index file and the companion directory of an MRXS / VSI slide, into an open zip.
fn add_companions(
    zip: &mut zip::ZipWriter<std::fs::File>,
    file: &std::path::Path,
    ext: &str,
) -> std::io::Result<()> {
    let stem_dir = file.with_extension("");
    let dir = if ext == "VSI" {
        let stem = stem_dir
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let exact = stem_dir.with_file_name(format!("_{stem}_"));
        if exact.is_dir() {
            exact
        } else {
            vsi_scanner_dir(file).unwrap_or(exact)
        }
    } else {
        stem_dir
    };
    let dir_name = dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let opts = stored();
    fn walk(
        zip: &mut zip::ZipWriter<std::fs::File>,
        dir: &std::path::Path,
        prefix: &str,
        o: zip::write::SimpleFileOptions,
    ) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = format!("{prefix}/{}", e.file_name().to_string_lossy());
            if e.path().is_dir() {
                zip.add_directory(format!("{name}/"), o)?;
                walk(zip, &e.path(), &name, o)?;
            } else {
                zip.start_file(name, o)?;
                std::io::copy(&mut std::fs::File::open(e.path())?, zip)?;
            }
        }
        Ok(())
    }
    walk(zip, &dir, &dir_name, opts)?;
    let main = if ext == "VSI" {
        format!(
            "{dir_name}/{}",
            file.file_name().unwrap_or_default().to_string_lossy()
        )
    } else {
        file.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    zip.start_file(main, opts)?;
    std::io::copy(&mut std::fs::File::open(file)?, zip)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{preview_window, vector_points, zip_companions, zip_files};
    use serde_json::json;

    #[test]
    fn the_preview_window_is_a_square_around_the_annotation() {
        let pts =
            vector_points(&json!({"x1": 1000, "y1": 2000, "x2": 1400, "y2": 2100, "frame": 2}));
        assert_eq!(pts, vec![(1000.0, 2000.0), (1400.0, 2100.0)]);
        // twice the larger side (800), centred on the box
        assert_eq!(preview_window(&pts, 256.0), Some((800.0, 1650.0, 800.0)));
        // a point still gets a window of the minimum size
        let point = vector_points(&json!({"x1": 500, "y1": 500, "x2": 500, "y2": 500}));
        assert_eq!(preview_window(&point, 256.0), Some((372.0, 372.0, 256.0)));
        assert_eq!(preview_window(&[], 256.0), None);
    }

    #[test]
    fn an_unreadable_slide_says_what_is_missing() {
        let dir = std::env::temp_dir().join(format!("exact-vsi-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let msg = |p: &std::path::Path| {
            let e = super::slide_err_at(1, &p.to_string_lossy(), exact_wsi::WsiError("x".into()));
            e.body["detail"].as_str().unwrap_or_default().to_string()
        };
        let vsi = dir.join("slide-1.vsi");
        assert!(msg(&vsi).contains("file of this image is missing"));
        std::fs::write(&vsi, b"index").unwrap();
        let m = msg(&vsi);
        assert!(
            m.starts_with("The slide cannot be read") && m.contains("`_slide-1_`"),
            "{m}"
        );
        std::fs::create_dir(dir.join("_slide_1_")).unwrap(); // the scanner's spelling counts
        assert_eq!(msg(&vsi), "The slide cannot be read.");
        let mrxs = dir.join("case.mrxs");
        std::fs::write(&mrxs, b"index").unwrap();
        assert!(msg(&mrxs).contains("`case`"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_vsi_is_zipped_with_the_folder_the_scanner_named() {
        let dir = std::env::temp_dir().join(format!("exact-vsi-{}", uuid::Uuid::new_v4()));
        // the scanner turns the hyphen of `slide-1.vsi` into an underscore in the folder name
        let data = dir.join("_slide_1_/stack1");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("frame_t.ets"), b"pixels").unwrap();
        let vsi = dir.join("slide-1.vsi");
        std::fs::write(&vsi, b"index").unwrap();
        let out = dir.join("out.zip");
        zip_companions(&vsi, "VSI", &out).unwrap();
        let names: Vec<String> = zip::ZipArchive::new(std::fs::File::open(&out).unwrap())
            .unwrap()
            .file_names()
            .map(String::from)
            .collect();
        assert!(
            names.contains(&"_slide_1_/stack1/frame_t.ets".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"_slide_1_/slide-1.vsi".to_string()),
            "{names:?}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_vsi_folder_is_found_with_an_image_prefix_and_the_plain_spelling_wins() {
        let dir = std::env::temp_dir().join(format!("exact-vsi-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("_Image_slide_1_")).unwrap();
        let vsi = dir.join("slide-1.vsi");
        std::fs::write(&vsi, b"index").unwrap();
        assert_eq!(
            super::vsi_scanner_dir(&vsi),
            Some(dir.join("_Image_slide_1_"))
        );
        std::fs::create_dir_all(dir.join("_slide_1_")).unwrap();
        assert_eq!(super::vsi_scanner_dir(&vsi), Some(dir.join("_slide_1_")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn several_images_are_zipped_with_their_names_and_the_missing_ones_listed() {
        let dir = std::env::temp_dir().join(format!("exact-many-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("a/ct.nii.gz"), b"one").unwrap();
        std::fs::write(dir.join("b/ct.nii.gz"), b"two").unwrap();
        let files = vec![
            (1, "ct".to_string(), dir.join("a/ct.nii.gz")),
            (2, "ct".to_string(), dir.join("b/ct.nii.gz")),
            (3, "gone".to_string(), dir.join("c/gone.svs")),
        ];
        let out = dir.join("out.zip");
        zip_files(&files, &out).unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let names: Vec<String> = z.file_names().map(String::from).collect();
        assert!(names.contains(&"ct.nii.gz".to_string()), "{names:?}");
        assert!(names.contains(&"2_ct.nii.gz".to_string()), "{names:?}");
        let mut note = String::new();
        std::io::Read::read_to_string(&mut z.by_name("NOT_INCLUDED.txt").unwrap(), &mut note)
            .unwrap();
        assert!(note.contains("gone"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
