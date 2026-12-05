//! Deterministic hash and value noise for the procedural sample images.

pub fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841);
    h ^= h >> 13;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 16;
    (h & 0x00ff_ffff) as f32 / 16_777_216.0
}

pub(crate) fn value(x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (fx, fy) = (x - xi, y - yi);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (x0, y0) = (xi as i32 as u32, yi as i32 as u32);
    let a = hash(x0, y0);
    let b = hash(x0.wrapping_add(1), y0);
    let c = hash(x0, y0.wrapping_add(1));
    let d = hash(x0.wrapping_add(1), y0.wrapping_add(1));
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    top + (bottom - top) * sy
}

/// Three octaves of value noise in 0..1.
pub fn fbm(x: f32, y: f32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut freq = 1.0;
    for _ in 0..3 {
        sum += value(x * freq, y * freq) * amp;
        amp *= 0.5;
        freq *= 2.3;
    }
    sum / 0.875
}
