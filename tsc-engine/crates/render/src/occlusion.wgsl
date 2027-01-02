// How much of the ambient light nearby surfaces keep off each other. Worked out from the depths of the
// solid scene, at half the size it is shown at. Spec: tsc-spec/specs/ambient-occlusion.md

struct Look {
    // Metres to the right and up at the edges of the picture, one metre ahead.
    half_view: vec2f,
    // Metres to the near plane, where the depth is 1.
    near: f32,
    // How directly something has to be in front of a surface to count: near by, and how much that
    // rises from 10 to 110 m.
    bias: f32,
    bias_rise: f32,
}

@group(0) @binding(0) var<uniform> look: Look;
@group(0) @binding(1) var depths: texture_depth_2d;
// The picture of the pass before: see the fragment functions.
@group(0) @binding(2) var before: texture_2d<f32>;

struct Out {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
}

// One triangle that covers the screen.
@vertex
fn vertex_screen(@builtin(vertex_index) index: u32) -> Out {
    let corner = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Out;
    out.clip = vec4f(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
    out.uv = corner;
    return out;
}

// Metres ahead that stand for the sky.
const SKY = 50000.0;

fn metres_ahead(uv: vec2f) -> f32 {
    let size = vec2f(textureDimensions(depths));
    let depth = textureLoad(depths, vec2i(clamp(uv * size, vec2f(0.0), size - 1.0)), 0);
    return min(look.near / max(depth, 1e-9), SKY);
}

// First the depths are made smaller, in metres. One of them is picked: a mean would be at an edge
// where there is nothing.
@fragment
fn fragment_depths(in: Out) -> @location(0) f32 {
    // The middle lies on a corner of the larger pixels, and this has to be the same one everywhere.
    return metres_ahead(in.uv - 0.5 / vec2f(textureDimensions(depths)));
}

// The place of a pixel of `before`: metres to the right, up and ahead.
fn place(pixel: vec2i, size: vec2i) -> vec3f {
    let inside = clamp(pixel, vec2i(0), size - 1);
    let ahead = textureLoad(before, inside, 0).r;
    let at = (vec2f(inside) + 0.5) / vec2f(size) * 2.0 - 1.0;
    return vec3f(vec2f(at.x, -at.y) * look.half_view * ahead, ahead);
}

// The step to the next pixel along `way`, from the neighbour that is more likely on the same surface.
fn slope(pixel: vec2i, way: vec2i, size: vec2i) -> vec3f {
    let here = place(pixel, size);
    let back = here - place(pixel - way, size);
    let on = place(pixel + way, size) - here;
    // At the border of the picture there is only one.
    if any(pixel - way < vec2i(0)) {
        return on;
    }
    if any(pixel + way >= size) {
        return back;
    }
    return select(on, back, abs(back.z) < abs(on.z));
}

// The original's numbers. The radius is a part of the picture's width and height, one metre ahead.
const RADIUS = 0.0625;
const STRENGTH = 2.5;
const FALLOFF = 0.25;
// The largest radius. Very near, in a cab, the original goes on, which costs a lot for little.
const LARGEST_RADIUS = 0.1;
const SPOTS = 8;
// The golden angle, which spreads any number of spots evenly.
const TURN = 2.39996;

// For each pixel of a 4 by 4 block how far its spots are turned, in sixteenths.
const TURNS = array<u32, 16>(0u, 8u, 2u, 10u, 12u, 4u, 14u, 6u, 3u, 11u, 1u, 9u, 15u, 7u, 13u, 5u);

// Then what is kept off, from `before`, the smaller depths. The second number is the depth.
@fragment
fn fragment_occlusion(in: Out) -> @location(0) vec2f {
    let size = vec2i(textureDimensions(before));
    let pixel = vec2i(in.clip.xy);
    let here = place(pixel, size);
    let radius = min(RADIUS / here.z, LARGEST_RADIUS) * vec2f(size);
    // Far away the spots would all be in this pixel.
    let share = saturate(radius.x - 1.0);
    if share <= 0.0 {
        return vec2f(0.0, here.z);
    }
    let right = slope(pixel, vec2i(1, 0), size);
    let down = slope(pixel, vec2i(0, 1), size);
    // Towards the camera.
    let normal = normalize(cross(right, down));
    let bias = look.bias + look.bias_rise * saturate((here.z - 10.0) / 100.0);
    let start = f32(TURNS[(pixel.y & 3) * 4 + (pixel.x & 3)]) / 16.0;
    var sum = 0.0;
    for (var spot = 0; spot < SPOTS; spot++) {
        let angle = f32(spot) * TURN + start * 6.28319;
        // As far out on average as the original's, which are at 1, 2, 3 and 4 quarters.
        let out = 0.25 + 0.75 * (f32(spot) + 0.5) / f32(SPOTS);
        let offset = vec2f(cos(angle), sin(angle)) * out * radius;
        let way = place(pixel + vec2i(round(offset)), size) - here;
        let far = length(way);
        if far > 1e-5 {
            sum += max(dot(normal, way) / far - bias, 0.0) / (1.0 + FALLOFF * far);
        }
    }
    return vec2f(saturate(sum * STRENGTH / f32(SPOTS)) * share, here.z);
}

// How much a depth counts for a place at another.
fn alike(one: f32, other: f32) -> f32 {
    return saturate(1.0 - abs(one - other) / (0.02 + 0.04 * one));
}

// Then the pattern of the turned spots is smoothed, within each surface.
@fragment
fn fragment_smooth(in: Out) -> @location(0) vec2f {
    let pixel = vec2i(in.clip.xy);
    let last = vec2i(textureDimensions(before)) - 1;
    let ahead = textureLoad(before, pixel, 0).g;
    var sum = 0.0;
    var weights = 0.0;
    for (var y = -2; y < 2; y++) {
        for (var x = -2; x < 2; x++) {
            let found = textureLoad(before, clamp(pixel + vec2i(x, y), vec2i(0), last), 0).rg;
            let weight = alike(ahead, found.g);
            sum += found.r * weight;
            weights += weight;
        }
    }
    // The pixel itself is among them, with weight 1.
    return vec2f(sum / weights, ahead);
}

// At last it is put on the scene. Solid surfaces have left the part of their colour that is ambient
// light in the alpha channel. This multiplies it by what is kept off.
@fragment
fn fragment_keep(in: Out) -> @location(0) vec4f {
    let ahead = metres_ahead(in.uv);
    let size = vec2i(textureDimensions(before));
    let at = in.uv * vec2f(size) - 0.5;
    let corner = vec2i(floor(at));
    let part = at - floor(at);
    var sum = 0.0;
    var weights = 0.0;
    for (var index = 0; index < 4; index++) {
        let step = vec2i(index & 1, index >> 1u);
        let found = textureLoad(before, clamp(corner + step, vec2i(0), size - 1), 0).rg;
        let near = mix(1.0 - part, part, vec2f(step));
        let weight = (near.x * near.y + 1e-3) * alike(ahead, found.g);
        sum += found.r * weight;
        weights += weight;
    }
    // Something too thin for the smaller picture is left as it is.
    return vec4f(0.0, 0.0, 0.0, sum / max(weights, 1e-4));
}

// And this takes that part of the colour away, and leaves the picture opaque.
@fragment
fn fragment_take() -> @location(0) vec4f {
    return vec4f(0.0, 0.0, 0.0, 1.0);
}
