// The develop pipeline for one pixel, stage for stage as `imaging::develop::develop_core`
// has it. Every constant and every order of operations here is that function's: change one
// and change the other, and the tests in `imaging::gpu` say when the two have come apart.
//
// The values follow the sRGB tone curve but are not held to 0..1: a channel below zero belongs
// to a colour outside sRGB, and the stages keep it there. The last step writes the pixel in
// the target's colour space (`imaging::space::Target`), which for sRGB is a clamp.

struct Params {
    f: array<vec4<f32>, 23>,
    i: array<vec4<u32>, 4>,
}

@group(0) @binding(0) var<uniform> P: Params;
// Every lookup table, end to end; `P.i` says where each starts.
@group(0) @binding(1) var<storage, read> T: array<f32>;
// The photo's light (linear), and its maps: brightness, the two blurs of it, and nothing.
@group(0) @binding(2) var src: texture_2d<f32>;
@group(0) @binding(3) var maps: texture_2d<f32>;
// Detail: the gain on brightness, and what colour noise reduction adds to red and blue.
@group(0) @binding(4) var detail: texture_2d<f32>;
@group(0) @binding(5) var out: texture_storage_2d<OUT_FORMAT, write>;

const HAS_GAIN: u32 = 1u;
const HAS_CHROMA: u32 = 2u;
const HAS_CURVE: u32 = 4u;
const HAS_MIXER: u32 = 8u;
const BW: u32 = 16u;
const HAS_GRADE: u32 = 32u;
const HAS_LOOK: u32 = 64u;
const HAS_VIGNETTE: u32 = 128u;
const HAS_CALIBRATION: u32 = 256u;
const HAS_DEFRINGE: u32 = 512u;
const HAS_LENS_GAIN: u32 = 1024u;
const DEEP: u32 = 2048u;
const WARP_PLAIN: u32 = 4096u;
const WARP_PROJECTIVE: u32 = 8192u;
const HAS_UNRADIAL: u32 = 16384u;
const HAS_TARGET: u32 = 32768u;
const HAS_POINT_COLOUR: u32 = 65536u;

fn luma(v: vec3<f32>) -> f32 {
    return 0.2126 * v.x + 0.7152 * v.y + 0.0722 * v.z;
}

// A colour's brightness as the pipeline measures it: that of the part of it sRGB holds.
fn luma_in_range(v: vec3<f32>) -> f32 {
    return luma(max(v, vec3<f32>(0.0)));
}

fn smooth_(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        return v * 12.92;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

// The display value of a linear one from zero up: looked up below white, as the reference does.
fn display_positive(x: f32) -> f32 {
    if x < 1.0 {
        return T[P.i[1].x + u32(x * 4096.0)];
    }
    return linear_to_srgb(x);
}

// The display value of a linear one. Light below zero goes through the curve mirrored.
fn display(x: f32) -> f32 {
    if x < 0.0 {
        return -display_positive(-x);
    }
    return display_positive(x);
}

// A table of `last + 1` evenly spaced values over 0 to 1, read between entries.
fn table(offset: u32, last: u32, x: f32) -> f32 {
    let at = clamp(x, 0.0, 1.0) * f32(last);
    let i = min(u32(at), last - 1u);
    let f = at - f32(i);
    return T[offset + i] * (1.0 - f) + T[offset + i + 1u] * f;
}

// `table` for a curve that runs the same way either side of zero.
fn mirrored(offset: u32, last: u32, x: f32) -> f32 {
    if x < 0.0 {
        return -table(offset, last, -x);
    }
    return table(offset, last, x);
}

// One channel through its tone curve: a value below black stays as far below the curve's
// value at black as it was.
fn curve_at(offset: u32, x: f32) -> f32 {
    if x < 0.0 {
        return T[offset] + x;
    }
    return table(offset, 4096u, x);
}

fn rem_euclid(a: f32, m: f32) -> f32 {
    let r = a - m * trunc(a / m);
    if r < 0.0 {
        return r + m;
    }
    return r;
}

// Hue in degrees and chroma, as `mixer::hue_chroma`.
fn hue_chroma(v: vec3<f32>) -> vec2<f32> {
    let hi = max(max(v.x, v.y), v.z);
    let lo = min(min(v.x, v.y), v.z);
    let chroma = hi - lo;
    if chroma <= 1e-6 {
        return vec2<f32>(0.0, 0.0);
    }
    var sector: f32;
    if hi == v.x {
        sector = rem_euclid((v.y - v.z) / chroma, 6.0);
    } else if hi == v.y {
        sector = (v.z - v.x) / chroma + 2.0;
    } else {
        sector = (v.x - v.y) / chroma + 4.0;
    }
    return vec2<f32>(sector * 60.0, chroma);
}

// A mixer table (two entries a degree) at a hue.
fn mixer_at(offset: u32, hue: f32) -> f32 {
    let position = rem_euclid(hue, 360.0) * 2.0;
    let i = min(u32(position), 719u);
    let f = position - f32(i);
    return T[offset + i] * (1.0 - f) + T[offset + i + 1u] * f;
}

fn colourfulness(chroma: f32) -> f32 {
    let t = clamp(chroma / 0.2, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn turn(v: vec3<f32>, hue: f32, degrees: f32) -> vec3<f32> {
    let hi = max(max(v.x, v.y), v.z);
    let lo = min(min(v.x, v.y), v.z);
    let chroma = hi - lo;
    let sector = rem_euclid(hue + degrees, 360.0) / 60.0;
    let x = chroma * (1.0 - abs(rem_euclid(sector, 2.0) - 1.0));
    var c: vec3<f32>;
    switch u32(sector) {
        case 0u { c = vec3<f32>(chroma, x, 0.0); }
        case 1u { c = vec3<f32>(x, chroma, 0.0); }
        case 2u { c = vec3<f32>(0.0, chroma, x); }
        case 3u { c = vec3<f32>(0.0, x, chroma); }
        case 4u { c = vec3<f32>(x, 0.0, chroma); }
        default { c = vec3<f32>(chroma, 0.0, x); }
    }
    return c + vec3<f32>(lo);
}

fn mixer_colour(v: vec3<f32>) -> vec3<f32> {
    let o = P.i[1].z;
    let hc = hue_chroma(v);
    if hc.y <= 1e-4 {
        return v;
    }
    var c = v;
    let degrees = mixer_at(o, hc.x);
    if degrees != 0.0 {
        let before = luma_in_range(v);
        c = turn(v, hc.x, degrees);
        let after = luma_in_range(c);
        if after > 1e-4 {
            c = c * min(before / after, 4.0);
        }
    }
    let saturation = mixer_at(o + 721u, hc.x);
    if saturation != 0.0 {
        let grey = luma_in_range(c);
        let factor = max(1.0 + saturation, 0.0);
        c = vec3<f32>(grey) + (c - vec3<f32>(grey)) * factor;
    }
    let luminance = mixer_at(o + 1442u, hc.x) * colourfulness(hc.y);
    if luminance != 0.0 {
        c = c * pow(2.0, 0.75 * luminance);
    }
    return c;
}

fn mixer_grey(v: vec3<f32>) -> f32 {
    let grey = luma_in_range(v);
    let hc = hue_chroma(v);
    if hc.y <= 1e-4 {
        return grey;
    }
    return grey * pow(2.0, mixer_at(P.i[1].z + 2163u, hc.x) * colourfulness(hc.y));
}

fn grade(v: vec3<f32>) -> vec3<f32> {
    let add = P.i[2].x;
    let dec = P.i[2].y;
    let enc = P.i[2].z;
    let lin = vec3<f32>(mirrored(dec, 4096u, v.x), mirrored(dec, 4096u, v.y), mirrored(dec, 4096u, v.z));
    let p = vec3<f32>(
        0.529317 * lin.x + 0.330092 * lin.y + 0.140588 * lin.z,
        0.09836802 * lin.x + 0.873465 * lin.y + 0.02816899 * lin.z,
        0.01687899 * lin.x + 0.117663 * lin.y + 0.865457 * lin.z,
    );
    let wide = vec3<f32>(table(enc, 4096u, p.x), table(enc, 4096u, p.y), table(enc, 4096u, p.z));
    let position = clamp((wide.x + wide.y + wide.z) / 3.0, 0.0, 1.0) * 1024.0;
    let i = min(u32(position), 1023u);
    let f = position - f32(i);
    let a = vec3<f32>(T[add + i * 3u], T[add + i * 3u + 1u], T[add + i * 3u + 2u]);
    let b = vec3<f32>(T[add + i * 3u + 3u], T[add + i * 3u + 4u], T[add + i * 3u + 5u]);
    // What the colour has below zero even in ProPhoto RGB is put back after the tint.
    let g = vec3<f32>(
        table(dec, 4096u, wide.x + a.x * (1.0 - f) + b.x * f),
        table(dec, 4096u, wide.y + a.y * (1.0 - f) + b.y * f),
        table(dec, 4096u, wide.z + a.z * (1.0 - f) + b.z * f),
    ) + min(p, vec3<f32>(0.0));
    let s = vec3<f32>(
        2.034193 * g.x + -0.7274198 * g.y + -0.3067655 * g.z,
        -0.2288108 * g.x + 1.231729 * g.y + -0.0029216 * g.z,
        -0.0085649 * g.x + -0.1532726 * g.y + 1.161839 * g.z,
    );
    // The colour may have left sRGB, and below zero the curve is mirrored: the same table read
    // at the light turned over, and taken away. That light is worked out a second time, from
    // a copy with a zero out of the uniforms added to it (`P.f[19].w` is always 0), which the
    // shader compiler cannot tell is the same. It must not: given a second use of `s`, Metal's
    // compiler rounds the sums above another way, and here and there a photo inside sRGB
    // comes out one step of its 65535 away from what it always was.
    let h = g + vec3<f32>(P.f[19].w);
    let below = -vec3<f32>(
        2.034193 * h.x + -0.7274198 * h.y + -0.3067655 * h.z,
        -0.2288108 * h.x + 1.231729 * h.y + -0.0029216 * h.z,
        -0.0085649 * h.x + -0.1532726 * h.y + 1.161839 * h.z,
    );
    return vec3<f32>(table(enc, 4096u, s.x), table(enc, 4096u, s.y), table(enc, 4096u, s.z))
        - vec3<f32>(table(enc, 4096u, below.x), table(enc, 4096u, below.y), table(enc, 4096u, below.z));
}

// Point Colour uses linear ProPhoto HSV. Its two matrices and swatches are packed
// into T by the same Rust model that the CPU develop and XMP use.
fn table_triplet(offset: u32) -> vec3<f32> {
    return vec3<f32>(T[offset], T[offset + 1u], T[offset + 2u]);
}

fn point_matrix(offset: u32, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(table_triplet(offset), v),
        dot(table_triplet(offset + 3u), v),
        dot(table_triplet(offset + 6u), v),
    );
}

fn point_wrap(h: f32) -> f32 {
    return h - 6.0 * floor(h / 6.0);
}

fn point_hsv(rgb: vec3<f32>) -> vec3<f32> {
    let value = max(max(rgb.r, rgb.g), rgb.b);
    let chroma = value - min(min(rgb.r, rgb.g), rgb.b);
    if value <= 0.0 || chroma <= 0.0 {
        return vec3<f32>(0.0, 0.0, value);
    }
    var hue = 4.0 + (rgb.r - rgb.g) / chroma;
    if value == rgb.r {
        hue = (rgb.g - rgb.b) / chroma;
    } else if value == rgb.g {
        hue = 2.0 + (rgb.b - rgb.r) / chroma;
    }
    return vec3<f32>(min(point_wrap(hue), 5.9999995), chroma / value, value);
}

fn point_rgb(hsv: vec3<f32>) -> vec3<f32> {
    let p = hsv.x + vec3<f32>(5.0, 3.0, 1.0);
    let k = p - 6.0 * floor(p / 6.0);
    return hsv.z * (1.0 - hsv.y * clamp(min(k, 4.0 - k), vec3<f32>(0.0), vec3<f32>(1.0)));
}

fn point_feather(v: f32, offset: u32) -> f32 {
    let lo = T[offset];
    let full_lo = T[offset + 1u];
    let full_hi = T[offset + 2u];
    let hi = T[offset + 3u];
    if v < lo || v > hi {
        return 0.0;
    }
    if v < full_lo {
        return smooth_(lo, full_lo, v);
    }
    if v > full_hi {
        return smooth_(hi, full_hi, v);
    }
    return 1.0;
}

fn point_colour(rgb: vec3<f32>) -> vec3<f32> {
    let offset = P.i[3].w;
    let lin = vec3<f32>(srgb_to_linear(abs(rgb.r)), srgb_to_linear(abs(rgb.g)), srgb_to_linear(abs(rgb.b))) * sign(rgb);
    let original = point_matrix(offset + 1u, lin);
    let clipped = clamp(original, vec3<f32>(0.0), vec3<f32>(1.0));
    let before = point_hsv(clipped);
    var hsv = before;
    let count = u32(T[offset]);
    for (var i = 0u; i < count; i++) {
        if hsv.y <= 0.025 {
            break;
        }
        let start = offset + 19u + i * 20u;
        let source = table_triplet(start);
        let hue = point_wrap(hsv.x - source.x + 3.0) - 3.0;
        let value = linear_to_srgb(hsv.z);
        let source_value = linear_to_srgb(source.z);
        let scale = exp2(1.5 * (0.5 - T[start + 6u]));
        let weight = smooth_(0.025, 0.058, hsv.y)
            * point_feather(0.5 + hue * scale / 1.375, start + 7u)
            * point_feather(source.y + (hsv.y - source.y) * scale, start + 11u)
            * point_feather(source_value + (value - source_value) * scale, start + 15u);
        if weight == 0.0 {
            continue;
        }
        let shift = table_triplet(start + 3u) * weight;
        let variance = T[start + 19u] * weight;
        let gain = 1.0 + 0.9 * abs(shift.y);
        let sat_gain = select(gain, 1.0 / gain, shift.y < 0.0);
        let val_gain = exp2((1.39 * abs(shift.z) - 0.24 * shift.z * shift.z) * sign(shift.z));
        let saturation = (source.y + (hsv.y - source.y) * exp2(0.79 * variance)) * sat_gain;
        let shifted_value = source_value + (value - source_value) * exp2(0.21 * variance);
        hsv = vec3<f32>(
            point_wrap(hsv.x + shift.x * (35.0 / 60.0) + hue * variance),
            clamp(saturation, 0.0, 1.0),
            clamp(srgb_to_linear(shifted_value) * val_gain, 0.0, 1.0),
        );
    }
    if all(hsv == before) {
        return rgb;
    }
    let out = point_matrix(offset + 10u, original + (point_rgb(hsv) - clipped));
    return vec3<f32>(linear_to_srgb(abs(out.r)), linear_to_srgb(abs(out.g)), linear_to_srgb(abs(out.b))) * sign(out);
}

fn look_cell(r: u32, g: u32, b: u32) -> vec3<f32> {
    let at = P.i[2].w + 15u + ((b * 33u + g) * 33u + r) * 3u;
    return vec3<f32>(T[at], T[at + 1u], T[at + 2u]);
}

fn built_in_look(v: vec3<f32>, amount: f32) -> vec3<f32> {
    let inside = clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
    let at = inside * 32.0;
    let low = min(vec3<u32>(floor(at)), vec3<u32>(31u));
    let f = at - vec3<f32>(low);
    var sum = vec3<f32>(0.0);
    for (var db = 0u; db < 2u; db++) {
        let wb = select(1.0 - f.z, f.z, db == 1u);
        for (var dg = 0u; dg < 2u; dg++) {
            let wg = select(1.0 - f.y, f.y, dg == 1u);
            for (var dr = 0u; dr < 2u; dr++) {
                let wr = select(1.0 - f.x, f.x, dr == 1u);
                sum += look_cell(low.x + dr, low.y + dg, low.z + db) * (wb * wg * wr);
            }
        }
    }
    var result = v + (sum - inside) * amount;
    // A colour outside sRGB keeps what it has below zero as far as the look keeps colour.
    if v.x < 0.0 || v.y < 0.0 || v.z < 0.0 {
        let spread_look = max(max(sum.x, sum.y), sum.z) - min(min(sum.x, sum.y), sum.z);
        let spread_inside = max(max(inside.x, inside.y), inside.z) - min(min(inside.x, inside.y), inside.z);
        let lost = 1.0 - min(spread_look / max(spread_inside, 1e-6), 1.0);
        result -= min(v, vec3<f32>(0.0)) * (lost * amount);
    }
    return result;
}

fn lut_input(v: vec3<f32>, encoding: u32) -> vec3<f32> {
    if encoding == 1u {
        return v;
    }
    var light = vec3<f32>(srgb_to_linear(abs(v.r)), srgb_to_linear(abs(v.g)), srgb_to_linear(abs(v.b)));
    if encoding == 3u {
        light = pow(light, vec3<f32>(1.0 / 2.4));
    }
    return light * sign(v);
}

fn lut_output(v: vec3<f32>, encoding: u32) -> vec3<f32> {
    if encoding == 1u {
        return v;
    }
    var light = abs(v);
    if encoding == 3u {
        light = pow(light, vec3<f32>(2.4));
    }
    return vec3<f32>(linear_to_srgb(light.r), linear_to_srgb(light.g), linear_to_srgb(light.b)) * sign(v);
}

fn lut_position(v: vec3<f32>, domain: u32, size: u32) -> vec3<f32> {
    let lo = table_triplet(domain);
    let hi = table_triplet(domain + 3u);
    return clamp((v - lo) / (hi - lo), vec3<f32>(0.0), vec3<f32>(1.0)) * f32(size - 1u);
}

fn lut_shaper(v: vec3<f32>, domain: u32, data: u32, size: u32) -> vec3<f32> {
    let pos = lut_position(v, domain, size);
    let lo = min(vec3<u32>(pos), vec3<u32>(size - 2u));
    let f = pos - vec3<f32>(lo);
    let step = data + lo * 3u + vec3<u32>(0u, 1u, 2u);
    let a = vec3<f32>(T[step.r], T[step.g], T[step.b]);
    let b = vec3<f32>(T[step.r + 3u], T[step.g + 3u], T[step.b + 3u]);
    return a + (b - a) * f;
}

fn lut_cube(v: vec3<f32>, domain: u32, data: u32, edge: u32) -> vec3<f32> {
    let pos = lut_position(v, domain, edge);
    let lo = min(vec3<u32>(pos), vec3<u32>(edge - 2u));
    let f = pos - vec3<f32>(lo);
    var x = 0u;
    var y = 1u;
    var z = 2u;
    if f[x] < f[y] {
        x = 1u;
        y = 0u;
    }
    if f[y] < f[z] {
        let previous = y;
        y = z;
        z = previous;
    }
    if f[x] < f[y] {
        let previous = x;
        x = y;
        y = previous;
    }
    let stride = vec3<u32>(3u, 3u * edge, 3u * edge * edge);
    let a = data + lo.x * stride.x + lo.y * stride.y + lo.z * stride.z;
    let b = a + stride[x];
    let c = b + stride[y];
    let d = c + stride[z];
    return table_triplet(a) * (1.0 - f[x]) + table_triplet(b) * (f[x] - f[y])
        + table_triplet(c) * (f[y] - f[z]) + table_triplet(d) * f[z];
}

fn look(v: vec3<f32>, amount: f32) -> vec3<f32> {
    let start = P.i[2].w;
    let encoding = u32(T[start]);
    if encoding == 0u {
        return built_in_look(v, amount);
    }
    let size = u32(T[start + 1u]);
    let edge = u32(T[start + 2u]);
    let first_domain = start + select(9u, 3u, size != 0u);
    let inside = clamp(lut_input(v, encoding), table_triplet(first_domain), table_triplet(first_domain + 3u));
    var output = inside;
    if size != 0u {
        output = lut_shaper(output, start + 3u, start + 15u, size);
    }
    if edge != 0u {
        output = lut_cube(output, start + 9u, start + 15u + size * 3u, edge);
    }
    return v + (lut_output(output, encoding) - lut_output(inside, encoding)) * amount;
}

fn colour_stage(v_in: vec3<f32>, flags: u32) -> vec3<f32> {
    var v = v_in;
    if (flags & HAS_CURVE) != 0u {
        let o = P.i[1].y;
        v = vec3<f32>(curve_at(o, v.x), curve_at(o + 4097u, v.y), curve_at(o + 8194u, v.z));
    }
    var lum = luma_in_range(v);
    let bw = (flags & BW) != 0u;
    if (flags & HAS_MIXER) != 0u {
        if bw {
            lum = mixer_grey(v);
        } else {
            v = mixer_colour(v);
            lum = luma_in_range(v);
        }
    }
    let vibrance = P.f[5].x;
    let saturation = P.f[5].y;
    let dehaze = P.f[4].w;
    if bw {
        v = vec3<f32>(lum);
    } else if vibrance != 0.0 || saturation != 0.0 || dehaze > 0.0 {
        let sat = max(max(v.x, v.y), v.z) - min(min(v.x, v.y), v.z);
        let f = 1.0 + saturation + max(dehaze, 0.0) * 0.25 + vibrance * (1.0 - min(sat * 1.6, 1.0));
        v = vec3<f32>(lum) + (v - vec3<f32>(lum)) * max(f, 0.0);
    }
    return v;
}

fn defringe(v: vec3<f32>, edge: f32) -> vec3<f32> {
    let hi = max(max(v.x, v.y), v.z);
    let lo = min(min(v.x, v.y), v.z);
    let chroma = hi - lo;
    if chroma < 0.02 {
        return v;
    }
    let near_edge = smooth_(0.015, 0.09, abs(edge));
    if near_edge <= 0.0 {
        return v;
    }
    var hue: f32;
    if hi == v.x {
        hue = 60.0 * rem_euclid((v.y - v.z) / chroma, 6.0);
    } else if hi == v.y {
        hue = 60.0 * ((v.z - v.x) / chroma + 2.0);
    } else {
        hue = 60.0 * ((v.x - v.y) / chroma + 4.0);
    }
    let r = P.f[7];
    var out_purple = 0.0;
    if hue < r.x {
        out_purple = r.x - hue;
    } else if hue > r.y {
        out_purple = hue - r.y;
    }
    var out_green = 0.0;
    if hue < r.z {
        out_green = r.z - hue;
    } else if hue > r.w {
        out_green = hue - r.w;
    }
    let within_purple = 1.0 - smooth_(0.0, 15.0, out_purple);
    let within_green = 1.0 - smooth_(0.0, 15.0, out_green);
    let take = min(P.f[6].x * within_purple + P.f[6].y * within_green, 1.0) * near_edge;
    if take <= 0.0 {
        return v;
    }
    let grey = luma(v);
    return vec3<f32>(grey) + (v - vec3<f32>(grey)) * (1.0 - take);
}

fn lens_gain(x: f32, y: f32) -> f32 {
    let a = P.f[8];
    let b = P.f[9];
    let dx = (x - a.x) * a.z;
    let dy = (y - a.y) * a.z;
    let r2 = dx * dx + dy * dy;
    var gain = 1.0;
    if a.w != 0.0 {
        let recorded = clamp(1.0 + r2 * (b.x + r2 * (b.y + r2 * b.z)), 0.05, 4.0);
        gain *= 1.0 + a.w * (1.0 / recorded - 1.0);
    }
    if b.w != 0.0 {
        let start = P.f[10].x;
        let t = clamp((sqrt(r2) - start) / (1.0 - start), 0.0, 1.0);
        gain *= exp(b.w * t * t * 0.69314718);
    }
    return max(gain, 0.0);
}

// Where a pixel of the photo sits on the crop: -1 to 1 across and down it.
fn frame_at(x: f32, y: f32, flags: u32) -> vec2<f32> {
    let a = P.f[13];
    let b = P.f[14];
    let norm = P.f[15].x;
    let centre = vec2<f32>(b.z / 2.0, b.w / 2.0);
    var p = vec2<f32>(x, y);
    if (flags & WARP_PLAIN) == 0u {
        var n = (p - centre) / norm;
        var k = 1.0;
        if (flags & HAS_UNRADIAL) != 0u {
            let rd = sqrt(n.x * n.x + n.y * n.y);
            let at = clamp(rd / 3.0 * 3072.0, 0.0, 3071.0);
            let i = u32(floor(at));
            let f = fract(at);
            k = T[P.i[3].x + i] * (1.0 - f) + T[P.i[3].x + i + 1u] * f;
        }
        n = n * k;
        if (flags & WARP_PROJECTIVE) != 0u {
            let m0 = P.f[16];
            let m1 = P.f[17];
            let m2 = P.f[18];
            let w = m2.x * n.x + m2.y * n.y + m2.z;
            n = vec2<f32>((m0.x * n.x + m0.y * n.y + m0.z) / w, (m1.x * n.x + m1.y * n.y + m1.z) / w);
        }
        p = centre + n * norm;
    }
    let axes = P.f[22];
    let d = p - centre;
    let oriented = vec2<f32>(dot(axes.xy, d), dot(axes.zw, d));
    let view_centre = vec2<f32>(dot(abs(axes.xy), centre), dot(abs(axes.zw), centre));
    let canvas = view_centre + vec2<f32>(oriented.x * a.y - oriented.y * a.x, oriented.x * a.x + oriented.y * a.y);
    return vec2<f32>((canvas.x - a.z) / b.x, (canvas.y - a.w) / b.y);
}

fn vignette(v: vec3<f32>, n: vec2<f32>) -> vec3<f32> {
    let a = P.f[11];
    let highlights = P.f[12].x;
    let aspect = P.f[12].y;
    let style = P.i[0].w;
    let oval = sqrt(n.x * n.x + n.y * n.y);
    var distance = oval;
    if a.w > 0.0 {
        let x = n.x * sqrt(aspect);
        let y = n.y / sqrt(aspect);
        distance = oval + (sqrt(x * x + y * y) - oval) * a.w;
    } else if a.w < 0.0 {
        let power = 2.0 - a.w * 6.0;
        distance = pow(pow(abs(n.x), power) + pow(abs(n.y), power), 1.0 / power);
    }
    var m = smooth_(a.y, a.z, distance) * abs(a.x) * 0.9;
    if m <= 0.0 {
        return v;
    }
    let darken = a.x < 0.0;
    // 2: paint overlay, 1: colour priority, 0: highlight priority.
    if style == 2u {
        if darken {
            return v * (1.0 - m);
        }
        return v + (vec3<f32>(1.0) - v) * m;
    }
    if darken {
        m = m * (1.0 - highlights * smooth_(0.45, 0.95, luma_in_range(v)));
    }
    if style == 1u {
        if darken {
            return v * (1.0 - m);
        }
        return v * (1.0 + m * 1.2);
    }
    var k: f32;
    if darken {
        k = exp(-3.0 * m * 0.69314718);
    } else {
        k = exp(2.0 * m * 0.69314718);
    }
    // Light below zero is scaled like the rest: through the curve mirrored.
    let c = abs(v);
    return sign(v) * vec3<f32>(
        linear_to_srgb(srgb_to_linear(c.x) * k),
        linear_to_srgb(srgb_to_linear(c.y) * k),
        linear_to_srgb(srgb_to_linear(c.z) * k),
    );
}

// One channel of the target: its code value for linear light `x`, read at the square root of
// it between two entries of the channel's table, as `space::Target::encode` reads it.
fn target_curve(offset: u32, x: f32) -> f32 {
    let steps = P.i[3].z;
    var place = 0.0;
    if x > 0.0 {
        place = sqrt(min(x, 1.0)) * f32(steps);
    }
    let i = min(u32(place), steps - 1u);
    let a = T[offset + i];
    let b = T[offset + i + 1u];
    return clamp(a + (b - a) * (place - f32(i)), 0.0, 1.0);
}

// A finished pixel in the target's colour space: out of the sRGB curve (mirrored below zero),
// through the matrix from linear sRGB, into the target's own curves.
fn to_target(v: vec3<f32>) -> vec3<f32> {
    let c = abs(v);
    let light = sign(v) * vec3<f32>(srgb_to_linear(c.x), srgb_to_linear(c.y), srgb_to_linear(c.z));
    let o = P.i[3].y;
    let each = P.i[3].z + 1u;
    return vec3<f32>(
        target_curve(o, P.f[19].x * light.x + P.f[19].y * light.y + P.f[19].z * light.z),
        target_curve(o + each, P.f[20].x * light.x + P.f[20].y * light.y + P.f[20].z * light.z),
        target_curve(o + 2u * each, P.f[21].x * light.x + P.f[21].y * light.y + P.f[21].z * light.z),
    );
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = P.i[0].xy;
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let at = vec2<i32>(id.xy);
    let flags = P.i[0].z;
    let map = textureLoad(maps, at, 0);
    let det = textureLoad(detail, at, 0);
    // Where the pixel is in the whole photo (a tile starts part of the way in).
    let gx = P.f[15].y + f32(id.x) + 0.5;
    let gy = P.f[15].z + f32(id.y) + 0.5;

    var lin = textureLoad(src, at, 0).rgb;
    if (flags & HAS_LENS_GAIN) != 0u {
        lin = lin * lens_gain(gx, gy);
    }
    // White balance and exposure (with calibration's primaries), then to display values.
    var v = vec3<f32>(
        display(P.f[0].x * lin.x + P.f[0].y * lin.y + P.f[0].z * lin.z),
        display(P.f[1].x * lin.x + P.f[1].y * lin.y + P.f[1].z * lin.z),
        display(P.f[2].x * lin.x + P.f[2].y * lin.y + P.f[2].z * lin.z),
    );
    if (flags & HAS_CALIBRATION) != 0u {
        let tint = P.f[5].w;
        if tint != 0.0 {
            let l = clamp(luma_in_range(v), 0.0, 1.0);
            let dark = max(1.0 - l / 0.5, 0.0);
            let t = tint * dark * dark;
            v = vec3<f32>(v.x + t, v.y - t * (0.2126 + 0.0722) / 0.7152, v.z + t);
        }
    }
    if (flags & HAS_DEFRINGE) != 0u {
        v = defringe(v, map.x - map.y);
    }
    if (flags & HAS_CHROMA) != 0u {
        let source = map.x;
        var k = 1.0;
        if source > 0.02 {
            k = clamp(luma_in_range(v) / source, 0.0, 4.0);
        }
        v.x += det.y * k;
        v.z += det.z * k;
        v.y -= (0.2126 * det.y + 0.0722 * det.z) / 0.7152 * k;
    }

    // Tone.
    let tone = P.f[3];
    let presence = P.f[4];
    let l0 = luma_in_range(v);
    var l = l0;
    if (flags & HAS_GAIN) != 0u {
        l *= det.x;
    }
    if tone.x != 0.0 {
        l += tone.x * 0.28 * smooth_(0.0, 0.12, l0) * (1.0 - smooth_(0.25, 0.62, l0));
    }
    if tone.y != 0.0 {
        l += tone.y * 0.28 * smooth_(0.42, 0.85, l0);
        if tone.y < 0.0 {
            l += tone.y * 0.85 * max(l0 - 1.0, 0.0);
        }
    }
    if tone.z != 0.0 {
        l += tone.z * 0.2 * smooth_(0.55, 1.0, l0);
    }
    if tone.w != 0.0 {
        l += tone.w * 0.16 * (1.0 - smooth_(0.0, 0.32, l0));
    }
    // Presence.
    if presence.x != 0.0 || presence.y != 0.0 {
        let fine = map.x - map.y;
        let coarse = map.x - map.z;
        let q = 2.0 * l - 1.0;
        let mid = max(1.0 - q * q, 0.0);
        l += presence.x * 1.6 * fine + presence.y * 1.1 * coarse * mid;
    }
    let lc = clamp(l, 0.0, 1.0);
    let s_curve = lc * lc * (3.0 - 2.0 * lc) - lc;
    l += presence.z * 1.4 * s_curve;
    let dehaze = presence.w;
    if dehaze > 0.0 {
        l = (l - 0.07 * dehaze) / (1.0 - 0.07 * dehaze) + dehaze * 0.8 * s_curve;
    } else if dehaze < 0.0 {
        let haze = -dehaze * 0.4;
        l = l * (1.0 - haze) + haze * 0.82;
    }
    if l0 > 0.004 {
        v = v * clamp(l / l0, 0.0, 16.0);
    } else {
        v = v + vec3<f32>(l - l0);
    }

    v = colour_stage(v, flags);
    if (flags & HAS_POINT_COLOUR) != 0u {
        v = point_colour(v);
    }
    if (flags & HAS_GRADE) != 0u {
        v = grade(v);
    }
    if (flags & HAS_LOOK) != 0u {
        v = look(v, P.f[5].z);
    }
    if (flags & HAS_VIGNETTE) != 0u {
        v = vignette(v, frame_at(gx, gy, flags));
    }

    // Into the target's colour space: for sRGB that is the clamp alone.
    var c: vec3<f32>;
    if (flags & HAS_TARGET) != 0u {
        c = to_target(v);
    } else {
        c = clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if (flags & DEEP) != 0u {
        let q = vec3<u32>(c * 65535.0 + vec3<f32>(0.5));
        textureStore(out, at, vec4<u32>(q, 65535u));
    } else {
        // Blue first: the bytes read back are the BGRA the reference writes.
        let q = vec3<u32>(c * 255.0 + vec3<f32>(0.5));
        textureStore(out, at, vec4<u32>(q.z, q.y, q.x, 255u));
    }
}
