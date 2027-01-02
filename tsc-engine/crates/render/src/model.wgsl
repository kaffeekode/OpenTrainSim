// Set for materials whose pixels are dropped by their alpha.
override CUT_OUT: bool = true;
// Set if they are dropped sample by sample instead, by the alpha of the colour.
override SOFT: bool = false;
// Which pass of a named shader this draw is.
override PASS: u32 = 0;
// For copies that are partly faded out: 1 if the surface is solid otherwise, 2 if it is blended.
override FADE: u32 = 0;
// Set for what the original draws after its lighting pass, which the boxes without daylight miss.
override FORWARD: bool = false;

struct Material {
    specular_power: f32,
    specular_exponent: f32,
    // How strongly the surroundings show in the surface.
    reflection: f32,
    // Pixels with alpha at or below this are dropped. Negative to keep all.
    alpha_test: f32,
    // 1 if the texture's alpha scales the highlight or reflection, otherwise 0.
    highlight_mask: f32,
    reflection_mask: f32,
    // Texture widths and heights per second.
    scroll: vec2f,
    // The rest is for the named shaders' stages: see `stages.rs`.
    stage_scroll: vec2f,
    stage_count: u32,
    // 1 if the diffuse argument is the lit colour.
    stage_lit: u32,
    stages: array<vec4u, 8>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var first_map: texture_2d<f32>;
// Normal map or light map.
@group(1) @binding(2) var second_map: texture_2d<f32>;
// Only for named shaders.
@group(1) @binding(3) var third_map: texture_2d<f32>;
@group(1) @binding(4) var fourth_map: texture_2d<f32>;

// Only for wet glass: the scene behind it.
@group(2) @binding(0) var behind: texture_2d<f32>;

// Of `VertexIn.flags`.
const LAMPLIT = 1u;
const STILL = 2u;
// Metres.
const TILE_SIZE = 1024.0;

// From the meshes that are skinned to the space around the camera, for each of their bones.
@group(0) @binding(4) var<storage, read> bones: array<mat4x4f>;

struct VertexIn {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv0: vec2f,
    @location(3) uv1: vec2f,
    @location(4) tangent: vec3f,
    @location(5) colour: vec4f,
    // The node's axes and origin, relative to the camera or, with STILL, to a tile's south-west
    // corner.
    @location(6) axis_x: vec3f,
    @location(7) axis_y: vec3f,
    @location(8) axis_z: vec3f,
    @location(9) origin: vec3f,
    // LAMPLIT if any lamp reaches it, and STILL; from the ninth bit how far it is faded out; and in the
    // upper two bytes its rows in the two palettes.
    @location(10) flags: u32,
    @location(11) uv2: vec2f,
    @location(12) uv3: vec2f,
    // Where its bones begin, if it is skinned; with STILL its tile, 16 bits east and then 16 north.
    @location(15) extra: u32,
}

struct VertexOut {
    @builtin(position) clip: vec4f,
    // Relative to the camera, so also the direction of view.
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) tangent: vec3f,
    @location(3) uv0: vec2f,
    @location(4) uv1: vec2f,
    @location(5) colour: vec4f,
    @location(6) @interpolate(flat) lamplit: u32,
    // For wires, in metres: the place across the wire, its radius and the size of a pixel there.
    @location(7) wire: vec3f,
    @location(8) uv2: vec2f,
    @location(9) uv3: vec2f,
}

// `position` is relative to the camera.
fn place(in: VertexIn, position: vec3f, normal: vec3f) -> VertexOut {
    var out: VertexOut;
    out.clip = frame.view_projection * vec4f(position, 1.0);
    out.position = position;
    out.normal = to_world(in, normal);
    out.tangent = to_world(in, in.tangent);
    // Textures repeat, so whole steps can go before they cost precision.
    out.uv0 = in.uv0 + fract(frame.time * material.scroll);
    out.uv1 = in.uv1;
    out.uv2 = in.uv2;
    out.uv3 = in.uv3;
    out.colour = in.colour;
    // Nobody has looked whether a lamp reaches a still one. The answer only saves time.
    // A still one keeps its fade and palette rows, only the lamp bit is worked out here.
    out.lamplit = select(in.flags, (in.flags & 0xffffff00u) | min(frame.lamp_count, 1u), (in.flags & STILL) != 0u);
    out.wire = vec3f(0.0);
    return out;
}

fn to_world(in: VertexIn, direction: vec3f) -> vec3f {
    return in.axis_x * direction.x + in.axis_y * direction.y + in.axis_z * direction.z;
}

fn own_position(in: VertexIn) -> vec3f {
    var origin = in.origin;
    if (in.flags & STILL) != 0u {
        // Within the tiles first, so that what is near the camera is exact.
        let packed = bitcast<i32>(in.extra);
        let tile = vec2i((packed << 16u) >> 16u, packed >> 16u);
        let between = vec2f(tile - frame.eye_tile) * TILE_SIZE;
        origin = origin - frame.eye + vec3f(between.x, 0.0, between.y);
    }
    return to_world(in, in.position) + origin;
}

const UP = vec3f(0.0, 1.0, 0.0);

@vertex
fn vertex_mesh(in: VertexIn) -> VertexOut {
    return place(in, own_position(in), in.normal);
}

// As the original's `SkinDiffuse.fx`: each bone moves the corner by its share.
fn held(in: VertexIn, weights: vec4f, held_by: vec4u) -> VertexIn {
    let first_bone = in.extra;
    let matrix = bones[first_bone + held_by.x] * weights.x
        + bones[first_bone + held_by.y] * weights.y
        + bones[first_bone + held_by.z] * weights.z
        + bones[first_bone + held_by.w] * weights.w;
    var moved = in;
    moved.axis_x = matrix[0].xyz;
    moved.axis_y = matrix[1].xyz;
    moved.axis_z = matrix[2].xyz;
    moved.origin = matrix[3].xyz;
    return moved;
}

@vertex
fn vertex_skinned(
    in: VertexIn,
    @location(13) weights: vec4f,
    @location(14) held_by: vec4u,
) -> VertexOut {
    let moved = held(in, weights, held_by);
    return place(moved, own_position(moved), in.normal);
}

@vertex
fn vertex_plant(in: VertexIn) -> VertexOut {
    return place(in, own_position(in), UP);
}

@vertex
fn vertex_facing_camera(in: VertexIn) -> VertexOut {
    let offset = in.uv1.x * frame.camera_right + in.uv1.y * frame.camera_up;
    return place(in, own_position(in) + offset, UP);
}

@vertex
fn vertex_around_axis(in: VertexIn) -> VertexOut {
    let position = own_position(in);
    let side = cross(to_world(in, in.normal), position);
    // Looking straight along the axis there is no side to move to.
    let offset = in.uv1.x * side / max(length(side), 1e-6);
    return place(in, position + offset, UP);
}

@vertex
fn vertex_wire(in: VertexIn) -> VertexOut {
    let position = own_position(in);
    let along = to_world(in, in.normal);
    // The same all along a straight wire, also behind the camera.
    let square = cross(along, position);
    let side = square / max(length(square), 1e-6);
    let depth = (frame.view_projection * vec4f(position, 1.0)).w;
    let pixel = depth * frame.pixel;
    // A pixel wider on both sides, for the ones that it covers partly.
    let radius = abs(in.uv1.x);
    let across = sign(in.uv1.x) * (radius + max(pixel, 0.0));
    var out = place(in, position + side * across, UP);
    // How its surfaces face on average, and how much the one in view faces outwards.
    let towards_camera = cross(along, side);
    let round = towards_camera + side * sign(in.uv1.x);
    let normal = to_world(in, in.tangent) + round * in.uv1.y;
    out.normal = select(round, normal, dot(normal, normal) > 0.01);
    out.wire = vec3f(across, radius, pixel);
    return out;
}

// The lamps to look at: see `lamps_near`.
fn own_lamps(in: VertexOut) -> vec2u {
    if (in.lamplit & 1u) == 0u {
        return vec2u(0u);
    }
    return lamps_near(in.position);
}

// How much of a pixel shows of a cut-out surface, set by `diffuse_texel`.
var<private> shown: f32 = 1.0;

// A soft edge, one pixel wide, where the alpha crosses the test. It stays centred on the test, so
// that a surface is as full as with the test alone, and see-through texels do not lend their colour.
fn part_shown(alpha: f32) -> f32 {
    let over = alpha - material.alpha_test;
    return saturate(over / max(fwidth(alpha), 1e-3) + 0.5);
}

// To be called after `fogged`.
fn alpha_out(in: VertexOut, alpha: f32) -> f32 {
    if SHARE {
        return ambient_share();
    }
    if FADE != 0u {
        let opacity = 1.0 - f32((in.lamplit >> 8u) & 0xffu) / 255.0;
        return select(alpha * opacity, opacity, FADE == 1u);
    }
    return select(alpha, shown, SOFT);
}

fn diffuse_texel(in: VertexOut) -> vec4f {
    let texel = textureSample(first_map, texture_sampler, in.uv0);
    if SOFT {
        shown = part_shown(texel.a);
    } else if CUT_OUT && texel.a <= material.alpha_test {
        discard;
    }
    return texel;
}

// What `diffuse` gives, with the back fill and the light from below: the game's object shaders
// take three directional lights.
fn lit_model(albedo: vec3f, normal: vec3f, openness: f32, position: vec3f, reaching: vec2u) -> vec3f {
    let lit = daylight(albedo, normal, openness, position) + albedo * fill_light(normal);
    return kept_out(lit, albedo, normal, position) + albedo * lamplight(position, normal, reaching);
}

fn kept_out(lit: vec3f, albedo: vec3f, normal: vec3f, position: vec3f) -> vec3f {
    if FORWARD {
        return lit;
    }
    return shaded(lit, albedo, normal, position, false);
}

// The mirrored surroundings: a fixed picture, scaled by the light so that it darkens at night.
fn surroundings(direction: vec3f) -> vec3f {
    return textureSample(surroundings_map, texture_sampler, direction).rgb * global_light();
}

fn highlight(view: vec3f, normal: vec3f) -> f32 {
    let half_way = normalize(frame.sun_direction - view);
    // `max` because 0 to the power 0 is not defined.
    return material.specular_power
        * pow(max(dot(half_way, normal), 1e-4), material.specular_exponent);
}

fn glossy(texel: vec4f, normal: vec3f, position: vec3f, lamps: vec2u) -> vec3f {
    let view = normalize(position);
    let facing = sunlight(normal);
    var sun = vec3f(0.0);
    if facing > 0.0 {
        sun = sun_left(position, normal) * frame.sun_colour;
    }
    ambient_part = texel.rgb * frame.ambient;
    var colour = texel.rgb * (frame.ambient + facing * sun + fill_light(normal));
    var lamplit = texel.rgb * lamplight(position, normal, lamps);
    if material.specular_exponent > 0.0 {
        // No highlight on the side facing away from the sun.
        // ASSUMPTION(Q144): the back fill and the light from below give none.
        colour += mix(1.0, texel.a, material.highlight_mask) * highlight(view, normal)
            * saturate(16.0 * facing) * sun;
        lamplit += mix(1.0, texel.a, material.highlight_mask) * material.specular_power
            * lampshine(position, normal, view, material.specular_exponent, lamps);
    }
    let reflection = mix(1.0, texel.a, material.reflection_mask) * material.reflection;
    colour += reflection * surroundings(reflect(view, normal));
    return kept_out(colour, texel.rgb, normal, position) + lamplit;
}

@fragment
fn fragment_lit(in: VertexOut) -> @location(0) vec4f {
    let texel = diffuse_texel(in);
    let colour = lit_model(texel.rgb, normalize(in.normal), 1.0, in.position, own_lamps(in));
    return vec4f(fogged(colour, in.position), alpha_out(in, texel.a));
}

// The colour of a palette's row, darkest on the left. From the finest level always: the ones after it
// would mix the rows, and the ramps that some palettes have side by side.
fn palette_colour(map: texture_2d<f32>, index: u32, lightness: f32) -> vec4f {
    let size = textureDimensions(map);
    let half_texel = 0.5 / vec2f(size);
    let u = mix(half_texel.x, 1.0 - half_texel.x, lightness);
    let v = f32(index % size.y) / f32(size.y) + half_texel.y;
    return textureSampleLevel(map, texture_sampler, vec2f(u, v), 0.0);
}

@fragment
fn fragment_palettes(in: VertexOut) -> @location(0) vec4f {
    let texel = textureSample(first_map, texture_sampler, in.uv0);
    let share = texel.r + texel.g;
    var colour = vec4f(0.0);
    if share > 0.0 {
        let one = palette_colour(second_map, (in.lamplit >> 16u) & 0xffu, texel.a);
        let two = palette_colour(third_map, in.lamplit >> 24u, texel.a);
        colour = (texel.r * one + texel.g * two) / share;
    }
    if CUT_OUT && !SOFT && colour.a <= material.alpha_test {
        discard;
    }
    // The palettes have no soft edges.
    shown = select(1.0, 0.0, SOFT && colour.a <= material.alpha_test);
    let lit = lit_model(colour.rgb, normalize(in.normal), 1.0, in.position, own_lamps(in));
    return vec4f(fogged(lit, in.position), alpha_out(in, colour.a));
}

// The lining of a tunnel: the red of its corners is how much daylight gets there. The boxes leave it
// alone.
@fragment
fn fragment_tunnel(in: VertexOut) -> @location(0) vec4f {
    let texel = diffuse_texel(in);
    let normal = normalize(in.normal);
    let day = (daylight(texel.rgb, normal, 1.0, in.position) + texel.rgb * fill_light(normal)) * in.colour.r;
    // As the original, which takes the sunlight away in tunnels too.
    ambient_part = day;
    let colour = day + texel.rgb * lamplight(in.position, normal, own_lamps(in));
    return vec4f(fogged(colour, in.position), alpha_out(in, texel.a));
}

@fragment
fn fragment_light_mapped(in: VertexOut) -> @location(0) vec4f {
    let texel = diffuse_texel(in);
    let openness = textureSample(second_map, texture_sampler, in.uv1).r;
    let colour = lit_model(texel.rgb, normalize(in.normal), openness, in.position, own_lamps(in));
    return vec4f(fogged(colour, in.position), alpha_out(in, texel.a));
}

@fragment
fn fragment_wire(in: VertexOut) -> @location(0) vec4f {
    let texel = textureSample(first_map, texture_sampler, in.uv0);
    let normal = normalize(in.normal);
    let day = daylight(texel.rgb, normal, 1.0, in.position) + texel.rgb * fill_light(normal);
    let colour = shaded(day, texel.rgb, normal, in.position, true)
        + texel.rgb * lamplight(in.position, normal, own_lamps(in));
    // In pixels: how much of this one lies between the wire's edges.
    let pixel = max(in.wire.z, 1e-6);
    let at = in.wire.x / pixel;
    let radius = in.wire.y / pixel;
    let covered = saturate(min(at + 0.5, radius) - max(at - 0.5, -radius));
    return vec4f(fogged(colour, in.position), alpha_out(in, covered));
}

@fragment
fn fragment_unlit(in: VertexOut) -> @location(0) vec4f {
    let colour = diffuse_texel(in) * in.colour;
    return vec4f(fogged(colour.rgb, in.position), alpha_out(in, colour.a));
}

@fragment
fn fragment_unlit_decal(in: VertexOut) -> @location(0) vec4f {
    let texel = diffuse_texel(in);
    return vec4f(fogged(texel.rgb, in.position), alpha_out(in, texel.a));
}

@fragment
fn fragment_glossy(in: VertexOut) -> @location(0) vec4f {
    let texel = diffuse_texel(in);
    let colour = glossy(texel, normalize(in.normal), in.position, own_lamps(in));
    return vec4f(fogged(colour, in.position), alpha_out(in, 1.0));
}

@fragment
fn fragment_bumped(in: VertexOut) -> @location(0) vec4f {
    let texel = diffuse_texel(in);
    let bump = textureSample(second_map, texture_sampler, in.uv1).xyz * 2.0 - 1.0;
    let up = normalize(in.normal);
    let across = cross(in.tangent, up);
    let along = cross(up, across);
    var normal = up;
    // A missing tangent would make this NaN.
    if dot(across, across) > 1e-12 {
        normal = normalize(bump.x * normalize(along) + bump.y * normalize(across) + bump.z * up);
    }
    let colour = glossy(texel, normal, in.position, own_lamps(in));
    return vec4f(fogged(colour, in.position), alpha_out(in, 1.0));
}

@fragment
fn fragment_glass(in: VertexOut) -> @location(0) vec4f {
    let texel = diffuse_texel(in);
    let normal = normalize(in.normal);
    let view = normalize(in.position);
    let light = frame.ambient
        + (sunlight(normal) + highlight(view, normal)) * sun_left(in.position, normal) * frame.sun_colour
        + fill_light(normal);
    // Seen at a shallow angle, glass reflects more and lets less through.
    let mirror = 0.3 + 0.4 * pow(1.0 - abs(dot(view, normal)), 5.0);
    let day = mix(texel.rgb * light, surroundings(reflect(view, normal)), mirror);
    let colour = shaded(day, texel.rgb, normal, in.position, true)
        + texel.rgb * lamplight(in.position, normal, own_lamps(in)) * (1.0 - mirror);
    return vec4f(fogged(colour, in.position), alpha_out(in, mix(texel.a, 1.0, mirror)));
}

// How far water shifts what is seen through it, in widths of the picture.
const BEND = 0.3;

fn glass_colour(in: VertexOut, colour: vec3f) -> vec3f {
    // The sun's colour counts twice. No lamp reaches it, nor fog.
    let normal = normalize(in.normal);
    let sun = sun_on(in.position, normal) * frame.sun_colour * frame.sun_colour;
    let lit = colour * (sun + fill_light(normal) + frame.ambient);
    return shaded(lit, colour, normal, in.position, true);
}

// Only counted.
@fragment
fn fragment_no_glass(in: VertexOut) -> @location(0) vec4f {
    return diffuse_texel(in);
}

// The same glass where its water is level.
@fragment
fn fragment_dry_glass(in: VertexOut) -> @location(0) vec4f {
    let texel = diffuse_texel(in);
    return vec4f(glass_colour(in, texel.rgb), alpha_out(in, texel.a));
}

// As the original's `TrainGlassWeatherEffects.fx`. The second map has how the water tilts, in texture
// coordinates, which here are taken for the screen's: see `windscreen.rs`. All that is behind it has
// been drawn, so this covers it.
@fragment
fn fragment_wet_glass(in: VertexOut) -> @location(0) vec4f {
    let texel = diffuse_texel(in);
    var tilt = textureSample(second_map, texture_sampler, in.uv0).xy * 2.0 - 1.0;
    // Level water is not quite level in 8 bits.
    tilt = select(tilt, vec2f(0.0), abs(tilt) < vec2f(0.004));
    // Water hides what is on the glass.
    let own = (1.0 - saturate(length(tilt))) * texel.a;
    tilt.x = -tilt.x;
    let size = vec2f(textureDimensions(behind));
    let place = in.clip.xy + tilt * abs(tilt) * BEND * size.x;
    let through = textureLoad(behind, vec2i(clamp(place, vec2f(0.5), size - 0.5)), 0).rgb;
    let glass = glass_colour(in, texel.rgb);
    return vec4f(mix(through, glass, own), alpha_out(in, 1.0));
}

// The older materials, by the Direct3D 9 texture stages of their named shader. Each stage takes an
// operation and two arguments for colour and the same for alpha; what it makes is "current" for
// the next. Numbers are Direct3D's: `D3DTOP_*` and `D3DTA_*`.

fn stage_coordinates(in: VertexOut, source: u32, moves: bool) -> vec2f {
    var uv: vec2f;
    switch source {
        case 0u: { uv = in.uv0; }
        case 1u: { uv = in.uv1; }
        case 2u: { uv = in.uv2; }
        case 3u: { uv = in.uv3; }
        // The normal or the mirrored direction of view, in camera space.
        default: {
            var direction = normalize(in.normal);
            if source == 9u {
                direction = reflect(normalize(in.position), direction);
            }
            // The game's texture matrix for generated coordinates: halved and moved to the middle.
            uv = 0.5 * vec2f(dot(direction, frame.camera_right), dot(direction, frame.camera_up)) + 0.5;
        }
    }
    if moves {
        uv += fract(frame.time * material.stage_scroll);
    }
    return uv;
}

// Every texture is sampled, so that sampling stays in uniform control flow.
fn stage_texel(slot: u32, uv: vec2f) -> vec4f {
    let first = textureSample(first_map, texture_sampler, uv);
    let second = textureSample(second_map, texture_sampler, uv);
    let third = textureSample(third_map, texture_sampler, uv);
    let fourth = textureSample(fourth_map, texture_sampler, uv);
    switch slot {
        case 0u: { return first; }
        case 1u: { return second; }
        case 2u: { return third; }
        case 3u: { return fourth; }
        // No texture: what Direct3D gives for none.
        default: { return vec4f(1.0); }
    }
}

struct StageInputs {
    diffuse: vec4f,
    current: vec4f,
    texel: vec4f,
}

fn stage_argument(code: u32, inputs: StageInputs) -> vec4f {
    var value: vec4f;
    switch code & 0xfu {
        case 0u: { value = inputs.diffuse; }
        case 1u: { value = inputs.current; }
        case 2u: { value = inputs.texel; }
        // The texture factor, white unless set; the game does not set it.
        case 3u: { value = vec4f(1.0); }
        // Specular, temporary and constant: nothing.
        default: { value = vec4f(0.0); }
    }
    if (code & 0x10u) != 0u {
        value = 1.0 - value;
    }
    if (code & 0x20u) != 0u {
        value = vec4f(value.a);
    }
    return value;
}

// `code` holds the operation and its two arguments, a byte each.
fn stage_operation(code: u32, inputs: StageInputs) -> vec4f {
    let one = stage_argument((code >> 8u) & 0xffu, inputs);
    let two = stage_argument((code >> 16u) & 0xffu, inputs);
    var result: vec4f;
    switch code & 0xffu {
        case 2u: { result = one; }
        case 3u: { result = two; }
        case 4u: { result = one * two; }
        case 5u: { result = one * two * 2.0; }
        case 6u: { result = one * two * 4.0; }
        case 7u: { result = one + two; }
        case 8u: { result = one + two - 0.5; }
        case 9u: { result = (one + two - 0.5) * 2.0; }
        case 10u: { result = one - two; }
        case 11u: { result = one + two - one * two; }
        case 12u: { result = mix(two, one, inputs.diffuse.a); }
        case 13u: { result = mix(two, one, inputs.texel.a); }
        // By the texture factor's alpha, which is 1.
        case 14u: { result = one; }
        case 15u: { result = one + two * (1.0 - inputs.texel.a); }
        case 16u: { result = mix(two, one, inputs.current.a); }
        case 18u: { result = one + one.a * two; }
        case 19u: { result = one * two + one.a; }
        case 20u: { result = one + (1.0 - one.a) * two; }
        case 21u: { result = (1.0 - one) * two + one.a; }
        case 24u: { result = vec4f(saturate(4.0 * dot(one.rgb - 0.5, two.rgb - 0.5))); }
        // The third argument is "current", as Direct3D starts it.
        case 25u: { result = inputs.current + one * two; }
        case 26u: { result = mix(two, one, inputs.current); }
        // Bump mapping and premodulation are not used by the game's shaders.
        default: { result = one; }
    }
    return saturate(result);
}

@fragment
fn fragment_stages(in: VertexOut) -> @location(0) vec4f {
    // The vertex colour, lit by the fixed-function lights if the shader has them.
    var vertex_colour = in.colour;
    var share = 0.0;
    if material.stage_lit != 0u {
        let lit = lit_model(in.colour.rgb, normalize(in.normal), 1.0, in.position, own_lamps(in));
        vertex_colour = vec4f(saturate(lit), in.colour.a);
        share = saturate(brightness_of(ambient_part) / max(brightness_of(lit), 1e-3));
    }
    var current = vertex_colour;
    for (var at = 0u; at < material.stage_count; at++) {
        let stage = material.stages[at];
        if stage.w != PASS {
            continue;
        }
        let colour_op = stage.x & 0xffu;
        // Disabled: this stage and the ones after it do nothing.
        if colour_op == 1u {
            break;
        }
        let uv = stage_coordinates(in, stage.z & 0xffu, ((stage.z >> 16u) & 1u) != 0u);
        let inputs = StageInputs(vertex_colour, current, stage_texel((stage.z >> 8u) & 0xffu, uv));
        let colour = stage_operation(stage.x, inputs).rgb;
        var alpha = current.a;
        if (stage.y & 0xffu) != 1u {
            alpha = stage_operation(stage.y, inputs).a;
        }
        current = vec4f(colour, alpha);
    }
    if CUT_OUT && current.a <= material.alpha_test {
        discard;
    }
    ambient_part = current.rgb * share;
    return vec4f(fogged(current.rgb, in.position), alpha_out(in, current.a));
}

// For the sun's shadow maps, where the camera's right and up are those of the map.

// How shadows are cut out: 1 by the material's own test, 2 where the alpha is over a half.
override CAST_TEST: u32 = 1;

struct CastOut {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
}

fn into_map(in: VertexIn, position: vec3f) -> CastOut {
    return CastOut(frame.view_projection * vec4f(position, 1.0), in.uv0);
}

@vertex
fn cast_mesh(in: VertexIn) -> CastOut {
    return into_map(in, own_position(in));
}

@vertex
fn cast_skinned(
    in: VertexIn,
    @location(13) weights: vec4f,
    @location(14) held_by: vec4u,
) -> CastOut {
    return into_map(in, own_position(held(in, weights, held_by)));
}

// What always faces the camera faces the light here.
@vertex
fn cast_facing(in: VertexIn) -> CastOut {
    let offset = in.uv1.x * frame.camera_right + in.uv1.y * frame.camera_up;
    // As far away from the light as it is wide. What faces the camera reaches no further behind, and
    // would be half in the shadow of itself otherwise.
    let away = -length(in.uv1) * cross(frame.camera_right, frame.camera_up);
    return into_map(in, own_position(in) + offset + away);
}

@fragment
fn fragment_cast(in: CastOut) {
    let alpha = textureSample(first_map, texture_sampler, in.uv).a;
    if alpha <= select(material.alpha_test, 0.5, CAST_TEST == 2u) {
        discard;
    }
}
