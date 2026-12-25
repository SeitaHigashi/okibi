//! Helpers for the animated wallpaper subsurface: exact cover cropping and changed-rectangle tracking.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_is_exact_or_refused() {
        assert_eq!(cover_crop(1152, 720, 1920, 1080), Some(Rect { x: 0, y: 36, w: 1152, h: 648 }));
        assert_eq!(cover_crop(1152, 720, 1920, 1200), Some(Rect { x: 0, y: 0, w: 1152, h: 720 }));
        assert_eq!(cover_crop(1152, 720, 1366, 768), None);
        assert_eq!(cover_crop(0, 720, 1920, 1080), None);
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
