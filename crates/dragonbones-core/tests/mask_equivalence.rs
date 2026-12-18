use dragonbones_core::animation::AnimationState;
use dragonbones_core::armature::{Bone, BoneIdx};

#[test]
fn mask_membership_matches_parent_walks() {
    let mut seed = 93u64;
    let mut draw = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as usize % n
    };
    for _ in 0..128 {
        let n = 3 + draw(60);
        let bones = (0..n)
            .map(|i| Bone {
                idx: BoneIdx(i as u32),
                bone_name: format!("b{i}"),
                parent: if i > 0 && draw(7) > 0 {
                    Some(BoneIdx(draw(i) as u32))
                } else {
                    None
                },
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let mut state = AnimationState::default();
        let mut reference = vec![];
        for _ in 0..128 {
            let index = draw(n);
            let root = &bones[index];
            let recursive = draw(2) > 0;
            match draw(10) {
                0 => {
                    reference.clear();
                    state.remove_all_bone_mask();
                }
                1..=5 => {
                    if !reference.contains(&root.idx) {
                        reference.push(root.idx);
                    }
                    if recursive {
                        for b in &bones {
                            if !reference.contains(&b.idx) && root.contains(&bones, b.idx) {
                                reference.push(b.idx);
                            }
                        }
                    }
                    state.add_bone_mask(&root.bone_name, recursive, &bones);
                }
                _ => {
                    reference.retain(|&b| b != root.idx);
                    if recursive {
                        if reference.is_empty() {
                            reference.extend(
                                bones
                                    .iter()
                                    .filter(|b| b.idx != root.idx && !root.contains(&bones, b.idx))
                                    .map(|b| b.idx),
                            );
                        } else {
                            reference.retain(|&b| !root.contains(&bones, b));
                        }
                    }
                    state.remove_bone_mask(&root.bone_name, recursive, &bones);
                }
            }
            for b in &bones {
                assert_eq!(
                    state.contains_bone_mask(&b.bone_name),
                    reference.is_empty() || reference.contains(&b.idx)
                );
            }
            assert_eq!(state.contains_bone_mask("unknown"), reference.is_empty());
        }
    }
}

fn unordered_bones() -> [Bone; 4] {
    // Index order differs from the hierarchy: arm -> elbow -> hand.
    let mut idx = 0;
    [
        ("hand", Some(1)),
        ("elbow", Some(3)),
        ("leg", None),
        ("arm", None),
    ]
    .map(|(name, parent)| {
        let bone = Bone {
            idx: BoneIdx(idx),
            bone_name: name.into(),
            parent: parent.map(BoneIdx),
            ..Bone::default()
        };
        idx += 1;
        bone
    })
}

#[test]
fn recursive_masks_on_hand_built_slices_follow_parent_indices() {
    let bones = unordered_bones();
    let mut state = AnimationState::default();
    state.add_bone_mask("missing", true, &bones);
    assert!(state.contains_bone_mask("unknown"));
    state.add_bone_mask("arm", true, &bones);
    assert!(state.contains_bone_mask("hand"));
    assert!(!state.contains_bone_mask("leg"));
    state.remove_all_bone_mask();
    state.remove_bone_mask("elbow", true, &bones);
    assert!(state.contains_bone_mask("arm"));
    assert!(state.contains_bone_mask("leg"));
    assert!(!state.contains_bone_mask("elbow"));
    assert!(!state.contains_bone_mask("hand"));
}

#[test]
fn config_duplicates_are_counted_but_runtime_additions_are_idempotent() {
    use dragonbones_core::armature::ArmatureIdx;
    use dragonbones_core::model::{AnimationConfig, AnimationData};

    let bones = unordered_bones();
    let mut state = AnimationState::default();
    let config = AnimationConfig {
        bone_mask: ["arm", "arm", "hand", "hand", "missing"]
            .map(str::to_owned)
            .into(),
        ..Default::default()
    };
    state.init(ArmatureIdx(0), &AnimationData::default(), &config);
    state.add_bone_mask("arm", true, &bones);
    state.add_bone_mask("arm", false, &bones);
    state.remove_bone_mask("arm", true, &bones);
    // One root occurrence remains, but every copy of a descendant is gone.
    assert!(state.contains_bone_mask("arm"));
    assert!(!state.contains_bone_mask("elbow"));
    assert!(!state.contains_bone_mask("hand"));
    state.remove_bone_mask("arm", false, &bones);
    assert!(!state.contains_bone_mask("arm"));
    assert!(state.contains_bone_mask("missing"));
    state.remove_bone_mask("missing", false, &bones);
    assert!(state.contains_bone_mask("unknown"));
}
