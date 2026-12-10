//! Compares the native NDPI reader with libopenslide on the same files: levels, properties and the pixels of regions at every level.
//! Usage: cargo run -p exact-wsi --example ndpi_compare -- <file.ndpi> [native|openslide|both]
//! `native` / `openslide` read only with that reader (to measure its time and memory from outside); `both` compares.
use exact_wsi::{ndpi::Ndpi, openslide::OpenSlidePool, Slide};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = &args[1];
    let mode = args.get(2).map_or("both", String::as_str);
    let t = Instant::now();
    let native = (mode != "openslide").then(|| Ndpi::open(path).expect("native open"));
    let t_native_open = t.elapsed();
    let t = Instant::now();
    let os = (mode != "native").then(|| OpenSlidePool::open_single(path).expect("openslide open"));
    let t_os_open = t.elapsed();
    println!("open: native {t_native_open:?}, openslide {t_os_open:?}");
    let any: &dyn Slide = match (&native, &os) {
        (Some(n), _) => n,
        (_, Some(o)) => o,
        _ => unreachable!(),
    };
    let dims = any.level_dimensions();
    let downs = any.level_downsamples();
    if let (Some(n), Some(o)) = (&native, &os) {
        println!(
            "levels equal: {}",
            n.level_dimensions() == o.level_dimensions()
        );
        println!(
            "   native    {:?}\n   openslide {:?}",
            n.level_dimensions(),
            o.level_dimensions()
        );
        let close = n
            .level_downsamples()
            .iter()
            .zip(o.level_downsamples())
            .all(|(a, b)| (a - b).abs() < 1e-6 * b);
        println!("downsamples equal: {close}");
        let (pn, po) = (n.properties(), o.properties());
        let mut differ = vec![];
        let mut only_native = vec![];
        for (k, v) in &pn {
            match po.get(k) {
                Some(w) if w == v => {}
                Some(w) => differ.push(format!("{k}: native {v:?} vs openslide {w:?}")),
                None => only_native.push(k.clone()),
            }
        }
        let only_os: Vec<_> = po
            .keys()
            .filter(|k| !pn.contains_key(*k))
            .cloned()
            .collect();
        println!(
            "properties: {} native, {} openslide, {} differ",
            pn.len(),
            po.len(),
            differ.len()
        );
        for d in differ.iter().take(15) {
            println!("   differ  {d}");
        }
        println!(
            "   only native ({}): {:?}",
            only_native.len(),
            &only_native[..only_native.len().min(6)]
        );
        let mut only_os = only_os;
        only_os.retain(|k| !k.starts_with("openslide.level["));
        only_os.sort();
        println!(
            "   only openslide, without openslide.level[..] ({}):",
            only_os.len()
        );
        for k in only_os.iter().chain(
            [
                "openslide.level[0].width".to_string(),
                "openslide.level[0].tile-width".to_string(),
                "openslide.level[0].tile-height".to_string(),
                "openslide.level[0].downsample".to_string(),
            ]
            .iter(),
        ) {
            println!(
                "      {k} = {:?}",
                po.get(k).map(|v| v.chars().take(70).collect::<String>())
            );
        }
        println!(
            "associated: native {:?}, openslide {:?}",
            n.associated_images(),
            o.associated_images()
        );
    }
    let (mut tn, mut to) = (0.0f64, 0.0f64);
    for (level, &(lw, lh)) in dims.iter().enumerate() {
        let (rw, rh) = (256u32.min(lw as u32), 256u32.min(lh as u32));
        let (mut n_reads, mut n_content) = (0, 0);
        let (mut sum, mut cnt, mut max, mut over2) = (0u64, 0u64, 0u8, 0u64);
        // a grid of positions over the slide (tissue and glass), plus the corners and a region reaching past the edge
        let mut spots: Vec<(i64, i64)> = vec![];
        for fy in [0.1, 0.3, 0.5, 0.7, 0.9] {
            for fx in [0.1, 0.3, 0.5, 0.7, 0.9] {
                spots.push((
                    ((lw as f64 * fx) as i64 - rw as i64 / 2).max(0),
                    ((lh as f64 * fy) as i64 - rh as i64 / 2).max(0),
                ));
            }
        }
        spots.push((0, 0));
        spots.push((lw as i64 - rw as i64, lh as i64 - rh as i64));
        spots.push((lw as i64 - rw as i64 / 2, lh as i64 - rh as i64 / 2)); // half outside
        for (x, y) in spots {
            let l0 = ((x as f64) * downs[level]) as i64;
            let l0y = ((y as f64) * downs[level]) as i64;
            let a = native.as_ref().map(|n| {
                let t = Instant::now();
                let r = n
                    .read_region(l0, l0y, level, rw, rh, 0)
                    .expect("native read");
                tn += t.elapsed().as_secs_f64();
                r
            });
            let b = os.as_ref().map(|o| {
                let t = Instant::now();
                let r = o
                    .read_region(l0, l0y, level, rw, rh, 0)
                    .expect("openslide read");
                to += t.elapsed().as_secs_f64();
                r
            });
            n_reads += 1;
            if let (Some(a), Some(b)) = (&a, &b) {
                let mut dark = false;
                for (p, q) in a.pixels().zip(b.pixels()) {
                    if p[3] != q[3] {
                        max = 255;
                        over2 += 1;
                    }
                    if p[3] == 0 {
                        continue;
                    }
                    dark |= p[0] < 200;
                    for c in 0..3 {
                        let d = p[c].abs_diff(q[c]);
                        sum += d as u64;
                        cnt += 1;
                        max = max.max(d);
                        over2 += (d > 2) as u64;
                    }
                }
                n_content += dark as i32;
            }
        }
        if cnt > 0 {
            println!(
                "level {level} ({lw}x{lh}): {n_reads} regions ({n_content} with tissue), mean |diff| {:.3}, max {max}, samples off by more than 2: {over2} of {cnt} ({:.4}%)",
                sum as f64 / cnt as f64,
                100.0 * over2 as f64 / cnt as f64
            );
        } else {
            println!("level {level} ({lw}x{lh}): {n_reads} regions read");
        }
    }
    println!("reading time: native {tn:.2}s, openslide {to:.2}s");
    // the deep zoom tiles that the viewer shows, over all zoom levels (the lowest ones come from different levels: OpenSlide makes up three)
    if let (Some(n), Some(o)) = (native, os) {
        let (dn, dos) = (
            exact_wsi::generator::DeepZoom::for_plane(std::sync::Arc::new(n), 0),
            exact_wsi::generator::DeepZoom::for_plane(std::sync::Arc::new(o), 0),
        );
        let tiles = dn.level_tiles().to_vec();
        for dz in (0..tiles.len()).rev().step_by(1) {
            let (cols, rows) = tiles[dz];
            let (mut sum, mut cnt, mut max, mut k) = (0u64, 0u64, 0u8, 0);
            for (tc, tr) in [
                (0, 0),
                (cols / 2, rows / 2),
                (cols - 1, rows - 1),
                (cols / 3, rows / 3),
                (cols * 2 / 3, rows / 2),
            ] {
                let (a, b) = (
                    dn.tile(dz, (tc, tr), 0).expect("native tile"),
                    dos.tile(dz, (tc, tr), 0).expect("openslide tile"),
                );
                if a.dimensions() != b.dimensions() {
                    println!(
                        "dz level {dz}: tile sizes differ {:?} vs {:?}",
                        a.dimensions(),
                        b.dimensions()
                    );
                    continue;
                }
                k += 1;
                for (p, q) in a.pixels().zip(b.pixels()) {
                    for c in 0..3 {
                        let d = p[c].abs_diff(q[c]);
                        sum += d as u64;
                        cnt += 1;
                        max = max.max(d);
                    }
                }
            }
            if dz >= tiles.len().saturating_sub(12) || dz < 4 {
                println!("dz level {dz:2} ({cols}x{rows} tiles): {k} tiles, mean |diff| {:.3}, max {max}", sum as f64 / cnt.max(1) as f64);
            }
        }
    }
}
