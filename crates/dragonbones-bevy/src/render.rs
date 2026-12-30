use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy::sprite_render::MeshMaterial2d;

use dragonbones_core::armature::{Armature, ArmatureIdx, BoneIdx, DisplayHandle, Slot};
use dragonbones_core::core::enums::{BoneType, binary_offset};
use dragonbones_core::geom::Matrix;
use dragonbones_core::model::{GeometryData, TextureData};

use crate::blend::DragonBonesBlend;
use crate::image_pool::{ImageMeshPool, ImageQuad};
use crate::material::{ATTRIBUTE_COLOR_OFFSET, DragonBonesMaterial};
use crate::math::{slot_color, slot_color_offset};
use crate::runtime::DragonBonesSlot;

/// What kind of geometry the adapter created for a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotRenderKind {
    /// Image or non-skinned mesh: the slot's own affine matrix applies.
    Local,
    /// Skinned mesh: vertices are rebuilt in armature space every frame.
    ArmatureSpace,
    /// No renderable geometry (empty slot / unsupported display).
    Empty,
}

/// One per-vertex bone influence of a skinned DragonBones mesh.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BoneWeight {
    pub bone: Option<BoneIdx>,
    pub weight: f32,
    pub x: f32,
    pub y: f32,
}

/// Skinning inputs. Deformed positions are written directly to the mesh.
#[derive(Clone, Debug, Default)]
pub(crate) struct WeightedMeshData {
    pub vertices: Vec<Vec<BoneWeight>>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// `GeometryData.inheritDeform` (geometry inherits the slot's FFD timeline).
    pub inherit_deform: bool,
}

/// CPU-side data for an unskinned mesh whose vertices may be moved by a
/// DragonBones FFD (deform) timeline or, when the slot's parent bone is a
/// Surface, warped per vertex by the Surface's local-to-armature matrix.
#[derive(Clone, Debug, Default)]
pub(crate) struct UnskinnedMeshData {
    pub base_positions: Vec<[f32; 3]>,
    /// Parent Surface bone when this mesh is a surface display; the slot then
    /// uses [`SlotRenderKind::ArmatureSpace`] and vertices are warped per frame.
    pub(crate) surface: Option<BoneIdx>,
    /// Reused scratch buffer for the deformed positions (see [`write_positions`]).
    positions: Vec<[f32; 3]>,
}

/// The slot's current FFD/deform offsets when the geometry inherits deform.
pub(crate) fn slot_deform(slot: &Slot) -> &[f64] {
    if slot
        .geometry_data
        .as_ref()
        .is_some_and(|geometry| geometry.inherit_deform)
    {
        slot.display_frame
            .and_then(|index| slot.display_frames.get(index))
            .map_or(&[], |frame| frame.deform_vertices.as_slice())
    } else {
        &[]
    }
}

/// The parent Surface bone when this slot renders a surface mesh.
fn slot_parent_surface(armature: &Armature, slot: &Slot) -> Option<BoneIdx> {
    armature
        .bones
        .get(slot.parent.index())
        .filter(|bone| bone.bone_type != BoneType::Bone)
        .map(|_| slot.parent)
}

/// Warps base (content-space) vertices through the Surface matrix.
///
/// Mirrors the reference adapters (`EgretSlot.ts:504-522`): for a surface mesh
/// each vertex is transformed by `Surface._getGlobalTransformMatrix(x, y)` and
/// the result lives in armature space, so the slot transform must be identity.
pub(crate) fn update_surface_positions(
    data: &mut UnskinnedMeshData,
    armature: &Armature,
    deform: &[f64],
    mesh: &mut Mesh,
) {
    let Some(surface) = data.surface else {
        return;
    };
    let Some(bone) = armature.bones.get(surface.index()) else {
        write_positions(mesh, &data.base_positions);
        return;
    };
    data.positions.clear();
    for (index, base) in data.base_positions.iter().enumerate() {
        let mut x = base[0] as f64;
        let mut y = base[1] as f64;
        if deform.len() >= index * 2 + 2 {
            x += deform[index * 2];
            y += deform[index * 2 + 1];
        }
        let matrix = bone.get_global_transform_matrix(x, y);
        data.positions.push([
            (matrix.a * x + matrix.c * y + matrix.tx) as f32,
            (matrix.b * x + matrix.d * y + matrix.ty) as f32,
            0.0,
        ]);
    }
    write_positions(mesh, &data.positions);
}

/// Writes `positions` into the mesh's position attribute, reusing the existing
/// attribute storage when possible.
///
/// The previous implementation built a fresh `Vec` and called
/// `insert_attribute` on every skinned slot every frame; at 60 Hz that is an
/// allocation + copy per slot per frame. Keeping the scratch buffer in the slot
/// visual and writing in place removes the steady-state allocation.
fn write_positions(mesh: &mut Mesh, positions: &[[f32; 3]]) {
    if let Some(VertexAttributeValues::Float32x3(values)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
        && values.len() == positions.len()
    {
        values.copy_from_slice(positions);
    } else {
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.to_vec());
    }
}

/// Adapter-side slot data needed to rebuild the mesh when the display frame
/// changes and to update skinned vertices every frame.
#[derive(Component)]
pub struct DragonBonesSlotVisual {
    pub kind: SlotRenderKind,
    pub atlas_size: UVec2,
    /// Atlas page image this slot samples. Together with [`Self::blend`] it
    /// identifies the shared [`DragonBonesMaterial`] of the slot, which is what
    /// the sync pass uses when the core slot's blend mode changes at runtime.
    pub atlas_image: Handle<Image>,
    /// Blend mode currently applied by the slot's material.
    pub blend: DragonBonesBlend,
    pub last_display_frame: Option<usize>,
    /// Last depth sent to the transparent phase. Bevy propagation can replace
    /// the slot's GlobalTransform before sync, so it cannot serve as history.
    pub(crate) last_z: f32,
    /// Fingerprint of the display/frame content the mesh was built from; the
    /// sync pass rebuilds the mesh when the content changes without a frame
    /// index change (runtime `replace_*` calls).
    pub content_hash: u64,
    /// Last color baked into the mesh's `ATTRIBUTE_COLOR`; the slot only rewrites
    /// vertex colors when this changes.
    pub color: Color,
    /// Last color offset baked into the mesh's `ATTRIBUTE_COLOR_OFFSET`; the
    /// slot only rewrites vertex offsets when this changes.
    pub color_offset: Vec4,
    pub(crate) weighted: Option<WeightedMeshData>,
    pub(crate) unskinned: Option<UnskinnedMeshData>,
}

/// Bakes a uniform color into the mesh's vertex color attribute.
///
/// Slots share one material per `(atlas page, blend mode)`, so the per-slot
/// DragonBones color multiplier (and global alpha) has to travel with the
/// geometry. [`DragonBonesMaterial`]'s fragment shader multiplies the sampled
/// texture by the vertex color when the mesh has `ATTRIBUTE_COLOR`. Vertex
/// colors are linear-space, hence `Color::to_linear`.
pub(crate) fn apply_vertex_color(mesh: &mut Mesh, color: Color) {
    let value = color.to_linear().to_f32_array();
    // count_vertices also considers a stale color buffer, so use the
    // position count when repairing an attribute of the wrong length.
    let vertex_count = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .map_or_else(|| mesh.count_vertices(), VertexAttributeValues::len);
    if let Some(VertexAttributeValues::Float32x4(colors)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
        && colors.len() == vertex_count
    {
        colors.fill(value);
    } else {
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![value; vertex_count]);
    }
}

/// Bakes a uniform additive color offset into the mesh's
/// [`ATTRIBUTE_COLOR_OFFSET`] vertex attribute so slots with non-zero offsets
/// keep sharing the same [`DragonBonesMaterial`].
pub(crate) fn apply_vertex_color_offset(mesh: &mut Mesh, color_offset: Vec4) {
    let value = color_offset.to_array();
    let vertex_count = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .map_or_else(|| mesh.count_vertices(), VertexAttributeValues::len);
    if let Some(VertexAttributeValues::Float32x4(offsets)) =
        mesh.attribute_mut(ATTRIBUTE_COLOR_OFFSET)
        && offsets.len() == vertex_count
    {
        offsets.fill(value);
    } else {
        mesh.insert_attribute(ATTRIBUTE_COLOR_OFFSET, vec![value; vertex_count]);
    }
}

/// Spawn one slot entity under the armature root.
///
/// Returns the spawned entity and the mesh handle so the runtime can release the
/// mesh asset when the armature is disposed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_slot(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    pool: Option<&mut ImageMeshPool>,
    root: Entity,
    armature_idx: ArmatureIdx,
    armature: &Armature,
    slot: &Slot,
    material: &Handle<DragonBonesMaterial>,
    blend: DragonBonesBlend,
    atlas_image: &Handle<Image>,
    atlas_size: UVec2,
    armature_scale: f64,
    color_offset: Vec4,
) -> (Entity, Handle<Mesh>) {
    // Preserve the image branch explicitly. An unskinned mesh may have
    // exactly the same layout and still receive deform writes later.
    let (mesh_handle, kind, weighted, unskinned) = if let Some(pool) = pool
        && slot.display == Some(DisplayHandle::Raw)
        && slot.geometry_data.is_none()
        && let Some(texture) = slot.texture_data.as_ref()
    {
        let quad = image_quad(slot, texture, atlas_size);
        let handle = pool.acquire(
            meshes,
            atlas_image.id(),
            quad,
            slot_color(slot),
            color_offset,
        );
        (handle, SlotRenderKind::Local, None, None)
    } else {
        let (mesh, kind, weighted, unskinned) =
            build_slot_visual(slot, armature, atlas_size, armature_scale);
        (meshes.add(mesh), kind, weighted, unskinned)
    };
    let entity = commands
        .spawn((
            Mesh2d(mesh_handle.clone()),
            MeshMaterial2d(material.clone()),
            Transform::default(),
            Visibility::Hidden,
            ChildOf(root),
            DragonBonesSlot {
                armature: armature_idx,
                slot: slot.idx,
            },
            DragonBonesSlotVisual {
                kind,
                atlas_size,
                atlas_image: atlas_image.clone(),
                blend,
                last_display_frame: slot.display_frame,
                last_z: 0.0,
                content_hash: crate::hash::slot_visual_hash(slot),
                color: slot_color(slot),
                color_offset,
                weighted,
                unskinned,
            },
        ))
        .id();
    (entity, mesh_handle)
}

/// Build the mesh and any per-frame skinning data for a slot.
///
/// The mesh already carries the slot's current color and additive offset as
/// vertex attributes; see [`apply_vertex_color`] and
/// [`apply_vertex_color_offset`].
pub(crate) fn build_slot_visual(
    slot: &Slot,
    armature: &Armature,
    atlas_size: UVec2,
    armature_scale: f64,
) -> (
    Mesh,
    SlotRenderKind,
    Option<WeightedMeshData>,
    Option<UnskinnedMeshData>,
) {
    let (mut mesh, kind, weighted, unskinned) =
        build_slot_geometry(slot, armature, atlas_size, armature_scale);
    apply_vertex_color(&mut mesh, slot_color(slot));
    apply_vertex_color_offset(&mut mesh, slot_color_offset(slot));
    (mesh, kind, weighted, unskinned)
}

/// Geometry-only half of [`build_slot_visual`]: no vertex color attribute yet.
fn build_slot_geometry(
    slot: &Slot,
    armature: &Armature,
    atlas_size: UVec2,
    armature_scale: f64,
) -> (
    Mesh,
    SlotRenderKind,
    Option<WeightedMeshData>,
    Option<UnskinnedMeshData>,
) {
    if slot.display.is_none() {
        return (empty_mesh(), SlotRenderKind::Empty, None, None);
    }

    if let Some(geometry) = &slot.geometry_data {
        let Some(texture) = slot.texture_data.as_ref() else {
            return (empty_mesh(), SlotRenderKind::Empty, None, None);
        };
        if geometry.weight.is_some() {
            let data = decode_weighted_mesh(slot, geometry, texture, atlas_size, armature_scale);
            let deform = slot_deform(slot);
            let mesh = build_weighted_mesh(&data, armature, deform);
            return (mesh, SlotRenderKind::ArmatureSpace, Some(data), None);
        }
        let (mut mesh, mut data) =
            build_unskinned_mesh(geometry, texture, atlas_size, armature_scale);
        if let Some(surface) = slot_parent_surface(armature, slot) {
            // Surface mesh: per-vertex Surface warp in armature space.
            data.surface = Some(surface);
            update_surface_positions(&mut data, armature, slot_deform(slot), &mut mesh);
            return (mesh, SlotRenderKind::ArmatureSpace, None, Some(data));
        }
        update_unskinned_positions(&mut data, slot_deform(slot), &mut mesh);
        return (mesh, SlotRenderKind::Local, None, Some(data));
    }

    if let Some(texture) = slot.texture_data.as_ref() {
        return (
            image_quad(slot, texture, atlas_size).into_mesh(),
            SlotRenderKind::Local,
            None,
            None,
        );
    }

    (empty_mesh(), SlotRenderKind::Empty, None, None)
}

/// Apply the current FFD/deform offsets to an unskinned mesh.
pub(crate) fn update_unskinned_positions(
    data: &mut UnskinnedMeshData,
    deform: &[f64],
    mesh: &mut Mesh,
) {
    if deform.len() < data.base_positions.len() * 2 {
        return;
    }
    data.positions.clear();
    data.positions
        .extend(data.base_positions.iter().enumerate().map(|(index, base)| {
            [
                base[0] + deform[index * 2] as f32,
                base[1] + deform[index * 2 + 1] as f32,
                base[2],
            ]
        }));
    write_positions(mesh, &data.positions);
}

/// Recompute skinned vertex positions from the current bone matrices and the
/// slot's FFD deform offsets.
pub(crate) fn update_weighted_positions(
    data: &WeightedMeshData,
    armature: &Armature,
    deform: &[f64],
    mesh: &mut Mesh,
) {
    let matrix = |idx: BoneIdx| {
        armature
            .bones
            .get(idx.index())
            .map(|bone| bone.base.global_transform_matrix)
    };
    if let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
    {
        weighted_positions_with(data, matrix, deform, positions);
    } else {
        let mut positions = Vec::new();
        weighted_positions_with(data, matrix, deform, &mut positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    }
}

/// Weighted position math shared by the initial mesh build and the per-frame
/// update.
///
/// Mirrors the weighted branch of `PixiSlot._updateMesh` (`PixiSlot.ts:281-313`):
/// each influence transforms its *own* bind position plus the next deform pair,
/// then the results are blended by weight. The deform cursor advances per
/// non-null influence (not per vertex), and a null bone consumes nothing — both
/// quirks are copied from the reference implementation instead of "fixed".
fn weighted_positions_with(
    data: &WeightedMeshData,
    mut bone_matrix: impl FnMut(BoneIdx) -> Option<Matrix>,
    deform: &[f64],
    positions: &mut Vec<[f32; 3]>,
) {
    positions.clear();
    positions.reserve(data.vertices.len());
    let has_deform = data.inherit_deform && !deform.is_empty();
    let mut deform_cursor = 0usize;
    for influences in &data.vertices {
        let mut x = 0.0f64;
        let mut y = 0.0f64;
        for influence in influences {
            let Some(bone_idx) = influence.bone else {
                continue;
            };
            let Some(matrix) = bone_matrix(bone_idx) else {
                continue;
            };
            let mut x_local = influence.x as f64;
            let mut y_local = influence.y as f64;
            if has_deform {
                x_local += deform.get(deform_cursor).copied().unwrap_or(0.0);
                y_local += deform.get(deform_cursor + 1).copied().unwrap_or(0.0);
                deform_cursor += 2;
            }
            let weight = influence.weight as f64;
            x += (matrix.a * x_local + matrix.c * y_local + matrix.tx) * weight;
            y += (matrix.b * x_local + matrix.d * y_local + matrix.ty) * weight;
        }
        positions.push([x as f32, y as f32, 0.0]);
    }
}

fn build_weighted_mesh(data: &WeightedMeshData, armature: &Armature, deform: &[f64]) -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    update_weighted_positions(data, armature, deform, &mut mesh);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, data.uvs.clone());
    mesh.insert_indices(Indices::U32(data.indices.clone()));
    mesh
}

fn empty_mesh() -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![[0.0f32, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        vec![[0.0f32, 0.0], [0.0, 0.0], [0.0, 0.0]],
    );
    mesh.insert_indices(Indices::U32(vec![0, 1, 2]));
    mesh
}

fn image_quad(slot: &Slot, texture: &TextureData, atlas_size: UVec2) -> ImageQuad {
    // Core's `pivot_x`/`pivot_y` already includes the trimmed frame offset
    // (`pivot * frame_size * scale + frame_xy * scale`, matching TS `Slot.ts:427-432`),
    // so the trimmed image quad starts at `(-pivot_x, -pivot_y)` directly.
    // Subtracting `frame.x` / `frame.y` here would shift trimmed sprites off-center.
    let (content_width, content_height) = image_content_size(texture);
    let x0 = (-slot.pivot_x) as f32;
    let y0 = (-slot.pivot_y) as f32;
    let x1 = x0 + content_width;
    let y1 = y0 + content_height;

    let positions = [[x0, y0, 0.0], [x1, y0, 0.0], [x1, y1, 0.0], [x0, y1, 0.0]];
    // Local quad corners: top-left, top-right, bottom-right, bottom-left.
    let uvs = [
        atlas_uv(texture, atlas_size, 0.0, 0.0),
        atlas_uv(texture, atlas_size, 1.0, 0.0),
        atlas_uv(texture, atlas_size, 1.0, 1.0),
        atlas_uv(texture, atlas_size, 0.0, 1.0),
    ];
    ImageQuad { positions, uvs }
}

fn build_unskinned_mesh(
    geometry: &GeometryData,
    texture: &TextureData,
    atlas_size: UVec2,
    armature_scale: f64,
) -> (Mesh, UnskinnedMeshData) {
    let Some(root) = geometry.root.as_ref() else {
        return (empty_mesh(), UnskinnedMeshData::default());
    };
    let ints = &root.ir.int_array;
    let floats = &root.ir.float_array;
    let geo = geometry.offset as usize;
    if geo + binary_offset::geometry::VERTEX_INDICES > ints.len() {
        return (empty_mesh(), UnskinnedMeshData::default());
    }
    let vertex_count = ints[geo + binary_offset::geometry::VERTEX_COUNT].max(0) as usize;
    let triangle_count = ints[geo + binary_offset::geometry::TRIANGLE_COUNT].max(0) as usize;
    if vertex_count == 0 || triangle_count == 0 {
        return (empty_mesh(), UnskinnedMeshData::default());
    }
    let float_offset = fix_i16_offset(ints[geo + binary_offset::geometry::FLOAT_OFFSET]);
    if float_offset + vertex_count * 2 > floats.len() {
        return (empty_mesh(), UnskinnedMeshData::default());
    }

    let mut positions = Vec::with_capacity(vertex_count);
    for i in 0..vertex_count {
        let x = floats[float_offset + i * 2] * armature_scale;
        let y = floats[float_offset + i * 2 + 1] * armature_scale;
        positions.push([x as f32, y as f32, 0.0]);
    }

    let uv_offset = float_offset + vertex_count * 2;
    let mut uvs = Vec::with_capacity(vertex_count);
    for i in 0..vertex_count {
        let u = floats.get(uv_offset + i * 2).copied().unwrap_or(0.0);
        let v = floats.get(uv_offset + i * 2 + 1).copied().unwrap_or(0.0);
        uvs.push(atlas_uv(texture, atlas_size, u, v));
    }

    let index_start = geo + binary_offset::geometry::VERTEX_INDICES;
    let index_count = triangle_count * 3;
    if index_start + index_count > ints.len() {
        return (empty_mesh(), UnskinnedMeshData::default());
    }
    let mut indices = Vec::with_capacity(index_count);
    for i in 0..index_count {
        let idx = ints[index_start + i];
        if idx < 0 || idx as usize >= vertex_count {
            return (empty_mesh(), UnskinnedMeshData::default());
        }
        indices.push(idx as u32);
    }

    let data = UnskinnedMeshData {
        base_positions: positions.clone(),
        surface: None,
        positions: Vec::new(),
    };
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    (mesh, data)
}

fn decode_weighted_mesh(
    slot: &Slot,
    geometry: &GeometryData,
    texture: &TextureData,
    atlas_size: UVec2,
    armature_scale: f64,
) -> WeightedMeshData {
    let Some(root) = geometry.root.as_ref() else {
        return WeightedMeshData::default();
    };
    let Some(weight) = geometry.weight.as_ref() else {
        return WeightedMeshData::default();
    };
    let ints = &root.ir.int_array;
    let floats = &root.ir.float_array;
    let geo = geometry.offset as usize;
    let Some(&vertex_count) = ints.get(geo + binary_offset::geometry::VERTEX_COUNT) else {
        return WeightedMeshData::default();
    };
    let vertex_count = vertex_count.max(0) as usize;
    let Some(&triangle_count) = ints.get(geo + binary_offset::geometry::TRIANGLE_COUNT) else {
        return WeightedMeshData::default();
    };
    let triangle_count = triangle_count.max(0) as usize;
    let Some(&raw_float_offset) = ints.get(geo + binary_offset::geometry::FLOAT_OFFSET) else {
        return WeightedMeshData::default();
    };
    let float_offset = fix_i16_offset(raw_float_offset);
    let weight_offset = weight.offset as usize;
    let Some(&raw_weight_float) = ints.get(weight_offset + binary_offset::weight::FLOAT_OFFSET)
    else {
        return WeightedMeshData::default();
    };
    let weight_float = fix_i16_offset(raw_weight_float);
    let bone_count = weight.bones.len();
    let mut ib = weight_offset + binary_offset::weight::BONE_INDICES + bone_count;
    let mut iv = weight_float;

    let mut vertices = Vec::with_capacity(vertex_count);
    for _ in 0..vertex_count {
        let Some(&influence_count) = ints.get(ib) else {
            return WeightedMeshData::default();
        };
        ib += 1;
        let count = influence_count.max(0) as usize;
        let mut influences = Vec::with_capacity(count);
        for _ in 0..count {
            let Some(&bone_slot) = ints.get(ib) else {
                return WeightedMeshData::default();
            };
            ib += 1;
            let Some(&w) = floats.get(iv) else {
                return WeightedMeshData::default();
            };
            let Some(&x) = floats.get(iv + 1) else {
                return WeightedMeshData::default();
            };
            let Some(&y) = floats.get(iv + 2) else {
                return WeightedMeshData::default();
            };
            iv += 3;
            let bone = if bone_slot < 0 {
                None
            } else {
                slot.geometry_bones
                    .get(bone_slot as usize)
                    .copied()
                    .flatten()
            };
            influences.push(BoneWeight {
                bone,
                weight: w as f32,
                x: (x * armature_scale) as f32,
                y: (y * armature_scale) as f32,
            });
        }
        vertices.push(influences);
    }

    // UVs follow the bind vertices, not the weight float block.
    let uv_offset = float_offset + vertex_count * 2;
    let mut uvs = Vec::with_capacity(vertex_count);
    for i in 0..vertex_count {
        let u = floats.get(uv_offset + i * 2).copied().unwrap_or(0.0);
        let v = floats.get(uv_offset + i * 2 + 1).copied().unwrap_or(0.0);
        uvs.push(atlas_uv(texture, atlas_size, u, v));
    }

    let index_start = geo + binary_offset::geometry::VERTEX_INDICES;
    let mut indices = Vec::with_capacity(triangle_count * 3);
    for i in 0..triangle_count * 3 {
        let Some(&idx) = ints.get(index_start + i) else {
            return WeightedMeshData::default();
        };
        if idx < 0 || idx as usize >= vertex_count {
            return WeightedMeshData::default();
        }
        indices.push(idx as u32);
    }

    WeightedMeshData {
        vertices,
        uvs,
        indices,
        inherit_deform: geometry.inherit_deform,
    }
}

/// Display size of an atlas region in content space.
///
/// Mirrors TS `Slot.ts:422-424`: a region stored rotated 90 degrees in the atlas
/// has its width/height swapped, but only when there is no trim frame.
fn image_content_size(texture: &TextureData) -> (f32, f32) {
    if texture.rotated && texture.frame.is_none() {
        (texture.region.height as f32, texture.region.width as f32)
    } else {
        (texture.region.width as f32, texture.region.height as f32)
    }
}

/// Maps a normalized content-space UV onto the atlas page.
///
/// The non-rotated case is the plain sub-rect mapping. For a rotated region the
/// content is stored rotated 90 degrees, so the atlas coordinates rotate with it
/// (`u' = 1 - v`, `v' = u`) — the same formula as the Phaser 3
/// (`PhaserSlot.ts:174-182`) and Cocos 1.x adapters.
fn atlas_uv(texture: &TextureData, atlas_size: UVec2, u: f64, v: f64) -> [f32; 2] {
    let width = atlas_size.x.max(1) as f64;
    let height = atlas_size.y.max(1) as f64;
    let (u, v) = if texture.rotated {
        (1.0 - v, u)
    } else {
        (u, v)
    };
    [
        ((texture.region.x + u * texture.region.width) / width) as f32,
        ((texture.region.y + v * texture.region.height) / height) as f32,
    ]
}

fn fix_i16_offset(value: i32) -> usize {
    if value < 0 {
        (value + 65536) as usize
    } else {
        value as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dragonbones_core::armature::NullArmatureProxy;
    use dragonbones_core::factory::BaseFactory;
    use serde_json::Value;
    use std::path::PathBuf;

    fn assets_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
    }

    fn build_factory(
        ske_name: &str,
        tex_name: &str,
        armature_name: &str,
    ) -> (BaseFactory, ArmatureIdx) {
        let dir = assets_dir();
        let ske = std::fs::read_to_string(dir.join(ske_name)).expect("read skeleton");
        let tex = std::fs::read_to_string(dir.join(tex_name)).expect("read atlas");
        let ske: Value = serde_json::from_str(&ske).expect("parse skeleton");
        let tex: Value = serde_json::from_str(&tex).expect("parse atlas");

        let mut factory = BaseFactory::new();
        factory
            .parse_dragon_bones_data(&ske, "db")
            .expect("skeleton");
        assert!(factory.parse_texture_atlas_data(&tex, "db"));
        let idx = factory
            .build_armature(
                armature_name,
                "db",
                "",
                "db",
                Box::new(NullArmatureProxy::new()),
            )
            .expect("armature");
        factory.advance_one(idx, 0.0);
        (factory, idx)
    }

    #[test]
    fn real_weighted_mesh_and_ffd_vertices_match_pixi() {
        let fixtures = assets_dir().join("../testdata/dbbin");
        for format in ["binary", "json"] {
            let mut factory = BaseFactory::new();
            if format == "binary" {
                let bytes = std::fs::read(fixtures.join("weighted_dragon.dbbin")).unwrap();
                factory
                    .parse_dragon_bones_data_binary(&bytes, "db")
                    .unwrap();
            } else {
                let ske = serde_json::from_slice(
                    &std::fs::read(assets_dir().join("龙/龙_ske.json")).unwrap(),
                )
                .unwrap();
                factory.parse_dragon_bones_data(&ske, "db").unwrap();
            }
            let atlas = serde_json::from_slice(
                &std::fs::read(assets_dir().join("龙/龙_tex.json")).unwrap(),
            )
            .unwrap();
            assert!(factory.parse_texture_atlas_data(&atlas, "db"));
            let idx = factory
                .build_armature(
                    "armatureName",
                    "db",
                    "",
                    "db",
                    Box::new(NullArmatureProxy::new()),
                )
                .unwrap();
            factory.attach_armature(factory.root_clock(), idx).unwrap();
            let samples: Value = serde_json::from_slice(
                &std::fs::read(fixtures.join("weighted_dragon_vertices.json")).unwrap(),
            )
            .unwrap();
            let mut frame = 0;
            for sample in samples.as_array().unwrap() {
                while frame < sample["frame"].as_u64().unwrap() {
                    if frame == 0 {
                        factory
                            .armature_mut(idx)
                            .animation
                            .goto_and_play_by_time("stand", 0.0, -1)
                            .unwrap();
                    }
                    factory.advance_time(1.0 / 24.0);
                    frame += 1;
                }
                let arm = factory.armature(idx);
                for (name, expected) in sample["slots"].as_object().unwrap() {
                    let slot = arm.slots.iter().find(|s| &s.slot_name == name).unwrap();
                    let (mesh, _, _, _) =
                        build_slot_visual(slot, arm, UVec2::splat(1024), arm.armature_data().scale);
                    let Some(VertexAttributeValues::Float32x3(vertices)) =
                        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                    else {
                        panic!("missing positions")
                    };
                    let expected = expected.as_array().unwrap();
                    assert_eq!(vertices.len() * 2, expected.len());
                    for (actual, want) in vertices.iter().flat_map(|v| &v[..2]).zip(expected) {
                        let want = want.as_f64().unwrap();
                        assert!(
                            (f64::from(*actual) - want).abs() < 1e-4,
                            "{format} frame {frame} slot {name}: {actual} vs {want}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn dragon_image_slot_builds_quad_mesh() {
        let (factory, idx) =
            build_factory("Dragon/Dragon_ske.json", "Dragon/Dragon_tex.json", "Dragon");
        let armature = factory.armatures[idx.index()].as_ref().unwrap();
        let slot = armature
            .slots
            .iter()
            .find(|slot| slot.geometry_data.is_none() && slot.texture_data.is_some())
            .expect("image slot");
        let (mesh, kind, weighted, unskinned) =
            build_slot_visual(slot, armature, UVec2::new(1024, 1024), 1.0);
        assert_eq!(kind, SlotRenderKind::Local);
        assert!(weighted.is_none());
        assert!(unskinned.is_none());
        assert_eq!(mesh.count_vertices(), 4);
    }

    #[test]
    fn rooster_weighted_slot_decodes_and_builds() {
        let (factory, idx) = build_factory(
            "Rooster_Ani/Rooster_Ani_ske.json",
            "Rooster_Ani/Rooster_Ani_tex.json",
            "armatureName",
        );
        let armature = factory.armatures[idx.index()].as_ref().unwrap();
        let slot = armature
            .slots
            .iter()
            .find(|slot| {
                slot.geometry_data
                    .as_ref()
                    .is_some_and(|g| g.weight.is_some())
            })
            .expect("weighted mesh slot");
        let scale = armature.armature_data().scale;
        let (mesh, kind, weighted, unskinned) =
            build_slot_visual(slot, armature, UVec2::new(512, 1024), scale);
        assert_eq!(kind, SlotRenderKind::ArmatureSpace);
        assert!(unskinned.is_none());
        let weighted = weighted.expect("weighted data");
        assert!(!weighted.vertices.is_empty());
        assert!(!weighted.indices.is_empty());
        assert!(mesh.count_vertices() > 0);

        let expected = positions(&mesh);
        let mut mesh = mesh;
        let buffer = |mesh: &Mesh| match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
            Some(VertexAttributeValues::Float32x3(values)) => values.as_ptr(),
            _ => panic!("missing position buffer"),
        };
        let initial = buffer(&mesh);
        update_weighted_positions(&weighted, armature, slot_deform(slot), &mut mesh);
        assert_eq!(initial, buffer(&mesh));
        assert_eq!(positions(&mesh), expected);
        mesh.remove_attribute(Mesh::ATTRIBUTE_POSITION);
        update_weighted_positions(&weighted, armature, slot_deform(slot), &mut mesh);
        assert_eq!(positions(&mesh), expected);
    }

    fn synthetic_texture(rotated: bool) -> TextureData {
        use dragonbones_core::geom::Rectangle;
        // Stored region 16 x 8 at (0, 0) on a 32 x 32 page: the content of a
        // rotated region is 8 wide x 16 high.
        TextureData {
            region: Rectangle::new(0.0, 0.0, 16.0, 8.0),
            rotated,
            ..TextureData::default()
        }
    }

    #[test]
    fn tint_reuses_a_matching_buffer_and_repairs_incomplete_colors() {
        fn colors(mesh: &Mesh) -> &[[f32; 4]] {
            match mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
                Some(VertexAttributeValues::Float32x4(values)) => values,
                _ => panic!("expected vertex colors"),
            }
        }

        let mut mesh = image_mesh(&synthetic_texture(false));
        apply_vertex_color(&mut mesh, Color::WHITE);
        let buffer = colors(&mesh).as_ptr();
        let tint = Color::linear_rgba(0.25, 0.5, 0.75, 0.125);
        apply_vertex_color(&mut mesh, tint);
        assert_eq!(colors(&mesh).as_ptr(), buffer);
        assert_eq!(colors(&mesh), &[tint.to_linear().to_f32_array(); 4]);

        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0_f32; 4]; 2]);
        apply_vertex_color(&mut mesh, Color::WHITE);
        assert_eq!(colors(&mesh), &[[1.0; 4]; 4]);
    }

    #[test]
    fn image_pool_keys_use_final_positions_uvs_and_linear_color_bits() {
        let mut pool = ImageMeshPool::default();
        let mut meshes = Assets::default();
        let mut slot = Slot::default();
        let mut bind = |texture: &TextureData, pivot, color, offset| {
            slot.pivot_x = pivot;
            let quad = image_quad(&slot, texture, UVec2::splat(32));
            pool.acquire(&mut meshes, AssetId::default(), quad, color, offset)
        };
        let mut texture = synthetic_texture(false);
        texture.region.height = texture.region.width;
        let original = bind(&texture, 0., Color::WHITE, Vec4::ZERO);
        let duplicate = bind(&texture, 0., Color::linear_rgba(1., 1., 1., 1.), Vec4::ZERO);
        assert_eq!(original, duplicate);
        let tint = bind(&texture, 0., Color::linear_rgba(0.5, 1., 1., 1.), Vec4::ZERO);
        let alpha = bind(&texture, 0., Color::linear_rgba(1., 1., 1., 0.5), Vec4::ZERO);
        let offset = bind(&texture, 0., Color::WHITE, Vec4::new(0.5, 0., 0., 0.));
        let shifted = bind(&texture, 1., Color::WHITE, Vec4::ZERO);
        texture.rotated = true; // Square region: only the UVs change.
        let rotated = bind(&texture, 0., Color::WHITE, Vec4::ZERO);
        texture.rotated = false;
        texture.frame = Some(dragonbones_core::geom::Rectangle::new(-2., -3., 24., 24.));
        // Core adds `frame.x` into `slot.pivot_x` when a trim frame is present.
        let trimmed = bind(&texture, -2., Color::WHITE, Vec4::ZERO);
        assert_eq!(meshes.len(), 7);
        for handle in [
            original, duplicate, tint, alpha, offset, shifted, rotated, trimmed,
        ] {
            pool.release(handle.id(), &mut meshes);
        }
        assert!(meshes.is_empty());
    }

    fn image_mesh(texture: &TextureData) -> Mesh {
        let slot = Slot::default(); // pivot 0,0
        image_quad(&slot, texture, UVec2::new(32, 32)).into_mesh()
    }

    fn positions(mesh: &Mesh) -> Vec<[f32; 3]> {
        match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
            Some(VertexAttributeValues::Float32x3(values)) => values.clone(),
            other => panic!("unexpected position attribute: {other:?}"),
        }
    }

    fn uvs(mesh: &Mesh) -> Vec<[f32; 2]> {
        match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
            Some(VertexAttributeValues::Float32x2(values)) => values.clone(),
            other => panic!("unexpected uv attribute: {other:?}"),
        }
    }

    #[test]
    fn non_rotated_image_quad_uses_region_size_and_plain_uvs() {
        let mesh = image_mesh(&synthetic_texture(false));
        assert_eq!(
            positions(&mesh),
            vec![
                [0.0, 0.0, 0.0],
                [16.0, 0.0, 0.0],
                [16.0, 8.0, 0.0],
                [0.0, 8.0, 0.0],
            ]
        );
        // top-left, top-right, bottom-right, bottom-left
        assert_eq!(
            uvs(&mesh),
            vec![[0.0, 0.0], [0.5, 0.0], [0.5, 0.25], [0.0, 0.25],]
        );
    }

    #[test]
    fn trimmed_image_quad_does_not_double_apply_frame_offset() {
        use dragonbones_core::geom::Rectangle;
        // 100x100 untrimmed image with a 10x10 trimmed region at untrimmed (20, 20),
        // pivoted at the untrimmed center (50, 50). Core sets pivot = 0.5*100 + (-20) = 30.
        let texture = TextureData {
            region: Rectangle::new(0.0, 0.0, 10.0, 10.0),
            frame: Some(Rectangle::new(-20.0, -20.0, 100.0, 100.0)),
            ..TextureData::default()
        };
        let slot = Slot {
            pivot_x: 30.0,
            pivot_y: 30.0,
            ..Slot::default()
        };
        let mesh = image_quad(&slot, &texture, UVec2::new(64, 64)).into_mesh();
        assert_eq!(
            positions(&mesh),
            vec![
                [-30.0, -30.0, 0.0],
                [-20.0, -30.0, 0.0],
                [-20.0, -20.0, 0.0],
                [-30.0, -20.0, 0.0],
            ]
        );
    }

    #[test]
    fn rotated_image_quad_swaps_content_size_and_rotates_uvs() {
        let mesh = image_mesh(&synthetic_texture(true));
        // The stored region is 16 x 8, so the displayed content is 8 x 16.
        assert_eq!(
            positions(&mesh),
            vec![
                [0.0, 0.0, 0.0],
                [8.0, 0.0, 0.0],
                [8.0, 16.0, 0.0],
                [0.0, 16.0, 0.0],
            ]
        );
        // u' = 1 - v, v' = u on the stored region: TL -> stored top-right,
        // TR -> bottom-right, BR -> bottom-left, BL -> top-left.
        assert_eq!(
            uvs(&mesh),
            vec![[0.5, 0.0], [0.5, 0.25], [0.0, 0.25], [0.0, 0.0],]
        );
    }

    #[test]
    fn atlas_uv_rotates_mesh_uvs() {
        let texture = synthetic_texture(true);
        let uv = atlas_uv(&texture, UVec2::new(32, 32), 0.2, 0.6);
        // u' = 1 - 0.6 = 0.4 -> 0.4 * 16 / 32 = 0.2
        // v' = 0.2       -> 0.2 * 8 / 32 = 0.05
        assert!((uv[0] - 0.2).abs() < 1e-6, "{uv:?}");
        assert!((uv[1] - 0.05).abs() < 1e-6, "{uv:?}");
    }

    fn weighted_data(influences: Vec<BoneWeight>, inherit_deform: bool) -> WeightedMeshData {
        WeightedMeshData {
            vertices: vec![influences],
            uvs: Vec::new(),
            indices: Vec::new(),
            inherit_deform,
        }
    }

    fn translate(x: f64, y: f64) -> Matrix {
        Matrix {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            tx: x,
            ty: y,
        }
    }

    #[test]
    fn weighted_mesh_applies_ffd_per_influence_like_the_reference() {
        // Two influences on one vertex; the deform cursor advances per
        // influence (PixiSlot.ts:281-313), not per vertex.
        let data = weighted_data(
            vec![
                BoneWeight {
                    bone: Some(BoneIdx(0)),
                    weight: 0.5,
                    x: 0.0,
                    y: 0.0,
                },
                BoneWeight {
                    bone: Some(BoneIdx(1)),
                    weight: 0.5,
                    x: 0.0,
                    y: 0.0,
                },
            ],
            true,
        );
        let matrices = [translate(10.0, 0.0), translate(0.0, 20.0)];
        let mut positions = Vec::new();
        weighted_positions_with(
            &data,
            |idx| Some(matrices[idx.index()]),
            &[2.0, 3.0, 4.0, 5.0],
            &mut positions,
        );
        // influence 0: (0+2, 0+3) + (10, 0) -> (12, 3) * 0.5
        // influence 1: (0+4, 0+5) + (0, 20) -> (4, 25) * 0.5
        assert!((positions[0][0] - 8.0).abs() < 1e-5, "{positions:?}");
        assert!((positions[0][1] - 14.0).abs() < 1e-5, "{positions:?}");
    }

    #[test]
    fn weighted_mesh_null_bone_does_not_consume_deform() {
        let data = weighted_data(
            vec![
                BoneWeight {
                    bone: None,
                    weight: 0.5,
                    x: 0.0,
                    y: 0.0,
                },
                BoneWeight {
                    bone: Some(BoneIdx(0)),
                    weight: 0.5,
                    x: 0.0,
                    y: 0.0,
                },
            ],
            true,
        );
        let mut positions = Vec::new();
        weighted_positions_with(
            &data,
            |_idx| Some(translate(0.0, 0.0)),
            &[2.0, 3.0, 4.0, 5.0],
            &mut positions,
        );
        // Reference quirk: a null bone is skipped without consuming floats, so
        // the valid influence reads the first deform pair (2, 3).
        assert!((positions[0][0] - 1.0).abs() < 1e-5, "{positions:?}");
        assert!((positions[0][1] - 1.5).abs() < 1e-5, "{positions:?}");
    }

    #[test]
    fn weighted_mesh_without_inherit_deform_ignores_deform() {
        let data = weighted_data(
            vec![BoneWeight {
                bone: Some(BoneIdx(0)),
                weight: 1.0,
                x: 1.0,
                y: 2.0,
            }],
            false,
        );
        let mut positions = Vec::new();
        weighted_positions_with(
            &data,
            |_idx| Some(translate(0.0, 0.0)),
            &[100.0, 100.0],
            &mut positions,
        );
        assert!((positions[0][0] - 1.0).abs() < 1e-5, "{positions:?}");
        assert!((positions[0][1] - 2.0).abs() < 1e-5, "{positions:?}");
    }
}
