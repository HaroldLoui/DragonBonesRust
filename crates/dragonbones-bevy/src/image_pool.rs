//! Only the adapter's fixed-index, uniformly tinted image quad can enter the pool.
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use std::collections::HashMap;

use crate::material::ATTRIBUTE_COLOR_OFFSET;

pub(crate) struct ImageQuad {
    pub positions: [[f32; 3]; 4],
    pub uvs: [[f32; 2]; 4],
}

impl ImageQuad {
    pub fn into_mesh(self) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions.to_vec());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs.to_vec());
        mesh.insert_indices(Indices::U32(vec![0, 1, 2, 0, 2, 3]));
        mesh
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ImageKey {
    image: AssetId<Image>,
    positions: [[u32; 3]; 4],
    uvs: [[u32; 2]; 4],
    tint: [u32; 4],
    color_offset: [u32; 4],
}

struct Entry {
    key: ImageKey,
    slots: usize,
}

#[derive(Resource, Default)]
pub(crate) struct ImageMeshPool {
    handles: HashMap<ImageKey, Handle<Mesh>>,
    entries: HashMap<AssetId<Mesh>, Entry>,
}

impl ImageMeshPool {
    pub fn acquire(
        &mut self,
        meshes: &mut Assets<Mesh>,
        image: AssetId<Image>,
        quad: ImageQuad,
        color: Color,
        color_offset: Vec4,
    ) -> Handle<Mesh> {
        let tint = color.to_linear().to_f32_array();
        let offset = color_offset.to_array();
        let key = ImageKey {
            image,
            positions: quad.positions.map(|p| p.map(f32::to_bits)),
            uvs: quad.uvs.map(|uv| uv.map(f32::to_bits)),
            tint: tint.map(f32::to_bits),
            color_offset: offset.map(f32::to_bits),
        };
        if let Some(handle) = self.handles.get(&key) {
            if meshes.contains(handle) {
                self.entries
                    .get_mut(&handle.id())
                    .expect("registered image")
                    .slots += 1;
                return handle.clone();
            }
            // An external removal can precede setup. The old slots will each
            // rebuild privately and must never evict the replacement entry.
            self.entries.remove(&handle.id());
        }
        let mut mesh = quad.into_mesh();
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![tint; 4]);
        mesh.insert_attribute(ATTRIBUTE_COLOR_OFFSET, vec![offset; 4]);
        let handle = meshes.add(mesh);
        self.handles.insert(key.clone(), handle.clone());
        self.entries.insert(handle.id(), Entry { key, slots: 1 });
        handle
    }

    /// Remove the last writer from both indices before allowing an in-place write.
    /// A shared writer keeps its claim until its replacement has been installed.
    pub fn try_make_private(&mut self, id: AssetId<Mesh>) -> bool {
        let std::collections::hash_map::Entry::Occupied(entry) = self.entries.entry(id) else {
            return true;
        };
        if entry.get().slots > 1 {
            return false;
        }
        self.handles.remove(&entry.remove().key);
        true
    }

    pub fn release(&mut self, id: AssetId<Mesh>, meshes: &mut Assets<Mesh>) {
        if self.try_make_private(id) {
            meshes.remove(id);
        } else {
            self.entries.get_mut(&id).expect("shared image").slots -= 1;
        }
    }
}
