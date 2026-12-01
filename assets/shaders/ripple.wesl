import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;

@group(constants::MATERIAL_BIND_GROUP)
@binding(0)
var<uniform> ripple_color: vec4<f32>;

@group(constants::MATERIAL_BIND_GROUP)
@binding(1)
var<uniform> ripple_radius: f32;

@fragment
fn fragment(
    mesh: VertexOutput,
) -> @location(0) vec4<f32> {
    let center = vec2<f32>(0.5, 0.5);

    let distance = length(mesh.uv - center);

    if distance > ripple_radius {
        discard;
    }

    return ripple_color;
}
