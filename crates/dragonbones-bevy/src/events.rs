//! DragonBones animation events forwarded into Bevy messages.
//!
//! Core dispatches every [`EventObject`] (start / complete / loopComplete /
//! frameEvent / soundEvent / fadeIn* / …) through the armature proxy
//! (`ArmatureProxy::dispatch_db_event` in `BaseFactory::dispatch_events`). The
//! adapter installs [`BevyArmatureProxy`], which keeps the reference listener
//! behaviour and additionally records the event in a shared queue; a Bevy system
//! drains that queue into [`DragonBonesEvent`] messages in `Update`.
//!
//! Consumers read them like any other Bevy message:
//!
//! ```rust,no_run
//! use bevy::prelude::*;
//! use dragonbones_bevy::prelude::*;
//!
//! fn on_events(mut events: MessageReader<DragonBonesEvent>) {
//!     for event in events.read() {
//!         info!("{} fired for armature {:?}", event.event_type(), event.armature);
//!     }
//! }
//! ```
//!
//! The queue is a non-send resource (`Rc<RefCell<…>>`): the core factory lives in
//! a non-send Bevy resource anyway, so the proxies and the draining system can
//! share the queue without any locking.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::DragonBonesStateId;

use bevy::prelude::*;
use dragonbones_core::armature::{ArmatureIdx, ArmatureProxy, NullArmatureProxy};
use dragonbones_core::event::{DbEventListener, EventDispatcher, EventObject, ListenerId};

/// One DragonBones animation event, mirrored into Bevy as a [`Message`].
#[derive(Message, Debug, Clone, PartialEq)]
pub struct DragonBonesEvent {
    /// The emitting entity, which can be a nested armature.
    pub entity: Entity,
    /// Outermost armature entity, suitable for finding the game character.
    pub root_entity: Entity,
    /// Clip at emission. The event name remains in `event.name`.
    pub animation: Option<Arc<str>>,
    /// The playback that emitted the event. A completed fade may have
    /// already retired this identity when the event is read.
    pub state_id: Option<DragonBonesStateId>,
    /// Armature instance that emitted the event (core arena index; matches
    /// [`crate::DragonBonesInstance::armature`]).
    pub armature: ArmatureIdx,
    /// Full core event: `event_type`, `time`, `name`, bone/slot names, action
    /// data and user data.
    pub event: EventObject,
}

impl DragonBonesEvent {
    /// Shorthand for the core event type string (`"start"`, `"complete"`,
    /// `"frameEvent"`, …). Compare against [`EventObject`] constants.
    #[must_use]
    pub fn event_type(&self) -> &str {
        &self.event.event_type
    }
}

#[derive(Clone, Copy)]
struct Owner {
    entity: Entity,
    root_entity: Entity,
    instance: u64,
}

#[derive(Default)]
struct Queue {
    events: Vec<DragonBonesEvent>,
    owners: bevy::platform::collections::HashMap<ArmatureIdx, Owner>,
    next_instance: u64,
}

/// Record the full Bevy entity generations at proxy dispatch. Looking them up
/// when the queue drains would alias a new build after Core index reuse.
#[derive(Default, Clone)]
pub(crate) struct DragonBonesEventQueue(Rc<RefCell<Queue>>);

impl DragonBonesEventQueue {
    pub(crate) fn bind(&self, id: ArmatureIdx, entity: Entity, root_entity: Entity) -> u64 {
        let mut queue = self.0.borrow_mut();
        let instance = queue.next_instance;
        queue.next_instance = instance
            .checked_add(1)
            .expect("armature build id exhausted");
        queue.owners.insert(
            id,
            Owner {
                entity,
                root_entity,
                instance,
            },
        );
        instance
    }

    pub(crate) fn unbind(&self, id: ArmatureIdx) {
        self.0.borrow_mut().owners.remove(&id);
    }

    fn push(&self, armature: ArmatureIdx, event: &EventObject) {
        let mut queue = self.0.borrow_mut();
        // A child removed independently can still be alive in Core.
        let Some(owner) = queue.owners.get(&armature).copied() else {
            return;
        };
        queue.events.push(DragonBonesEvent {
            entity: owner.entity,
            root_entity: owner.root_entity,
            state_id: event.state_id.map(|state| DragonBonesStateId {
                instance: owner.instance,
                state,
            }),
            animation: event.animation_name.clone(),
            armature,
            event: event.clone(),
        });
    }
}

/// Armature proxy that records events in [`DragonBonesEventQueue`].
///
/// Listener registration/removal is delegated to [`NullArmatureProxy`], so the
/// reference `addDBEventListener` semantics stay available even when the Bevy
/// message path is not used.
pub(crate) struct BevyArmatureProxy {
    inner: NullArmatureProxy,
    queue: DragonBonesEventQueue,
}

impl BevyArmatureProxy {
    pub(crate) fn new(queue: DragonBonesEventQueue) -> Self {
        Self {
            inner: NullArmatureProxy::new(),
            queue,
        }
    }
}

impl EventDispatcher for BevyArmatureProxy {
    fn add_db_event_listener(&mut self, ty: &str, listener: DbEventListener) -> ListenerId {
        self.inner.add_db_event_listener(ty, listener)
    }

    fn remove_db_event_listener(&mut self, id: ListenerId) {
        self.inner.remove_db_event_listener(id);
    }

    /// The Bevy bridge is a permanent listener for every event type.
    ///
    /// Core gates event *creation/buffering* on this method (`action.rs`,
    /// `animation_state.rs`, `armature.rs` all call
    /// `proxy.has_db_event_listener(type)` before buffering), so returning the
    /// inner listener state would suppress events that no plain listener asked
    /// for. The adapter forwards every event into Bevy messages, hence the
    /// unconditional `true`.
    fn has_db_event_listener(&mut self, _ty: &str) -> bool {
        true
    }

    fn dispatch_db_event(&mut self, ty: &str, event: &EventObject) {
        self.inner.dispatch_db_event(ty, event);
        // `EventObject.armature` is set by core before dispatch; fall back to the
        // armature recorded by `db_init` for defensive completeness.
        if let Some(armature) = event.armature.or(self.inner.armature) {
            self.queue.push(armature, event);
        }
    }
}

impl ArmatureProxy for BevyArmatureProxy {
    fn db_init(&mut self, armature: ArmatureIdx) {
        self.inner.db_init(armature);
    }

    fn db_clear(&mut self) {
        self.inner.db_clear();
    }

    fn db_update(&mut self) {
        self.inner.db_update();
    }

    fn dispose(&mut self, dispose_proxy: bool) {
        self.inner.dispose(dispose_proxy);
    }
}

/// Drains queued core events into [`DragonBonesEvent`] messages.
///
/// Runs after [`crate::DragonBonesSystems::Advance`]'s advance step, so events
/// produced by this frame's animation update are readable in the same frame.
pub(crate) fn forward_dragonbones_events(
    queue: NonSend<DragonBonesEventQueue>,
    mut writer: MessageWriter<DragonBonesEvent>,
) {
    for event in queue.0.borrow_mut().events.drain(..) {
        writer.write(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_records_dispatched_events() {
        let queue = DragonBonesEventQueue::default();
        let mut proxy = BevyArmatureProxy::new(queue.clone());
        proxy.db_init(ArmatureIdx(0));
        let first = Entity::from_raw_u32(1).unwrap();
        let next = Entity::from_raw_u32(2).unwrap();
        queue.bind(ArmatureIdx(0), first, first);
        let event = EventObject {
            event_type: "start".to_owned(),
            armature: Some(ArmatureIdx(0)),
            ..EventObject::default()
        };
        proxy.dispatch_db_event("start", &event);
        queue.unbind(ArmatureIdx(0));
        queue.bind(ArmatureIdx(0), next, next);
        let events = &queue.0.borrow().events;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type(), "start");
        assert_eq!(events[0].entity, first);
        assert_eq!(events[0].root_entity, first);
        assert!(events[0].state_id.is_none());
    }
}
