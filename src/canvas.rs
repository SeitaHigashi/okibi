/// Premultiplied ARGB8888 canvas, stored as bytes in BGRA order (little-endian ARGB8888).
#[derive(Debug, Clone)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// BGRA premultiplied bytes, length = width * height * 4.
    pub data: Vec<u8>,
}

#[inline]
fn to_u8(v: f32) -> u8 {
    if !v.is_finite() {
        return 0;
    }
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Canvas {
        Canvas { width, height, data: vec![0u8; width as usize * height as usize * 4] }
    }

    pub fn from_data(width: u32, height: u32, data: Vec<u8>) -> Canvas {
        Canvas { width, height, data }
    }

    pub fn fill_from(&mut self, other: &[u8]) {
        if other.len() == self.data.len() {
            self.data.copy_from_slice(other);
        }
    }

    #[inline]
    fn over_pixel(&mut self, x: i64, y: i64, r: f32, g: f32, b: f32, a: f32) {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return;
        }
        let a = if a.is_finite() { a.clamp(0.0, 1.0) } else { 0.0 };
        if a <= 0.0 {
            return;
        }
        let r = if r.is_finite() { r.clamp(0.0, 1.0) } else { 0.0 };
        let g = if g.is_finite() { g.clamp(0.0, 1.0) } else { 0.0 };
        let b = if b.is_finite() { b.clamp(0.0, 1.0) } else { 0.0 };
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let inv = 1.0 - a;
        let sa = a * 255.0;
        let sr = r * sa;
        let sg = g * sa;
        let sb = b * sa;
        let db = self.data[i] as f32 * inv + sb;
        let dg = self.data[i + 1] as f32 * inv + sg;
        let dr = self.data[i + 2] as f32 * inv + sr;
        let da = self.data[i + 3] as f32 * inv + sa;
        self.data[i] = (db + 0.5).min(255.0) as u8;
        self.data[i + 1] = (dg + 0.5).min(255.0) as u8;
        self.data[i + 2] = (dr + 0.5).min(255.0) as u8;
        self.data[i + 3] = (da + 0.5).min(255.0) as u8;
    }

    pub fn clear(&mut self, r: f32, g: f32, b: f32, a: f32) {
        let a = if a.is_finite() { a.clamp(0.0, 1.0) } else { 0.0 };
        let r = if r.is_finite() { r.clamp(0.0, 1.0) } else { 0.0 } * a;
        let g = if g.is_finite() { g.clamp(0.0, 1.0) } else { 0.0 } * a;
        let b = if b.is_finite() { b.clamp(0.0, 1.0) } else { 0.0 } * a;
        let px = [to_u8(b), to_u8(g), to_u8(r), to_u8(a)];
        for chunk in self.data.as_chunks_mut::<4>().0 {
            *chunk = px;
        }
    }

    pub fn plot(&mut self, x: f32, y: f32, r: f32, g: f32, b: f32, a: f32) {
        // Most pixels of a typical effect are transparent.
        if !x.is_finite() || !y.is_finite() || a <= 0.0 {
            return;
        }
        self.over_pixel(x.floor() as i64, y.floor() as i64, r, g, b, a);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, g: f32, b: f32, a: f32) {
        if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
            return;
        }
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let xs = x0.ceil() as i64;
        let ys = y0.ceil() as i64;
        let xe = x1.ceil() as i64;
        let ye = y1.ceil() as i64;
        let xs = xs.max(0);
        let ys = ys.max(0);
        let xe = xe.min(self.width as i64);
        let ye = ye.min(self.height as i64);
        for y in ys..ye {
            for x in xs..xe {
                self.over_pixel(x, y, r, g, b, a);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn disc(&mut self, cx: f32, cy: f32, rad: f32, r: f32, g: f32, b: f32, a: f32) {
        if !cx.is_finite() || !cy.is_finite() || !rad.is_finite() || rad <= 0.0 {
            return;
        }
        let x0 = ((cx - rad - 1.0).floor() as i64).max(0);
        let y0 = ((cy - rad - 1.0).floor() as i64).max(0);
        let x1 = ((cx + rad + 1.0).ceil() as i64).min(self.width as i64);
        let y1 = ((cy + rad + 1.0).ceil() as i64).min(self.height as i64);
        for y in y0..y1 {
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = (rad - dist + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.over_pixel(x, y, r, g, b, a * cov);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, r: f32, g: f32, b: f32, a: f32) {
        if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() || !width.is_finite() {
            return;
        }
        if width <= 0.0 {
            return;
        }
        let half = width * 0.5;
        let pad = half + 1.0;
        let bx0 = (x0.min(x1) - pad).floor() as i64;
        let by0 = (y0.min(y1) - pad).floor() as i64;
        let bx1 = (x0.max(x1) + pad).ceil() as i64;
        let by1 = (y0.max(y1) + pad).ceil() as i64;
        let bx0 = bx0.max(0);
        let by0 = by0.max(0);
        let bx1 = bx1.min(self.width as i64);
        let by1 = by1.min(self.height as i64);
        let vx = x1 - x0;
        let vy = y1 - y0;
        let len2 = vx * vx + vy * vy;
        for y in by0..by1 {
            for x in bx0..bx1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let t = if len2 > 0.0 { (((px - x0) * vx + (py - y0) * vy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let qx = x0 + vx * t;
                let qy = y0 + vy * t;
                let dist = ((px - qx) * (px - qx) + (py - qy) * (py - qy)).sqrt();
                let cov = (half - dist + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.over_pixel(x, y, r, g, b, a * cov);
                }
            }
        }
    }

    /// Converts premultiplied BGRA to straight RGBA for PNG output.
    pub fn to_straight_rgba(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.data.len()];
        for (src, dst) in self.data.as_chunks::<4>().0.iter().zip(out.as_chunks_mut::<4>().0.iter_mut()) {
            let a = src[3];
            if a == 0 {
                *dst = [0, 0, 0, 0];
            } else {
                let un = |c: u8| -> u8 { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
                dst[0] = un(src[2]);
                dst[1] = un(src[1]);
                dst[2] = un(src[0]);
                dst[3] = a;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_plot_and_over() {
        let mut c = Canvas::new(4, 4);
        c.clear(0.0, 0.0, 0.0, 0.0);
        c.plot(1.9, 2.1, 1.0, 0.0, 0.0, 1.0);
        let i = (2 * 4 + 1) * 4;
        assert_eq!(&c.data[i..i + 4], &[0, 0, 255, 255]);
        // 50% black over red: premultiplied (0.5,0,0,0.5)
        c.plot(1.0, 2.0, 0.0, 0.0, 0.0, 0.5);
        let i = (2 * 4 + 1) * 4;
        assert!((c.data[i + 2] as i32 - 128).abs() <= 1);
        assert!((c.data[i + 3] as i32 - 255).abs() <= 1);
        // out of bounds is ignored
        c.plot(-1.0, 0.0, 1.0, 1.0, 1.0, 1.0);
        c.plot(4.0, 0.0, 1.0, 1.0, 1.0, 1.0);
    }

    #[test]
    fn rect_disc_line() {
        let mut c = Canvas::new(16, 16);
        c.rect(2.0, 3.0, 5.0, 6.0, 1.0, 1.0, 1.0, 1.0);
        assert_eq!(c.data[(3 * 16 + 2) * 4 + 3], 255);
        assert_eq!(c.data[(3 * 16 + 5) * 4 + 3], 0);
        assert_eq!(c.data[(2 * 16 + 2) * 4 + 3], 0);
        assert_eq!(c.data[(6 * 16 + 2) * 4 + 3], 0);

        let mut d = Canvas::new(32, 32);
        d.disc(16.0, 16.0, 5.0, 1.0, 1.0, 1.0, 1.0);
        assert_eq!(d.data[(16 * 32 + 16) * 4 + 3], 255);
        assert_eq!(d.data[3], 0);

        let mut l = Canvas::new(32, 32);
        l.line(2.0, 2.0, 30.0, 30.0, 2.0, 1.0, 1.0, 1.0, 1.0);
        assert_eq!(l.data[(16 * 32 + 16) * 4 + 3], 255);
        assert_eq!(l.data[(2 * 32 + 30) * 4 + 3], 0);
    }

    #[test]
    fn straight_conversion() {
        let mut c = Canvas::new(1, 1);
        c.clear(1.0, 0.0, 0.0, 0.5);
        let rgba = c.to_straight_rgba();
        assert_eq!(rgba[3], 128);
        assert!(rgba[0] >= 254);
    }
}
