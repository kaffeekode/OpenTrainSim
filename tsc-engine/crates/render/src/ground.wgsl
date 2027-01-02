// The ground. Spec: tsc-spec/specs/terrain.md

struct Layer {
    // Number in the palette, counted from 1.
    texture: u32,
    // At the corners, four signed bytes: south-west, south-east, north-west, north-east.
    strengths: u32,
}

// Red, green and blue, with the detail (0 to 31) times 8 in alpha.
@group(1) @binding(0) var pictures: texture_2d_array<f32>;
@group(1) @binding(1) var picture_sampler: sampler;
// For each texture twice its first picture, plus 1 if it has eight that fit together.
@group(1) @binding(2) var<storage, read> palette: array<u32>;
// Which of the eight to show, for 32 by 32 cells.
@group(1) @binding(3) var<storage, read> choices: array<u32>;
// The game's `detaillow.dds`, added signed to the nearest levels.
@group(1) @binding(4) var detail_map: texture_2d<f32>;
@group(1) @binding(5) var detail_sampler: sampler;
@group(1) @binding(6) var<uniform> levels: Levels;

struct Levels {
    // The middle of each level's window relative to the camera, east then north, two levels to a row.
    centres: array<vec4f, 4>,
    // Where in the detail picture the camera is, as a fraction of its repeat.
    detail_phase: vec2f,
    // The finest level that is drawn.
    first: u32,
    // How high the ground begins in its image in water, relative to the camera.
    floor: f32,
    // What the widest level fades to.
    distant: vec3f,
}

// For each cell its first layer, times 256, plus the number of layers.
@group(2) @binding(0) var<storage, read> cells: array<u32>;
@group(2) @binding(1) var<storage, read> layers: array<Layer>;

const CELLS = 128u;
const SPACING = 8.0;
// How far to each side of the camera there is ground in its image in water, in metres.
const MIRRORED = 1408.0;
// Holes in the ground can end inside a cell.
const CELL_PARTS = 256.0;
// Pixels along a side of a picture.
const PICTURE = 256.0;

// Spec: terrain.md, "Levels". The original draws the ground in eight levels, from the widest
// (4096 m) to the finest (32 m), each fading out in a circle around the camera.
const LEVELS = 8u;
// Metres across the finest level's window; each level after it is twice as wide.
const WINDOW = 32.0;
// A level is fully there inside this fraction of its window's width and gone beyond the other.
const FADE_FULL = 0.354;
const FADE_NONE = 0.48;
// The finest levels have the detail picture added.
const DETAIL_LEVELS = 3u;
const DETAIL_PER_METRE = 0.24;
// A level is a texture of five mip levels, the last being 16 times coarser than the first.
const LEVEL_MIPS = 4.0;
// The anisotropy of the sampler of the pictures.
const ANISOTROPY = 8.0;

struct GroundIn {
    @location(0) height: f32,
    // From the south-west corner, in parts of a cell.
    @location(1) at: vec2u,
    // East and north parts.
    @location(2) normal: vec2f,
    // The tile's south-west corner at sea level, relative to the camera.
    @location(3) origin: vec3f,
}

struct GroundOut {
    @builtin(position) clip: vec4f,
    @location(0) at: vec2f,
    @location(1) normal: vec3f,
    // Relative to the camera.
    @location(2) position: vec3f,
}

fn place_ground(in: GroundIn) -> GroundOut {
    var out: GroundOut;
    let at = vec2f(in.at) / CELL_PARTS;
    let position = in.origin + vec3f(at.x * SPACING, in.height, at.y * SPACING);
    out.clip = frame.view_projection * vec4f(position, 1.0);
    out.at = at;
    out.position = position;
    let up = sqrt(max(1.0 - dot(in.normal, in.normal), 0.0));
    out.normal = vec3f(in.normal.x, up, in.normal.y);
    return out;
}

@vertex
fn vertex_ground(in: GroundIn) -> GroundOut {
    return place_ground(in);
}

// How far the game sinks the ground along its normal where it throws shadows, in metres, so that it
// throws none on itself.
const SUNK = 2.0;

// For the sun's shadow maps.
@vertex
fn cast_ground(in: GroundIn) -> @builtin(position) vec4f {
    let out = place_ground(in);
    return frame.view_projection * vec4f(out.position - SUNK * out.normal, 1.0);
}

// How much of a level there is at a place, relative to the camera, in metres east and north.
fn level_alpha(level: u32, place: vec2f) -> f32 {
    let row = levels.centres[level >> 1u];
    let centre = select(row.xy, row.zw, (level & 1u) == 1u);
    let across = length(place - centre) / (WINDOW * f32(1u << level));
    return saturate((FADE_NONE - across) / (FADE_NONE - FADE_FULL));
}

// The original's sampler of a level's picture is biased towards the sharper mip levels: by 1 in
// the levels with detail, 2 in the other ones and not in the widest.
fn level_bias(level: u32) -> f32 {
    if level < DETAIL_LEVELS {
        return -1.0;
    }
    if level < LEVELS - 1u {
        return -2.0;
    }
    return 0.0;
}

// The gradients to sample the pictures with for one level. A level is the pictures at the mip
// level of its number, which the original's texture of it then samples with its own bias and no
// further than its fifth mip level.
fn level_gradients(level: u32, across: vec2f, down: vec2f) -> array<vec2f, 2> {
    let longest = max(length(across), length(down)) * PICTURE;
    let shortest = max(min(length(across), length(down)) * PICTURE, 1e-6);
    // What an anisotropic filter makes of the footprint.
    let footprint = max(longest / clamp(longest / shortest, 1.0, ANISOTROPY), 1e-6);
    let wanted = log2(footprint) + level_bias(level) - f32(level);
    if wanted < 0.0 {
        // Finer than the level's own texels: they are magnified.
        let size = exp2(f32(level)) / PICTURE;
        return array<vec2f, 2>(vec2f(size, 0.0), vec2f(0.0, size));
    }
    let scale = exp2(min(wanted, LEVEL_MIPS) + f32(level) - log2(footprint));
    return array<vec2f, 2>(across * scale, down * scale);
}

// The colour of the ground in one level, before detail is added.
fn level_colour(level: u32, cell: vec2u, inside: vec2f, choice: u32, across: vec2f, down: vec2f) -> vec3f {
    let gradients = level_gradients(level, across, down);
    var colour = vec3f(0.5);
    var strongest = -1000.0;
    let packed = cells[cell.y * CELLS + cell.x];
    let first = packed >> 8u;
    for (var index = first; index < first + (packed & 255u); index++) {
        let layer = layers[index];
        if layer.texture > arrayLength(&palette) {
            continue;
        }
        let entry = palette[layer.texture - 1u];
        let picture = (entry >> 1u) + (entry & 1u) * choice;
        let texel = textureSampleGrad(pictures, picture_sampler, inside, picture, gradients[0], gradients[1]);
        let corners = unpack4x8snorm(layer.strengths) * 127.0;
        let south = mix(corners.x, corners.y, inside.x);
        let north = mix(corners.z, corners.w, inside.x);
        let strength = mix(south, north, inside.y) + texel.a * 255.0 / 8.0;
        colour = mix(colour, texel.rgb, saturate((strength - strongest) / 16.0));
        strongest = max(strongest, strength);
    }
    return colour;
}

fn ground_colour(in: GroundOut) -> vec4f {
    let across = dpdx(in.at);
    let down = dpdy(in.at);
    let cell = min(vec2u(max(in.at, vec2f(0.0))), vec2u(CELLS - 1u));
    let inside = saturate(in.at - vec2f(cell));
    let choice = choices[(cell.y & 31u) * 32u + (cell.x & 31u)];
    // Added signed to the levels near the camera.
    let detail_at = levels.detail_phase + in.position.xz * DETAIL_PER_METRE;
    let detail = textureSampleGrad(detail_map, detail_sampler, detail_at, dpdx(detail_at), dpdy(detail_at)).rgb - 0.5;

    // From the finest level out, until one hides the rest.
    var colour = vec3f(0.0);
    var left = 1.0;
    for (var level = levels.first; level < LEVELS && left > 0.0; level++) {
        let alpha = level_alpha(level, in.position.xz);
        if alpha <= 0.0 {
            continue;
        }
        var here = level_colour(level, cell, inside, choice, across, down);
        if level < DETAIL_LEVELS {
            here += detail;
        }
        colour += saturate(here) * alpha * left;
        left *= 1.0 - alpha;
    }
    // Beyond the widest level there is only the distant terrain.
    colour += levels.distant * left;
    var lamps = vec2u(0u);
    if frame.lamp_count > 0u {
        lamps = lamps_near(in.position);
    }
    let lit = diffuse(colour, normalize(in.normal), 1.0, in.position, lamps);
    let colour_seen = fogged(lit, in.position);
    return vec4f(colour_seen, select(1.0, ambient_share(), SHARE));
}

@fragment
fn fragment_ground(in: GroundOut) -> @location(0) vec4f {
    return ground_colour(in);
}

// The ground as water mirrors it: without what lies below the surface.
@fragment
fn fragment_mirrored(in: GroundOut) -> @location(0) vec4f {
    let across = abs(in.position.xz);
    if in.position.y < levels.floor || max(across.x, across.y) > MIRRORED {
        discard;
    }
    return ground_colour(in);
}
