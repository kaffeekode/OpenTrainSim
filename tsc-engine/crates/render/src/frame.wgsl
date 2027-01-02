// Shared by all shaders.

struct Frame {
    // From positions relative to the camera to clip space.
    view_projection: mat4x4f,
    // Towards the sun or the moon, whichever gives the light.
    sun_direction: vec3f,
    sun_colour: vec3f,
    ambient: vec3f,
    // Seconds.
    time: f32,
    camera_right: vec3f,
    camera_up: vec3f,
    fog_colour: vec3f,
    // Per metre.
    fog_density: f32,
    // How many of `lamps` are lit.
    lamp_count: u32,
    // Metres across a pixel, one metre ahead.
    pixel: f32,
    // The part of each light's colour that reflections take.
    reflection_share: f32,
    // How many of `shades` there are.
    shade_count: u32,
    // Towards the back fill and the light from below, and their colours: black in deferred mode.
    fill_directions: array<vec3f, 2>,
    fill_colours: array<vec3f, 2>,
    // The tile the camera is in, and where in it: metres from its south-west corner and up.
    eye_tile: vec2i,
    // Metres ahead where the fog begins and where it hides everything, without deferred mode.
    fog_range: vec2f,
    eye: vec3f,
    // From a place relative to the camera to where its cloud shadow is in `cloud_shadow_map`.
    cloud_shadow: array<vec4f, 2>,
    lamps: array<Lamp, 256>,
    shades: array<Shade, 64>,
    shadows: Shadows,
}

// The maps of what the sun or the moon reaches: see `shadow.rs`.
struct Shadows {
    // Across the maps, up them, and towards the light.
    axes: array<vec4f, 3>,
    // For each map its middle relative to the camera, one over half its side, and metres across a pixel.
    parts: array<vec4f, 5>,
    // How far towards the light the least depth is, and one over the metres from there to the most.
    above: f32,
    depth_scale: f32,
    // How many maps there are.
    count: u32,
    // 1 to look at 3 by 3 places of a map.
    soft: u32,
}

// A box that daylight does not get into: see `shade.rs`.
struct Shade {
    // From the space around the camera to the box, which goes from -0.5 to 0.5.
    rows: array<vec4f, 3>,
    // How steeply the darkness sets in from each side, and 1 if glass is spared.
    steepness_spares: vec4f,
    // What is left of the ambient light, and how far that replaces the daylight.
    colour: vec4f,
}

// A local light. A spot light's cone is `direction`, with the cosines of its outer and inner
// half angles; a point light has an outer cosine below -1.
struct Lamp {
    // Relative to the camera, with the range in metres.
    position_range: vec4f,
    // Red, green, blue, and the cosine of the inner half angle.
    colour_inner: vec4f,
    // Where the cone points, and the cosine of the outer half angle.
    direction_outer: vec4f,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var texture_sampler: sampler;
@group(0) @binding(2) var surroundings_map: texture_cube<f32>;

// For each part of the view where the numbers of the lamps that can reach it begin, times 512, plus
// how many there are; then those numbers. See `clusters.rs`.
@group(0) @binding(3) var<storage, read> lamp_list: array<u32>;

// How much of the sun's light the clouds let through. Group 0 of `clouds.rs` has an empty one.
@group(0) @binding(5) var cloud_shadow_map: texture_2d<f32>;

// The nearest depth in each part of the view from the sun. Group 0 of what draws them has an empty one.
@group(0) @binding(6) var shadow_maps: texture_depth_2d_array;
@group(0) @binding(7) var shadow_sampler: sampler_comparison;

// Set for surfaces that are added to the picture.
override FOG_TO_BLACK: bool = false;
// Set for solid surfaces if ambient occlusion is on: their alpha is then `ambient_share`.
override SHARE: bool = false;

// What of the surface's colour is ambient light, and the whole of it, as far as it is worked out yet.
var<private> ambient_part: vec3f = vec3f(0.0);
var<private> whole: vec3f = vec3f(0.0);

fn brightness_of(colour: vec3f) -> f32 {
    return dot(min(colour, vec3f(1.0)), vec3f(0.299, 0.587, 0.114));
}

// How much of the colour that `fogged` gave is ambient light: what `occlusion.wgsl` may take away.
fn ambient_share() -> f32 {
    return saturate(brightness_of(ambient_part) / max(brightness_of(whole), 1e-3));
}

fn sunlight(normal: vec3f) -> f32 {
    return saturate(dot(normal, frame.sun_direction));
}

// What the clouds leave of the sun's light at a place relative to the camera. Towards the edge of the
// picture their shadows fade.
fn cloud_light(position: vec3f) -> f32 {
    let place = vec4f(position, 1.0);
    let at = vec2f(dot(frame.cloud_shadow[0], place), dot(frame.cloud_shadow[1], place));
    let out = saturate(2.0 * abs(2.0 * at - 1.0) - 1.0);
    let edge = max(out.x, out.y);
    if edge >= 1.0 {
        return 1.0;
    }
    return max(textureSampleLevel(cloud_shadow_map, texture_sampler, at, 0.0).r, edge);
}

// How much of the light one of the maps lets through to a place in it, 0 to 1 from the left and the top.
fn map_light(part: u32, at: vec2f, depth: f32) -> f32 {
    if frame.shadows.soft == 0u {
        return textureSampleCompareLevel(shadow_maps, shadow_sampler, at, part, depth);
    }
    // The mean of 3 by 3 places a pixel apart, each smoothed over the four pixels around it. Those
    // are 4 by 4 pixels with the weights 1 - f, 1, 1 and f each way. The sampler gives any two
    // neighbours at once, mixed by where between them it looks, so four looks are enough.
    let size = vec2f(textureDimensions(shadow_maps));
    let pixel = at * size - 0.5;
    let first = floor(pixel);
    let f = pixel - first;
    let low_weight = 2.0 - f;
    let high_weight = 1.0 + f;
    let low = (first - 0.5 + 1.0 / low_weight) / size;
    let high = (first + 1.5 + f / high_weight) / size;
    let sum = low_weight.x * low_weight.y
            * textureSampleCompareLevel(shadow_maps, shadow_sampler, low, part, depth)
        + high_weight.x * low_weight.y
            * textureSampleCompareLevel(shadow_maps, shadow_sampler, vec2f(high.x, low.y), part, depth)
        + low_weight.x * high_weight.y
            * textureSampleCompareLevel(shadow_maps, shadow_sampler, vec2f(low.x, high.y), part, depth)
        + high_weight.x * high_weight.y
            * textureSampleCompareLevel(shadow_maps, shadow_sampler, high, part, depth);
    return sum / 9.0;
}

// ASSUMPTION(Q169): the share of a map at its edge in which the next one takes over. Past the last one nothing is in
// shadow.
const SHADOW_BLEND = 0.1;

// What everything in the way leaves of the sun's light. `position` is relative to the camera.
fn shadow_light(position: vec3f, normal: vec3f) -> f32 {
    let axes = frame.shadows.axes;
    let facing = dot(normal, axes[2].xyz);
    // How many pixels away the map is looked at, which on a slope is a step up or down it.
    let reach = select(1.0, 2.5, frame.shadows.soft != 0u) * sqrt(saturate(1.0 - facing * facing));
    let edge = 1.0 - 8.0 / f32(textureDimensions(shadow_maps).x);
    var light = 0.0;
    var left = 1.0;
    for (var number = 0u; number < frame.shadows.count && left > 0.0; number++) {
        let part = frame.shadows.parts[number];
        let off = (vec2f(dot(axes[0].xyz, position), dot(axes[1].xyz, position)) - part.xy) * part.z;
        let share = saturate((edge - max(abs(off.x), abs(off.y))) / SHADOW_BLEND);
        if share <= 0.0 {
            continue;
        }
        // Moved off the surface, or it would throw a shadow on itself.
        let place = position + (normal * reach + axes[2].xyz * 0.5) * part.w;
        let across = vec2f(dot(axes[0].xyz, place), dot(axes[1].xyz, place)) - part.xy;
        let at = vec2f(0.5, -0.5) * across * part.z + 0.5;
        let depth = (frame.shadows.above - dot(axes[2].xyz, place)) * frame.shadows.depth_scale;
        light += left * share * map_light(number, at, depth);
        left *= 1.0 - share;
    }
    return light + left;
}

// What is left of the sun's light at a place relative to the camera.
fn sun_left(position: vec3f, normal: vec3f) -> f32 {
    if frame.shadows.count == 0u {
        return cloud_light(position);
    }
    let light = shadow_light(position, normal);
    if light <= 0.0 {
        return 0.0;
    }
    return light * cloud_light(position);
}

// How brightly the sun lights a surface: nothing is looked up for one that faces away.
fn sun_on(position: vec3f, normal: vec3f) -> f32 {
    let facing = sunlight(normal);
    if facing <= 0.0 {
        return 0.0;
    }
    return facing * sun_left(position, normal);
}

// The game's "global light colour": the ambient light plus the lights in use, divided by 1.33 times
// their number, at most 1.
fn global_light() -> vec3f {
    let lights = frame.sun_colour + frame.fill_colours[0] + frame.fill_colours[1];
    return min(frame.ambient + lights * frame.reflection_share, vec3f(1.0));
}

// The parts of the view, as in `clusters.rs`.
const ACROSS = 24u;
const DOWN = 14u;
const SLICES = 16u;

// Where in `lamp_list` the lamps that can reach a place begin, and how many there are.
fn lamps_near(position: vec3f) -> vec2u {
    let clip = frame.view_projection * vec4f(position, 1.0);
    let depth = max(clip.w, 1e-3);
    let at = (clip.xy / depth * 0.5 + 0.5) * vec2f(f32(ACROSS), f32(DOWN));
    let cell = vec2u(clamp(at, vec2f(0.0), vec2f(f32(ACROSS) - 1.0, f32(DOWN) - 1.0)));
    let slice = u32(clamp(floor(log2(depth / 2.0) * 1.875) + 1.0, 0.0, f32(SLICES) - 1.0));
    let entry = lamp_list[(slice * DOWN + cell.y) * ACROSS + cell.x];
    return vec2u(entry >> 9u, entry & 511u);
}

// What one lamp does to a surface: its attenuation and cone factor. `squared` is the
// distance to it squared, and `way` the unit vector towards it.
fn lamp_reach(number: u32, squared: f32, range: f32, way: vec3f) -> f32 {
    // The original's falloff, for point and spot lights alike: 1 - (distance / range)^2.
    let reach = saturate(1.0 - squared / (range * range));
    let direction_outer = frame.lamps[number].direction_outer;
    if direction_outer.w <= -1.0 {
        return reach;
    }
    // The cone narrows from the inner to the outer angle.
    let across = dot(-way, direction_outer.xyz);
    return reach * smoothstep(direction_outer.w, frame.lamps[number].colour_inner.w, across);
}

// What the lamps near a surface add. `position` is relative to the camera. `reaching` is where
// in `lamp_list` the lamps to look at begin, and how many there are.
fn lamplight(position: vec3f, normal: vec3f, reaching: vec2u) -> vec3f {
    var total = vec3f(0.0);
    for (var index = 0u; index < reaching.y; index++) {
        let number = lamp_list[reaching.x + index];
        // Most lamps are too far away, so nothing else of them is read before this is known.
        let place = frame.lamps[number].position_range;
        let to_lamp = place.xyz - position;
        let squared = dot(to_lamp, to_lamp);
        if squared >= place.w * place.w {
            continue;
        }
        let way = to_lamp * inverseSqrt(max(squared, 1e-8));
        let reach = lamp_reach(number, squared, place.w, way);
        total += frame.lamps[number].colour_inner.rgb * (reach * saturate(dot(normal, way)));
    }
    return total;
}

// The highlights of the lamps, before the material's power: Blinn's, and none on the side
// facing away from the lamp. `view` is the unit vector from the camera.
fn lampshine(position: vec3f, normal: vec3f, view: vec3f, exponent: f32, reaching: vec2u) -> vec3f {
    var total = vec3f(0.0);
    for (var index = 0u; index < reaching.y; index++) {
        let number = lamp_list[reaching.x + index];
        let place = frame.lamps[number].position_range;
        let to_lamp = place.xyz - position;
        let squared = dot(to_lamp, to_lamp);
        if squared >= place.w * place.w {
            continue;
        }
        let way = to_lamp * inverseSqrt(max(squared, 1e-8));
        let facing = saturate(dot(normal, way));
        if facing > 0.0 {
            let reach = lamp_reach(number, squared, place.w, way);
            let half_way = normalize(way - view);
            let blinn = pow(max(dot(half_way, normal), 1e-4), exponent);
            total += frame.lamps[number].colour_inner.rgb * (reach * blinn * saturate(16.0 * facing));
        }
    }
    return total;
}

// What the back fill and the light from below add, without deferred mode. Only models take them.
// ASSUMPTION(Q144): the near ground takes one light, as the distant terrain does.
fn fill_light(normal: vec3f) -> vec3f {
    return saturate(dot(normal, frame.fill_directions[0])) * frame.fill_colours[0]
        + saturate(dot(normal, frame.fill_directions[1])) * frame.fill_colours[1];
}

// What is left of daylight inside the boxes that keep it out. `lit` is the surface in full daylight,
// without the lamps, which come on top. `position` is relative to the camera.
// Spec: environment.md, "Dark tunnels".
fn shaded(lit: vec3f, albedo: vec3f, normal: vec3f, position: vec3f, glass: bool) -> vec3f {
    var colour = lit;
    for (var number = 0u; number < frame.shade_count; number++) {
        let rows = frame.shades[number].rows;
        let place = vec4f(position, 1.0);
        let at = vec3f(dot(rows[0], place), dot(rows[1], place), dot(rows[2], place));
        let depth = 1.0 - 2.0 * abs(at);
        if any(depth <= vec3f(0.0)) {
            continue;
        }
        let steepness = frame.shades[number].steepness_spares;
        if glass && steepness.w > 0.5 {
            continue;
        }
        // Surfaces that face the middle darken sooner than those that face away from it.
        let facing = vec3f(dot(rows[0].xyz, normal), dot(rows[1].xyz, normal), dot(rows[2].xyz, normal));
        let outwards = dot(normalize(at + vec3f(0.0, 1.0, 0.0)), facing / max(length(facing), 1e-6));
        let set_in = saturate(depth * steepness.xyz * (1.0 - 0.5 * outwards));
        let smooth_in = set_in * (2.0 - set_in);
        let dark = frame.shades[number].colour;
        let replaced = dark.a * smooth_in.x * smooth_in.y * smooth_in.z;
        colour = mix(colour, albedo * dark.rgb, replaced);
        ambient_part *= 1.0 - replaced;
    }
    return colour;
}

// `openness` is how much of the ambient light gets there. `position` is relative to the camera.
fn daylight(albedo: vec3f, normal: vec3f, openness: f32, position: vec3f) -> vec3f {
    let sun = sun_on(position, normal) * frame.sun_colour;
    ambient_part = albedo * openness * frame.ambient;
    return albedo * (openness * frame.ambient + sun);
}

// `position` is relative to the camera.
fn diffuse(albedo: vec3f, normal: vec3f, openness: f32, position: vec3f, reaching: vec2u) -> vec3f {
    return shaded(daylight(albedo, normal, openness, position), albedo, normal, position, false)
        + albedo * lamplight(position, normal, reaching);
}

// `position` is relative to the camera.
fn fogged(colour: vec3f, position: vec3f) -> vec3f {
    let fog = 1.0 - exp(-frame.fog_density * length(position));
    ambient_part *= 1.0 - fog;
    whole = mix(colour, select(frame.fog_colour, vec3f(0.0), FOG_TO_BLACK), fog);
    return whole;
}
