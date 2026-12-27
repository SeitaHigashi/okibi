use crate::canvas::Canvas;
use crate::kaze::batch::{Lanes, LANES};
use crate::wallpaper::Background;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Abs,
    Floor,
    Ceil,
    Round,
    Fract,
    Sqrt,
    Pow,
    Exp,
    Log,
    Log2,
    Sin,
    Cos,
    Tan,
    Atan,
    Atan2,
    Min,
    Max,
    Clamp,
    Mix,
    Step,
    Smoothstep,
    Sign,
    Mod,
    Hypot,
    Length,
    Hash1,
    Hash2,
    Noise1,
    Noise2,
    Fbm2,
    Clear,
    Plot,
    Rect,
    Disc,
    Line,
    BgR,
    BgG,
    BgB,
}

impl Builtin {
    pub fn from_name(name: &str) -> Option<Builtin> {
        use Builtin::*;
        Some(match name {
            "abs" => Abs,
            "floor" => Floor,
            "ceil" => Ceil,
            "round" => Round,
            "fract" => Fract,
            "sqrt" => Sqrt,
            "pow" => Pow,
            "exp" => Exp,
            "log" => Log,
            "log2" => Log2,
            "sin" => Sin,
            "cos" => Cos,
            "tan" => Tan,
            "atan" => Atan,
            "atan2" => Atan2,
            "min" => Min,
            "max" => Max,
            "clamp" => Clamp,
            "mix" => Mix,
            "step" => Step,
            "smoothstep" => Smoothstep,
            "sign" => Sign,
            "mod" => Mod,
            "hypot" => Hypot,
            "length" => Length,
            "hash1" => Hash1,
            "hash2" => Hash2,
            "noise1" => Noise1,
            "noise2" => Noise2,
            "fbm2" => Fbm2,
            "clear" => Clear,
            "plot" => Plot,
            "rect" => Rect,
            "disc" => Disc,
            "line" => Line,
            "bg_r" => BgR,
            "bg_g" => BgG,
            "bg_b" => BgB,
            _ => return None,
        })
    }

    pub fn arity(self) -> usize {
        use Builtin::*;
        match self {
            Abs | Floor | Ceil | Round | Fract | Sqrt | Exp | Log | Log2 | Sin | Cos | Tan | Atan | Sign => 1,
            Hash1 | Noise1 => 1,
            Pow | Atan2 | Min | Max | Step | Mod | Hypot | Length => 2,
            Hash2 | Noise2 => 2,
            Clamp | Mix | Smoothstep => 3,
            Fbm2 => 3,
            Clear => 4,
            Plot | BgR | BgG | BgB => {
                if self == Plot {
                    6
                } else {
                    2
                }
            }
            Rect => 8,
            Disc => 7,
            Line => 9,
        }
    }

    pub fn is_pure(self) -> bool {
        use Builtin::*;
        !self.draws() && !matches!(self, BgR | BgG | BgB)
    }

    /// Whether it changes the canvas.
    pub fn draws(self) -> bool {
        use Builtin::*;
        matches!(self, Clear | Plot | Rect | Disc | Line)
    }
}

pub fn floor_mod(a: f32, b: f32) -> f32 {
    if b == 0.0 {
        return f32::NAN;
    }
    a - b * (a / b).floor()
}

pub fn smoothstep_f(e0: f32, e1: f32, x: f32) -> f32 {
    if e0 == e1 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn to_int_bits(x: f32) -> u32 {
    if !x.is_finite() {
        return 0;
    }
    (x.floor() as i64) as u32
}

#[inline]
pub fn mix32(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h
}

#[inline]
fn hash_bits(xi: u32, yi: u32) -> u32 {
    mix32(xi ^ yi.rotate_left(16))
}

#[inline]
pub fn unit_hash(h: u32) -> f32 {
    // The cast through i32 is exact for 24 bits and has a vector instruction, unlike u32.
    ((h >> 8) as i32 as f32) / 16_777_216.0
}

#[inline]
pub fn hash1(n: f32) -> f32 {
    unit_hash(mix32(to_int_bits(n)))
}

#[inline]
pub fn hash2(x: f32, y: f32) -> f32 {
    unit_hash(hash_bits(to_int_bits(x), to_int_bits(y)))
}

#[inline]
pub fn noise1(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let i = x.floor();
    let f = x - i;
    let u = f * f * (3.0 - 2.0 * f);
    let xi = (i as i64) as u32;
    let a = unit_hash(mix32(xi));
    let b = unit_hash(mix32(xi.wrapping_add(1)));
    a + (b - a) * u
}

#[inline]
fn noise2_bits(xi: u32, yi: u32, ux: f32, uy: f32) -> f32 {
    let y0 = yi.rotate_left(16);
    let y1 = yi.wrapping_add(1).rotate_left(16);
    let x1 = xi.wrapping_add(1);
    let a = unit_hash(mix32(xi ^ y0));
    let b = unit_hash(mix32(x1 ^ y0));
    let c = unit_hash(mix32(xi ^ y1));
    let d = unit_hash(mix32(x1 ^ y1));
    let top = a + (b - a) * ux;
    let bottom = c + (d - c) * ux;
    top + (bottom - top) * uy
}

#[inline]
pub fn noise2(x: f32, y: f32) -> f32 {
    if !x.is_finite() || !y.is_finite() {
        return 0.0;
    }
    let ix = x.floor();
    let iy = y.floor();
    let fx = x - ix;
    let fy = y - iy;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    noise2_bits((ix as i64) as u32, (iy as i64) as u32, ux, uy)
}

fn octaves(oct: f32) -> i32 {
    if oct.is_finite() {
        oct.round().clamp(1.0, 8.0) as i32
    } else {
        1
    }
}

#[inline]
pub fn fbm2(x: f32, y: f32, oct: f32) -> f32 {
    if !x.is_finite() || !y.is_finite() {
        return 0.0;
    }
    let oct = octaves(oct);
    let mut fx = x;
    let mut fy = y;
    let mut amp = 1.0f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    for _ in 0..oct {
        let ix = fx.floor();
        let iy = fy.floor();
        let ux0 = fx - ix;
        let uy0 = fy - iy;
        let ux = ux0 * ux0 * (3.0 - 2.0 * ux0);
        let uy = uy0 * uy0 * (3.0 - 2.0 * uy0);
        sum += amp * noise2_bits((ix as i64) as u32, (iy as i64) as u32, ux, uy);
        norm += amp;
        fx *= 2.0;
        fy *= 2.0;
        amp *= 0.5;
    }
    sum / norm
}

/// `fbm2` for every lane, written to `x`. Bit-identical to calling `fbm2` in a loop.
pub fn fbm2_lanes(x: &mut Lanes, y: &Lanes, oct: &Lanes) {
    // In this range every octave fits an i32, and one octave count serves all lanes.
    let in_range = |v: &f32| v.abs() < 8_000_000.0;
    if !(x.iter().all(in_range) && y.iter().all(in_range) && oct.iter().all(|o| *o == oct[0])) {
        for ((x, y), oct) in x.iter_mut().zip(y).zip(oct) {
            *x = fbm2(*x, *y, *oct);
        }
        return;
    }
    let oct = octaves(oct[0]);
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the CPU supports AVX2 and the coordinates were checked above.
        unsafe { fbm2_lanes_avx2(x, y, oct) };
        return;
    }
    // SAFETY: the coordinates were checked above.
    unsafe { fbm2_lanes_in_range(x, y, oct) }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn fbm2_lanes_avx2(x: &mut Lanes, y: &Lanes, oct: i32) {
    unsafe { fbm2_lanes_in_range(x, y, oct) }
}

/// # Safety
/// Coordinates times 2^7 must fit an i32.
#[inline(always)]
unsafe fn fbm2_lanes_in_range(x: &mut Lanes, y: &Lanes, oct: i32) {
    // `f32::floor` is a library call without SSE4.1, which would keep this loop from being vectorised.
    let floor = |v: f32| {
        let i = unsafe { v.to_int_unchecked::<i32>() };
        i - i32::from(i as f32 > v)
    };
    let mut fy = *y;
    let mut sum = [0.0f32; LANES];
    let mut amp = 1.0f32;
    let mut norm = 0.0f32;
    for _ in 0..oct {
        for ((fx, fy), sum) in x.iter_mut().zip(&mut fy).zip(&mut sum) {
            let (ix, iy) = (floor(*fx), floor(*fy));
            let ux0 = *fx - ix as f32;
            let uy0 = *fy - iy as f32;
            let ux = ux0 * ux0 * (3.0 - 2.0 * ux0);
            let uy = uy0 * uy0 * (3.0 - 2.0 * uy0);
            *sum += amp * noise2_bits(ix as u32, iy as u32, ux, uy);
            *fx *= 2.0;
            *fy *= 2.0;
        }
        norm += amp;
        amp *= 0.5;
    }
    for (x, sum) in x.iter_mut().zip(sum) {
        *x = sum / norm;
    }
}

/// Evaluates a pure (value-returning) builtin.
#[inline]
pub fn eval_pure(b: Builtin, a: &[f32]) -> f32 {
    use Builtin::*;
    match b {
        Abs => a[0].abs(),
        Floor => a[0].floor(),
        Ceil => a[0].ceil(),
        Round => (a[0] + 0.5).floor(),
        Fract => a[0] - a[0].floor(),
        Sqrt => a[0].sqrt(),
        Pow => a[0].powf(a[1]),
        Exp => a[0].exp(),
        Log => a[0].ln(),
        Log2 => a[0].log2(),
        Sin => a[0].sin(),
        Cos => a[0].cos(),
        Tan => a[0].tan(),
        Atan => a[0].atan(),
        Atan2 => a[0].atan2(a[1]),
        Min => a[0].min(a[1]),
        Max => a[0].max(a[1]),
        Clamp => {
            let (lo, hi) = if a[1] <= a[2] { (a[1], a[2]) } else { (a[2], a[1]) };
            // `f32::clamp` panics on a NaN bound.
            if lo.is_nan() || hi.is_nan() {
                f32::NAN
            } else {
                a[0].clamp(lo, hi)
            }
        }
        Mix => a[0] + (a[1] - a[0]) * a[2],
        Step => {
            if a[1] < a[0] {
                0.0
            } else {
                1.0
            }
        }
        Smoothstep => smoothstep_f(a[0], a[1], a[2]),
        Sign => {
            if a[0] > 0.0 {
                1.0
            } else if a[0] < 0.0 {
                -1.0
            } else {
                0.0
            }
        }
        Mod => floor_mod(a[0], a[1]),
        Hypot | Length => a[0].hypot(a[1]),
        Hash1 => hash1(a[0]),
        Hash2 => hash2(a[0], a[1]),
        Noise1 => noise1(a[0]),
        Noise2 => noise2(a[0], a[1]),
        Fbm2 => fbm2(a[0], a[1], a[2]),
        _ => 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub fn call_canvas(b: Builtin, a: &[f32], canvas: &mut Canvas, background: Option<&Background>) -> f32 {
    use Builtin::*;
    match b {
        Clear => {
            canvas.clear(a[0], a[1], a[2], a[3]);
            0.0
        }
        Plot => {
            canvas.plot(a[0], a[1], a[2], a[3], a[4], a[5]);
            0.0
        }
        Rect => {
            canvas.rect(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]);
            0.0
        }
        Disc => {
            canvas.disc(a[0], a[1], a[2], a[3], a[4], a[5], a[6]);
            0.0
        }
        Line => {
            canvas.line(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8]);
            0.0
        }
        BgR | BgG | BgB => {
            let Some(bg) = background else { return 0.0 };
            if !a[0].is_finite() || !a[1].is_finite() {
                return 0.0;
            }
            let x = a[0].floor() as i64;
            let y = a[1].floor() as i64;
            let rgb = bg.sample_rgb(x, y);
            match b {
                BgR => rgb[0],
                BgG => rgb[1],
                BgB => rgb[2],
                _ => 0.0,
            }
        }
        _ => eval_pure(b, a),
    }
}

#[derive(Debug, Clone)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    /// RGBA8 straight alpha, row-major.
    pub rgba: Vec<u8>,
}

impl Texture {
    pub fn from_bytes(data: &[u8]) -> Result<Texture, String> {
        let img = image::load_from_memory(data).map_err(|e| format!("texture decode: {e}"))?;
        let (width, height) = (img.width(), img.height());
        let rgba = img.to_rgba8().into_raw();
        Ok(Texture { width, height, rgba })
    }

    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Texture {
        Texture { width, height, rgba }
    }

    fn channel(&self, x: i32, y: i32, ch: usize) -> f32 {
        let x = x.clamp(0, self.width as i32 - 1) as usize;
        let y = y.clamp(0, self.height as i32 - 1) as usize;
        self.rgba[(y * self.width as usize + x) * 4 + ch] as f32 / 255.0
    }

    /// Bilinear sample with edge clamping; `u`, `v` are 0..=1.
    pub fn sample(&self, u: f32, v: f32, ch: usize) -> f32 {
        if self.width == 0 || self.height == 0 || !u.is_finite() || !v.is_finite() {
            return 0.0;
        }
        let ch = ch.min(3);
        let x = u * self.width as f32 - 0.5;
        let y = v * self.height as f32 - 0.5;
        let x0 = x.floor();
        let y0 = y.floor();
        let fx = x - x0;
        let fy = y - y0;
        let xi = x0 as i32;
        let yi = y0 as i32;
        let c00 = self.channel(xi, yi, ch);
        let c10 = self.channel(xi + 1, yi, ch);
        let c01 = self.channel(xi, yi + 1, ch);
        let c11 = self.channel(xi + 1, yi + 1, ch);
        let top = c00 + (c10 - c00) * fx;
        let bottom = c01 + (c11 - c01) * fx;
        top + (bottom - top) * fy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_arity_table() {
        assert_eq!(Builtin::from_name("clamp").unwrap().arity(), 3);
        assert_eq!(Builtin::from_name("line").unwrap().arity(), 9);
        assert_eq!(Builtin::from_name("bg_r").unwrap().arity(), 2);
        assert_eq!(Builtin::from_name("plot").unwrap().arity(), 6);
        assert!(Builtin::from_name("nope").is_none());
    }

    #[test]
    fn math_values() {
        assert!((floor_mod(-1.0, 3.0) - 2.0).abs() < 1e-6);
        assert!((floor_mod(5.5, 2.0) - 1.5).abs() < 1e-6);
        assert_eq!(eval_pure(Builtin::Step, &[0.5, 0.4]), 0.0);
        assert_eq!(eval_pure(Builtin::Step, &[0.5, 0.5]), 1.0);
        assert!((eval_pure(Builtin::Smoothstep, &[0.0, 1.0, 0.5]) - 0.5).abs() < 1e-6);
        assert_eq!(eval_pure(Builtin::Mix, &[2.0, 4.0, 0.25]), 2.5);
        assert_eq!(eval_pure(Builtin::Clamp, &[5.0, 1.0, 3.0]), 3.0);
        assert!(eval_pure(Builtin::Clamp, &[0.5, f32::NAN, 1.0]).is_nan());
        assert!(eval_pure(Builtin::Clamp, &[0.5, 0.0, f32::NAN]).is_nan());
        assert_eq!(eval_pure(Builtin::Sign, &[-2.0]), -1.0);
        assert_eq!(eval_pure(Builtin::Round, &[2.5]), 3.0);
        assert_eq!(eval_pure(Builtin::Fract, &[-0.25]), 0.75);
        assert_eq!(eval_pure(Builtin::Hypot, &[3.0, 4.0]), 5.0);
    }

    #[test]
    fn texture_bilinear() {
        // 2x1 texture: left black, right white.
        let t = Texture::from_rgba(2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]);
        assert_eq!(t.sample(0.0, 0.5, 0), 0.0);
        assert_eq!(t.sample(1.0, 0.5, 0), 1.0);
        // Clamped edges.
        assert_eq!(t.sample(-1.0, 0.5, 0), 0.0);
        assert_eq!(t.sample(2.0, 0.5, 0), 1.0);
        // Center between the two texel centers (u=0.5) interpolates halfway.
        let mid = t.sample(0.5, 0.5, 0);
        assert!((mid - 0.5).abs() < 1e-5, "mid={mid}");
    }
}
