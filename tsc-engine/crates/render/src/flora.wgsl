
// How far the wind moves a top east and north; the first is nothing.
@group(1) @binding(0) var<uniform> sways: array<vec4f, 4>;
@group(1) @binding(1) var picture: texture_2d<f32>;

struct Corner {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) colour: vec4f,
}

const QUARTER = 1.5707964;

@vertex
fn vertex(
    @builtin(vertex_index) index: u32,
    @location(0) place: vec3f,
    @location(1) height: f32,
    @location(2) half_width: f32,
    @location(3) turn: f32,
    @location(4) brightness: f32,
    @location(5) look: u32,
) -> Corner {
    // Each of the four halves of the cards goes from the middle outwards, and up.
    var corners = array<vec2u, 6>(
        vec2u(0u, 0u), vec2u(1u, 0u), vec2u(1u, 1u),
        vec2u(0u, 0u), vec2u(1u, 1u), vec2u(0u, 1u),
    );
    let corner = corners[index % 6u];
    // The half that points away from the camera first, then those beside it, then the nearest.
    var order = array<u32, 4>(0u, 1u, 3u, 2u);
    let furthest = u32(i32(round((atan2(place.x, place.z) - turn) / QUARTER)) + 8);
    let half = (furthest + order[index / 6u]) % 4u;

    let angle = turn + f32(half) * QUARTER;
    var position = place;
    position.x += sin(angle) * half_width * f32(corner.x);
    position.z += cos(angle) * half_width * f32(corner.x);
    if corner.y == 1u {
        let sway = sways[(look >> (4u + 2u * corner.x * (half + 1u))) & 3u];
        position += vec3f(sway.x, height, sway.y);
    }

    let sun = frame.sun_colour * sun_left(place, vec3f(0.0, 1.0, 0.0));
    let light = saturate(
        frame.ambient
            + (sun + frame.fill_colours[0] + frame.fill_colours[1]) * frame.reflection_share
    );
    // One card has the picture's left edge at the first half, the other at the second.
    let across = select(0.5, select(0.0, 1.0, half >= 2u), corner.x == 1u);
    let number = look & 15u;
    var out: Corner;
    out.position = frame.view_projection * vec4f(position, 1.0);
    out.uv = (vec2f(across, 1.0 - f32(corner.y)) + vec2f(f32(number % 4u), f32(number / 4u))) * 0.25;
    // Whole up to 30 m and gone at 80 m.
    out.colour = vec4f(light * brightness, 1.0 - saturate((length(position) - 30.0) * 0.02));
    return out;
}

@fragment
fn fragment(corner: Corner) -> @location(0) vec4f {
    return textureSample(picture, texture_sampler, corner.uv) * corner.colour;
}
