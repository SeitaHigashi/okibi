//! Helpers for the animated wallpaper subsurface: exact cover cropping and changed rectangles per frame step.

use crate::animation::Animation;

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

/// Tiles of `crop`, row by row, that hold a changed pixel.
struct Tiles {
    crop: Rect,
    /// Width of the frame that `crop` is cut from.
    src_w: usize,
    /// Edge of the square tiles that group changed pixels.
    tile: usize,
    cols: usize,
    changed: Vec<bool>,
}

impl Tiles {
    fn new(crop: Rect, src_w: usize) -> Tiles {
        // A small frame is scaled up on screen and its tiles with it, so finer tiles save the compositor work.
        let tile = if crop.w < 960 { 8 } else { 16 };
        let cols = crop.w.div_ceil(tile);
        Tiles { crop, src_w, tile, cols, changed: vec![false; cols * crop.h.div_ceil(tile)] }
    }

    /// Marks `count` consecutive frame pixels from index `start`, which may span rows.
    fn mark(&mut self, start: usize, count: usize) {
        let (mut i, end) = (start, start + count);
        while i < end {
            let (x, y) = (i % self.src_w, i / self.src_w);
            let stop = (x + end - i).min(self.src_w);
            i += stop - x;
            let (x0, x1) = (x.max(self.crop.x), stop.min(self.crop.x + self.crop.w));
            if x0 < x1 && (self.crop.y..self.crop.y + self.crop.h).contains(&y) {
                let row = (y - self.crop.y) / self.tile * self.cols;
                self.changed[row + (x0 - self.crop.x) / self.tile..=row + (x1 - 1 - self.crop.x) / self.tile]
                    .fill(true);
            }
        }
    }

    /// Marks every tile where the frames `a` and `b` differ.
    fn mark_difference(&mut self, a: &[u32], b: &[u32]) {
        let Rect { x, y, w, h } = self.crop;
        for row in 0..h {
            let line = (y + row) * self.src_w + x..(y + row) * self.src_w + x + w;
            let flags = &mut self.changed[row / self.tile * self.cols..];
            for ((a, b), flag) in a[line.clone()].chunks(self.tile).zip(b[line].chunks(self.tile)).zip(flags) {
                *flag |= a != b;
            }
        }
    }

    /// Groups the marked tiles into rectangles in `crop` coordinates and clears the marks. Each rectangle is grown
    /// by one pixel because bilinear scaling bleeds into the neighbours.
    fn take_rects(&mut self) -> Vec<Rect> {
        let (crop, tile, cols) = (self.crop, self.tile, self.cols);
        let mut done: Vec<Rect> = Vec::new();
        // Spans of the previous tile row that may still grow downwards.
        let mut open: Vec<Rect> = Vec::new();
        for (ty, changed) in (0..crop.h).step_by(tile).zip(self.changed.chunks(cols)) {
            let th = tile.min(crop.h - ty);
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
                let x = first * tile;
                let mut span = Rect { x, y: ty, w: (c * tile).min(crop.w) - x, h: th };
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
        self.changed.fill(false);
        done
    }
}

/// Merges the pair whose bounding box adds the least area until at most `max` rectangles remain.
pub fn limit(rects: &mut Vec<Rect>, max: usize) {
    let area = |r: Rect| (r.w * r.h) as i64;
    let union = |a: Rect, b: Rect| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
    };
    let added = |a: Rect, b: Rect| area(union(a, b)) - area(a) - area(b);
    let cheapest = |rects: &[Rect], i: usize| {
        let others = (0..rects.len()).filter(|&j| j != i);
        others.map(|j| (added(rects[i], rects[j]), j)).min().unwrap_or((i64::MAX, i))
    };
    let max = max.max(1);
    if rects.len() <= max {
        return;
    }
    // The cheapest partner of every rectangle, kept up to date so a merge does not compare all pairs again.
    let mut best: Vec<(i64, usize)> = (0..rects.len()).map(|i| cheapest(rects, i)).collect();
    while rects.len() > max {
        let Some(i) = (0..rects.len()).min_by_key(|&i| best[i].0) else { return };
        let (keep, gone) = (i.min(best[i].1), i.max(best[i].1));
        rects[keep] = union(rects[keep], rects[gone]);
        rects.swap_remove(gone);
        best.swap_remove(gone);
        let moved = rects.len();
        for k in 0..rects.len() {
            if k == keep || best[k].1 == keep || best[k].1 == gone {
                best[k] = cheapest(rects, k);
                continue;
            }
            if best[k].1 == moved {
                best[k].1 = gone;
            }
            best[k] = best[k].min((added(rects[k], rects[keep]), keep));
        }
    }
}

/// Damage for every frame step, computed once: element `i` is the change from frame `i - 1` to `i`
/// (element 0: from the last frame back to the first), in `crop` coordinates.
pub fn step_rects(anim: &Animation, crop: Rect, max: usize) -> Result<Vec<Vec<Rect>>, String> {
    let mut tiles = Tiles::new(crop, anim.width as usize);
    // to_vec: deltas need a writable frame; `first` stays shared with the animation.
    let mut frame = anim.first.pixels.to_vec();
    let mut scratch = Vec::new();
    let mut decomp = zstd::bulk::Decompressor::new().map_err(|e| format!("zstd: {e}"))?;
    let mut steps = vec![Vec::new(); anim.frame_count()];
    for (i, step) in steps.iter_mut().enumerate().skip(1) {
        // The delta already lists the changed pixels, so frames are not compared again.
        anim.apply_delta(i, &mut frame, &mut scratch, &mut decomp, |start, count| tiles.mark(start, count))?;
        *step = tiles.take_rects();
        limit(step, max);
    }
    tiles.mark_difference(&frame, &anim.first.pixels);
    steps[0] = tiles.take_rects();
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
        let old = vec![0u32; w * h];
        let mut new = old.clone();
        let mut tiles = Tiles::new(crop, w);
        tiles.mark_difference(&old, &new);
        assert!(tiles.take_rects().is_empty());
        // one pixel, a tile-crossing vertical pair, the last pixel, and one outside the crop
        let changed = [(0, 2), (20, 17), (20, 18), (49, 37), (5, 0)];
        for (x, y) in changed {
            new[y * w + x] = 1;
        }
        tiles.mark_difference(&old, &new);
        let rects = tiles.take_rects();
        for (x, y) in [(0, 0), (20, 15), (20, 16), (49, 35)] {
            assert!(rects.iter().any(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h), "{x},{y}");
        }
        assert!(rects.iter().all(|r| r.x + r.w <= crop.w && r.y + r.h <= crop.h));
        // marking the same pixels as runs gives the same rectangles
        for (x, y) in changed {
            tiles.mark(y * w + x, 1);
        }
        assert_eq!(tiles.take_rects(), rects);
        // the same columns in two tile rows merge into one span, grown by one pixel
        tiles.mark(22 * w + 20, 1);
        tiles.mark(10 * w + 20, 1);
        assert_eq!(tiles.take_rects(), [Rect { x: 15, y: 7, w: 10, h: 18 }]);
        assert!(tiles.take_rects().is_empty());
    }

    #[test]
    fn runs_wrap_rows_and_clip_to_the_crop() {
        let (w, h) = (100, 64);
        let crop = Rect { x: 20, y: 16, w: 60, h: 40 };
        for (start, count) in [(18 * w + 95, 30), (0, w * h), (20 * w + 70, 3 * w), (16 * w + 80, 40), (0, w)] {
            let old = vec![0u32; w * h];
            let mut new = old.clone();
            new[start..start + count].fill(1);
            let (mut runs, mut compared) = (Tiles::new(crop, w), Tiles::new(crop, w));
            runs.mark(start, count);
            compared.mark_difference(&old, &new);
            assert_eq!(runs.changed, compared.changed, "{start}+{count}");
        }
    }
}
