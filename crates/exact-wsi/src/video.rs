//! MP4/AVI (and anything else libav decodes) as a time series of frames, in process through the system ffmpeg
//! libraries. Replaces `util/video_handler.py` (OpenCV). Frames are decoded sequentially where possible and
//! looked up by index: a seek lands on the preceding keyframe and decoding runs forward to the target frame.

use crate::{err, formats::crop_transparent, Result, Slide, WsiError};
use ffmpeg_next as ff;
use image::RgbaImage;
use moka::sync::Cache;
use std::{collections::HashMap, sync::Mutex};

struct Decoder {
    input: ff::format::context::Input,
    decoder: ff::decoder::Video,
    scaler: ff::software::scaling::Context,
    stream: usize,
    /// index of the frame decoded last; None right after a seek
    last: Option<i64>,
    eof: bool,
}

// The libav contexts are not thread-affine; they are only ever touched under the `Video::dec` mutex.
unsafe impl Send for Decoder {}

pub struct Video {
    path: String,
    /// the browser can play the file itself (H.264 in MP4, constant frame rate, index first): see `browser_playable`
    direct: bool,
    width: u32,
    height: u32,
    frames: i64,
    pub fps: f64,
    pub codec: String,
    time_base: f64,
    start_pts: i64,
    dec: Mutex<Option<Decoder>>,
    cache: Cache<u32, std::sync::Arc<RgbaImage>>,
}

fn ferr(e: ff::Error) -> WsiError {
    WsiError(format!("video: {e}"))
}

impl Video {
    pub fn open(path: &str) -> Result<Self> {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| {
            let _ = ff::init();
            ff::util::log::set_level(ff::util::log::Level::Error);
        });
        let input = ff::format::input(&path).map_err(ferr)?;
        let st = input
            .streams()
            .best(ff::media::Type::Video)
            .ok_or_else(|| WsiError("no video stream".into()))?;
        // the nominal rate (as OpenCV reports it); the average rate drifts and would shift frame indices
        let nominal = st.rate();
        let rate = if nominal.denominator() != 0 && nominal.numerator() != 0 {
            nominal
        } else {
            st.avg_frame_rate()
        };
        let fps = if rate.denominator() != 0 {
            rate.numerator() as f64 / rate.denominator() as f64
        } else {
            0.0
        };
        let tb = st.time_base();
        let time_base = tb.numerator() as f64 / tb.denominator().max(1) as f64;
        let ctx = ff::codec::context::Context::from_parameters(st.parameters()).map_err(ferr)?;
        let codec = ctx.id().name().to_string();
        let video = ctx.decoder().video().map_err(ferr)?;
        let (width, height) = (video.width(), video.height());
        let mut frames = st.frames();
        if frames <= 0 && fps > 0.0 {
            frames = (st.duration() as f64 * time_base * fps).round() as i64;
        }
        if width == 0 || height == 0 || frames <= 0 {
            return err("video without frames");
        }
        let start = st.start_time();
        let direct = browser_playable(path);
        Ok(Self {
            path: path.to_string(),
            direct,
            width,
            height,
            frames,
            fps,
            codec,
            time_base,
            start_pts: if start == ff::ffi::AV_NOPTS_VALUE {
                0
            } else {
                start
            },
            dec: Mutex::new(None),
            cache: Cache::new(32),
        })
    }

    pub fn frame_descriptors(&self) -> Vec<String> {
        (0..self.frames)
            .map(|i| format!("{:.2}", i as f64 / self.fps))
            .collect()
    }

    fn start(&self) -> Result<Decoder> {
        let input = ff::format::input(&self.path).map_err(ferr)?;
        let st = input
            .streams()
            .best(ff::media::Type::Video)
            .ok_or_else(|| WsiError("no video stream".into()))?;
        let stream = st.index();
        let ctx = ff::codec::context::Context::from_parameters(st.parameters()).map_err(ferr)?;
        let decoder = ctx.decoder().video().map_err(ferr)?;
        let mut scaler = ff::software::scaling::Context::get(
            decoder.format(),
            decoder.width(),
            decoder.height(),
            ff::format::Pixel::RGBA,
            decoder.width(),
            decoder.height(),
            ff::software::scaling::Flags::BILINEAR,
        )
        .map_err(ferr)?;
        // The YUV -> RGB matrix of the file (swscale assumes BT.601 otherwise): BT.709 for HD material without a tag, as browsers and
        // players do, so that a frame read here looks like the one a browser plays.
        {
            use ff::color::{Range, Space};
            let table = match decoder.color_space() {
                Space::BT709 => ff::ffi::SWS_CS_ITU709,
                Space::BT470BG | Space::SMPTE170M => ff::ffi::SWS_CS_ITU601,
                Space::SMPTE240M => ff::ffi::SWS_CS_SMPTE240M,
                Space::BT2020NCL | Space::BT2020CL => ff::ffi::SWS_CS_BT2020,
                // untagged: HD is BT.709 and the rest BT.601 (JPEG-style material always), the rule browsers follow
                _ if decoder.format() == ff::format::Pixel::YUVJ420P
                    || decoder.format() == ff::format::Pixel::YUVJ422P =>
                {
                    ff::ffi::SWS_CS_ITU601
                }
                _ if decoder.height() >= 720 || decoder.width() > 1024 => ff::ffi::SWS_CS_ITU709,
                _ => ff::ffi::SWS_CS_ITU601,
            };
            let src_full = i32::from(
                decoder.color_range() == Range::JPEG
                    || decoder.format() == ff::format::Pixel::YUVJ420P,
            );
            // SAFETY: the scaler is a live SwsContext owned by `scaler`; the coefficient tables are static data of libswscale
            unsafe {
                let coeffs = ff::ffi::sws_getCoefficients(table);
                let dst = ff::ffi::sws_getCoefficients(ff::ffi::SWS_CS_DEFAULT);
                ff::ffi::sws_setColorspaceDetails(
                    scaler.as_mut_ptr(),
                    coeffs,
                    src_full,
                    dst,
                    1,
                    0,
                    1 << 16,
                    1 << 16,
                );
            }
        }
        Ok(Decoder {
            input,
            decoder,
            scaler,
            stream,
            last: None,
            eof: false,
        })
    }

    fn index_of(&self, pts: i64) -> i64 {
        (((pts - self.start_pts) as f64) * self.time_base * self.fps).round() as i64
    }

    /// Next decoded frame with its index; as RGBA only from a few frames before `want` on (the colour conversion is a good part of the
    /// cost, and the frames between the key frame and the wanted one are not needed).
    fn next_frame(&self, d: &mut Decoder, want: i64) -> Result<Option<(i64, Option<RgbaImage>)>> {
        let mut raw = ff::frame::Video::empty();
        loop {
            if d.decoder.receive_frame(&mut raw).is_ok() {
                let pts = raw.timestamp().or(raw.pts()).unwrap_or(0);
                let idx = self.index_of(pts);
                if idx + 3 < want {
                    return Ok(Some((idx, None)));
                }
                let mut out = ff::frame::Video::empty();
                d.scaler.run(&raw, &mut out).map_err(ferr)?;
                let (w, h, stride) = (out.width() as usize, out.height() as usize, out.stride(0));
                let data = out.data(0);
                let mut buf = Vec::with_capacity(w * h * 4);
                for row in 0..h {
                    buf.extend_from_slice(&data[row * stride..row * stride + w * 4]);
                }
                let img = RgbaImage::from_raw(w as u32, h as u32, buf)
                    .ok_or_else(|| WsiError("bad frame".into()))?;
                return Ok(Some((idx, Some(img))));
            }
            if d.eof {
                return Ok(None);
            }
            let mut sent = false;
            for (s, packet) in d.input.packets() {
                if s.index() == d.stream {
                    d.decoder.send_packet(&packet).map_err(ferr)?;
                    sent = true;
                    break;
                }
            }
            if !sent {
                d.eof = true;
                let _ = d.decoder.send_eof();
            }
        }
    }

    fn frame(&self, target: i64) -> Result<std::sync::Arc<RgbaImage>> {
        if let Some(f) = self.cache.get(&(target as u32)) {
            return Ok(f);
        }
        let mut guard = self.dec.lock().unwrap_or_else(|e| e.into_inner());
        // the tiles of one frame come in a crowd: whoever waited for the decoder finds the frame done by the one before
        if let Some(f) = self.cache.get(&(target as u32)) {
            return Ok(f);
        }
        if guard.is_none() {
            *guard = Some(self.start()?);
        }
        let d = guard.as_mut().expect("started");
        let near = d.last.is_some_and(|l| target > l && target - l <= 48);
        if !near {
            // seek to the keyframe before the target (AV_TIME_BASE units), then decode forward
            let ts = ((target as f64 / self.fps) * 1_000_000.0) as i64;
            let ts = (ts - 500_000).max(0);
            d.input.seek(ts, ..ts + 1).map_err(ferr)?;
            d.decoder.flush();
            d.last = None;
            d.eof = false;
        }
        loop {
            match self.next_frame(d, target)? {
                Some((idx, img)) => {
                    d.last = Some(idx);
                    if let Some(img) = img {
                        let img = std::sync::Arc::new(img);
                        self.cache.insert(idx.max(0) as u32, img.clone());
                        if idx >= target {
                            return Ok(img);
                        }
                    }
                }
                None => {
                    *guard = None;
                    return err("frame not found");
                }
            }
        }
    }
}

impl Slide for Video {
    fn level_dimensions(&self) -> Vec<(u64, u64)> {
        vec![(self.width as u64, self.height as u64)]
    }
    fn level_downsamples(&self) -> Vec<f64> {
        vec![1.0]
    }
    fn best_level_for_downsample(&self, _d: f64) -> usize {
        0
    }
    fn properties(&self) -> HashMap<String, String> {
        HashMap::from([
            ("openslide.background-color".into(), "000000".into()),
            ("openslide.mpp-x".into(), "0".into()),
            ("openslide.mpp-y".into(), "0".into()),
            ("openslide.objective-power".into(), "1".into()),
            ("openslide.vendor".into(), "MP4".into()),
        ])
    }
    fn frame_count(&self) -> u32 {
        self.frames as u32
    }
    fn frame_kind(&self) -> crate::FrameKind {
        crate::FrameKind::TimeSeries
    }
    fn frame_rate(&self) -> Option<f64> {
        (self.fps > 0.0).then_some(self.fps)
    }
    fn browser_playable(&self) -> bool {
        self.direct
    }
    fn frame_labels(&self) -> Vec<String> {
        self.frame_descriptors()
    }
    fn read_region(
        &self,
        x: i64,
        y: i64,
        level: usize,
        w: u32,
        h: u32,
        frame: u32,
    ) -> Result<RgbaImage> {
        if level != 0 {
            return err("Only level 0 is supported for video files.");
        }
        let idx = (frame as i64).clamp(0, self.frames - 1);
        match self.frame(idx) {
            Ok(img) => Ok(crop_transparent(&img, x, y, w, h)),
            // Django answers a failed frame read with a transparent tile
            Err(_) => Ok(RgbaImage::new(w, h)),
        }
    }
}

/// Whether the file can be played by a browser's own `<video>` element exactly as it is, and with the frame numbers of this reader
/// (`index = round(time * fps)`): MP4 or QuickTime with H.264 (baseline, main or high profile, 4:2:0, at most 4096 x 4096), a constant
/// frame rate, no rotation, a start at time 0. The index (`moov`) may also be behind the media data: the server then sends the file with the index moved to the front
/// (see `faststart`).
/// Everything else keeps being read frame by frame.
pub fn browser_playable(path: &str) -> bool {
    probe_playable(path).unwrap_or(false)
}

fn probe_playable(path: &str) -> Option<bool> {
    let lower = path.to_ascii_lowercase();
    if !(lower.ends_with(".mp4") || lower.ends_with(".m4v") || lower.ends_with(".mov"))
        || !(moov_first(path)? || crate::faststart::Faststart::open(path).is_some())
    {
        return Some(false);
    }
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = ff::init();
        ff::util::log::set_level(ff::util::log::Level::Error);
    });
    let input = ff::format::input(&path).ok()?;
    let st = input.streams().best(ff::media::Type::Video)?;
    let par = st.parameters();
    // SAFETY: `par` owns a valid AVCodecParameters for the lifetime of this function; only plain fields are read
    let (codec_id, profile, format, w, h, field_order, sar) = unsafe {
        let p = par.as_ptr();
        (
            (*p).codec_id,
            (*p).profile,
            (*p).format,
            (*p).width,
            (*p).height,
            (*p).field_order,
            (*p).sample_aspect_ratio,
        )
    };
    // square pixels: a browser stretches a picture with another pixel aspect, this reader does not
    if sar.num != 0 && sar.den != 0 && sar.num != sar.den {
        return Some(false);
    }
    if codec_id != ff::ffi::AVCodecID::AV_CODEC_ID_H264 {
        return Some(false);
    }
    // 66 baseline (578 constrained), 77 main, 100 high; 4:2:0 only (also the "full range" flavour)
    let profile_ok = matches!(profile, 66 | 77 | 100 | 578);
    let pix_ok = format == ff::ffi::AVPixelFormat::AV_PIX_FMT_YUV420P as i32
        || format == ff::ffi::AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32;
    let progressive = matches!(
        field_order,
        ff::ffi::AVFieldOrder::AV_FIELD_PROGRESSIVE | ff::ffi::AVFieldOrder::AV_FIELD_UNKNOWN
    );
    if !profile_ok || !pix_ok || !progressive || w <= 0 || h <= 0 || w > 4096 || h > 4096 {
        return Some(false);
    }
    // constant frame rate: the nominal and the average rate agree, and the number of frames fits the duration
    let (r, a) = (st.rate(), st.avg_frame_rate());
    if r.denominator() == 0 || r.numerator() == 0 || a.denominator() == 0 || a.numerator() == 0 {
        return Some(false);
    }
    let (rf, af) = (
        r.numerator() as f64 / r.denominator() as f64,
        a.numerator() as f64 / a.denominator() as f64,
    );
    if (rf - af).abs() > 0.002 * rf {
        return Some(false);
    }
    let tb = st.time_base();
    let tbf = tb.numerator() as f64 / tb.denominator().max(1) as f64;
    let start = st.start_time();
    if start != ff::ffi::AV_NOPTS_VALUE && (start as f64 * tbf).abs() > 0.5 / rf {
        return Some(false);
    }
    if st.frames() > 0
        && st.duration() > 0
        && ((st.duration() as f64 * tbf * rf) - st.frames() as f64).abs() > 1.5
    {
        return Some(false);
    }
    // a rotated recording is turned by the browser but not by this reader: the two would not agree
    if st.metadata().get("rotate").is_some_and(|v| v.trim() != "0") {
        return Some(false);
    }
    if st
        .side_data()
        .any(|d| d.kind() == ff::packet::side_data::Type::DisplayMatrix)
    {
        return Some(false);
    }
    Some(true)
}

/// Is the `moov` box (the index of an MP4 file) in front of the media data (`mdat`)? Reads only the box headers.
pub fn moov_first(path: &str) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut pos = 0u64;
    for _ in 0..64 {
        if pos + 8 > len {
            return Some(false);
        }
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut h = [0u8; 8];
        f.read_exact(&mut h).ok()?;
        let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        match &h[4..8] {
            b"moov" => return Some(true),
            b"mdat" => return Some(false),
            _ => {}
        }
        if size == 1 {
            let mut b = [0u8; 8];
            f.read_exact(&mut b).ok()?;
            size = u64::from_be_bytes(b);
        } else if size == 0 {
            return Some(false);
        }
        if size < 8 {
            return Some(false);
        }
        pos += size;
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_must_come_before_the_media_data() {
        let dir = std::env::temp_dir().join(format!("exact-moov-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let boxed = |name: &[u8; 4], body: usize| {
            let mut v = ((8 + body) as u32).to_be_bytes().to_vec();
            v.extend_from_slice(name);
            v.extend(std::iter::repeat_n(0u8, body));
            v
        };
        let fast = dir.join("fast.mp4");
        std::fs::write(
            &fast,
            [
                boxed(b"ftyp", 8),
                boxed(b"free", 4),
                boxed(b"moov", 20),
                boxed(b"mdat", 100),
            ]
            .concat(),
        )
        .unwrap();
        let slow = dir.join("slow.mp4");
        std::fs::write(
            &slow,
            [boxed(b"ftyp", 8), boxed(b"mdat", 100), boxed(b"moov", 20)].concat(),
        )
        .unwrap();
        assert_eq!(moov_first(fast.to_str().unwrap()), Some(true));
        assert_eq!(moov_first(slow.to_str().unwrap()), Some(false));
        assert!(!browser_playable(slow.to_str().unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
