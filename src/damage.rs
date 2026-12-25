//! Helpers for the animated wallpaper subsurface: exact cover cropping and changed rectangles per frame step.

use crate::animation::Animation;

/// Tile edge used to group changed pixels.
const TILE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// The cover crop of a `bw x bh` frame shown at `lw x lh`, only if it falls on whole pixels.
pub fn cover_crop(bw: usize, bh: usize, lw: usize, lh: usize) -> Option<Rect> {
    if bw == 0 || bh == 0 || lw == 0 || lh == 0 {
        return None;
    }
    let (w, h) = if bw * lh > bh * lw {
        ((bh * lw).is_multiple_of(lh).then(|| bh * lw / lh)?, bh)
    } else {
        (bw, (bw * lh).is_multiple_of(lw).then(|| bw * lh / lw)?)
    };
    ((bw - w).is_multiple_of(2) && (bh - h).is_multiple_of(2)).then(|| Rect { x: (bw - w) / 2, y: (bh - h) / 2, w, h })
}

/// Copies `crop` of `src` (rows of `src_w`) into `dst` (`crop.w x crop.h`) and returns what changed, in `dst`
/// coordinates. Each rectangle is grown by one pixel because bilinear scaling bleeds into the neighbours.
pub fn copy_changed(src: &[u32], src_w: usize, crop: Rect, dst: &mut [u32]) -> Vec<Rect> {
    let cols = crop.w.div_ceil(TILE);
    let mut changed = vec![false; cols];
    let mut done: Vec<Rect> = Vec::new();
    // Spans of the previous tile row that may still grow downwards.
    let mut open: Vec<Rect> = Vec::new();
    for ty in (0..crop.h).step_by(TILE) {
        let th = TILE.min(crop.h - ty);
        changed.fill(false);
        for y in ty..ty + th {
            let start = (crop.y + y) * src_w + crop.x;
            let from = &src[start..start + crop.w];
            let to = &mut dst[y * crop.w..(y + 1) * crop.w];
            for ((a, b), flag) in from.chunks(TILE).zip(to.chunks_mut(TILE)).zip(&mut changed) {
                if a != &*b {
                    b.copy_from_slice(a);
                    *flag = true;
                }
            }
        }
        let mut row: Vec<Rect> = Vec::new();
        let mut c = 0;
        while c < cols {
            if !changed[c] {
                c += 1;
                continue;
            }
            let first = c;
            while c < cols && changed[c] {
                c += 1;
            }
            let x = first * TILE;
            let mut span = Rect { x, y: ty, w: (c * TILE).min(crop.w) - x, h: th };
            if let Some(i) = open.iter().position(|r| r.x == span.x && r.w == span.w) {
                let above = open.swap_remove(i);
                span.y = above.y;
                span.h += above.h;
            }
            row.push(span);
        }
        done.append(&mut open);
        open = row;
    }
    done.append(&mut open);
    for r in &mut done {
        let (x0, y0) = (r.x.saturating_sub(1), r.y.saturating_sub(1));
        *r = Rect { x: x0, y: y0, w: (r.x + r.w + 1).min(crop.w) - x0, h: (r.y + r.h + 1).min(crop.h) - y0 };
    }
    done
}

/// Merges the pair whose bounding box adds the least area until at most `max` rectangles remain.
pub fn limit(rects: &mut Vec<Rect>, max: usize) {
    let area = |r: Rect| (r.w * r.h) as i64;
    let union = |a: Rect, b: Rect| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
    };
    while rects.len() > max.max(1) {
        let (mut best, mut cost) = ((0, 1), i64::MAX);
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let added = area(union(rects[i], rects[j])) - area(rects[i]) - area(rects[j]);
                if added < cost {
                    (best, cost) = ((i, j), added);
                }
            }
        }
        let other = rects.swap_remove(best.1);
        rects[best.0] = union(rects[best.0], other);
    }
}

/// Damage for every frame step, computed once: element `i` is the change from frame `i - 1` to `i`
/// (element 0: from the last frame back to the first), in `crop` coordinates.
pub fn step_rects(anim: &Animation, crop: Rect, max: usize) -> Result<Vec<Vec<Rect>>, String> {
    let width = anim.width as usize;
    // to_vec: deltas need a writable frame; `first` stays shared with the animation.
    let mut frame = anim.first.pixels.to_vec();
    let mut shown = vec![0; crop.w * crop.h];
    copy_changed(&frame, width, crop, &mut shown);
    let mut scratch = Vec::new();
    let mut decomp = zstd::bulk::Decompressor::new().map_err(|e| format!("zstd: {e}"))?;
    let mut steps = vec![Vec::new(); anim.frame_count()];
    for (i, step) in steps.iter_mut().enumerate().skip(1) {
        anim.bring_to_reuse(&mut frame, Some(i - 1), i, &mut scratch, &mut decomp)?;
        *step = copy_changed(&frame, width, crop, &mut shown);
        limit(step, max);
    }
    steps[0] = copy_changed(&anim.first.pixels, width, crop, &mut shown);
    limit(&mut steps[0], max);
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::{prepare_program, ProgramWallpaper};
    use crate::kaze::Program;
    use crate::pack::Fit;

    #[test]
    fn crop_is_exact_or_refused() {
        assert_eq!(cover_crop(1152, 720, 1920, 1080), Some(Rect { x: 0, y: 36, w: 1152, h: 648 }));
        assert_eq!(cover_crop(1152, 720, 1920, 1200), Some(Rect { x: 0, y: 0, w: 1152, h: 720 }));
        assert_eq!(cover_crop(1152, 720, 1366, 768), None);
        assert_eq!(cover_crop(0, 720, 1920, 1080), None);
    }

    #[test]
    fn limit_keeps_coverage() {
        let r = |x, y| Rect { x, y, w: 2, h: 2 };
        let start = [r(0, 0), r(3, 0), r(40, 40), r(43, 40), r(0, 80)];
        let mut rects = start.to_vec();
        limit(&mut rects, 3);
        assert_eq!(rects.len(), 3);
        for a in start {
            assert!(rects.iter().any(|b| a.x >= b.x && a.y >= b.y && a.x + 2 <= b.x + b.w && a.y + 2 <= b.y + b.h));
        }
        assert!(rects.contains(&Rect { x: 0, y: 0, w: 5, h: 2 }));
    }

    #[test]
    fn steps_cover_the_loop_seam() {
        // one bright pixel moves right over three frames of a 64x1 wallpaper
        let src = "fn frame(t, w, h) {\n clear(0, 0, 0, 1)\n plot(round(t * 10) * 20, 0, 1, 0, 0, 1)\n}\n";
        let wp = ProgramWallpaper {
            program: Program::compile(src, "wall.kaze", &[], &[]).unwrap(),
            source: src.to_string(),
            size: Some([64, 1]),
            fps: 10,
            frames: 3,
            max_steps: 100_000,
            params: Vec::new(),
        };
        let anim = prepare_program(&wp, &[], 64, 1, Fit::Cover, [0, 0, 0, 255]).unwrap();
        let steps = step_rects(&anim, Rect { x: 0, y: 0, w: 64, h: 1 }, usize::MAX).unwrap();
        let hit = |step: usize, x: usize| steps[step].iter().any(|r| x >= r.x && x < r.x + r.w);
        assert!(hit(1, 0) && hit(1, 20) && !hit(1, 40));
        assert!(hit(2, 20) && hit(2, 40) && !hit(2, 0));
        // element 0 is the wrap from the last frame back to the first
        assert!(hit(0, 40) && hit(0, 0) && !hit(0, 20));
    }

    #[test]
    fn changed_rects_cover_every_difference() {
        let (w, h) = (50, 40);
        let crop = Rect { x: 0, y: 2, w, h: h - 4 };
        let mut src = vec![0u32; w * h];
        let mut dst = vec![0u32; w * crop.h];
        assert!(copy_changed(&src, w, crop, &mut dst).is_empty());
        // one pixel, a tile-crossing vertical pair, the last pixel, and one outside the crop
        for (x, y) in [(0, 2), (20, 17), (20, 18), (49, 37), (5, 0)] {
            src[y * w + x] = 1;
        }
        let rects = copy_changed(&src, w, crop, &mut dst);
        assert_eq!(dst, src[2 * w..38 * w]);
        for (x, y) in [(0, 0), (20, 15), (20, 16), (49, 35)] {
            assert!(rects.iter().any(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h), "{x},{y}");
        }
        assert!(rects.iter().all(|r| r.x + r.w <= crop.w && r.y + r.h <= crop.h));
        // the same columns in two tile rows merge into one span, grown by one pixel
        src[2 * w + 20 * w + 20] = 2;
        src[2 * w + 8 * w + 20] = 2;
        assert_eq!(copy_changed(&src, w, crop, &mut dst), [Rect { x: 15, y: 0, w: 18, h: 33 }]);
    }
}
