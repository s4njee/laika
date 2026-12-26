//! Colour science for the develop pipeline: white points from colour temperature and tint,
//! Bradford chromatic adaptation for white balance, and CIEDE2000 for measuring colour error.

/// The white assumed for photos without an As-shot white (JPEG, PNG, HEIC), as (Kelvin, tint).
pub const DEFAULT_WHITE: (f32, f32) = (5500.0, 0.0);
/// The Kelvin range the Temp slider can reach, as in Lightroom.
pub const KELVIN_RANGE: (f32, f32) = (2000.0, 50_000.0);
/// Temp slider units are linear in mireds (micro reciprocal degrees), which track how different
/// colour temperatures look far better than Kelvin does.
const MIRED_PER_UNIT: f32 = 2.0;
/// CIE 1960 Δuv per Tint unit; positive tint moves the assumed light toward green, which makes
/// the photo more magenta (Lightroom's direction).
const DUV_PER_TINT: f32 = 1.0 / 3000.0;

/// The colour temperature a Temp offset gives, from the photo's As-shot temperature.
pub fn target_kelvin(as_shot: f32, temp: f32) -> f32 {
    let mired = 1e6 / as_shot - MIRED_PER_UNIT * temp;
    let (lo, hi) = KELVIN_RANGE;
    if mired <= 1e6 / hi { hi } else { (1e6 / mired).clamp(lo, hi) }
}

/// The Temp offset that reaches `kelvin` from `as_shot` (inverse of `target_kelvin`).
pub fn temp_offset(as_shot: f32, kelvin: f32) -> f32 {
    (1e6 / as_shot - 1e6 / kelvin) / MIRED_PER_UNIT
}

/// CIE 1931 xy of a light of `kelvin` on the Planckian locus (Kang et al. 2002).
fn planck_xy(kelvin: f32) -> (f64, f64) {
    let t = (kelvin as f64).clamp(1667.0, 25_000.0);
    let x = if t <= 4000.0 {
        -0.2661239e9 / t.powi(3) - 0.2343589e6 / t.powi(2) + 0.8776956e3 / t + 0.179910
    } else {
        -3.0258469e9 / t.powi(3) + 2.1070379e6 / t.powi(2) + 0.2226347e3 / t + 0.240390
    };
    let y = if t <= 2222.0 {
        -1.1063814 * x.powi(3) - 1.34811020 * x.powi(2) + 2.18555832 * x - 0.20219683
    } else if t <= 4000.0 {
        -0.9549476 * x.powi(3) - 1.37418593 * x.powi(2) + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x.powi(3) - 5.87338670 * x.powi(2) + 3.75112997 * x - 0.37001483
    };
    (x, y)
}

fn xy_to_uv(x: f64, y: f64) -> (f64, f64) {
    let d = -2.0 * x + 12.0 * y + 3.0;
    (4.0 * x / d, 6.0 * y / d)
}

fn uv_to_xy(u: f64, v: f64) -> (f64, f64) {
    let d = 2.0 * u - 8.0 * v + 4.0;
    (3.0 * u / d, 2.0 * v / d)
}

/// XYZ (Y = 1) of the light with this colour temperature and tint.
pub fn white_xyz(kelvin: f32, tint: f32) -> [f64; 3] {
    let (u, v) = {
        let (x, y) = planck_xy(kelvin);
        xy_to_uv(x, y)
    };
    // Perpendicular to the locus, pointing toward green (above it).
    let mired = 1e6 / kelvin.clamp(1667.0, 25_000.0) as f64;
    let (x2, y2) = planck_xy((1e6 / (mired - 1.0)) as f32);
    let (u2, v2) = xy_to_uv(x2, y2);
    let (du, dv) = (u2 - u, v2 - v);
    let len = (du * du + dv * dv).sqrt().max(1e-12);
    let (nu, nv) = (dv / len, -du / len);
    let duv = tint as f64 * DUV_PER_TINT as f64;
    let (x, y) = uv_to_xy(u + nu * duv, v + nv * duv);
    [x / y, 1.0, (1.0 - x - y) / y]
}

type Mat3 = [[f64; 3]; 3];

fn mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn apply(m: &Mat3, v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

const BRADFORD: Mat3 = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
const BRADFORD_INV: Mat3 = [
    [0.9869929, -0.1470543, 0.1599627],
    [0.4323053, 0.5183603, 0.0492912],
    [-0.0085287, 0.0400428, 0.9684867],
];
const SRGB_TO_XYZ: Mat3 = [[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.0721750], [0.0193339, 0.1191920, 0.9503041]];
const XYZ_TO_SRGB: Mat3 = [[3.2404542, -1.5371385, -0.4985314], [-0.9692660, 1.8760108, 0.0415560], [0.0556434, -0.2040259, 1.0572252]];

/// The white-balance matrix for linear sRGB pixels. The photo's pixels are balanced for its
/// As-shot light; this re-balances them as if lit by the light that Temp and Tint describe, by
/// adapting from that light to the As-shot one (Bradford). Neutral brightness is preserved.
pub fn white_balance_matrix(as_shot: (f32, f32), temp: f32, tint: f32) -> [[f32; 3]; 3] {
    if temp == 0.0 && tint == 0.0 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let source = apply(&BRADFORD, white_xyz(target_kelvin(as_shot.0, temp), as_shot.1 + tint));
    let destination = apply(&BRADFORD, white_xyz(as_shot.0, as_shot.1));
    let scale = [0, 1, 2].map(|i| destination[i] / source[i]);
    let diag: Mat3 = [[scale[0], 0.0, 0.0], [0.0, scale[1], 0.0], [0.0, 0.0, scale[2]]];
    let xyz = mul(&BRADFORD_INV, &mul(&diag, &BRADFORD));
    let rgb = mul(&XYZ_TO_SRGB, &mul(&xyz, &SRGB_TO_XYZ));
    // Keep a neutral grey at the same brightness.
    let white = apply(&rgb, [1.0, 1.0, 1.0]);
    let y = 0.2126 * white[0] + 0.7152 * white[1] + 0.0722 * white[2];
    rgb.map(|row| row.map(|v| (v / y) as f32))
}

/// The colour temperature and tint of a light given as XYZ: the inverse of [`white_xyz`], for
/// a camera's As-shot white worked out from its white balance and colour matrix.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn xyz_kelvin_tint(xyz: [f64; 3]) -> Option<(f32, f32)> {
    let sum = xyz[0] + xyz[1] + xyz[2];
    if !(sum.is_finite() && sum > 0.0 && xyz[1] > 0.0) {
        return None;
    }
    let (u, v) = xy_to_uv(xyz[0] / sum, xyz[1] / sum);
    Some(kelvin_tint(u, v))
}

/// The colour temperature and tint of the light whose CIE 1960 chromaticity is `(u, v)`: the
/// inverse of [`white_xyz`]. The temperature is the one on the locus whose normal passes
/// through the point, and the tint how far along that normal the point lies.
fn kelvin_tint(u: f64, v: f64) -> (f32, f32) {
    // The locus point at `mired`, its tangent (toward hotter light) and its normal (toward green).
    let frame = |mired: f64| {
        let at = |m: f64| {
            let (x, y) = planck_xy((1e6 / m) as f32);
            xy_to_uv(x, y)
        };
        let ((u0, v0), (u1, v1)) = (at(mired), at(mired - 1.0));
        let (du, dv) = (u1 - u0, v1 - v0);
        let len = (du * du + dv * dv).sqrt().max(1e-12);
        ((u0, v0), (du / len, dv / len), (dv / len, -du / len))
    };
    // How far ahead of the locus point (toward hotter light) the given point lies.
    let ahead = |mired: f64| {
        let ((u0, v0), (tu, tv), _) = frame(mired);
        (u - u0) * tu + (v - v0) * tv
    };
    // `planck_xy` covers 1667 K to 25 000 K; the tangent needs a mired of room at the hot end.
    let (mut hot, mut cold) = (1e6 / 25_000.0 + 1.0, 1e6 / 1667.0);
    let mired = if ahead(hot) >= 0.0 {
        hot
    } else if ahead(cold) <= 0.0 {
        cold
    } else {
        for _ in 0..48 {
            let mid = (hot + cold) / 2.0;
            if ahead(mid) >= 0.0 { cold = mid } else { hot = mid }
        }
        (hot + cold) / 2.0
    };
    let ((u0, v0), _, (nu, nv)) = frame(mired);
    let duv = (u - u0) * nu + (v - v0) * nv;
    ((1e6 / mired) as f32, (duv / DUV_PER_TINT as f64) as f32)
}

/// The Temp and Tint that make `light` come out grey: `light` is a colour in the photo as its
/// pixels have it (linear sRGB, balanced for `as_shot`), and the answer is the white balance
/// under which [`white_balance_matrix`] maps it to equal red, green and blue. The values are
/// whole slider steps within the sliders' reach, so a light too far from any the sliders can
/// describe is brought as close to grey as they go. `None` for a colour with no light in a
/// channel: there is nothing to balance it against.
pub fn neutralising(as_shot: (f32, f32), light: [f32; 3]) -> Option<(f32, f32)> {
    const REACH: f32 = 100.0;
    let light = light.map(|c| c as f64);
    if light.iter().any(|&c| !c.is_finite() || c <= 0.0) {
        return None;
    }
    // In cone space the adaptation is a scale for each cone, so the light it has to come from
    // can be read off directly: the one whose cones stand to the As-shot light's as this
    // colour's stand to grey's.
    let cones = apply(&BRADFORD, apply(&SRGB_TO_XYZ, light));
    let grey = apply(&BRADFORD, apply(&SRGB_TO_XYZ, [1.0, 1.0, 1.0]));
    let shot = apply(&BRADFORD, white_xyz(as_shot.0, as_shot.1));
    if cones.iter().any(|&c| c <= 0.0) {
        return None;
    }
    let source = apply(&BRADFORD_INV, [0, 1, 2].map(|i| shot[i] * cones[i] / grey[i]));
    let sum = source[0] + source[1] + source[2];
    if source.iter().any(|&c| c <= 0.0) || sum <= 0.0 {
        return None;
    }
    let (u, v) = xy_to_uv(source[0] / sum, source[1] / sum);
    let (kelvin, tint) = kelvin_tint(u, v);
    let (lo, hi) = KELVIN_RANGE;
    let mut temp = temp_offset(as_shot.0, kelvin.clamp(lo, hi)).clamp(-REACH, REACH);
    let mut tint = (tint - as_shot.1).clamp(-REACH, REACH);
    // The colour left over at a setting: how far red and blue are from green.
    let left = |temp: f32, tint: f32| {
        let m = white_balance_matrix(as_shot, temp, tint);
        let out = [0, 1, 2].map(|r| (0..3).map(|c| m[r][c] as f64 * light[c]).sum::<f64>());
        [out[0] / out[1] - 1.0, out[2] / out[1] - 1.0]
    };
    let size = |e: [f64; 2]| e[0] * e[0] + e[1] * e[1];
    // Where the sliders' ends cut the answer short the closed form is no longer the nearest
    // they can get: a few Newton steps on what is left over settle it.
    for _ in 0..4 {
        let e = left(temp, tint);
        let (a, b) = (left(temp + 0.5, tint), left(temp, tint + 0.5));
        let j = [[(a[0] - e[0]) * 2.0, (b[0] - e[0]) * 2.0], [(a[1] - e[1]) * 2.0, (b[1] - e[1]) * 2.0]];
        let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
        if det.abs() < 1e-12 {
            break;
        }
        let step = [(e[0] * j[1][1] - e[1] * j[0][1]) / det, (e[1] * j[0][0] - e[0] * j[1][0]) / det];
        let next = ((temp - step[0] as f32).clamp(-REACH, REACH), (tint - step[1] as f32).clamp(-REACH, REACH));
        if size(left(next.0, next.1)) >= size(e) {
            break;
        }
        (temp, tint) = next;
    }
    // Whole steps, as the sliders hold them: of the four around the answer, the greyest.
    let mut best = (temp.round(), tint.round());
    for t in [temp.floor(), temp.ceil()] {
        for n in [tint.floor(), tint.ceil()] {
            if size(left(t, n)) < size(left(best.0, best.1)) {
                best = (t, n);
            }
        }
    }
    Some(best)
}

/// 8-bit sRGB to CIE L*a*b* (D65).
#[cfg(test)]
pub fn srgb8_to_lab(p: [u8; 3]) -> [f64; 3] {
    let lin = p.map(|c| {
        let c = c as f64 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    let xyz = apply(&SRGB_TO_XYZ, lin);
    let white = [0.95047, 1.0, 1.08883];
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(xyz[0] / white[0]), f(xyz[1] / white[1]), f(xyz[2] / white[2]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIEDE2000 colour difference.
#[cfg(test)]
pub fn delta_e2000(a: [f64; 3], b: [f64; 3]) -> f64 {
    use std::f64::consts::PI;
    let [l1, a1, b1] = a;
    let [l2, a2, b2] = b;
    let c1 = (a1 * a1 + b1 * b1).sqrt();
    let c2 = (a2 * a2 + b2 * b2).sqrt();
    let cb = (c1 + c2) / 2.0;
    let g = 0.5 * (1.0 - (cb.powi(7) / (cb.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = ((a1p * a1p + b1 * b1).sqrt(), (a2p * a2p + b2 * b2).sqrt());
    let hue = |b: f64, a: f64| if b == 0.0 && a == 0.0 { 0.0 } else { b.atan2(a).rem_euclid(2.0 * PI) };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let mut dh = h2p - h1p;
    if c1p * c2p != 0.0 {
        if dh > PI {
            dh -= 2.0 * PI;
        } else if dh < -PI {
            dh += 2.0 * PI;
        }
    }
    let dhh = 2.0 * (c1p * c2p).sqrt() * (dh / 2.0).sin();
    let lb = (l1 + l2) / 2.0;
    let cbp = (c1p + c2p) / 2.0;
    let hbp = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= PI {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 2.0 * PI {
        (h1p + h2p + 2.0 * PI) / 2.0
    } else {
        (h1p + h2p - 2.0 * PI) / 2.0
    };
    let t = 1.0 - 0.17 * (hbp - PI / 6.0).cos() + 0.24 * (2.0 * hbp).cos() + 0.32 * (3.0 * hbp + PI / 30.0).cos()
        - 0.20 * (4.0 * hbp - 63.0 * PI / 180.0).cos();
    let dtheta = 30.0 * (-((hbp * 180.0 / PI - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cbp.powi(7) / (cbp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lb - 50.0).powi(2) / (20.0 + (lb - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cbp;
    let sh = 1.0 + 0.015 * cbp * t;
    let rt = -(2.0 * dtheta * PI / 180.0).sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dhh / sh).powi(2) + rt * (dc / sc) * (dhh / sh)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply_f32(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
    }

    #[test]
    fn the_locus_matches_known_white_points() {
        // D65 is close to 6504 K, slightly above the Planckian locus.
        let (x, y) = planck_xy(6504.0);
        assert!((x - 0.3135).abs() < 0.003 && (y - 0.3237).abs() < 0.003, "{x} {y}");
        // Illuminant A is 2856 K on the locus.
        let (x, y) = planck_xy(2856.0);
        assert!((x - 0.4476).abs() < 0.002 && (y - 0.4074).abs() < 0.002, "{x} {y}");
    }

    #[test]
    fn white_balance_moves_the_way_lightroom_does() {
        let grey = [0.18f32; 3];
        let as_shot = (5000.0, 0.0);
        let identity = white_balance_matrix(as_shot, 0.0, 0.0);
        assert_eq!(apply_f32(&identity, grey), grey);
        // Higher Temp warms the photo: more red than blue.
        let warmer = apply_f32(&white_balance_matrix(as_shot, 30.0, 0.0), grey);
        assert!(warmer[0] > warmer[2], "{warmer:?}");
        let cooler = apply_f32(&white_balance_matrix(as_shot, -30.0, 0.0), grey);
        assert!(cooler[2] > cooler[0], "{cooler:?}");
        // Positive Tint is magenta: green drops below red and blue.
        let magenta = apply_f32(&white_balance_matrix(as_shot, 0.0, 30.0), grey);
        assert!(magenta[1] < magenta[0] && magenta[1] < magenta[2], "{magenta:?}");
        // Brightness of neutrals is kept.
        let y = 0.2126 * warmer[0] + 0.7152 * warmer[1] + 0.0722 * warmer[2];
        assert!((y - 0.18).abs() < 1e-4);
    }

    #[test]
    fn temp_offsets_and_kelvin_round_trip_and_clamp() {
        for k in [2500.0, 3200.0, 5500.0, 7500.0, 12000.0] {
            assert!((target_kelvin(5200.0, temp_offset(5200.0, k)) - k).abs() < 1.0);
        }
        assert_eq!(target_kelvin(5200.0, 1000.0), KELVIN_RANGE.1);
        assert_eq!(target_kelvin(5200.0, -1000.0), KELVIN_RANGE.0);
    }

    #[test]
    fn a_light_is_found_again_from_its_colour() {
        for (kelvin, tint) in [(5500.0f32, 0.0f32), (3000.0, 10.0), (8000.0, -20.0), (2200.0, 35.0), (15_000.0, -40.0)] {
            let xyz = white_xyz(kelvin, tint);
            let sum = xyz[0] + xyz[1] + xyz[2];
            let (u, v) = xy_to_uv(xyz[0] / sum, xyz[1] / sum);
            let (k, t) = kelvin_tint(u, v);
            assert!((1e6 / k - 1e6 / kelvin).abs() < 0.05 && (t - tint).abs() < 0.05, "{kelvin} K, {tint}: {k} K, {t}");
        }
    }

    /// Whatever light a grey was shot under, the white balance found for it makes it grey.
    #[test]
    fn neutralising_makes_a_colour_grey() {
        for as_shot in [(5500.0, 0.0), (3200.0, 12.0), (7200.0, -8.0)] {
            // A grey is already grey.
            assert_eq!(neutralising(as_shot, [0.3, 0.3, 0.3]), Some((0.0, 0.0)));
            for (temp, tint) in [(40.0, 0.0), (-30.0, 20.0), (10.0, -45.0), (60.0, -30.0)] {
                let cast = apply_f32(&white_balance_matrix(as_shot, temp, tint), [0.2; 3]);
                let (t, n) = neutralising(as_shot, cast).unwrap();
                let grey = apply_f32(&white_balance_matrix(as_shot, t, n), cast);
                let off = (grey[0] / grey[1] - 1.0).abs().max((grey[2] / grey[1] - 1.0).abs());
                assert!(off < 0.012, "{as_shot:?} ({temp}, {tint}): {grey:?} at ({t}, {n})");
            }
        }
        // No light in a channel: nothing to go by.
        assert_eq!(neutralising((5500.0, 0.0), [0.2, 0.0, 0.1]), None);
    }

    #[test]
    fn delta_e2000_matches_the_published_test_data() {
        // Sharma, Wu & Dalal (2005), pairs 1 and 17.
        let d = delta_e2000([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485]);
        assert!((d - 2.0425).abs() < 1e-3, "{d}");
        let d = delta_e2000([50.0, 2.5, 0.0], [73.0, 25.0, -18.0]);
        assert!((d - 27.1492).abs() < 1e-3, "{d}");
    }
}

