//! Hamamatsu NDPI, read natively by seeking: nothing of the file is read but the directories, the table of restart markers and the
//! bytes of the intervals a region needs.
//!
//! An NDPI is a TIFF whose levels are single JPEG "strips" (one JPEG of 100 000 x 100 000 pixels is normal) with a private table of
//! the file positions of its restart intervals (tag 65426), so that a region can be decoded without reading the rest. The offsets are
//! 32 bits wide; in a file over 4 GB (strips of 5 GB occur) the high bits are missing everywhere: in the directory pointers, in the
//! pointers to tag values, in the offset and byte count of a strip, and in the table itself (it wraps). libopenslide and slideio guess
//! the high bits from the position of the directory and fail on files whose strips are longer than 4 GB. Here they are found by looking
//! at the file: a strip starts with the JPEG start marker and ends with its end marker, the table starts at the first byte after the
//! JPEG header and only ever grows.

use crate::{err, Result, Slide, WsiError};
use image::{RgbImage, RgbaImage};
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    os::unix::fs::FileExt,
    sync::Arc,
    sync::Mutex,
};

/// Blocks in which a large region is decoded (a JPEG is at most 65 535 pixels wide, and memory stays small).
const BLOCK: u32 = 4096;
/// A level without restart intervals is decoded whole: not above this many pixels.
const WHOLE_MAX_PIXELS: u64 = 200_000_000;
/// The largest tag value that is read (the table of 23 gigapixels is 5 MB).
const MAX_VALUE_BYTES: u64 = 256 * 1024 * 1024;

const TAG_WIDTH: u16 = 256;
const TAG_LENGTH: u16 = 257;
const TAG_COMPRESSION: u16 = 259;
const TAG_STRIP_OFFSET: u16 = 273;
const TAG_STRIP_BYTES: u16 = 279;
const TAG_XRES: u16 = 282;
const TAG_YRES: u16 = 283;
const TAG_UNIT: u16 = 296;
const TAG_MAKE: u16 = 271;
const TAG_MODEL: u16 = 272;
const TAG_SOFTWARE: u16 = 305;
const TAG_DATETIME: u16 = 306;
const TAG_SOURCE_LENS: u16 = 65421;
const TAG_X_OFFSET: u16 = 65422;
const TAG_Y_OFFSET: u16 = 65423;
const TAG_FOCAL: u16 = 65424;
const TAG_MCU_STARTS: u16 = 65426;
const TAG_REFERENCE: u16 = 65427;
const TAG_PROPERTIES: u16 = 65449;

fn type_size(t: u16) -> u64 {
    match t {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => 1,
    }
}

/// One directory: the entries as (type, count, the 4 value bytes), and where it is.
struct Dir {
    at: u64,
    next32: u32,
    tags: HashMap<u16, (u16, u64, [u8; 4])>,
}

fn read_at(f: &File, off: u64, n: usize) -> Result<Vec<u8>> {
    let len = f
        .metadata()
        .map(|m| m.len())
        .map_err(|e| WsiError(e.to_string()))?;
    if off.checked_add(n as u64).is_none_or(|e| e > len) {
        return err(format!("NDPI: {n} bytes at {off} are outside the file"));
    }
    let mut b = vec![0u8; n];
    f.read_exact_at(&mut b, off)
        .map_err(|e| WsiError(format!("NDPI read at {off}: {e}")))?;
    Ok(b)
}

/// The directory at `at`, if there is a plausible one: entries in ascending tag order with known types.
fn read_dir(f: &File, at: u64) -> Option<Dir> {
    let n = u16::from_le_bytes(read_at(f, at, 2).ok()?[..2].try_into().ok()?) as usize;
    if !(4..=512).contains(&n) {
        return None;
    }
    let raw = read_at(f, at + 2, n * 12 + 4).ok()?;
    let mut tags = HashMap::new();
    let mut last = 0u16;
    for e in raw[..n * 12].as_chunks::<12>().0.iter() {
        let tag = u16::from_le_bytes([e[0], e[1]]);
        let typ = u16::from_le_bytes([e[2], e[3]]);
        if tag < last || !(1..=18).contains(&typ) {
            return None;
        }
        last = tag;
        let count = u32::from_le_bytes(e[4..8].try_into().ok()?) as u64;
        tags.insert(tag, (typ, count, e[8..12].try_into().ok()?));
    }
    let next32 = u32::from_le_bytes(raw[n * 12..].try_into().ok()?);
    let d = Dir { at, next32, tags };
    // a level, the macro picture or the map: the entries every one of them has
    (d.has(TAG_WIDTH) && d.has(TAG_LENGTH) && d.has(TAG_STRIP_OFFSET) && d.has(TAG_STRIP_BYTES))
        .then_some(d)
}

impl Dir {
    fn has(&self, t: u16) -> bool {
        self.tags.contains_key(&t)
    }

    /// The first value of a tag whose value sits in the entry itself.
    fn inline(&self, t: u16) -> Option<u64> {
        let (typ, _c, v) = *self.tags.get(&t)?;
        Some(match type_size(typ) {
            1 => v[0] as u64,
            2 => u16::from_le_bytes([v[0], v[1]]) as u64,
            _ => u32::from_le_bytes(v) as u64,
        })
    }

    /// The bytes of a tag's value: in the entry, or where its 32-bit pointer says. The pointer is a low half; of the candidates, nearest
    /// to the directory first, the first that `ok` accepts is read (the values of the first level sit at the start of the file, those of
    /// the others near their directory: what a value looks like decides).
    fn value(&self, f: &File, t: u16, ok: &dyn Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
        let (typ, count, v) = *self.tags.get(&t)?;
        let size = count.checked_mul(type_size(typ))?;
        if size <= 4 {
            return Some(v[..size as usize].to_vec());
        }
        if size > MAX_VALUE_BYTES {
            return None;
        }
        let (low, len) = (u32::from_le_bytes(v) as u64, f.metadata().ok()?.len());
        let mut cands: Vec<u64> = (0..=(len >> 32))
            .map(|k| low + (k << 32))
            .filter(|c| c.checked_add(size).is_some_and(|e| e <= len))
            .collect();
        cands.sort_by_key(|c| c.abs_diff(self.at));
        cands
            .into_iter()
            .find_map(|c| read_at(f, c, size as usize).ok().filter(|b| ok(b)))
    }

    fn text(&self, f: &File, t: u16) -> Option<String> {
        let b = self.value(f, t, &looks_like_text)?;
        Some(
            String::from_utf8_lossy(&b)
                .trim_end_matches('\0')
                .trim()
                .to_string(),
        )
    }

    /// A RATIONAL resolution in pixels per unit (3 centimetre, 2 inch) that gives 0.01 to 100 microns per pixel.
    fn resolution_raw(&self, f: &File, t: u16) -> Option<f64> {
        let micron = self.microns_per_unit()?;
        let value = |b: &[u8]| -> Option<f64> {
            let n = u32::from_le_bytes(b.get(0..4)?.try_into().ok()?) as f64;
            let d = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as f64;
            (d != 0.0 && n > 0.0).then_some(n / d)
        };
        let plausible = |b: &[u8]| value(b).is_some_and(|r| (0.01..=100.0).contains(&(micron / r)));
        value(&self.value(f, t, &plausible)?)
    }

    fn microns_per_unit(&self) -> Option<f64> {
        match self.inline(TAG_UNIT) {
            Some(3) => Some(10_000.0),
            Some(2) => Some(25_400.0),
            _ => None,
        }
    }

    fn float(&self, t: u16) -> Option<f32> {
        let (typ, _c, v) = *self.tags.get(&t)?;
        (typ == 11).then(|| f32::from_le_bytes(v))
    }

    fn signed(&self, t: u16) -> Option<i32> {
        let (typ, _c, v) = *self.tags.get(&t)?;
        (typ == 9 || typ == 4).then(|| i32::from_le_bytes(v))
    }
}

/// Text as the scanner writes it: printable characters, line breaks and the odd other byte.
fn looks_like_text(b: &[u8]) -> bool {
    let t = match b.iter().rposition(|&c| c != 0) {
        Some(p) => &b[..=p],
        None => return false,
    };
    t.iter()
        .filter(|&&c| matches!(c, 9 | 10 | 13 | 32..=126))
        .count()
        * 100
        >= t.len() * 97
}

/// Unwraps a table of 32-bit positions that only ever grow: whenever a value is smaller than the one before, another 2^32 has passed.
pub(crate) fn unwrap_monotonic(raw: &[u32]) -> Vec<u64> {
    let (mut high, mut prev) = (0u64, 0u32);
    raw.iter()
        .map(|&v| {
            if v < prev {
                high += 1 << 32;
            }
            prev = v;
            high + v as u64
        })
        .collect()
}

/// A JPEG strip in the file: its start, length and the parsed header.
struct Strip {
    start: u64,
    len: u64,
    /// SOI .. end of the SOS segment (the entropy-coded data follows)
    header: Vec<u8>,
    /// position of the height and width (2 bytes each, big endian) in `header`
    dims_at: usize,
    /// MCUs per restart interval, 0 = none
    restart: u32,
    mcu: (u32, u32),
}

/// Looks for the strip: `low_off` and `low_len` are the low 32 bits. The right one starts with the JPEG start marker and ends with the end marker.
fn find_strip(f: &File, low_off: u64, low_len: u64) -> Option<(u64, u64)> {
    let file_len = f.metadata().ok()?.len();
    for k in 0..=(file_len >> 32) {
        let start = low_off + (k << 32);
        if start + 4 > file_len || read_at(f, start, 2).ok()? != [0xff, 0xd8] {
            continue;
        }
        for j in 0..=(file_len >> 32) {
            let len = low_len + (j << 32);
            if start + len > file_len || len < 4 {
                continue;
            }
            if read_at(f, start + len - 2, 2).ok()? == [0xff, 0xd9] {
                return Some((start, len));
            }
        }
    }
    None
}

fn parse_header(f: &File, start: u64, len: u64) -> Result<Strip> {
    let head = read_at(f, start, len.min(1 << 20) as usize)?;
    if head[..2] != [0xff, 0xd8] {
        return err("NDPI: no JPEG at the start of the strip");
    }
    let (mut i, mut dims_at, mut restart, mut samp) = (2usize, None, 0u32, (1u32, 1u32));
    loop {
        if i + 4 > head.len() || head[i] != 0xff {
            return err("NDPI: damaged JPEG header");
        }
        let (m, l) = (
            head[i + 1],
            u16::from_be_bytes([head[i + 2], head[i + 3]]) as usize,
        );
        match m {
            0xc0 => {
                // baseline: precision, height, width, components with their sampling factors
                dims_at = Some(i + 5);
                let n = *head
                    .get(i + 9)
                    .ok_or_else(|| WsiError("NDPI: short JPEG header".into()))?
                    as usize;
                for c in 0..n {
                    let s = *head
                        .get(i + 11 + 3 * c)
                        .ok_or_else(|| WsiError("NDPI: short JPEG header".into()))?;
                    samp = (samp.0.max((s >> 4) as u32), samp.1.max((s & 15) as u32));
                }
            }
            0xc1..=0xc3 | 0xc5..=0xcf if m != 0xc4 && m != 0xc8 && m != 0xcc => {
                return err("NDPI: only baseline JPEG is supported");
            }
            0xdd => restart = u16::from_be_bytes([head[i + 4], head[i + 5]]) as u32,
            0xda => {
                let end = i + 2 + l;
                let dims_at = dims_at.ok_or_else(|| WsiError("NDPI: no frame header".into()))?;
                return Ok(Strip {
                    start,
                    len,
                    header: head[..end].to_vec(),
                    dims_at,
                    restart,
                    mcu: (8 * samp.0, 8 * samp.1),
                });
            }
            _ => {}
        }
        i += 2 + l;
    }
}

/// The restart intervals of a level: where each starts (relative to the strip) and how they lie in the picture.
struct Intervals {
    starts: Vec<u64>,
    tile: (u32, u32),
    per_row: u64,
}

/// Directories read at most: levels x focal planes (a z-stack of 100 planes has 600).
const MAX_DIRS: usize = 4096;

struct Level {
    file: Arc<File>,
    width: u64,
    height: u64,
    strip: Strip,
    intervals: Option<Intervals>,
    /// the whole level, decoded once, for levels without restart intervals
    whole: Mutex<Option<Arc<RgbImage>>>,
}

impl Level {
    /// The JPEG that holds `ntc` x `ntr` tiles from (`tc0`, `tr0`): the header of the file, with the size of the part, and the bytes of the intervals.
    fn compose(&self, iv: &Intervals, tc0: u64, tr0: u64, ntc: u64, ntr: u64) -> Result<Vec<u8>> {
        let mut out = self.strip.header.clone();
        let (w, h) = (ntc * iv.tile.0 as u64, ntr * iv.tile.1 as u64);
        let d = self.strip.dims_at;
        out[d..d + 2].copy_from_slice(&(h as u16).to_be_bytes());
        out[d + 2..d + 4].copy_from_slice(&(w as u16).to_be_bytes());
        let mut seq = 0u8;
        for tr in tr0..tr0 + ntr {
            for tc in tc0..tc0 + ntc {
                let idx = (tr * iv.per_row + tc) as usize;
                let from = *iv
                    .starts
                    .get(idx)
                    .ok_or_else(|| WsiError("NDPI: interval outside the table".into()))?;
                let to = match iv.starts.get(idx + 1) {
                    Some(n) => n - 2,           // the restart marker between the intervals
                    None => self.strip.len - 2, // the end marker
                };
                if to < from || to > self.strip.len {
                    return err("NDPI: damaged table of restart markers");
                }
                out.extend_from_slice(&read_at(
                    &self.file,
                    self.strip.start + from,
                    (to - from) as usize,
                )?);
                if tr + 1 < tr0 + ntr || tc + 1 < tc0 + ntc {
                    out.extend_from_slice(&[0xff, 0xd0 + (seq & 7)]);
                    seq = seq.wrapping_add(1);
                }
            }
        }
        out.extend_from_slice(&[0xff, 0xd9]);
        Ok(out)
    }

    fn whole(&self) -> Result<Arc<RgbImage>> {
        let mut g = self.whole.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = g.as_ref() {
            return Ok(i.clone());
        }
        if self.width * self.height > WHOLE_MAX_PIXELS || self.strip.len > MAX_VALUE_BYTES {
            return err("NDPI: a level without restart intervals is too large to decode");
        }
        let mut data = read_at(&self.file, self.strip.start, self.strip.len as usize)?;
        let d = self.strip.dims_at;
        data[d..d + 2].copy_from_slice(&(self.height as u16).to_be_bytes());
        data[d + 2..d + 4].copy_from_slice(&(self.width as u16).to_be_bytes());
        let img = decode(&data)?;
        let img = Arc::new(img);
        *g = Some(img.clone());
        Ok(img)
    }

    /// RGB of a region that lies inside the level, w x h at most `BLOCK` pixels.
    fn block(&self, x: u64, y: u64, w: u32, h: u32) -> Result<RgbImage> {
        let Some(iv) = &self.intervals else {
            let whole = self.whole()?;
            return Ok(
                image::imageops::crop_imm(whole.as_ref(), x as u32, y as u32, w, h).to_image(),
            );
        };
        let (tw, th) = (iv.tile.0 as u64, iv.tile.1 as u64);
        let (tc0, tc1) = (x / tw, (x + w as u64 - 1) / tw);
        let (tr0, tr1) = (y / th, (y + h as u64 - 1) / th);
        let jpeg = self.compose(iv, tc0, tr0, tc1 - tc0 + 1, tr1 - tr0 + 1)?;
        let img = decode(&jpeg)?;
        let (ox, oy) = (x - tc0 * tw, y - tr0 * th);
        if ox + w as u64 > img.width() as u64 || oy + h as u64 > img.height() as u64 {
            return err("NDPI: decoded part is smaller than expected");
        }
        Ok(image::imageops::crop_imm(&img, ox as u32, oy as u32, w, h).to_image())
    }
}

fn decode(jpeg: &[u8]) -> Result<RgbImage> {
    image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .map(|i| i.to_rgb8())
        .map_err(|e| WsiError(format!("NDPI JPEG: {e}")))
}

pub struct Ndpi {
    /// the levels of every focal plane, by ascending focal position
    frames: Vec<Vec<Level>>,
    /// the focal position of every plane in nanometres
    z_nm: Vec<i64>,
    dims: Vec<(u64, u64)>,
    downs: Vec<f64>,
    props: HashMap<String, String>,
    macro_: Option<Arc<RgbImage>>,
}

impl Ndpi {
    pub fn open(path: &str) -> Result<Self> {
        let f = Arc::new(File::open(path).map_err(|e| WsiError(format!("{path}: {e}")))?);
        let len = f.metadata().map_err(|e| WsiError(e.to_string()))?.len();
        let head = read_at(&f, 0, 8)?;
        if head[..4] != *b"II*\0" {
            return err("NDPI: not a little endian classic TIFF");
        }
        // the directories: the first pointer is a low half, every next one follows the one before
        let first32 = u32::from_le_bytes(head[4..8].try_into().expect("4 bytes")) as u64;
        let mut cur = (0..=(len >> 32))
            .map(|k| first32 + (k << 32))
            .find_map(|o| read_dir(&f, o))
            .ok_or_else(|| WsiError("NDPI: no directory found".into()))?;
        let mut dirs = Vec::new();
        loop {
            let (at, next32) = (cur.at, cur.next32 as u64);
            dirs.push(cur);
            if next32 == 0 || dirs.len() > MAX_DIRS {
                break;
            }
            let Some(next) = (0..=(len >> 32))
                .map(|k| next32 + (k << 32))
                .filter(|&o| o > at)
                .find_map(|o| read_dir(&f, o))
            else {
                break;
            };
            cur = next;
        }
        let first = &dirs[0];
        if first.has(TAG_MCU_STARTS) || first.float(TAG_SOURCE_LENS).is_some() {
            // an NDPI
        } else {
            return err("NDPI: not an NDPI file");
        }
        // the levels of every focal plane (tag 65424, in nanometres; a file without the tag has one plane at 0)
        let mut planes: BTreeMap<i64, Vec<(Level, f32)>> = BTreeMap::new();
        let mut macro_img = None;
        for d in &dirs {
            if d.inline(TAG_COMPRESSION) != Some(7) {
                continue; // the map (uncompressed grey) is not shown
            }
            let lens = d.float(TAG_SOURCE_LENS).unwrap_or(0.0);
            if lens == 0.0 {
                continue;
            }
            let (low_off, low_len) = (
                d.inline(TAG_STRIP_OFFSET).unwrap_or(0),
                d.inline(TAG_STRIP_BYTES).unwrap_or(0),
            );
            let Some((start, slen)) = find_strip(&f, low_off, low_len) else {
                return err("NDPI: the JPEG of a level cannot be found in the file");
            };
            let strip = parse_header(&f, start, slen)?;
            let (width, height) = (
                d.inline(TAG_WIDTH).unwrap_or(0),
                d.inline(TAG_LENGTH).unwrap_or(0),
            );
            if width == 0 || height == 0 {
                return err("NDPI: a level has no size");
            }
            if lens < 0.0 {
                // the macro picture: a small complete JPEG
                if macro_img.is_none() && slen <= MAX_VALUE_BYTES {
                    let mut data = read_at(&f, start, slen as usize)?;
                    let at = strip.dims_at;
                    data[at..at + 2].copy_from_slice(&(height as u16).to_be_bytes());
                    data[at + 2..at + 4].copy_from_slice(&(width as u16).to_be_bytes());
                    macro_img = decode(&data).ok().map(Arc::new);
                }
                continue;
            }
            let intervals = if strip.restart > 0 && d.has(TAG_MCU_STARTS) {
                Some(read_intervals(&f, d, &strip, width, height)?)
            } else {
                None
            };
            let z = d.signed(TAG_FOCAL).unwrap_or(0);
            planes.entry(z as i64).or_default().push((
                Level {
                    file: f.clone(),
                    width,
                    height,
                    strip,
                    intervals,
                    whole: Mutex::new(None),
                },
                lens,
            ));
        }
        if planes.is_empty() {
            return err("NDPI: no levels");
        }
        for l in planes.values_mut() {
            l.sort_by_key(|(l, _)| std::cmp::Reverse(l.width));
        }
        // the plane at 0 (or the middle one) sets the geometry; a plane that is not built the same way is left out
        let keys: Vec<i64> = planes.keys().copied().collect();
        let default_frame = keys.iter().position(|&z| z == 0).unwrap_or(keys.len() / 2);
        let shape = |l: &Vec<(Level, f32)>| -> Vec<(u64, u64)> {
            l.iter().map(|(l, _)| (l.width, l.height)).collect()
        };
        let reference = shape(&planes[&keys[default_frame]]);
        planes.retain(|_, l| shape(l) == reference);
        let z_nm: Vec<i64> = planes.keys().copied().collect();
        let frames: Vec<Vec<Level>> = planes
            .values_mut()
            .map(|l| std::mem::take(l).into_iter().map(|(l, _)| l).collect())
            .collect();
        let default_frame = z_nm.iter().position(|&z| z == 0).unwrap_or(z_nm.len() / 2);
        let lens0 = dirs
            .iter()
            .find_map(|d| d.float(TAG_SOURCE_LENS).filter(|v| *v > 0.0))
            .unwrap_or(0.0);
        let levels = &frames[default_frame];
        let dims: Vec<(u64, u64)> = levels.iter().map(|l| (l.width, l.height)).collect();
        let (w0, h0) = (dims[0].0 as f64, dims[0].1 as f64);
        let downs: Vec<f64> = dims
            .iter()
            .map(|d| (w0 / d.0 as f64 + h0 / d.1 as f64) / 2.0)
            .collect();
        let d0 = dirs
            .iter()
            .find(|d| d.float(TAG_SOURCE_LENS).is_some_and(|v| v > 0.0))
            .unwrap_or(first);
        let mut props = HashMap::from([
            ("openslide.vendor".to_string(), "hamamatsu".to_string()),
            (
                "openslide.background-color".to_string(),
                "ffffff".to_string(),
            ),
            ("openslide.objective-power".to_string(), lens0.to_string()),
            ("hamamatsu.SourceLens".to_string(), lens0.to_string()),
        ]);
        if let Some(m) = d0.microns_per_unit() {
            props.insert(
                "tiff.ResolutionUnit".into(),
                if m == 10_000.0 { "centimeter" } else { "inch" }.into(),
            );
            for (axis, tag) in [("x", TAG_XRES), ("y", TAG_YRES)] {
                if let Some(r) = d0.resolution_raw(&f, tag) {
                    props.insert(format!("openslide.mpp-{axis}"), (m / r).to_string());
                    props.insert(
                        format!("tiff.{}Resolution", axis.to_uppercase()),
                        r.to_string(),
                    );
                }
            }
        }
        if let Some(r) = d0.text(&f, TAG_REFERENCE).filter(|t| !t.is_empty()) {
            props.insert("hamamatsu.Reference".into(), r);
        }
        props.insert("openslide.level-count".into(), levels.len().to_string());
        for (i, l) in levels.iter().enumerate() {
            let (tw, th) = l.intervals.as_ref().map_or((l.width, l.height), |iv| {
                (iv.tile.0 as u64, iv.tile.1 as u64)
            });
            props.insert(format!("openslide.level[{i}].width"), l.width.to_string());
            props.insert(format!("openslide.level[{i}].height"), l.height.to_string());
            props.insert(
                format!("openslide.level[{i}].downsample"),
                downs[i].to_string(),
            );
            props.insert(format!("openslide.level[{i}].tile-width"), tw.to_string());
            props.insert(format!("openslide.level[{i}].tile-height"), th.to_string());
        }
        if let Some(m) = &macro_img {
            props.insert(
                "openslide.associated.macro.width".into(),
                m.width().to_string(),
            );
            props.insert(
                "openslide.associated.macro.height".into(),
                m.height().to_string(),
            );
        }
        for (key, tag) in [
            ("Make", TAG_MAKE),
            ("Model", TAG_MODEL),
            ("Software", TAG_SOFTWARE),
            ("DateTime", TAG_DATETIME),
        ] {
            if let Some(t) = d0.text(&f, tag).filter(|t| !t.is_empty()) {
                props.insert(format!("tiff.{key}"), t);
            }
        }
        if let Some(v) = d0.signed(TAG_X_OFFSET) {
            props.insert("hamamatsu.XOffsetFromSlideCentre".into(), v.to_string());
        }
        if let Some(v) = d0.signed(TAG_Y_OFFSET) {
            props.insert("hamamatsu.YOffsetFromSlideCentre".into(), v.to_string());
        }
        if let Some(text) = d0.text(&f, TAG_PROPERTIES) {
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    props.insert(format!("hamamatsu.{}", k.trim()), v.trim().to_string());
                }
            }
        }
        if frames.len() > 1 {
            props.insert("hamamatsu.FocalPlanes".into(), frames.len().to_string());
        }
        Ok(Self {
            frames,
            z_nm,
            dims,
            downs,
            props,
            macro_: macro_img,
        })
    }
}

fn read_intervals(f: &File, d: &Dir, strip: &Strip, width: u64, height: u64) -> Result<Intervals> {
    let (mw, mh) = (strip.mcu.0 as u64, strip.mcu.1 as u64);
    let (per_row_mcus, mcu_rows) = (width.div_ceil(mw), height.div_ceil(mh));
    let n = strip.restart as u64;
    let (tile, per_row, rows_per_tile) = if per_row_mcus.is_multiple_of(n) {
        ((n * mw, mh), per_row_mcus / n, 1)
    } else if n.is_multiple_of(per_row_mcus) {
        (
            (per_row_mcus * mw, n / per_row_mcus * mh),
            1,
            n / per_row_mcus,
        )
    } else {
        return err("NDPI: the restart interval does not fit the rows");
    };
    let expected = per_row * mcu_rows.div_ceil(rows_per_tile);
    let (typ, count, v) = *d
        .tags
        .get(&TAG_MCU_STARTS)
        .ok_or_else(|| WsiError("NDPI: no table".into()))?;
    if typ != 4 || count != expected {
        return err(format!(
            "NDPI: the table has {count} restart markers, {expected} expected"
        ));
    }
    // the table sits where the first of its positions is the first byte of entropy-coded data
    let file_len = f.metadata().map_err(|e| WsiError(e.to_string()))?.len();
    let size = count * 4;
    let entropy_start = strip.header.len() as u64;
    let low = u32::from_le_bytes(v) as u64;
    let at = (0..=(file_len >> 32))
        .map(|k| low + (k << 32))
        .filter(|c| c + size <= file_len)
        .find(|&c| {
            read_at(f, c, 4).is_ok_and(|b| {
                u32::from_le_bytes(b[..4].try_into().expect("4")) as u64 == entropy_start
            })
        })
        .ok_or_else(|| WsiError("NDPI: the table of restart markers cannot be found".into()))?;
    let raw = read_at(f, at, size as usize)?;
    let raw: Vec<u32> = raw
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    let starts = unwrap_monotonic(&raw);
    if starts.last().is_some_and(|&l| l + 2 > strip.len) {
        return err("NDPI: the table of restart markers does not fit the strip");
    }
    Ok(Intervals {
        starts,
        tile: (tile.0 as u32, tile.1 as u32),
        per_row,
    })
}

impl Slide for Ndpi {
    fn level_dimensions(&self) -> Vec<(u64, u64)> {
        self.dims.clone()
    }
    fn level_downsamples(&self) -> Vec<f64> {
        self.downs.clone()
    }
    /// OpenSlide: the level with the largest downsample that does not exceed the requested one
    fn best_level_for_downsample(&self, d: f64) -> usize {
        if d < self.downs[0] {
            return 0;
        }
        for (i, v) in self.downs.iter().enumerate().skip(1) {
            if d < *v {
                return i - 1;
            }
        }
        self.downs.len() - 1
    }
    fn properties(&self) -> HashMap<String, String> {
        self.props.clone()
    }
    fn frame_count(&self) -> u32 {
        self.frames.len() as u32
    }
    fn frame_kind(&self) -> crate::FrameKind {
        if self.frames.len() > 1 {
            crate::FrameKind::ZStack
        } else {
            crate::FrameKind::None
        }
    }
    fn frame_labels(&self) -> Vec<String> {
        if self.frames.len() < 2 {
            return Vec::new();
        }
        self.z_nm
            .iter()
            .map(|&z| format!("z={} µm", z as f64 / 1000.0))
            .collect()
    }
    fn z_positions(&self) -> Option<(Vec<f64>, String)> {
        (self.frames.len() > 1).then(|| {
            (
                self.z_nm.iter().map(|&z| z as f64 / 1000.0).collect(),
                "µm".to_string(),
            )
        })
    }
    fn associated_images(&self) -> Vec<String> {
        self.macro_.iter().map(|_| "macro".to_string()).collect()
    }
    fn associated_image(&self, name: &str) -> Result<RgbImage> {
        match (&self.macro_, name) {
            (Some(m), "macro") => Ok(m.as_ref().clone()),
            _ => err("no such associated image"),
        }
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
        let lv = self.frames[(frame as usize).min(self.frames.len() - 1)]
            .get(level)
            .ok_or_else(|| WsiError("Invalid level".into()))?;
        let ds = self.downs[level];
        // the location is in level-0 pixels
        let (lx, ly) = (
            (x as f64 / ds).floor() as i64,
            (y as f64 / ds).floor() as i64,
        );
        let mut out = RgbaImage::new(w, h); // transparent outside the slide
        let (x0, y0) = (lx.max(0), ly.max(0));
        let (x1, y1) = (
            (lx + w as i64).min(lv.width as i64),
            (ly + h as i64).min(lv.height as i64),
        );
        if x1 <= x0 || y1 <= y0 {
            return Ok(out);
        }
        let mut by = y0;
        while by < y1 {
            let bh = (y1 - by).min(BLOCK as i64);
            let mut bx = x0;
            while bx < x1 {
                let bw = (x1 - bx).min(BLOCK as i64);
                let rgb = lv.block(bx as u64, by as u64, bw as u32, bh as u32)?;
                for (px, py, p) in rgb.enumerate_pixels() {
                    out.put_pixel(
                        (bx - lx) as u32 + px,
                        (by - ly) as u32 + py,
                        image::Rgba([p[0], p[1], p[2], 255]),
                    );
                }
                bx += bw;
            }
            by += bh;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_that_wraps_at_4_gb_is_unwrapped() {
        let raw = [
            660u32,
            3_000_000_000,
            4_294_967_036,
            2320,
            900_000,
            4_000_000_000,
            5,
        ];
        let u = unwrap_monotonic(&raw);
        assert_eq!(u[2], 4_294_967_036);
        assert_eq!(u[3], 2320 + (1 << 32));
        assert_eq!(u[5], 4_000_000_000 + (1 << 32));
        assert_eq!(u[6], 5 + (2 << 32));
        assert!(u.windows(2).all(|w| w[0] < w[1]));
    }

    const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/tiny.ndpi");

    /// The whole level decoded straight from its JPEG (with the size put in), without the table of restart markers.
    fn reference(lv: &Level) -> RgbImage {
        let mut data = read_at(&lv.file, lv.strip.start, lv.strip.len as usize).unwrap();
        let d = lv.strip.dims_at;
        data[d..d + 2].copy_from_slice(&(lv.height as u16).to_be_bytes());
        data[d + 2..d + 4].copy_from_slice(&(lv.width as u16).to_be_bytes());
        decode(&data).unwrap()
    }

    #[test]
    fn the_miniature_ndpi_is_read_with_its_properties_and_macro_picture() {
        let n = Ndpi::open(FIXTURE).unwrap();
        assert_eq!(n.level_dimensions(), vec![(512, 256), (256, 128)]);
        assert_eq!(n.level_downsamples(), vec![1.0, 2.0]);
        let p = n.properties();
        assert_eq!(p["openslide.vendor"], "hamamatsu");
        assert_eq!(p["openslide.objective-power"], "20");
        assert!(
            p["openslide.mpp-x"].starts_with("2.29"),
            "{}",
            p["openslide.mpp-x"]
        );
        assert_eq!(p["hamamatsu.Product"], "TINY");
        assert_eq!(n.associated_images(), vec!["macro".to_string()]);
        assert_eq!(n.associated_image("macro").unwrap().dimensions(), (96, 32));
        // level 0 has restart intervals (tiles of 128 x 8), level 1 has none
        assert_eq!(
            n.frames[0][0].intervals.as_ref().map(|i| i.tile),
            Some((128, 8))
        );
        assert!(n.frames[0][1].intervals.is_none());
    }

    #[test]
    fn a_region_equals_the_same_part_of_the_whole_level() {
        let n = Ndpi::open(FIXTURE).unwrap();
        let whole = reference(&n.frames[0][0]);
        // not aligned to the intervals, spanning several tiles in both directions
        for (x, y, w, h) in [
            (100u32, 37u32, 200u32, 90u32),
            (0, 0, 512, 256),
            (511, 255, 1, 1),
            (127, 7, 2, 2),
        ] {
            let r = n.read_region(x as i64, y as i64, 0, w, h, 0).unwrap();
            for py in 0..h {
                for px in 0..w {
                    let (a, b) = (r.get_pixel(px, py), whole.get_pixel(x + px, y + py));
                    assert_eq!(
                        [a[0], a[1], a[2], a[3]],
                        [b[0], b[1], b[2], 255],
                        "at {x}+{px},{y}+{py}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_level_without_restart_intervals_and_the_edges_of_the_slide() {
        let n = Ndpi::open(FIXTURE).unwrap();
        let whole = reference(&n.frames[0][1]);
        // level 1: the location is in level-0 pixels (x2)
        let r = n.read_region(40, 20, 1, 60, 30, 0).unwrap();
        for (px, py, p) in r.enumerate_pixels() {
            let b = whole.get_pixel(20 + px, 10 + py);
            assert_eq!([p[0], p[1], p[2]], [b[0], b[1], b[2]]);
        }
        // partly outside: the part outside is transparent, the part inside is the slide
        let r = n.read_region(-10, -5, 0, 30, 20, 0).unwrap();
        assert_eq!(r.get_pixel(0, 0)[3], 0);
        assert_eq!(r.get_pixel(15, 10)[3], 255);
        assert_eq!(
            n.read_region(5000, 5000, 0, 10, 10, 0)
                .unwrap()
                .get_pixel(3, 3)[3],
            0
        );
    }

    #[test]
    fn focal_planes_are_the_frames_of_a_z_stack() {
        let n = Ndpi::open(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/tiny_z.ndpi"
        ))
        .unwrap();
        // three planes, the levels of the one at 0 are the pyramid
        assert_eq!(n.frame_count(), 3);
        assert_eq!(n.frame_kind(), crate::FrameKind::ZStack);
        assert_eq!(n.level_dimensions(), vec![(512, 256), (256, 128)]);
        assert_eq!(
            n.z_positions(),
            Some((vec![-0.5, 0.0, 0.5], "µm".to_string()))
        );
        assert_eq!(n.frame_labels(), vec!["z=-0.5 µm", "z=0 µm", "z=0.5 µm"]);
        // every plane has its own picture (the fixture shifts the red channel by 40 per plane)
        let red = |f| n.read_region(100, 50, 0, 8, 8, f).unwrap().get_pixel(0, 0)[0] as i32;
        assert!((red(1) - red(0) - 40).abs() <= 3, "{} {}", red(0), red(1));
        assert!((red(2) - red(1) - 40).abs() <= 3);
        // a frame past the end is the last one
        assert_eq!(red(9), red(2));
        // the stack without the focal tag is a single image
        let one = Ndpi::open(FIXTURE).unwrap();
        assert_eq!(one.frame_count(), 1);
        assert!(one.z_positions().is_none());
    }
}
