use fast_image_resize::images::Image;
use fast_image_resize::{PixelType, ResizeAlg, ResizeOptions, Resizer};

use crate::pack::{Fit, MAX_IMAGE_DECODED, MAX_IMAGE_DIM};

#[derive(Debug, Clone)]
pub struct Wallpaper {
    pub width: u32,
    pub height: u32,
    /// RGBA, straight alpha, row-major.
    pub rgba: Vec<u8>,
}

/// Output-sized wallpaper in XRGB8888 as `0xFFRRGGBB` values.
#[derive(Debug, Clone)]
pub struct Background {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

impl Background {
    pub fn sample_rgb(&self, x: i64, y: i64) -> [f32; 3] {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return [0.0; 3];
        }
        let p = self.pixels[y as usize * self.width as usize + x as usize];
        [((p >> 16) & 0xFF) as f32 / 255.0, ((p >> 8) & 0xFF) as f32 / 255.0, (p & 0xFF) as f32 / 255.0]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geom {
    /// Resized source dimensions.
    pub rw: u32,
    pub rh: u32,
    /// Where the resized source is placed in the target (may be negative for center).
    pub ox: i64,
    pub oy: i64,
}

pub fn fit_geometry(sw: u32, sh: u32, tw: u32, th: u32, fit: Fit) -> Geom {
    if sw == 0 || sh == 0 || tw == 0 || th == 0 {
        return Geom { rw: tw.max(1), rh: th.max(1), ox: 0, oy: 0 };
    }
    let swf = sw as f64;
    let shf = sh as f64;
    let twf = tw as f64;
    let thf = th as f64;
    match fit {
        Fit::Cover => {
            let s = (twf / swf).max(thf / shf);
            let rw = ((swf * s).round() as u32).max(tw);
            let rh = ((shf * s).round() as u32).max(th);
            Geom { rw, rh, ox: -(((rw - tw) / 2) as i64), oy: -(((rh - th) / 2) as i64) }
        }
        Fit::Contain => {
            let s = (twf / swf).min(thf / shf);
            let rw = ((swf * s).round() as u32).clamp(1, tw);
            let rh = ((shf * s).round() as u32).clamp(1, th);
            Geom { rw, rh, ox: ((tw - rw) / 2) as i64, oy: ((th - rh) / 2) as i64 }
        }
        Fit::Center => Geom { rw: sw, rh: sh, ox: (tw as i64 - sw as i64) / 2, oy: (th as i64 - sh as i64) / 2 },
        Fit::Tile => Geom { rw: sw, rh: sh, ox: 0, oy: 0 },
    }
}

pub fn decode(data: &[u8]) -> Result<Wallpaper, String> {
    let img = image::load_from_memory(data).map_err(|e| format!("failed to decode image: {e}"))?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        return Err(format!("image dimensions {w}x{h} out of range"));
    }
    if w as u64 * h as u64 * 4 > MAX_IMAGE_DECODED {
        return Err("image too large".into());
    }
    let rgba = img.to_rgba8().into_raw();
    Ok(Wallpaper { width: w, height: h, rgba })
}

pub fn resize_rgba(src: &Wallpaper, dw: u32, dh: u32) -> Result<Wallpaper, String> {
    if src.width == dw && src.height == dh {
        return Ok(src.clone());
    }
    let src_img = Image::from_vec_u8(src.width, src.height, src.rgba.clone(), PixelType::U8x4)
        .map_err(|e| format!("resize source: {e}"))?;
    let mut dst_img = Image::new(dw, dh, PixelType::U8x4);
    let mut resizer = Resizer::new();
    let opts = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(fast_image_resize::FilterType::Lanczos3))
        .use_alpha(false);
    resizer.resize(&src_img, &mut dst_img, &opts).map_err(|e| format!("resize failed: {e}"))?;
    let rgba = dst_img.into_vec();
    Ok(Wallpaper { width: dw, height: dh, rgba })
}

fn sample(src: &Wallpaper, x: i64, y: i64) -> [u8; 4] {
    if x < 0 || y < 0 || x >= src.width as i64 || y >= src.height as i64 {
        return [0, 0, 0, 0];
    }
    let i = (y as usize * src.width as usize + x as usize) * 4;
    [src.rgba[i], src.rgba[i + 1], src.rgba[i + 2], src.rgba[i + 3]]
}

fn set_px(buf: &mut [u8], w: usize, x: usize, y: usize, c: [u8; 4]) {
    let i = (y * w + x) * 4;
    buf[i..i + 4].copy_from_slice(&c);
}

/// Fits and scales the decoded wallpaper to exactly `tw x th`.
pub fn render(wp: &Wallpaper, fit: Fit, backdrop: [u8; 4], tw: u32, th: u32) -> Result<Background, String> {
    if tw == 0 || th == 0 {
        return Err("target size must not be zero".into());
    }
    let geo = fit_geometry(wp.width, wp.height, tw, th, fit);
    let mut out = vec![0u8; tw as usize * th as usize * 4];
    let bg = [backdrop[0], backdrop[1], backdrop[2], 255];
    match fit {
        Fit::Cover | Fit::Contain => {
            let resized = resize_rgba(wp, geo.rw, geo.rh)?;
            if fit == Fit::Contain {
                for y in 0..th {
                    for x in 0..tw {
                        set_px(&mut out, tw as usize, x as usize, y as usize, bg);
                    }
                }
            }
            let dw = tw as i64;
            let dh = th as i64;
            let rw = geo.rw as i64;
            let rh = geo.rh as i64;
            let x_start = geo.ox.max(0);
            let y_start = geo.oy.max(0);
            let x_end = (geo.ox + rw).min(dw);
            let y_end = (geo.oy + rh).min(dh);
            for y in y_start..y_end {
                for x in x_start..x_end {
                    let c = sample(&resized, x - geo.ox, y - geo.oy);
                    set_px(&mut out, tw as usize, x as usize, y as usize, c);
                }
            }
        }
        Fit::Center => {
            for y in 0..th as i64 {
                for x in 0..tw as i64 {
                    let c = sample(wp, x - geo.ox, y - geo.oy);
                    let c = if c[3] == 0 { bg } else { c };
                    set_px(&mut out, tw as usize, x as usize, y as usize, c);
                }
            }
        }
        Fit::Tile => {
            for y in 0..th {
                for x in 0..tw {
                    let c = sample(wp, (x % wp.width) as i64, (y % wp.height) as i64);
                    let c = if c[3] == 0 { bg } else { c };
                    set_px(&mut out, tw as usize, x as usize, y as usize, c);
                }
            }
        }
    }
    let pixels = out
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| 0xFF00_0000 | ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32)
        .collect();
    Ok(Background { width: tw, height: th, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> Wallpaper {
        Wallpaper { width: w, height: h, rgba: c.repeat((w * h) as usize) }
    }

    #[test]
    fn geometry() {
        // cover fills and overflows the shorter axis
        let g = fit_geometry(100, 50, 80, 80, Fit::Cover);
        assert_eq!((g.rw, g.rh), (160, 80));
        assert_eq!(g.ox, -40);
        assert_eq!(g.oy, 0);
        // contain fits inside
        let g = fit_geometry(100, 50, 80, 80, Fit::Contain);
        assert_eq!((g.rw, g.rh), (80, 40));
        assert_eq!((g.ox, g.oy), (0, 20));
        let g = fit_geometry(100, 50, 80, 80, Fit::Center);
        assert_eq!((g.rw, g.rh), (100, 50));
        assert_eq!((g.ox, g.oy), (-10, 15));
    }

    #[test]
    fn render_cover_and_contain() {
        let wp = solid(10, 5, [255, 0, 0, 255]);
        let bg = render(&wp, Fit::Cover, [0, 0, 0, 255], 20, 20).unwrap();
        assert_eq!(bg.pixels.len(), 400);
        assert_eq!(bg.pixels[0], 0xFFFF0000);
        assert_eq!(bg.sample_rgb(19, 19), [1.0, 0.0, 0.0]);
        assert_eq!(bg.sample_rgb(-1, 0), [0.0; 3]);
        let bg = render(&wp, Fit::Contain, [16, 16, 20, 255], 20, 20).unwrap();
        assert_eq!(bg.pixels[0], 0xFF101014);
        assert_eq!(bg.pixels[20 * 9 + 10], 0xFFFF0000);
    }

    #[test]
    fn render_tile_and_center() {
        let mut wp = solid(2, 2, [255, 0, 0, 255]);
        wp.rgba[0..4].copy_from_slice(&[0, 255, 0, 255]);
        let bg = render(&wp, Fit::Tile, [0, 0, 0, 255], 4, 4).unwrap();
        assert_eq!(bg.pixels[0], 0xFF00FF00);
        assert_eq!(bg.pixels[1], 0xFFFF0000);
        assert_eq!(bg.pixels[4], 0xFFFF0000);
        assert_eq!(bg.pixels[5], 0xFFFF0000);
        let bg = render(&solid(2, 2, [0, 0, 255, 255]), Fit::Center, [1, 2, 3, 255], 6, 6).unwrap();
        assert_eq!(bg.pixels[0], 0xFF010203);
        assert_eq!(bg.pixels[2 * 6 + 2], 0xFF0000FF);
    }
}
