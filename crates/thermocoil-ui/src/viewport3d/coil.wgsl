// A straight face or a bend of the plan path, as in `sweep::Piece`.
struct Piece {
    // Developed start, world x and z, and heading there.
    start: vec4<f32>,
    // Curvature, zero on a straight face.
    bend: vec4<f32>,
};

struct Camera {
    view_projection: mat4x4<f32>,
    // Developed position of the axial section, light direction along z, the
    // number of path pieces, and the developed length of the tube mesh.
    settings: vec4<f32>,
    path: array<Piece, 17>,
};

@group(0) @binding(0) var<uniform> camera: Camera;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) developed_x: f32,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
};

@vertex
fn vertex(
    @location(0) point: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) center: vec3<f32>,
    @location(3) size: vec3<f32>,
    @location(4) color: vec4<f32>,
) -> Varying {
    // Developed position: x along the tubes, y up, z toward the outside of
    // the bends. `Sweep::point` repeats this mapping for picking.
    var developed = center + point * size;
    // The mesh is cut where the coil bends, so its x is that of the coil. A
    // tube that is shorter than the coil gathers the rest of it at its end.
    developed.x = clamp(
        point.x * camera.settings.w,
        center.x - 0.5 * size.x,
        center.x + 0.5 * size.x,
    );
    var index = 0u;
    while index + 1u < u32(camera.settings.z) && camera.path[index + 1u].start.x <= developed.x {
        index += 1u;
    }
    let start = camera.path[index].start;
    let curvature = camera.path[index].bend.x;
    let along = developed.x - start.x;
    let heading = start.w + curvature * along;
    let s = sin(heading);
    let c = cos(heading);
    var position = vec2<f32>(along * c, -along * s);
    if curvature != 0.0 {
        position = vec2<f32>(s - sin(start.w), c - cos(start.w)) / curvature;
    }
    position += start.yz + developed.z * vec2<f32>(s, c);
    let world = vec3<f32>(position.x, developed.y, position.y);
    let turned = vec3<f32>(
        normal.x * c + normal.z * s,
        normal.y,
        normal.z * c - normal.x * s,
    );
    return Varying(
        camera.view_projection * vec4<f32>(world, 1.0),
        developed.x,
        turned,
        color,
    );
}

fn shade(input: Varying) -> vec4<f32> {
    if input.developed_x > camera.settings.x {
        discard;
    }
    let light = normalize(vec3<f32>(0.34, 0.82, camera.settings.y));
    let brightness = 0.46 + 0.54 * max(0.0, dot(normalize(input.normal), light));
    return vec4<f32>(input.color.rgb * brightness, input.color.a);
}

@fragment
fn fragment_gamma(input: Varying) -> @location(0) vec4<f32> {
    return shade(input);
}

@fragment
fn fragment_linear(input: Varying) -> @location(0) vec4<f32> {
    let c = shade(input);
    let low = c.rgb / 12.92;
    let high = pow((c.rgb + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(low, high, c.rgb >= vec3<f32>(0.04045)), c.a);
}
