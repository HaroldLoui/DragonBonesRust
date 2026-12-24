//! AnimationState's allow-list and reusable scratch space for target refreshes.

use rustc_hash::FxHashMap;

use crate::armature::{Bone, BoneIdx};

/// Keep ordinary unmasked states allocation-free. Scratch capacity survives a
/// clear, but must never affect membership or animation state equality.
#[derive(Debug, Clone, Default)]
pub(super) struct BoneMask(Option<Box<MaskData>>);

#[derive(Debug, Clone, Default)]
struct MaskData {
    // AnimationConfig accepts duplicate names. A non-recursive removal takes
    // out only one occurrence, whereas runtime additions are idempotent.
    names: FxHashMap<String, usize>,
    descendants: Vec<bool>,
    targets: Vec<TargetStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TargetStatus {
    Inactive,
    Missing,
    Present,
}

impl PartialEq for BoneMask {
    fn eq(&self, other: &Self) -> bool {
        self.members() == other.members()
    }
}

impl BoneMask {
    pub(super) fn from_names(names: &[String]) -> Self {
        let mut mask = Self::default();
        if !names.is_empty() {
            let data = mask.0.get_or_insert_with(Box::default);
            for name in names {
                *data.names.entry(name.clone()).or_default() += 1;
            }
        }
        mask
    }

    fn members(&self) -> Option<&FxHashMap<String, usize>> {
        self.0
            .as_ref()
            .map(|data| &data.names)
            .filter(|names| !names.is_empty())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.members().is_none()
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.members().is_none_or(|names| names.contains_key(name))
    }

    pub(super) fn add(&mut self, name: &str, recursive: bool, bones: &[Bone]) -> bool {
        let Some(root) = bones.iter().find(|bone| bone.bone_name == name) else {
            return false;
        };
        let data = self.0.get_or_insert_with(Box::default);
        let old_len = data.names.len();
        if recursive {
            data.mark_subtree(root.idx, bones);
            for (bone, &inside) in bones.iter().zip(&data.descendants) {
                if inside && !data.names.contains_key(&bone.bone_name) {
                    data.names.insert(bone.bone_name.clone(), 1);
                }
            }
        } else if !data.names.contains_key(name) {
            data.names.insert(name.to_owned(), 1);
        }
        old_len != data.names.len()
    }

    pub(super) fn remove(&mut self, name: &str, recursive: bool, bones: &[Bone]) -> bool {
        let mut changed = false;
        if let Some(data) = &mut self.0
            && let Some(count) = data.names.get_mut(name)
        {
            *count -= 1;
            if *count == 0 {
                data.names.remove(name);
                changed = true;
            }
        }
        if recursive && let Some(root) = bones.iter().find(|bone| bone.bone_name == name) {
            let data = self.0.get_or_insert_with(Box::default);
            data.mark_subtree(root.idx, bones);
            // An empty list means "all". In that case removing a subtree
            // builds its complement. Otherwise only remove listed descendants.
            let complement = data.names.is_empty();
            for (bone, &inside) in bones.iter().zip(&data.descendants) {
                if complement && !inside {
                    data.names.insert(bone.bone_name.clone(), 1);
                    changed = true;
                } else if !complement && inside && bone.idx != root.idx {
                    changed |= data.names.remove(&bone.bone_name).is_some();
                }
            }
        }
        changed
    }

    pub(super) fn clear(&mut self) -> bool {
        if let Some(data) = &mut self.0
            && !data.names.is_empty()
        {
            data.names.clear();
            return true;
        }
        false
    }

    pub(super) fn target_scratch(&mut self) -> &mut Vec<TargetStatus> {
        &mut self.0.get_or_insert_with(Box::default).targets
    }
}

impl MaskData {
    fn mark_subtree(&mut self, root: BoneIdx, bones: &[Bone]) {
        self.descendants.resize(bones.len(), false);
        for (i, bone) in bones.iter().enumerate() {
            // Assembled armatures are parent-first, so marking a subtree
            // needs one forward pass. The public API also accepts hand-built
            // slices. Follow their indices with a bound for malformed cycles.
            self.descendants[i] =
                if bone.idx.index() != i || bone.parent.is_some_and(|p| p.index() >= i) {
                    std::iter::successors(Some(bone.idx), |idx| bones.get(idx.index())?.parent)
                        .take(bones.len() + 1)
                        .any(|idx| idx == root)
                } else {
                    bone.idx == root || bone.parent.is_some_and(|p| self.descendants[p.index()])
                };
        }
    }
}
