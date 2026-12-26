use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::canvas::Canvas;
use crate::kaze::builtins::Texture;
use crate::kaze::Program;
use crate::pack::{Fit, MAX_WALLPAPER_DELTAS, MAX_WALLPAPER_FRAMES, MAX_WALLPAPER_TOTAL_PIXELS};
use crate::wallpaper::{self, Background, Wallpaper};

/// Each worker holds about three frames, so 4K needs roughly 100 MB per thread while preparing.
const MAX_PREPARE_THREADS: usize = 4;
const CACHE_MAGIC: &[u8; 8] = b"OKBKZ001";

/// A compiled kaze wallpaper program plus its theme settings.
#[derive(Debug, Clone)]
pub struct ProgramWallpaper {
    pub program: Program,
    pub source: String,
    /// Internal canvas size; None means render at the output pixel size.
    pub size: Option<[u32; 2]>,
    pub fps: u32,
    pub frames: usize,
    pub max_steps: u64,
    /// Parameter values in sorted-name order (matching compile time).
    pub params: Vec<f32>,
}

/// One animated wallpaper prepared for a particular output pixel size.
pub struct Animation {
    pub width: u32,
    pub height: u32,
    /// First frame, also used as the background image for effects' bg_* sampling.
    pub first: Arc<Background>,
    /// zstd-compressed delta frames for frame indices 1..frame_count, stored contiguously.
    delta_data: Vec<u8>,
    /// (offset, compressed len, raw len) of each delta in `delta_data`.
    delta_ranges: Vec<(usize, usize, usize)>,
    /// Start time of each frame within one loop, in milliseconds.
    starts_ms: Vec<u64>,
    pub total_ms: u64,
    /// 0 means infinite; n means the animation plays n times.
    pub loop_count: u32,
}

impl std::fmt::Debug for Animation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Animation")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("frames", &self.starts_ms.len())
            .field("total_ms", &self.total_ms)
            .field("loop_count", &self.loop_count)
            .field("delta_bytes", &self.delta_data.len())
            .finish()
    }
}

impl Animation {
    pub fn frame_count(&self) -> usize {
        self.starts_ms.len()
    }

    pub fn delta_bytes(&self) -> usize {
        self.delta_data.len()
    }

    /// Returns the frame index to display at `elapsed_ms` from the start.
    /// For finite animations that have finished, holds the last frame.
    pub fn frame_at(&self, elapsed_ms: u64) -> usize {
        let n = self.frame_count();
        if n <= 1 || self.total_ms == 0 {
            return 0;
        }
        if self.loop_count != 0 {
            let total = self.total_ms;
            let loops_done = elapsed_ms / total;
            if loops_done >= self.loop_count as u64 {
                return n - 1;
            }
        }
        let within = elapsed_ms % self.total_ms;
        let idx = self.starts_ms.partition_point(|&s| s <= within);
        idx.saturating_sub(1).min(n - 1)
    }

    pub fn is_finished(&self, elapsed_ms: u64) -> bool {
        self.loop_count != 0 && self.total_ms > 0 && elapsed_ms >= self.total_ms * self.loop_count as u64
    }

    /// Elapsed time (ms from start) of the next frame boundary after `elapsed_ms`,
    /// or None if a finite animation has finished.
    pub fn next_boundary_ms(&self, elapsed_ms: u64) -> Option<u64> {
        let n = self.frame_count();
        if n <= 1 || self.total_ms == 0 || self.is_finished(elapsed_ms) {
            return None;
        }
        let total = self.total_ms;
        let loop_idx = elapsed_ms / total;
        let idx = self.frame_at(elapsed_ms);
        if idx + 1 < n {
            Some(loop_idx * total + self.starts_ms[idx + 1])
        } else {
            let next_loop = loop_idx + 1;
            if self.loop_count != 0 && next_loop >= self.loop_count as u64 {
                Some(self.total_ms * self.loop_count as u64)
            } else {
                Some(next_loop * total)
            }
        }
    }

    /// Brings a buffer currently showing `current` to `target`, applying deltas.
    /// `current == None` means the buffer content is unknown and is reset to frame 0.
    #[cfg(test)]
    pub fn bring_to(&self, dst: &mut [u32], current: Option<usize>, target: usize) -> Result<usize, String> {
        let mut scratch = Vec::new();
        let mut decomp = zstd::bulk::Decompressor::new().map_err(|e| format!("zstd: {e}"))?;
        self.bring_to_reuse(dst, current, target, &mut scratch, &mut decomp)
    }

    /// Same as `bring_to`, reusing the scratch buffer and zstd decompressor.
    pub fn bring_to_reuse(
        &self,
        dst: &mut [u32],
        current: Option<usize>,
        target: usize,
        scratch: &mut Vec<u8>,
        decomp: &mut zstd::bulk::Decompressor,
    ) -> Result<usize, String> {
        let n = self.frame_count();
        if target >= n {
            return Err(format!("animation frame {target} out of range ({n})"));
        }
        if dst.len() < self.first.pixels.len() {
            return Err("animation buffer too small".into());
        }
        let mut cur = current;
        if cur.is_none() || cur.is_some_and(|c| c > target) {
            dst[..self.first.pixels.len()].copy_from_slice(&self.first.pixels);
            cur = Some(0);
        }
        let mut c = cur.unwrap();
        while c < target {
            c += 1;
            self.apply_delta(c, dst, scratch, decomp, |_, _| ())?;
        }
        Ok(c)
    }

    /// Turns frame `frame - 1` in `dst` into `frame`, reporting each changed run as (first pixel, count).
    pub fn apply_delta(
        &self,
        frame: usize,
        dst: &mut [u32],
        scratch: &mut Vec<u8>,
        decomp: &mut zstd::bulk::Decompressor,
        on_run: impl FnMut(usize, usize),
    ) -> Result<(), String> {
        let Some(&(off, len, raw_len)) = self.delta_ranges.get(frame - 1) else {
            return Err("missing animation delta".into());
        };
        if len == 0 {
            return Ok(());
        }
        let comp = &self.delta_data[off..off + len];
        if scratch.len() < raw_len {
            scratch.resize(raw_len, 0);
        }
        let n = decomp.decompress_to_buffer(comp, &mut &mut *scratch).map_err(|e| format!("animation delta: {e}"))?;
        apply_run_stream(&scratch[..n], dst, on_run)
    }
}

fn put_varint(mut v: u32, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn read_varint(raw: &[u8], pos: &mut usize) -> Result<u32, String> {
    let mut v = 0u32;
    let mut shift = 0u32;
    loop {
        let b = *raw.get(*pos).ok_or("truncated animation delta")?;
        *pos += 1;
        if shift >= 32 {
            return Err("invalid animation delta varint".into());
        }
        v |= ((b & 0x7f) as u32) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
    }
}

/// Encodes pixels that changed from `prev` to `cur` as a run stream of
/// (skip count, changed count, changed pixels...).
pub fn encode_delta_runs(prev: &[u32], cur: &[u32]) -> Vec<u8> {
    let mut raw = Vec::new();
    let n = cur.len().min(prev.len());
    let mut i = 0usize;
    while i < n {
        let mut skip = 0usize;
        while i < n && prev[i] == cur[i] {
            i += 1;
            skip += 1;
        }
        if i >= n {
            break;
        }
        let start = i;
        while i < n && prev[i] != cur[i] {
            i += 1;
        }
        let cnt = i - start;
        put_varint(skip as u32, &mut raw);
        put_varint(cnt as u32, &mut raw);
        for p in &cur[start..i] {
            raw.extend_from_slice(&p.to_le_bytes());
        }
    }
    raw
}

pub fn apply_run_stream(raw: &[u8], dst: &mut [u32], mut on_run: impl FnMut(usize, usize)) -> Result<(), String> {
    let mut pos = 0usize;
    let mut idx = 0usize;
    while pos < raw.len() {
        let skip = read_varint(raw, &mut pos)? as usize;
        let cnt = read_varint(raw, &mut pos)? as usize;
        idx = idx.checked_add(skip).ok_or("animation delta index overflow")?;
        let bytes = cnt.checked_mul(4).ok_or("animation delta count overflow")?;
        let end = idx.checked_add(cnt).ok_or("animation delta index overflow")?;
        if pos + bytes > raw.len() || end > dst.len() {
            return Err("animation delta out of bounds".into());
        }
        #[cfg(target_endian = "little")]
        unsafe {
            std::ptr::copy_nonoverlapping(raw.as_ptr().add(pos), dst[idx..end].as_mut_ptr() as *mut u8, bytes);
        }
        #[cfg(not(target_endian = "little"))]
        {
            let mut p = pos;
            for slot in &mut dst[idx..end] {
                *slot = u32::from_le_bytes([raw[p], raw[p + 1], raw[p + 2], raw[p + 3]]);
                p += 4;
            }
        }
        on_run(idx, cnt);
        idx = end;
        pos += bytes;
    }
    Ok(())
}

/// Composites the premultiplied canvas over the opaque backdrop as `0xFFRRGGBB` pixels.
fn composite_over_backdrop(canvas: &Canvas, backdrop: [u8; 4]) -> Vec<u32> {
    let [br, bg, bb, _] = backdrop.map(u32::from);
    let pixel = |c: &[u8; 4]| {
        let [b, g, r, a] = c.map(u32::from);
        let inv = 255 - a;
        let over = |fore: u32, back: u32| (fore + (back * inv + 127) / 255).min(255);
        0xFF00_0000 | (over(r, br) << 16) | (over(g, bg) << 8) | over(b, bb)
    };
    canvas.data.as_chunks::<4>().0.iter().map(pixel).collect()
}

/// Renders one frame of a kaze wallpaper program and fits it to `out_w x out_h`.
pub fn render_program_frame(
    wp: &ProgramWallpaper,
    textures: &[Texture],
    out_w: u32,
    out_h: u32,
    t: f32,
    fit: Fit,
    backdrop: [u8; 4],
) -> Result<Background, String> {
    let (cw, ch) = match wp.size {
        Some([w, h]) => (w, h),
        None => (out_w, out_h),
    };
    let canvas =
        wp.program.run_frame(cw, ch, t, None, textures, &wp.params, wp.max_steps).map_err(|e| e.to_string())?;
    let pixels = composite_over_backdrop(&canvas, backdrop);
    if (cw, ch) == (out_w, out_h) {
        return Ok(Background { width: out_w, height: out_h, pixels });
    }
    let rgba = pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
    wallpaper::render(&Wallpaper { width: cw, height: ch, rgba }, fit, backdrop, out_w, out_h)
}

/// Prepares output-sized delta frames from a kaze wallpaper program.
pub fn prepare_program(
    wp: &ProgramWallpaper,
    textures: &[Texture],
    target_w: u32,
    target_h: u32,
    fit: Fit,
    backdrop: [u8; 4],
) -> Result<Animation, String> {
    if target_w == 0 || target_h == 0 {
        return Err("wallpaper target size must not be zero".into());
    }
    if wp.frames == 0 || wp.frames > MAX_WALLPAPER_FRAMES {
        return Err(format!("wallpaper program has {} frames (max {MAX_WALLPAPER_FRAMES})", wp.frames));
    }
    let internal = wp.size.unwrap_or([target_w, target_h]);
    let total_pixels = internal[0] as u64 * internal[1] as u64 * wp.frames as u64;
    if total_pixels > MAX_WALLPAPER_TOTAL_PIXELS {
        return Err(format!(
            "wallpaper program renders {total_pixels} pixels to prepare (max {MAX_WALLPAPER_TOTAL_PIXELS}); lower size, fps, or duration"
        ));
    }
    let render =
        |n: usize| render_program_frame(wp, textures, target_w, target_h, n as f32 / wp.fps as f32, fit, backdrop);
    let first = Arc::new(render(0)?);
    let delta_bytes = AtomicUsize::new(0);
    // Frames depend only on their number, so each worker takes a consecutive range and re-renders its predecessor.
    let encode_range = |range: std::ops::Range<usize>| -> Result<Vec<(Vec<u8>, usize)>, String> {
        let mut prev = render(range.start - 1)?.pixels;
        let mut deltas = Vec::with_capacity(range.len());
        for n in range {
            let cur = render(n)?.pixels;
            let raw = encode_delta_runs(&prev, &cur);
            let comp = if raw.is_empty() {
                Vec::new()
            } else {
                zstd::stream::encode_all(&raw[..], 3).map_err(|e| format!("animation compress: {e}"))?
            };
            if delta_bytes.fetch_add(comp.len(), Ordering::Relaxed) + comp.len() > MAX_WALLPAPER_DELTAS {
                return Err(format!(
                    "wallpaper program changes too much per frame (more than {} MiB of deltas); lower size, fps, or duration",
                    MAX_WALLPAPER_DELTAS >> 20
                ));
            }
            deltas.push((comp, raw.len()));
            prev = cur;
        }
        Ok(deltas)
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_PREPARE_THREADS);
    let chunk = (wp.frames - 1).div_ceil(threads).max(1);
    let parts = std::thread::scope(|scope| {
        let workers: Vec<_> = (1..wp.frames)
            .step_by(chunk)
            .map(|start| start..(start + chunk).min(wp.frames))
            .map(|range| scope.spawn(|| encode_range(range)))
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap_or_else(|_| Err("wallpaper worker panicked".into())))
            .collect::<Result<Vec<_>, String>>()
    })?;
    let mut delta_data: Vec<u8> = Vec::with_capacity(delta_bytes.into_inner());
    let mut delta_ranges: Vec<(usize, usize, usize)> = Vec::with_capacity(wp.frames - 1);
    for (comp, raw_len) in parts.into_iter().flatten() {
        delta_ranges.push((delta_data.len(), comp.len(), raw_len));
        delta_data.extend_from_slice(&comp);
    }
    let starts_ms = (0..wp.frames as u64).map(|n| n * 1000 / wp.fps as u64).collect();
    let total_ms = ((wp.frames as u64 * 1000) / wp.fps as u64).max(1);
    Ok(Animation {
        width: target_w,
        height: target_h,
        first,
        delta_data,
        delta_ranges,
        starts_ms,
        total_ms,
        loop_count: 0,
    })
}

fn cache_dir() -> std::path::PathBuf {
    let base = if let Ok(x) = std::env::var("XDG_CACHE_HOME") {
        if !x.is_empty() {
            std::path::PathBuf::from(x)
        } else {
            home_dir().join(".cache")
        }
    } else {
        home_dir().join(".cache")
    };
    base.join("okibi")
}

fn home_dir() -> std::path::PathBuf {
    std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from("."))
}

fn cache_key(wp: &ProgramWallpaper, textures: &[Texture], tw: u32, th: u32, fit: Fit, backdrop: [u8; 4]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let mut meta = Vec::new();
    meta.extend_from_slice(&tw.to_le_bytes());
    meta.extend_from_slice(&th.to_le_bytes());
    meta.push(match fit {
        Fit::Cover => 0,
        Fit::Contain => 1,
        Fit::Center => 2,
        Fit::Tile => 3,
    });
    meta.extend_from_slice(&backdrop);
    meta.extend_from_slice(&wp.fps.to_le_bytes());
    meta.extend_from_slice(&(wp.frames as u32).to_le_bytes());
    meta.extend_from_slice(&wp.max_steps.to_le_bytes());
    match wp.size {
        Some([w, h]) => {
            meta.push(1);
            meta.extend_from_slice(&w.to_le_bytes());
            meta.extend_from_slice(&h.to_le_bytes());
        }
        None => meta.push(0),
    }
    for p in &wp.params {
        meta.extend_from_slice(&p.to_bits().to_le_bytes());
    }
    feed(&meta);
    feed(wp.source.as_bytes());
    for tex in textures {
        feed(&tex.width.to_le_bytes());
        feed(&tex.height.to_le_bytes());
        feed(&tex.rgba);
    }
    h
}

fn cache_path(
    wp: &ProgramWallpaper,
    textures: &[Texture],
    tw: u32,
    th: u32,
    fit: Fit,
    backdrop: [u8; 4],
) -> std::path::PathBuf {
    let key = cache_key(wp, textures, tw, th, fit, backdrop);
    cache_dir().join(format!("wall-v1-{key:016x}.bin"))
}

fn read_u32<R: std::io::Read>(r: &mut R) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).map_err(|e| format!("animation cache: {e}"))?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64<R: std::io::Read>(r: &mut R) -> Result<u64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| format!("animation cache: {e}"))?;
    Ok(u64::from_le_bytes(b))
}

fn load_cache(path: &std::path::Path) -> Result<Animation, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("animation cache: {e}"))?;
    let mut r = std::io::BufReader::new(file);
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic).map_err(|e| format!("animation cache: {e}"))?;
    if &magic != CACHE_MAGIC {
        return Err("animation cache: bad magic".into());
    }
    let width = read_u32(&mut r)?;
    let height = read_u32(&mut r)?;
    let loop_count = read_u32(&mut r)?;
    let total_ms = read_u64(&mut r)?;
    let frame_count = read_u32(&mut r)? as usize;
    if frame_count == 0 || frame_count > MAX_WALLPAPER_FRAMES || width == 0 || height == 0 {
        return Err("animation cache: invalid header".into());
    }
    let pixels = width as usize * height as usize;
    let mut starts_ms = Vec::with_capacity(frame_count);
    for _ in 0..frame_count {
        starts_ms.push(read_u64(&mut r)?);
    }
    let mut pixel_bytes = vec![0u8; pixels * 4];
    r.read_exact(&mut pixel_bytes).map_err(|e| format!("animation cache: {e}"))?;
    let mut first_pixels = vec![0u32; pixels];
    unsafe {
        std::ptr::copy_nonoverlapping(pixel_bytes.as_ptr(), first_pixels.as_mut_ptr() as *mut u8, pixel_bytes.len());
    }
    let mut delta_data = Vec::new();
    let mut delta_ranges = Vec::with_capacity(frame_count.saturating_sub(1));
    for _ in 1..frame_count {
        let len = read_u32(&mut r)? as usize;
        let raw_len = read_u32(&mut r)? as usize;
        let off = delta_data.len();
        delta_data.resize(off + len, 0);
        r.read_exact(&mut delta_data[off..off + len]).map_err(|e| format!("animation cache: {e}"))?;
        delta_ranges.push((off, len, raw_len));
    }
    let first = Arc::new(Background { width, height, pixels: first_pixels });
    Ok(Animation { width, height, first, delta_data, delta_ranges, starts_ms, total_ms, loop_count })
}

fn save_cache(path: &std::path::Path, anim: &Animation) -> Result<(), String> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("animation cache: {e}"))?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let result = (|| -> Result<(), String> {
        let file = std::fs::File::create(&tmp).map_err(|e| format!("animation cache: {e}"))?;
        let mut w = std::io::BufWriter::new(file);
        w.write_all(CACHE_MAGIC).map_err(|e| e.to_string())?;
        w.write_all(&anim.width.to_le_bytes()).map_err(|e| e.to_string())?;
        w.write_all(&anim.height.to_le_bytes()).map_err(|e| e.to_string())?;
        w.write_all(&anim.loop_count.to_le_bytes()).map_err(|e| e.to_string())?;
        w.write_all(&anim.total_ms.to_le_bytes()).map_err(|e| e.to_string())?;
        w.write_all(&(anim.starts_ms.len() as u32).to_le_bytes()).map_err(|e| e.to_string())?;
        for s in &anim.starts_ms {
            w.write_all(&s.to_le_bytes()).map_err(|e| e.to_string())?;
        }
        let first_bytes =
            unsafe { std::slice::from_raw_parts(anim.first.pixels.as_ptr() as *const u8, anim.first.pixels.len() * 4) };
        w.write_all(first_bytes).map_err(|e| e.to_string())?;
        for &(off, len, raw_len) in &anim.delta_ranges {
            w.write_all(&(len as u32).to_le_bytes()).map_err(|e| e.to_string())?;
            w.write_all(&(raw_len as u32).to_le_bytes()).map_err(|e| e.to_string())?;
            w.write_all(&anim.delta_data[off..off + len]).map_err(|e| e.to_string())?;
        }
        w.flush().map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Loads the prepared kaze wallpaper animation from the cache when possible,
/// otherwise renders the program frames and writes the cache for later runs.
pub fn prepare_program_cached(
    wp: &ProgramWallpaper,
    textures: &[Texture],
    target_w: u32,
    target_h: u32,
    fit: Fit,
    backdrop: [u8; 4],
) -> Result<Animation, String> {
    let path = cache_path(wp, textures, target_w, target_h, fit, backdrop);
    if let Ok(anim) = load_cache(&path) {
        return Ok(anim);
    }
    let anim = prepare_program(wp, textures, target_w, target_h, fit, backdrop)?;
    let _ = save_cache(&path, &anim);
    Ok(anim)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_runs_roundtrip() {
        let prev: Vec<u32> = (0..100).map(|i| 0xFF00_0000 | i).collect();
        let mut cur = prev.clone();
        cur[3] = 0xFFFF_0000;
        cur[4] = 0xFF00_FF00;
        cur[50] = 0xFF00_00FF;
        let raw = encode_delta_runs(&prev, &cur);
        let mut dst = prev.clone();
        apply_run_stream(&raw, &mut dst, |_, _| ()).unwrap();
        assert_eq!(dst, cur);
        let empty = encode_delta_runs(&cur, &cur);
        assert!(empty.is_empty());
        let mut same = cur.clone();
        apply_run_stream(&empty, &mut same, |_, _| ()).unwrap();
        assert_eq!(same, cur);
    }

    #[test]
    fn prepared_frames_match_direct_rendering() {
        // more frames than workers, so range boundaries are covered
        let src = "fn frame(t, w, h) {\n clear(0, 0, 0, 0.5)\n disc(t * 10, 4, 3, 1, 0.5, 0, 0.7)\n}\n";
        let wp = ProgramWallpaper {
            program: Program::compile(src, "wall.kaze", &[], &[]).unwrap(),
            source: src.to_string(),
            size: Some([32, 8]),
            fps: 10,
            frames: 23,
            max_steps: 1000,
            params: Vec::new(),
        };
        let backdrop = [16, 32, 64, 255];
        let anim = prepare_program(&wp, &[], 32, 8, Fit::Cover, backdrop).unwrap();
        assert_eq!(anim.frame_count(), 23);
        let mut dst = vec![0; 32 * 8];
        for n in 0..23usize {
            anim.bring_to(&mut dst, n.checked_sub(1), n).unwrap();
            let direct = render_program_frame(&wp, &[], 32, 8, n as f32 / 10.0, Fit::Cover, backdrop).unwrap();
            assert_eq!(dst, direct.pixels, "frame {n}");
        }
    }

    #[test]
    fn frame_timing() {
        let bg = Arc::new(Background { width: 1, height: 1, pixels: vec![0] });
        let anim = Animation {
            width: 1,
            height: 1,
            first: bg,
            delta_data: Vec::new(),
            delta_ranges: vec![(0, 0, 0), (0, 0, 0)],
            starts_ms: vec![0, 33, 67],
            total_ms: 100,
            loop_count: 0,
        };
        assert_eq!(anim.frame_at(0), 0);
        assert_eq!(anim.frame_at(32), 0);
        assert_eq!(anim.frame_at(33), 1);
        assert_eq!(anim.frame_at(66), 1);
        assert_eq!(anim.frame_at(67), 2);
        assert_eq!(anim.frame_at(100), 0);
        assert_eq!(anim.next_boundary_ms(0), Some(33));
        assert_eq!(anim.next_boundary_ms(33), Some(67));
        assert_eq!(anim.next_boundary_ms(67), Some(100));
        assert!(!anim.is_finished(1000));
    }

    #[test]
    fn bring_to_handles_wrap() {
        let bg = Arc::new(Background { width: 4, height: 1, pixels: vec![0xFF00_0000; 4] });
        let mut f1 = vec![0xFF00_0000u32; 4];
        f1[1] = 0xFF11_1111;
        let raw1 = encode_delta_runs(&bg.pixels, &f1);
        let mut f2 = f1.clone();
        f2[2] = 0xFF22_2222;
        let raw2 = encode_delta_runs(&f1, &f2);
        let d1 = zstd::stream::encode_all(&raw1[..], 1).unwrap();
        let d2 = zstd::stream::encode_all(&raw2[..], 1).unwrap();
        let mut delta_data = d1.clone();
        let off2 = delta_data.len();
        delta_data.extend_from_slice(&d2);
        let anim = Animation {
            width: 4,
            height: 1,
            first: bg.clone(),
            delta_data,
            delta_ranges: vec![(0, d1.len(), raw1.len()), (off2, d2.len(), raw2.len())],
            starts_ms: vec![0, 10, 20],
            total_ms: 30,
            loop_count: 0,
        };
        let mut dst = vec![0u32; 4];
        assert_eq!(anim.bring_to(&mut dst, None, 2).unwrap(), 2);
        assert_eq!(dst, f2);
        // Wrap back to frame 1 resets to frame 0 and applies delta 1.
        assert_eq!(anim.bring_to(&mut dst, Some(2), 1).unwrap(), 1);
        assert_eq!(dst, f1);
        // Reusing frame 1 at the same index is a no-op.
        assert_eq!(anim.bring_to(&mut dst, Some(1), 1).unwrap(), 1);
        assert_eq!(dst, f1);
    }

    #[test]
    fn cache_roundtrip() {
        let bg = Arc::new(Background { width: 2, height: 1, pixels: vec![0xFF00_0000, 0xFF00_0000] });
        let mut f1 = bg.pixels.clone();
        f1[0] = 0xFFFF_0000;
        let raw = encode_delta_runs(&bg.pixels, &f1);
        let comp = zstd::stream::encode_all(&raw[..], 1).unwrap();
        let anim = Animation {
            width: 2,
            height: 1,
            first: bg,
            delta_data: comp.clone(),
            delta_ranges: vec![(0, comp.len(), raw.len())],
            starts_ms: vec![0, 33],
            total_ms: 66,
            loop_count: 2,
        };
        let dir = std::env::temp_dir().join(format!("okibi-anim-cache-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.bin");
        save_cache(&path, &anim).unwrap();
        let loaded = load_cache(&path).unwrap();
        assert_eq!(loaded.width, 2);
        assert_eq!(loaded.height, 1);
        assert_eq!(loaded.starts_ms, vec![0, 33]);
        assert_eq!(loaded.total_ms, 66);
        assert_eq!(loaded.loop_count, 2);
        let mut dst = vec![0u32; 2];
        assert_eq!(loaded.bring_to(&mut dst, None, 1).unwrap(), 1);
        assert_eq!(dst, f1);
        assert!(loaded.is_finished(132));
        assert_eq!(loaded.frame_at(132), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn test_program(src: &str, frames: usize) -> ProgramWallpaper {
        let program = Program::compile(src, "wall.kaze", &[], &[]).unwrap();
        ProgramWallpaper {
            program,
            source: src.to_string(),
            size: Some([2, 1]),
            fps: 10,
            frames,
            max_steps: 100_000,
            params: Vec::new(),
        }
    }

    #[test]
    fn program_prepare_and_render() {
        let wp = test_program(
            r#"
fn frame(t, w, h) {
    clear(0, 0, 0, 1)
    let x = round(t * 10)
    plot(x, 0, 1, 0, 0, 1)
}
"#,
            2,
        );
        let anim = prepare_program(&wp, &[], 4, 2, Fit::Cover, [0, 0, 0, 255]).unwrap();
        assert_eq!(anim.frame_count(), 2);
        assert_eq!(anim.width, 4);
        assert_eq!(anim.height, 2);
        assert_eq!(anim.first.width, 4);
        let f0 = render_program_frame(&wp, &[], 4, 2, 0.0, Fit::Cover, [0, 0, 0, 255]).unwrap();
        let f1 = render_program_frame(&wp, &[], 4, 2, 0.1, Fit::Cover, [0, 0, 0, 255]).unwrap();
        assert_ne!(f0.pixels, f1.pixels);
        let mut dst = vec![0u32; 8];
        anim.bring_to(&mut dst, None, 1).unwrap();
        // f1 is frame index 1 (t=0.1)
        assert_eq!(dst, f1.pixels);
    }
}
