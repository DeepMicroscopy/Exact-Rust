//! Slide reading and tiling: format readers behind one `Slide` trait, the DeepZoom tile generator
//! (port of `openslide.deepzoom.DeepZoomGenerator` incl. `limit_bounds`) and a slide handle cache.

pub mod crop;
pub mod czi;
pub mod deepzoom;
pub mod dicom;
pub mod faststart;
pub mod formats;
pub mod generator;
pub mod generic_tiff;
#[cfg(feature = "video")]
pub mod live;
pub mod mkt;
pub mod ndpi;
pub mod nifti;
pub mod nrrd;
pub mod ome;
pub mod openslide;
pub mod registration;
pub mod repair;
pub mod slideio;
pub mod tiff;
pub mod tiff_write;
#[cfg(feature = "video")]
pub mod video;

/// Frames per group of the live H.264 of gray time series (see `live`).
pub const LIVE_GOP: u32 = 24;

/// Whether the viewer can be given this slide as live video: gray frames, and an H.264 encoder in this build.
pub fn live_available(slide: &dyn Slide) -> bool {
    #[cfg(feature = "video")]
    {
        slide.live_gray() && live::has_encoder()
    }
    #[cfg(not(feature = "video"))]
    {
        let _ = slide;
        false
    }
}

/// A group of `LIVE_GOP` frames encoded for the browser: the codec string, the coded picture size and the packed access units.
pub struct LiveGroup {
    pub codec: String,
    pub coded: (u32, u32),
    pub body: Vec<u8>,
}

/// The `k`-th group (frames `k * LIVE_GOP ..`) of a `live_gray` slide as H.264; `None` past the last frame.
pub fn live_group(slide: &dyn Slide, k: u32) -> Result<Option<LiveGroup>> {
    #[cfg(feature = "video")]
    {
        let (start, count) = (k.saturating_mul(LIVE_GOP), slide.frame_count());
        if !slide.live_gray() || start >= count {
            return Ok(None);
        }
        let fps = slide.frame_rate().unwrap_or(0.0);
        let mut size = (0, 0);
        let mut frames = Vec::new();
        for f in start..(start + LIVE_GOP).min(count) {
            let (w, h, g) = slide.gray_frame(f)?;
            size = (w, h);
            frames.push(g);
        }
        let g = live::encode_group(size.0, size.1, fps, &frames)?;
        Ok(Some(LiveGroup {
            codec: g.codec.clone(),
            coded: g.coded,
            body: live::pack(&g),
        }))
    }
    #[cfg(not(feature = "video"))]
    {
        let _ = (slide, k);
        err("this build has no video support")
    }
}

/// Can a browser play this file as it is (see `video::browser_playable`)? Always false without the `video` feature.
pub fn browser_playable(path: &str) -> bool {
    #[cfg(feature = "video")]
    {
        video::browser_playable(path)
    }
    #[cfg(not(feature = "video"))]
    {
        let _ = path;
        false
    }
}

/// Is the index (`moov`) of this MP4 in front of its media data? (false for other files)
pub fn index_first(path: &str) -> bool {
    #[cfg(feature = "video")]
    {
        video::moov_first(path).unwrap_or(false)
    }
    #[cfg(not(feature = "video"))]
    {
        let _ = path;
        false
    }
}
pub mod vsi;

use image::RgbaImage;
use std::collections::HashMap;

#[derive(Debug)]
pub struct WsiError(pub String);

impl std::fmt::Display for WsiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for WsiError {}

pub type Result<T> = std::result::Result<T, WsiError>;

pub fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(WsiError(msg.into()))
}

/// What the frames of a slide are; decides how a viewer lets the user move through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    /// a single image
    None,
    /// focus planes of a microscopy z-stack: neighbouring planes are similar, a viewer can blend between them
    ZStack,
    /// slices of a radiology volume (CT, MR, NIfTI): discrete slices, no blending
    Volume,
    /// frames of a movie or a time series (MP4, AVI, Cellvizio): played along time
    TimeSeries,
}

impl FrameKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FrameKind::None => "none",
            FrameKind::ZStack => "zstack",
            FrameKind::Volume => "volume",
            FrameKind::TimeSeries => "timeseries",
        }
    }
}

/// An opened slide. Mirrors the parts of `openslide.OpenSlide` that EXACT uses; levels are ordered from the
/// highest resolution (0) down. `read_region` returns straight (non-premultiplied) RGBA; pixels outside the
/// image are transparent.
pub trait Slide: Send + Sync {
    fn level_dimensions(&self) -> Vec<(u64, u64)>;
    fn level_downsamples(&self) -> Vec<f64>;
    fn best_level_for_downsample(&self, downsample: f64) -> usize;
    fn properties(&self) -> HashMap<String, String>;
    fn read_region(
        &self,
        x: i64,
        y: i64,
        level: usize,
        w: u32,
        h: u32,
        frame: u32,
    ) -> Result<RgbaImage>;
    fn frame_count(&self) -> u32 {
        1
    }
    /// Names of the pictures the scanner stored next to the pyramid (`label`, `macro`, `thumbnail`, ...); empty for formats that have none.
    fn associated_images(&self) -> Vec<String> {
        Vec::new()
    }
    /// One of `associated_images`, composited on white.
    fn associated_image(&self, _name: &str) -> Result<image::RgbImage> {
        err("this format has no associated images")
    }
    fn frame_kind(&self) -> FrameKind {
        FrameKind::None
    }
    /// Frames per second of a movie or time series (the speed it was recorded at), when the file knows it.
    fn frame_rate(&self) -> Option<f64> {
        None
    }
    /// A movie file that a browser can play as it is (so the viewer streams the file instead of reading it frame by frame), with the
    /// frame numbers of this reader.
    fn browser_playable(&self) -> bool {
        false
    }
    /// A time series of plain 8-bit gray pictures that the server can encode to H.264 on the fly for playback (`live`): `gray_frame`
    /// then gives the frames, the same pixels the tiles show.
    fn live_gray(&self) -> bool {
        false
    }
    /// Width, height and the pixels (one byte each, row by row) of a frame of a `live_gray` series.
    fn gray_frame(&self, _frame: u32) -> Result<(u32, u32, std::sync::Arc<Vec<u8>>)> {
        err("this format has no gray frames")
    }
    /// One label per frame (`z=1.20 mm`, `3.50 s (42)`, ...); empty if the format has none.
    fn frame_labels(&self) -> Vec<String> {
        Vec::new()
    }
    /// Real positions of the frames of a z-stack and their unit, when the file knows them.
    fn z_positions(&self) -> Option<(Vec<f64>, String)> {
        None
    }
    /// True for formats whose pyramid levels can be displaced against each other (seen in Zeiss CZI read through
    /// slideio); the caller then measures `registration::estimate_level_offsets` once, stores the result and hands it to
    /// `DeepZoom::build`.
    fn needs_registration(&self) -> bool {
        false
    }
    /// True values (HU, signal, ...) of axial slice `z` as float32 in the pixel grid of the axial plane (`plane_dimensions(0)`,
    /// row-major), for programs that compute on them; `None` for readers that have no volume data.
    fn intensity_slice(&self, _z: u32) -> Option<Vec<f32>> {
        None
    }
    /// Problems found in the file that viewers should know about (`damaged_pyramid`: lower levels are not copies of level 0).
    fn issues(&self) -> Vec<String> {
        Vec::new()
    }
    /// Volumetric readers (NIfTI) can show the axial (0), coronal (1) and sagittal (2) reformat; `None` = no planes.
    fn plane_dimensions(&self, _plane: u32) -> Option<(u64, u64)> {
        None
    }
    /// Number of slices along the normal axis of the plane.
    fn plane_frames(&self, _plane: u32) -> u32 {
        1
    }
    fn plane_frame_descriptors(&self, _plane: u32) -> Vec<String> {
        Vec::new()
    }
    #[allow(clippy::too_many_arguments)]
    fn read_region_plane(
        &self,
        x: i64,
        y: i64,
        level: usize,
        w: u32,
        h: u32,
        frame: u32,
        _plane: u32,
    ) -> Result<RgbaImage> {
        self.read_region(x, y, level, w, h, frame)
    }
}

pub trait SlideExt: Slide {
    fn level_count(&self) -> usize {
        self.level_dimensions().len()
    }
    fn dimensions(&self) -> (u64, u64) {
        self.level_dimensions()[0]
    }
    /// `OpenSlide.get_thumbnail`: smallest suitable level, composited on the background, Lanczos-reduced to fit.
    fn thumbnail(&self, size: (u32, u32)) -> Result<image::RgbImage> {
        let (w, h) = self.dimensions();
        let ds = (w as f64 / size.0 as f64).max(h as f64 / size.1 as f64);
        let level = self.best_level_for_downsample(ds);
        let (lw, lh) = self.level_dimensions()[level];
        if lw.saturating_mul(lh) > THUMBNAIL_READ_PIXELS {
            return self.thumbnail_in_bands(size, level);
        }
        let tile = self.read_region(0, 0, level, lw as u32, lh as u32, 0)?;
        let bg = background(&self.properties());
        let rgb = composite(&tile, bg);
        let (tw, th) = fit(rgb.width(), rgb.height(), size.0, size.1);
        if (tw, th) == (rgb.width(), rgb.height()) {
            return Ok(rgb);
        }
        Ok(image::imageops::resize(
            &rgb,
            tw,
            th,
            image::imageops::FilterType::Lanczos3,
        ))
    }

    /// The thumbnail of a level that is too large to hold in memory (a slide without a small pyramid level: a 100 000 x 100 000
    /// pixel level would take 40 GB as RGBA): the level is read in bands of rows, each band is reduced to the rows it covers in the
    /// thumbnail (area average) and only the thumbnail is kept. Memory: one band, `THUMBNAIL_READ_PIXELS` pixels at most.
    fn thumbnail_in_bands(&self, size: (u32, u32), level: usize) -> Result<image::RgbImage> {
        let (lw, lh) = self.level_dimensions()[level];
        let down = self.level_downsamples().get(level).copied().unwrap_or(1.0);
        let bg = background(&self.properties());
        let (tw, th) = fit(
            lw.min(u32::MAX as u64) as u32,
            lh.min(u32::MAX as u64) as u32,
            size.0,
            size.1,
        );
        let (tw, th) = (tw.max(1) as usize, th.max(1) as usize);
        // sums of the source pixels per thumbnail pixel (x is reduced when a band is read, y over the bands)
        let mut sum = vec![[0u64; 3]; tw * th];
        let mut count = vec![0u32; tw * th];
        let band = (THUMBNAIL_READ_PIXELS / lw.max(1)).clamp(1, lh);
        let mut y = 0u64;
        while y < lh {
            let rows = band.min(lh - y);
            let tile = self.read_region(
                0,
                (down * y as f64) as i64,
                level,
                lw as u32,
                rows as u32,
                0,
            )?;
            let rgb = composite(&tile, bg);
            for (ry, row) in rgb.rows().enumerate() {
                let ty = ((y + ry as u64) * th as u64 / lh) as usize;
                for (rx, p) in row.enumerate() {
                    let i = ty.min(th - 1) * tw + (rx as u64 * tw as u64 / lw) as usize;
                    for c in 0..3 {
                        sum[i][c] += p[c] as u64;
                    }
                    count[i] += 1;
                }
            }
            y += rows;
        }
        let mut out = image::RgbImage::new(tw as u32, th as u32);
        for (i, p) in out.pixels_mut().enumerate() {
            let n = count[i].max(1) as u64;
            for c in 0..3 {
                p[c] = ((sum[i][c] + n / 2) / n) as u8;
            }
        }
        Ok(out)
    }
}
impl<T: Slide + ?Sized> SlideExt for T {}

/// A pyramid level larger than this (in pixels) is not read at once for a thumbnail, see `thumbnail_in_bands` (16 MP: 64 MB as RGBA).
const THUMBNAIL_READ_PIXELS: u64 = 16_000_000;

/// PIL `Image.thumbnail` size rule: keep the aspect ratio, never enlarge.
pub fn fit(w: u32, h: u32, mw: u32, mh: u32) -> (u32, u32) {
    if w <= mw && h <= mh {
        return (w, h);
    }
    let (fw, fh) = (mw as f64 / w as f64, mh as f64 / h as f64);
    if fw < fh {
        (mw, ((h as f64 * fw).round() as u32).max(1))
    } else {
        (((w as f64 * fh).round() as u32).max(1), mh)
    }
}

pub fn background(props: &HashMap<String, String>) -> [u8; 3] {
    props
        .get("openslide.background-color")
        .and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok())
        .map_or([255, 255, 255], |v| {
            [(v >> 16) as u8, (v >> 8) as u8, v as u8]
        })
}

/// Alpha-composites onto a solid background (`Image.composite(tile, bg, tile)`).
pub fn composite(tile: &RgbaImage, bg: [u8; 3]) -> image::RgbImage {
    let mut out = image::RgbImage::new(tile.width(), tile.height());
    for (o, p) in out.pixels_mut().zip(tile.pixels()) {
        let a = p[3] as u32;
        for c in 0..3 {
            o[c] = ((p[c] as u32 * a + bg[c] as u32 * (255 - a) + 127) / 255) as u8;
        }
    }
    out
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A single-level slide of 20 000 x 20 000 pixels (a 1.6 GB level as RGBA): left half red, right half blue.
    struct Huge {
        biggest: AtomicU64,
    }
    impl Slide for Huge {
        fn level_dimensions(&self) -> Vec<(u64, u64)> {
            vec![(20_000, 20_000)]
        }
        fn level_downsamples(&self) -> Vec<f64> {
            vec![1.0]
        }
        fn best_level_for_downsample(&self, _d: f64) -> usize {
            0
        }
        fn properties(&self) -> HashMap<String, String> {
            HashMap::new()
        }
        fn read_region(
            &self,
            x: i64,
            _y: i64,
            _l: usize,
            w: u32,
            h: u32,
            _f: u32,
        ) -> Result<RgbaImage> {
            self.biggest
                .fetch_max(w as u64 * h as u64, Ordering::Relaxed);
            Ok(RgbaImage::from_fn(w, h, |px, _| {
                if x + (px as i64) < 10_000 {
                    image::Rgba([255, 0, 0, 255])
                } else {
                    image::Rgba([0, 0, 255, 255])
                }
            }))
        }
    }

    #[test]
    fn a_level_too_large_for_memory_is_read_in_bands() {
        let s = Huge {
            biggest: AtomicU64::new(0),
        };
        let t = s.thumbnail((128, 128)).unwrap();
        assert_eq!((t.width(), t.height()), (128, 128));
        assert!(s.biggest.load(Ordering::Relaxed) <= THUMBNAIL_READ_PIXELS);
        assert_eq!(t.get_pixel(5, 64).0, [255, 0, 0]);
        assert_eq!(t.get_pixel(122, 64).0, [0, 0, 255]);
    }
}
