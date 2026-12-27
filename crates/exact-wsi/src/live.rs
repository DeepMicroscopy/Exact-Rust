//! Live H.264 for the viewer: a few frames of a gray time series (`Slide::gray_frame`) encoded on request into one *group of pictures*
//! (an IDR frame and the frames after it, no B-frames, so that decoding order is display order). The browser decodes these with
//! WebCodecs and draws them itself, so it controls exactly which frame is on display; a seek asks for the group of the frame.
//!
//! Wire format of a group (`pack`): `u32` number of frames (little endian), then per frame `u8` 1 = key frame and `u32` length and
//! the access unit (Annex B, the key frame carries SPS and PPS).

use crate::{err, Result, WsiError};
use ffmpeg_next as ff;
use std::sync::Arc;

/// Frames per group: one second of a Cellvizio recording, and the unit a seek costs at most.
pub const GOP: u32 = crate::LIVE_GOP;

pub struct Group {
    /// WebCodecs codec string (`avc1.42c01e`), from the SPS
    pub codec: String,
    /// coded size: the picture size rounded up to even numbers (the extra row and column repeat the edge)
    pub coded: (u32, u32),
    /// (is key frame, access unit)
    pub frames: Vec<(bool, Vec<u8>)>,
}

fn init() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = ff::init();
        ff::util::log::set_level(ff::util::log::Level::Error);
    });
}

/// Does this ffmpeg have the libx264 encoder? (Debian's libavcodec has; a minimal build may not: the viewer then reads frame by frame.)
pub fn has_encoder() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        init();
        ff::encoder::find_by_name("libx264").is_some()
    })
}

/// `avc1.PPCCLL` from the first SPS (NAL type 7) of an Annex B stream.
fn codec_string(au: &[u8]) -> Option<String> {
    let mut i = 0;
    while i + 4 < au.len() {
        let sc = if au[i..].starts_with(&[0, 0, 1]) {
            3
        } else if au[i..].starts_with(&[0, 0, 0, 1]) {
            4
        } else {
            i += 1;
            continue;
        };
        let n = i + sc;
        if au.get(n).is_some_and(|b| b & 0x1f == 7) && n + 3 < au.len() {
            return Some(format!(
                "avc1.{:02x}{:02x}{:02x}",
                au[n + 1],
                au[n + 2],
                au[n + 3]
            ));
        }
        i = n;
    }
    None
}

/// Encodes the frames (all `w` x `h`, gray) as one group at `fps`.
pub fn encode_group(w: u32, h: u32, fps: f64, frames: &[Arc<Vec<u8>>]) -> Result<Group> {
    init();
    if frames.is_empty() || fps <= 0.0 {
        return err("nothing to encode");
    }
    let e = |what: &str, x: ff::Error| WsiError(format!("encoder {what}: {x}"));
    let (cw, ch) = (w + (w & 1), h + (h & 1));
    let codec = ff::encoder::find_by_name("libx264")
        .ok_or_else(|| WsiError("this ffmpeg has no libx264 encoder".into()))?;
    let mut enc = ff::codec::context::Context::new_with_codec(codec)
        .encoder()
        .video()
        .map_err(|x| e("context", x))?;
    enc.set_width(cw);
    enc.set_height(ch);
    enc.set_format(ff::format::Pixel::YUV420P);
    let den = (fps * 1000.0).round().max(1.0) as i32;
    enc.set_time_base(ff::Rational::new(1000, den));
    enc.set_frame_rate(Some(ff::Rational::new(den, 1000)));
    enc.set_gop(GOP);
    enc.set_max_b_frames(0);
    let mut opts = ff::Dictionary::new();
    opts.set("preset", "ultrafast");
    opts.set("tune", "zerolatency");
    opts.set("profile", "baseline");
    opts.set("x264-params", "scenecut=0:repeat-headers=1:threads=1");
    let mut enc = enc.open_with(opts).map_err(|x| e("open", x))?;

    let mut out: Vec<(bool, Vec<u8>)> = Vec::with_capacity(frames.len());
    let drain =
        |enc: &mut ff::encoder::video::Encoder, out: &mut Vec<(bool, Vec<u8>)>| -> Result<()> {
            let mut pkt = ff::Packet::empty();
            loop {
                match enc.receive_packet(&mut pkt) {
                    Ok(()) => out.push((pkt.is_key(), pkt.data().unwrap_or_default().to_vec())),
                    Err(ff::Error::Other { errno }) if errno == ff::util::error::EAGAIN => {
                        return Ok(())
                    }
                    Err(ff::Error::Eof) => return Ok(()),
                    Err(x) => return Err(e("receive", x)),
                }
            }
        };
    for (i, g) in frames.iter().enumerate() {
        if g.len() != (w * h) as usize {
            return err("a gray frame of another size");
        }
        let mut f = ff::frame::Video::new(ff::format::Pixel::YUV420P, cw, ch);
        let stride = f.stride(0);
        {
            let y = f.data_mut(0);
            for row in 0..ch as usize {
                let src = &g[row.min(h as usize - 1) * w as usize..][..w as usize];
                let dst = &mut y[row * stride..][..cw as usize];
                dst[..w as usize].copy_from_slice(src);
                if cw > w {
                    dst[w as usize] = src[w as usize - 1];
                }
            }
        }
        for plane in 1..3 {
            let s = f.stride(plane);
            let d = f.data_mut(plane);
            for row in 0..(ch / 2) as usize {
                d[row * s..][..(cw / 2) as usize].fill(128);
            }
        }
        f.set_pts(Some(i as i64 * 1000));
        if i == 0 {
            f.set_kind(ff::util::picture::Type::I);
        }
        enc.send_frame(&f).map_err(|x| e("send", x))?;
        drain(&mut enc, &mut out)?;
    }
    enc.send_eof().map_err(|x| e("flush", x))?;
    drain(&mut enc, &mut out)?;
    if out.len() != frames.len() {
        return err("the encoder returned another number of frames");
    }
    let codec = out
        .first()
        .and_then(|f| codec_string(&f.1))
        .ok_or_else(|| WsiError("no SPS in the stream".into()))?;
    Ok(Group {
        codec,
        coded: (cw, ch),
        frames: out,
    })
}

/// The wire format of a group.
pub fn pack(g: &Group) -> Vec<u8> {
    let mut b = Vec::with_capacity(4 + g.frames.iter().map(|f| f.1.len() + 5).sum::<usize>());
    b.extend((g.frames.len() as u32).to_le_bytes());
    for (key, data) in &g.frames {
        b.push(u8::from(*key));
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(data);
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_decodes_back_to_the_same_number_of_pictures() {
        // 24 frames of a moving gradient, odd size
        let (w, h) = (101u32, 75u32);
        let frames: Vec<Arc<Vec<u8>>> = (0..GOP)
            .map(|f| {
                Arc::new(
                    (0..w * h)
                        .map(|i| ((i % w) as u8).wrapping_add(f as u8 * 5))
                        .collect(),
                )
            })
            .collect();
        let g = encode_group(w, h, 12.0, &frames).unwrap();
        assert_eq!(g.frames.len(), GOP as usize);
        assert!(
            g.frames[0].0 && g.frames[1..].iter().all(|f| !f.0),
            "one key frame, at the start"
        );
        assert_eq!(g.coded, (102, 76));
        assert!(g.codec.starts_with("avc1.42"), "{}", g.codec); // baseline profile
                                                                // decode with libav and compare the first picture with the source (lossy, but close)
        let dec = ff::decoder::find(ff::codec::Id::H264).unwrap();
        let mut d = ff::codec::context::Context::new_with_codec(dec)
            .decoder()
            .video()
            .unwrap();
        let mut seen = 0;
        let mut first_mean_err = None;
        for (_, au) in &g.frames {
            d.send_packet(&ff::Packet::copy(au)).unwrap();
            let mut fr = ff::frame::Video::empty();
            while d.receive_frame(&mut fr).is_ok() {
                if seen == 0 {
                    let s = fr.stride(0);
                    let mut err = 0u64;
                    for y in 0..h as usize {
                        for x in 0..w as usize {
                            err += (fr.data(0)[y * s + x] as i64
                                - frames[0][y * w as usize + x] as i64)
                                .unsigned_abs();
                        }
                    }
                    first_mean_err = Some(err as f64 / (w * h) as f64);
                }
                seen += 1;
            }
        }
        d.send_eof().unwrap();
        let mut fr = ff::frame::Video::empty();
        while d.receive_frame(&mut fr).is_ok() {
            seen += 1;
        }
        assert_eq!(seen, GOP);
        assert!(first_mean_err.unwrap() < 6.0, "{first_mean_err:?}");
        let p = pack(&g);
        assert_eq!(u32::from_le_bytes([p[0], p[1], p[2], p[3]]), GOP);
    }

    #[test]
    fn a_short_last_group_is_fine() {
        let f: Vec<Arc<Vec<u8>>> = (0..5).map(|i| Arc::new(vec![i * 40; 16 * 16])).collect();
        let g = encode_group(16, 16, 25.0, &f).unwrap();
        assert_eq!((g.frames.len(), g.coded), (5, (16, 16)));
    }
}
