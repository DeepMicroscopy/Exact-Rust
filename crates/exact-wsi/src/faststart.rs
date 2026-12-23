//! An MP4 whose index (`moov`) is behind the media data, read as if the index were in front ("faststart"), without writing a copy.
//!
//! The virtual file has the length of the original: `[0, mdat)` of the original, then the index with every chunk offset moved
//! by its own length, then `[mdat, moov)`, then what follows the index. A browser can start playing and seeking at once, the file on
//! disk stays byte for byte what was uploaded and no second copy is stored.

/// A piece of the virtual file.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Piece {
    /// `len` bytes of the original file from `off` on
    File { off: u64, len: u64 },
    /// bytes of the rewritten index
    Mem(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct Faststart {
    /// start of the first `mdat` in the original
    mdat: u64,
    /// start and length of the index in the original
    moov_at: u64,
    moov_len: u64,
    /// the index with moved chunk offsets
    moov: Vec<u8>,
    /// length of the file (the same as the original's)
    pub len: u64,
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Header of the box at the start of `b`: (type, header length, size), the size of a box that reaches to the end of `b` is `b.len()`.
fn header(b: &[u8]) -> Option<([u8; 4], usize, u64)> {
    if b.len() < 8 {
        return None;
    }
    let t = [b[4], b[5], b[6], b[7]];
    match be32(b) {
        1 if b.len() >= 16 => Some((t, 16, be64(&b[8..16]))),
        0 => Some((t, 8, b.len() as u64)),
        s => Some((t, 8, s as u64)),
    }
}

/// Moves the chunk offsets (`stco`, `co64`) in `moov` that point into `[from, to)` by `delta`. None if one does not fit.
fn shift(moov: &mut [u8], from: u64, to: u64, delta: u64) -> Option<()> {
    let (_, hl, size) = header(moov)?;
    walk(moov, hl, size as usize, from, to, delta)
}

fn walk(b: &mut [u8], start: usize, end: usize, from: u64, to: u64, delta: u64) -> Option<()> {
    let mut pos = start;
    while pos + 8 <= end {
        let (t, hl, size) = header(&b[pos..end])?;
        let size = size as usize;
        if size < hl || pos + size > end {
            return None;
        }
        match &t {
            b"trak" | b"mdia" | b"minf" | b"stbl" => {
                walk(b, pos + hl, pos + size, from, to, delta)?
            }
            b"stco" | b"co64" => {
                let wide = &t == b"co64";
                let w = if wide { 8 } else { 4 };
                let body = pos + hl + 4; // version and flags
                if body + 4 > pos + size {
                    return None;
                }
                let n = be32(&b[body..]) as usize;
                let first = body + 4;
                if first + n * w > pos + size {
                    return None;
                }
                for i in 0..n {
                    let at = first + i * w;
                    let o = if wide {
                        be64(&b[at..])
                    } else {
                        be32(&b[at..]) as u64
                    };
                    if o >= from && o < to {
                        let moved = o.checked_add(delta)?;
                        if wide {
                            b[at..at + 8].copy_from_slice(&moved.to_be_bytes());
                        } else {
                            b[at..at + 4]
                                .copy_from_slice(&u32::try_from(moved).ok()?.to_be_bytes());
                        }
                    }
                }
            }
            _ => {}
        }
        pos += size;
    }
    Some(())
}

impl Faststart {
    /// The layout of a file whose `moov` is behind its `mdat`; None for any other file (or one this cannot rewrite).
    pub fn open(path: &str) -> Option<Faststart> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(path).ok()?;
        let len = f.metadata().ok()?.len();
        let (mut pos, mut mdat, mut moov) = (0u64, None, None);
        for _ in 0..4096 {
            if pos + 8 > len {
                break;
            }
            f.seek(SeekFrom::Start(pos)).ok()?;
            let mut h = [0u8; 16];
            let got = f.read(&mut h).ok()?;
            let (t, _, size) = header(&h[..got])?;
            let size = if be32(&h) == 0 { len - pos } else { size };
            if size < 8 || pos + size > len {
                return None;
            }
            match &t {
                b"mdat" if mdat.is_none() => mdat = Some(pos),
                b"moov" => {
                    moov = Some((pos, size));
                    break;
                }
                _ => {}
            }
            pos += size;
        }
        let (moov_at, moov_len) = moov?;
        let mdat = mdat?;
        if moov_at < mdat || moov_len > 256 << 20 {
            return None;
        }
        f.seek(SeekFrom::Start(moov_at)).ok()?;
        let mut bytes = vec![0u8; moov_len as usize];
        f.read_exact(&mut bytes).ok()?;
        shift(&mut bytes, mdat, moov_at, moov_len)?;
        Some(Faststart {
            mdat,
            moov_at,
            moov_len,
            moov: bytes,
            len,
        })
    }

    /// The pieces that make up the bytes `[start, end]` (both included) of the virtual file.
    pub fn pieces(&self, start: u64, end: u64) -> Vec<Piece> {
        let end = end.min(self.len.saturating_sub(1));
        let mut out = Vec::new();
        if start > end {
            return out;
        }
        // (virtual start, length, source): the source of a File piece is its offset in the original
        let parts: [(u64, u64, Option<u64>); 4] = [
            (0, self.mdat, Some(0)),
            (self.mdat, self.moov_len, None),
            (
                self.mdat + self.moov_len,
                self.moov_at - self.mdat,
                Some(self.mdat),
            ),
            (
                self.moov_at + self.moov_len,
                self.len - self.moov_at - self.moov_len,
                Some(self.moov_at + self.moov_len),
            ),
        ];
        for (vs, vl, src) in parts {
            if vl == 0 {
                continue;
            }
            let (a, b) = (start.max(vs), end.min(vs + vl - 1));
            if a > b {
                continue;
            }
            match src {
                Some(o) => out.push(Piece::File {
                    off: o + (a - vs),
                    len: b - a + 1,
                }),
                None => out.push(Piece::Mem(
                    self.moov[(a - vs) as usize..=(b - vs) as usize].to_vec(),
                )),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((8 + body.len()) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(name);
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn the_index_is_read_in_front_and_the_offsets_follow() {
        let ftyp = boxed(b"ftyp", &[7; 8]);
        let mdat = boxed(b"mdat", &(0..100u8).collect::<Vec<_>>());
        let mdat_at = ftyp.len() as u64;
        // two chunks in the media data, one stale offset (before it) that must stay
        let mut stco = vec![0, 0, 0, 0, 0, 0, 0, 3];
        for o in [mdat_at + 8, mdat_at + 58, 4u64] {
            stco.extend_from_slice(&(o as u32).to_be_bytes());
        }
        let moov = boxed(
            b"moov",
            &boxed(
                b"trak",
                &boxed(
                    b"mdia",
                    &boxed(b"minf", &boxed(b"stbl", &boxed(b"stco", &stco))),
                ),
            ),
        );
        let file = [ftyp.clone(), mdat.clone(), moov.clone()].concat();
        let dir = std::env::temp_dir().join(format!("exact-fs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("slow.mp4");
        std::fs::write(&p, &file).unwrap();
        let fs = Faststart::open(p.to_str().unwrap()).unwrap();
        assert_eq!(fs.len, file.len() as u64);
        // assemble the whole virtual file, and a window of it
        let read = |a: u64, b: u64| -> Vec<u8> {
            fs.pieces(a, b)
                .into_iter()
                .flat_map(|pc| match pc {
                    Piece::File { off, len } => file[off as usize..(off + len) as usize].to_vec(),
                    Piece::Mem(m) => m,
                })
                .collect()
        };
        let all = read(0, fs.len - 1);
        assert_eq!(all.len(), file.len());
        assert_eq!(&all[..ftyp.len()], &ftyp[..]);
        assert_eq!(&all[ftyp.len() + 4..ftyp.len() + 8], b"moov");
        let after = ftyp.len() + moov.len();
        assert_eq!(&all[after..after + mdat.len()], &mdat[..]);
        // the offsets of the chunks moved by the length of the index; the stale one did not
        let tail = &all[ftyp.len()..after];
        let first = tail.len() - 12;
        let got: Vec<u32> = (0..3).map(|i| be32(&tail[first + i * 4..])).collect();
        assert_eq!(
            got,
            vec![
                (mdat_at + 8) as u32 + moov.len() as u32,
                (mdat_at + 58) as u32 + moov.len() as u32,
                4
            ]
        );
        // each chunk is where the offset says in the virtual file
        assert_eq!(all[got[0] as usize], 0);
        assert_eq!(all[got[1] as usize], 50);
        // a window across the pieces equals the same window of the whole
        assert_eq!(
            read(10, all.len() as u64 - 3),
            all[10..all.len() - 2].to_vec()
        );
        // a file with the index in front is not for this
        let fast = dir.join("fast.mp4");
        std::fs::write(&fast, [ftyp, moov, mdat].concat()).unwrap();
        assert!(Faststart::open(fast.to_str().unwrap()).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
