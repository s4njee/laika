// The geometry of a developed photo, as `imaging::geometry::apply` does it: each output pixel
// is found on the developed photo through the crop, the straighten turn, the transform and
// the lens's change of radius, and read between its four neighbours. Then the grain, as
// `imaging::effects::Grain::apply` lays it on. The developed photo is whole numbers (8 or 16
// bits a channel), as it is in the reference when the geometry reads it.

struct Params {
    f: array<vec4<f32>, 16>,
    i: array<vec4<u32>, 2>,
}

@group(0) @binding(0) var<uniform> G: Params;
@group(0) @binding(1) var developed: texture_2d<u32>;
@group(0) @binding(2) var out: texture_storage_2d<OUT_FORMAT, write>;

const PLAIN: u32 = 1u;
const PROJECTIVE: u32 = 2u;
const HAS_TCA: u32 = 4u;
const HAS_GRAIN: u32 = 8u;
const RESAMPLE: u32 = 16u;

fn poly(at: u32, x: f32) -> f32 {
    let a = G.f[at];
    let c4 = G.f[at + 1u].x;
    return a.x + x * (a.y + x * (a.z + x * (a.w + x * c4)));
}

// Where a canvas point comes from on the photo (green's place).
fn to_photo(x: f32, y: f32) -> vec2<f32> {
    let size = G.f[1].xy;
    let rot = G.f[0].zw;
    let centre = size / 2.0;
    let axes = G.f[15];
    let view_centre = vec2<f32>(dot(abs(axes.xy), centre), dot(abs(axes.zw), centre));
    let d = vec2<f32>(x, y) - view_centre;
    let unturned = vec2<f32>(d.x * rot.y + d.y * rot.x, -d.x * rot.x + d.y * rot.y);
    let p = centre + vec2<f32>(dot(axes.xy, unturned), dot(axes.zw, unturned));
    let flags = G.i[0].z;
    if (flags & PLAIN) != 0u {
        return p;
    }
    let norm = G.f[1].z;
    var n = (p - centre) / norm;
    if (flags & PROJECTIVE) != 0u {
        let m0 = G.f[2];
        let m1 = G.f[3];
        let m2 = G.f[4];
        let w = m2.x * n.x + m2.y * n.y + m2.z;
        n = vec2<f32>((m0.x * n.x + m0.y * n.y + m0.z) / w, (m1.x * n.x + m1.y * n.y + m1.z) / w);
    }
    let count = G.i[0].w;
    if count > 0u {
        var r = sqrt(n.x * n.x + n.y * n.y);
        var factor = 1.0;
        for (var j = 0u; j < count; j++) {
            let k = poly(5u + j * 2u, r);
            r *= k;
            factor *= k;
        }
        n = n * factor;
    }
    return centre + n * norm;
}

// How much of the developed photo there is at a point: all of it on the photo, none a pixel
// or more beyond, falling off evenly between (`imaging::geometry::cover`, which says why).
fn cover(px: f32, py: f32) -> f32 {
    let dims = vec2<f32>(textureDimensions(developed));
    let at = vec2<f32>(px, py);
    let along = clamp(min(at, dims - at) + vec2<f32>(1.0), vec2<f32>(0.0), vec2<f32>(1.0));
    return along.x * along.y;
}

// One channel of the developed photo at a point between pixels. Beyond the photo its edge
// pixels carry on.
fn photo_at(channel: u32, px: f32, py: f32) -> f32 {
    let dims = vec2<i32>(textureDimensions(developed));
    let x = px - 0.5;
    let y = py - 0.5;
    let x0 = floor(x);
    let y0 = floor(y);
    let fx = x - x0;
    let fy = y - y0;
    var sum = 0.0;
    for (var dy = 0; dy < 2; dy++) {
        let wy = select(1.0 - fy, fy, dy == 1);
        for (var dx = 0; dx < 2; dx++) {
            let wx = select(1.0 - fx, fx, dx == 1);
            let cx = clamp(i32(x0) + dx, 0, dims.x - 1);
            let cy = clamp(i32(y0) + dy, 0, dims.y - 1);
            sum += f32(textureLoad(developed, vec2<i32>(cx, cy), 0)[channel]) * wx * wy;
        }
    }
    return sum;
}

fn hash(x: u32, y: u32) -> f32 {
    var h = (x * 0x8da6b343u) ^ (y * 0xd8163841u);
    h ^= h >> 13u;
    h *= 0x85ebca6bu;
    h ^= h >> 16u;
    return f32(h & 0x00ffffffu) / 16777216.0;
}

fn value_noise(x: f32, y: f32) -> f32 {
    let xi = floor(x);
    let yi = floor(y);
    let fx = x - xi;
    let fy = y - yi;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let x0 = bitcast<u32>(i32(xi));
    let y0 = bitcast<u32>(i32(yi));
    let a = hash(x0, y0);
    let b = hash(x0 + 1u, y0);
    let c = hash(x0, y0 + 1u);
    let d = hash(x0 + 1u, y0 + 1u);
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    return top + (bottom - top) * sy;
}

// The grain at a place, in pixels of the original from the corner of the output.
fn grain_at(u: f32, v: f32, footprint: f32) -> f32 {
    let g = G.f[13];
    let x = u / g.y;
    let y = v / g.y;
    let soft = value_noise(x, y) - 0.5;
    let fine = value_noise(x * 2.9 + 31.7, y * 2.9 + 11.3) - 0.5;
    let coarse = value_noise(x * 0.37 + 5.1, y * 0.37 + 77.9) - 0.5;
    let grain = soft * (1.0 - 0.5 * g.z) + fine * (0.25 + g.z) + coarse * 0.5 * g.z;
    let seen = min(g.y / max(footprint, 1e-3), 1.0);
    return grain * g.x * 0.5 * seen;
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = G.i[0].xy;
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let flags = G.i[0].z;
    // Which channel is red and which blue (8-bit photos are kept blue first), and full scale.
    let red = G.i[1].x;
    let blue = 2u - red;
    let top = G.f[14].x;

    var p: vec3<f32>;
    if (flags & RESAMPLE) != 0u {
        let x = G.f[0].x + f32(id.x) + 0.5;
        let y = G.f[0].y + f32(id.y) + 0.5;
        let green = to_photo(x, y);
        var v = vec3<f32>(0.0);
        // As much of the photo as there is where green is, for all three channels.
        let there = cover(green.x, green.y);
        if there > 0.0 {
            var at_red = green;
            var at_blue = green;
            if (flags & HAS_TCA) != 0u {
                let centre = G.f[1].xy / 2.0;
                let norm = G.f[1].z;
                let n = (green - centre) / norm;
                let r = sqrt(n.x * n.x + n.y * n.y);
                let kr = poly(9u, r);
                let kb = poly(11u, r);
                at_red = centre + n * kr * norm;
                at_blue = centre + n * kb * norm;
            }
            v[1] = photo_at(1u, green.x, green.y);
            v[red] = photo_at(red, at_red.x, at_red.y);
            v[blue] = photo_at(blue, at_blue.x, at_blue.y);
            v *= there;
        }
        p = floor(min(v + vec3<f32>(0.5), vec3<f32>(top)));
    } else {
        p = vec3<f32>(textureLoad(developed, vec2<i32>(id.xy), 0).rgb);
    }

    if (flags & HAS_GRAIN) != 0u {
        let g = G.f[13];
        let scale = G.f[14].y;
        let origin = G.f[14].zw;
        // Brightness, whichever way round the channels are kept.
        let l = (0.7152 * p.y + 0.2126 * p[red] + 0.0722 * p[blue]) / top;
        let u = (f32(id.x) + origin.x + 0.5) / scale;
        let v = (f32(id.y) + origin.y + 0.5) / scale;
        let shows = 0.35 + 0.65 * 4.0 * l * (1.0 - l);
        let add = grain_at(u, v, 1.0 / scale) * shows * top;
        p = floor(clamp(p + vec3<f32>(add + 0.5), vec3<f32>(0.0), vec3<f32>(top)));
    }
    textureStore(out, vec2<i32>(id.xy), vec4<u32>(vec3<u32>(p), u32(top)));
}
