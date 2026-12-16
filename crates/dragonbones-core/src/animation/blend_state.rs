//! Deterministic target weight allocation (`AnimationState.ts:1528-1601`).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlendStateKind {
    BoneTransform,
    BoneAlpha,
    Surface,
    SlotDeform,
    SlotAlpha,
    SlotZIndex,
}

/// Lookup identity only. It is never used to determine update order.
///
/// The runtime interns each (kind, name) once when building its timeline axes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BlendStateKey {
    pub kind: BlendStateKind,
    pub target_name: std::sync::Arc<str>,
}

/// Public name-keyed blend states for callers maintaining their own mapping.
pub type BlendStates = rustc_hash::FxHashMap<BlendStateKey, BlendState>;

/// Append-only while any timelines are alive. Playback can use IndexMap's
/// dense indices as entries never move on insertion or per-frame reset.
/// Animation::on_clear drops every state before clearing the table.
pub(crate) type BlendTable =
    indexmap::IndexMap<BlendStateKey, BlendState, rustc_hash::FxBuildHasher>;

/// Same hash as BlendStateKey, without allocating an Arc on a lookup hit.
#[derive(Hash)]
struct BlendLookup<'a> {
    kind: BlendStateKind,
    target_name: &'a str,
}

impl indexmap::Equivalent<BlendStateKey> for BlendLookup<'_> {
    fn equivalent(&self, key: &BlendStateKey) -> bool {
        self.kind == key.kind && self.target_name == key.target_name.as_ref()
    }
}

pub(crate) fn bind_blend(
    states: &mut BlendTable,
    kind: BlendStateKind,
    target_name: &str,
) -> usize {
    if let Some(index) = states.get_index_of(&BlendLookup { kind, target_name }) {
        return index;
    }
    let key = BlendStateKey {
        kind,
        target_name: target_name.into(),
    };
    states.insert_full(key, BlendState::default()).0
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlendState {
    pub dirty: u32,
    pub layer: i32,
    pub left_weight: f64,
    pub layer_weight: f64,
    pub blend_weight: f64,
}

impl Default for BlendState {
    fn default() -> Self {
        Self {
            dirty: 0,
            layer: 0,
            left_weight: 0.0,
            layer_weight: 0.0,
            blend_weight: 0.0,
        }
    }
}

impl BlendState {
    /// Allocates a state weight in the same target/layer traversal order as TS.
    pub fn update(&mut self, animation_layer: i32, mut animation_weight: f64) -> bool {
        if self.dirty > 0 {
            if self.left_weight > 0.0 {
                if self.layer != animation_layer {
                    if self.layer_weight >= self.left_weight {
                        self.dirty += 1;
                        self.layer = animation_layer;
                        self.left_weight = 0.0;
                        self.blend_weight = 0.0;
                        return false;
                    }

                    self.layer = animation_layer;
                    self.left_weight -= self.layer_weight;
                    self.layer_weight = 0.0;
                }

                animation_weight *= self.left_weight;
                self.dirty += 1;
                self.blend_weight = animation_weight;
                self.layer_weight += self.blend_weight;
                return true;
            }
            return false;
        }

        self.dirty += 1;
        self.layer = animation_layer;
        self.left_weight = 1.0;
        self.blend_weight = animation_weight;
        self.layer_weight = animation_weight;
        true
    }

    pub fn reset(&mut self) {
        self.dirty = 0;
        self.layer = 0;
        self.left_weight = 0.0;
        self.layer_weight = 0.0;
        self.blend_weight = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::{BlendState, BlendStateKey, BlendStateKind, BlendStates, BlendTable, bind_blend};

    #[test]
    fn binding_keeps_indices_across_growth_and_weight_resets() {
        let mut table = BlendTable::default();
        let transform = bind_blend(&mut table, BlendStateKind::BoneTransform, "root");
        let alpha = bind_blend(&mut table, BlendStateKind::BoneAlpha, "root");
        assert_ne!(transform, alpha);
        assert!(table[transform].update(1, 0.5));
        for index in 0..256 {
            bind_blend(
                &mut table,
                BlendStateKind::SlotDeform,
                &format!("slot_{index}"),
            );
        }
        assert_eq!(
            bind_blend(&mut table, BlendStateKind::BoneTransform, "root"),
            transform
        );
        assert_eq!(table[transform].blend_weight, 0.5);
        assert_eq!(table[alpha].dirty, 0);
        for state in table.values_mut() {
            state.reset();
        }
        assert_eq!(
            bind_blend(&mut table, BlendStateKind::BoneAlpha, "root"),
            alpha
        );
        assert_eq!(table[transform].dirty, 0);
        assert_eq!(table.len(), 258);
    }

    #[test]
    fn first_writer_gets_full_budget_and_same_layer_accumulates() {
        let mut blend = BlendState::default();

        assert!(blend.update(0, 0.4));
        assert_eq!(blend.dirty, 1);
        assert_eq!(blend.left_weight, 1.0);
        assert_eq!(blend.blend_weight, 0.4);
        assert_eq!(blend.layer_weight, 0.4);

        assert!(blend.update(0, 0.3));
        assert_eq!(blend.blend_weight, 0.3);
        assert_eq!(blend.layer_weight, 0.7);
    }

    #[test]
    fn higher_layer_consumes_remaining_weight_then_blocks_lower_layers() {
        let mut blend = BlendState::default();
        assert!(blend.update(0, 0.6));
        assert!(blend.update(1, 0.8));
        assert_eq!(blend.left_weight, 0.4);
        assert!((blend.layer_weight - 0.32).abs() < 1e-12);
        assert!((blend.blend_weight - 0.32).abs() < 1e-12);

        assert!(blend.update(2, 0.5));
        assert_eq!(blend.layer, 2);
        assert!((blend.left_weight - 0.08).abs() < 1e-12);
        assert!((blend.blend_weight - 0.04).abs() < 1e-12);
        assert!((blend.layer_weight - 0.04).abs() < 1e-12);
    }

    #[test]
    fn exhausted_lower_layer_budget_is_blocked() {
        let mut blend = BlendState::default();
        assert!(blend.update(0, 1.0));

        assert!(!blend.update(1, 0.8));
        assert_eq!(blend.layer, 1);
        assert_eq!(blend.left_weight, 0.0);
        assert_eq!(blend.blend_weight, 0.0);
        assert!(!blend.update(2, 0.5));
    }

    #[test]
    fn reset_restores_first_writer_state() {
        let mut blend = BlendState::default();
        assert!(blend.update(4, 0.75));
        blend.reset();
        assert_eq!(blend, BlendState::default());
    }

    #[test]
    fn same_target_name_with_different_kind_uses_distinct_budget_entries() {
        let transform = BlendStateKey {
            kind: BlendStateKind::BoneTransform,
            target_name: "root".into(),
        };
        let alpha = BlendStateKey {
            kind: BlendStateKind::BoneAlpha,
            target_name: "root".into(),
        };
        let z_index = BlendStateKey {
            kind: BlendStateKind::SlotZIndex,
            target_name: "root".into(),
        };
        assert_ne!(transform, alpha);
        assert_ne!(alpha, z_index);

        let mut states = BlendStates::default();
        states.entry(transform.clone()).or_default().update(0, 0.4);
        states.entry(alpha.clone()).or_default().update(1, 0.8);
        states.entry(z_index.clone()).or_default().update(2, 0.2);

        assert_eq!(states.len(), 3);
        assert!((states[&transform].layer_weight - 0.4).abs() < 1e-12);
        assert!((states[&alpha].layer_weight - 0.8).abs() < 1e-12);
        assert!((states[&z_index].layer_weight - 0.2).abs() < 1e-12);
    }
}
