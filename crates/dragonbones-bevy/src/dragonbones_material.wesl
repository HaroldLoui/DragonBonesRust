// Vertex + fragment shader for the adapter's shared DragonBones material.
//
// One material per (atlas page image, blend mode): the texture binding is the
// atlas page, vertex colors carry the per-slot DragonBones multiplier tint
// (including global alpha), vertex color offsets carry the per-slot additive
// color offset, and the blend mode is baked into the pipeline's blend state by
// `DragonBonesMaterial::specialize` on the Rust side.
//
// Imports use the owning crate's WESL package name: `package::` would resolve
// to this crate (`dragonbones_bevy`), while the mesh2d modules are registered
// under `bevy_sprite_render`.
import bevy_sprite_render::mesh2d::{
    functions as mesh_functions,
    view_bindings::view,
};

@if(TONEMAP_IN_SHADER)
import bevy_core_pipeline::tonemapping;
@if(SRGB_OUTPUT)
import bevy_render::color_operations::linear_to_srgb;
@if(OKLAB_OUTPUT)
import bevy_render::color_operations::linear_rgb_to_oklab;

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var atlas_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var atlas_sampler: sampler;

struct Vertex {
    @builtin(instance_index) instance_index: u32,
    @if(VERTEX_POSITIONS && VERTEX_POSITIONS_COMPRESSED)
    @location(0) compressed_position: vec4<f32>,
    @if(VERTEX_POSITIONS && !VERTEX_POSITIONS_COMPRESSED)
    @location(0) position: vec3<f32>,
    @if(VERTEX_UVS && VERTEX_UVS_COMPRESSED)
    @location(2) compressed_uv: vec2<f32>,
    @if(VERTEX_UVS && !VERTEX_UVS_COMPRESSED)
    @location(2) uv: vec2<f32>,
    @if(VERTEX_COLORS)
    @location(4) color: vec4<f32>,
    @if(VERTEX_COLOR_OFFSETS)
    @location(5) color_offset: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @if(VERTEX_COLORS)
    @location(1) color: vec4<f32>,
    @if(VERTEX_COLOR_OFFSETS)
    @location(2) color_offset: vec4<f32>,
};

@vertex
fn vertex(vertex: Vertex) -> VertexOutput {
    var out: VertexOutput;

    @if(VERTEX_POSITIONS) {
        @if(VERTEX_POSITIONS_COMPRESSED)
        let pos_metadata = mesh_functions::get_metadata(vertex.instance_index);
        @if(VERTEX_POSITIONS_COMPRESSED)
        let pos = bevy_render::utils::decompress_vertex_position(
            vertex.compressed_position,
            pos_metadata.aabb_center,
            pos_metadata.aabb_half_extents,
        );
        @else
        let pos = vertex.position;

        let world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);
        let world_position = mesh_functions::mesh2d_position_local_to_world(
            world_from_local,
            vec4<f32>(pos, 1.0),
        );
        out.position = mesh_functions::mesh2d_position_world_to_clip(world_position);
    } @else {
        out.position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    @if(VERTEX_UVS) {
        @if(VERTEX_UVS_COMPRESSED) {
            let uv_metadata = mesh_functions::get_metadata(vertex.instance_index);
            out.uv = bevy_render::utils::decompress_vertex_uv(
                vertex.compressed_uv,
                uv_metadata.uv_channels_min_and_extents[0],
            );
        } @else {
            out.uv = vertex.uv;
        }
    } @else {
        out.uv = vec2<f32>(0.0, 0.0);
    }

    @if(VERTEX_COLORS)
    out.color = vertex.color;

    @if(VERTEX_COLOR_OFFSETS)
    out.color_offset = vertex.color_offset;

    return out;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    var color = textureSample(atlas_texture, atlas_sampler, in.uv);

    @if(VERTEX_COLORS)
    color = color * in.color;

    // DragonBones color transform: channel = texture * multiplier + offset.
    @if(VERTEX_COLOR_OFFSETS)
    color = clamp(color + in.color_offset, vec4<f32>(0.0), vec4<f32>(1.0));

    @if(TONEMAP_IN_SHADER)
    color = tonemapping::tone_mapping(color, view.color_grading);
    @if(SRGB_OUTPUT)
    color = vec4(linear_to_srgb(color.rgb), color.a);
    @if(OKLAB_OUTPUT)
    color = vec4(linear_rgb_to_oklab(color.rgb), color.a);

    return color;
}
