use dragonbones_core::model::{ArmatureData, BoneData, ConstraintData};

// Direct model of the original cyclic scan, independent of the ready queue.
fn scan_order(data: &ArmatureData) -> Vec<String> {
    let names = &data.sorted_bones;
    let mut out = vec![];
    for _ in 0..=names.len() {
        let previous = out.len();
        for name in names {
            if out.contains(name) {
                continue;
            }
            if data
                .constraints
                .values()
                .any(|c| c.root == *name && !out.contains(&c.target))
            {
                continue;
            }
            if data.bones[name]
                .parent
                .as_ref()
                .is_some_and(|parent| !out.contains(parent))
            {
                continue;
            }
            out.push(name.clone());
        }
        if previous == out.len() {
            break;
        }
    }
    out
}

#[test]
fn dependencies_behind_the_cursor_wait_for_the_next_pass() {
    let mut data = ArmatureData::default();
    for (name, parent) in [
        ("leaf", Some("child")),
        ("child", Some("root")),
        ("root", None),
        ("target", None),
        ("sibling", Some("root")),
        ("a", Some("b")),
        ("b", Some("a")),
        ("orphan", Some("missing")),
        ("blocked", None),
    ] {
        data.add_bone(BoneData {
            name: name.into(),
            parent: parent.map(str::to_owned),
            ..Default::default()
        });
    }
    for (root, target) in [("child", "target"), ("blocked", "missing")] {
        data.add_constraint(ConstraintData {
            name: root.into(),
            root: root.into(),
            target: target.into(),
            ..Default::default()
        });
    }
    data.sort_bones();
    assert_eq!(
        data.sorted_bones,
        ["root", "target", "sibling", "child", "leaf"]
    );
    data.sort_bones();
    assert_eq!(
        data.sorted_bones,
        ["root", "target", "sibling", "child", "leaf"]
    );
}

#[test]
fn dependency_queue_matches_cyclic_scan_for_shuffled_bones_and_constraints() {
    let mut seed = 22_u64;
    let mut sample = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 32) as usize % n
    };
    for case in 0..4096 {
        let n = 1 + sample(50);
        let mut data = ArmatureData::default();
        let mut order = (0..n).collect::<Vec<_>>();
        for i in 1..n {
            order.swap(i, sample(i + 1));
        }
        for i in order {
            let parent = if case % 10 == 0 {
                Some(sample(n + 2).to_string())
            } else if i > 0 && sample(5) > 0 {
                Some(sample(i).to_string())
            } else {
                None
            };
            data.add_bone(BoneData {
                name: i.to_string(),
                parent,
                ..Default::default()
            });
        }
        for i in 0..sample(n) {
            let root = sample(n);
            let target = if case % 4 == 0 {
                sample(n + 2)
            } else if root > 0 {
                sample(root)
            } else {
                continue;
            };
            data.add_constraint(ConstraintData {
                name: i.to_string(),
                root: root.to_string(),
                target: target.to_string(),
                ..Default::default()
            });
        }
        let expected = scan_order(&data);
        data.sort_bones();
        assert_eq!(expected, data.sorted_bones, "case {case}");
    }
}

#[test]
fn build_resolves_parents_after_reordering_and_ignores_duplicate_entries() {
    use dragonbones_core::armature::NullArmatureProxy;
    use dragonbones_core::factory::BaseFactory;
    use serde_json::json;
    use std::sync::Arc;

    let input = json!({
        "version":"5.5","frameRate":24,"name":"fixture",
        "armature":[{
            "name":"rig", "type":"Armature",
            "bone":[{"name":"leaf","parent":"middle"},{"name":"middle","parent":"root"},{"name":"root"}],
            "slot":[{"name":"first","parent":"leaf"},{"name":"second","parent":"middle"}],
            "skin":[{"name":"default","slot":[]}]
        }]
    });
    let mut f = BaseFactory::new();
    f.parse_dragon_bones_data(&input, "fixture").unwrap();
    let data = Arc::get_mut(f.data_map.get_mut("fixture").unwrap()).unwrap();
    let model = &mut data.armatures["rig"];
    assert_eq!(model.sorted_bones, ["root", "middle", "leaf"]);
    model.sorted_bones.insert(1, "root".to_owned());
    model.sorted_slots = vec![
        "second".into(),
        "missing".into(),
        "second".into(),
        "first".into(),
    ];
    let id = f
        .build_armature("rig", "fixture", "", "", Box::new(NullArmatureProxy::new()))
        .unwrap();
    let arm = f.armature(id);
    assert_eq!(arm.bones.len(), 3);
    assert_eq!(arm.bones[2].parent, arm.get_bone("middle"));
    assert_eq!(arm.slots.len(), 2);
    assert_eq!(arm.slots[0].slot_name, "second");
    assert_eq!(arm.slots[1].slot_name, "first");
    assert_eq!(arm.slots[0].parent, arm.get_bone("middle").unwrap());
    assert_eq!(arm.slots[1].parent, arm.get_bone("leaf").unwrap());
}
