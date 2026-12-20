//! Firework rocket boosting: simulating the boost client-side and using
//! rockets from the inventory.

use azalea::{
    Vec3,
    client_inventory::{
        ContainerClickEvent, LastSentSelectedHotbarSlot, SetSelectedHotbarSlotEvent,
    },
    core::entity_id::MinecraftEntityId,
    ecs::prelude::*,
    entity::{
        HasClientLoaded, LocalEntity, LookDirection, Physics,
        inventory::Inventory,
        metadata::{AttachedToTarget, FallFlying, FireworkRocket},
        view_vector,
    },
    interact::{BlockStatePredictionHandler, SwingArmEvent},
    inventory::operations::SwapClick,
    packet::game::SendGamePacketEvent,
    protocol::packets::game::{ServerboundUseItem, s_interact::InteractionHand},
};

use crate::inventory::{RocketInventory, RocketLocation};

pub fn is_attached_to(attached: &AttachedToTarget, id: MinecraftEntityId) -> bool {
    attached.0.0 == Some(id.0 as u32)
}

/// The velocity after one tick of being pushed by a rocket
/// (`FireworkRocketEntity.tick` in vanilla).
pub fn boosted_velocity(velocity: Vec3, look: Vec3) -> Vec3 {
    let push = |l: f64, v: f64| l * 0.1 + (l * 1.5 - v) * 0.5;
    velocity
        + Vec3::new(
            push(look.x, velocity.x),
            push(look.y, velocity.y),
            push(look.z, velocity.z),
        )
}

/// Azalea doesn't tick firework entities, so the boost they give to the player
/// they're attached to has to be applied here. In vanilla this also happens
/// client-side, since the client is in charge of its own movement.
#[allow(clippy::type_complexity)]
pub fn apply_firework_boost(
    fireworks: Query<&AttachedToTarget, With<FireworkRocket>>,
    mut players: Query<
        (
            &MinecraftEntityId,
            &FallFlying,
            &LookDirection,
            &mut Physics,
        ),
        (With<LocalEntity>, With<HasClientLoaded>),
    >,
) {
    if fireworks.is_empty() {
        return;
    }
    for (&id, fall_flying, look, mut physics) in &mut players {
        if !**fall_flying {
            continue;
        }
        let look = view_vector(*look);
        for _ in fireworks.iter().filter(|a| is_attached_to(a, id)) {
            physics.velocity = boosted_velocity(physics.velocity, look);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FireResult {
    Fired,
    /// Moving or selecting rockets, try again next tick.
    Preparing,
    NoRockets,
}

/// Everything needed to right-click a rocket.
pub struct RocketUser<'a> {
    pub entity: Entity,
    pub inventory: &'a Inventory,
    pub last_sent_slot: Option<&'a LastSentSelectedHotbarSlot>,
    pub prediction: &'a mut BlockStatePredictionHandler,
    pub look: LookDirection,
}

impl RocketUser<'_> {
    pub fn fire(
        &mut self,
        commands: &mut Commands,
        rockets: RocketInventory,
        rocket_hotbar_slot: u8,
    ) -> FireResult {
        match rockets.best {
            None => FireResult::NoRockets,
            Some(RocketLocation::Offhand) => {
                self.use_item(commands, InteractionHand::OffHand);
                FireResult::Fired
            }
            Some(RocketLocation::Hotbar(slot)) => {
                if self.inventory.selected_hotbar_slot != slot {
                    commands.trigger(SetSelectedHotbarSlotEvent {
                        entity: self.entity,
                        slot,
                    });
                    return FireResult::Preparing;
                }
                // the server has to know we switched slots before we use the item
                if self.last_sent_slot.is_none_or(|s| s.slot != slot) {
                    return FireResult::Preparing;
                }
                self.use_item(commands, InteractionHand::MainHand);
                commands.trigger(SwingArmEvent {
                    entity: self.entity,
                });
                FireResult::Fired
            }
            Some(RocketLocation::MainInventory(source_slot)) => {
                if self.inventory.id != 0 || self.inventory.carried.is_present() {
                    // a container is open, so the player inventory can't be clicked
                    return FireResult::NoRockets;
                }
                commands.trigger(ContainerClickEvent {
                    entity: self.entity,
                    window_id: 0,
                    operation: SwapClick {
                        source_slot,
                        target_slot: rocket_hotbar_slot.min(8),
                    }
                    .into(),
                });
                FireResult::Preparing
            }
        }
    }

    // sent directly rather than with StartUseItemEvent so that a block in
    // reach doesn't turn this into placing the rocket on the block
    fn use_item(&mut self, commands: &mut Commands, hand: InteractionHand) {
        let seq = self.prediction.start_predicting();
        commands.trigger(SendGamePacketEvent::new(
            self.entity,
            ServerboundUseItem {
                hand,
                seq,
                x_rot: self.look.x_rot(),
                y_rot: self.look.y_rot(),
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boost_converges_to_rocket_speed() {
        let look = Vec3::new(0., 0., 1.);
        let mut v = Vec3::ZERO;
        for _ in 0..20 {
            v = boosted_velocity(v, look);
        }
        assert!((v.z - 1.7).abs() < 1e-3, "{v:?}");
        assert!(v.x.abs() < 1e-9 && v.y.abs() < 1e-9);
    }
}
