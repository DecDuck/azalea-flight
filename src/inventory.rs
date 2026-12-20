//! Reading elytra and rocket state out of the player's inventory.

use azalea::{
    entity::inventory::Inventory,
    registry::{
        builtin::ItemKind,
        item::{
            ItemStack,
            components::{Damage, EquipmentSlot, Fireworks, Glider, MaxDamage, Unbreakable},
        },
    },
};

/// Player menu index of the first main-inventory (non-hotbar) slot.
const MAIN_INVENTORY_START: u16 = 9;
/// Offset of the hotbar inside `Player::inventory`.
const HOTBAR_OFFSET: usize = 27;

/// The state of the glider in the chest slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElytraStatus {
    /// Nothing that can glide is equipped.
    Missing,
    /// The glider can't be used anymore (vanilla refuses to glide with an
    /// item whose next damage would break it).
    Broken,
    /// Usable, with this many durability points left. `None` means it's
    /// unbreakable.
    Usable { remaining: Option<i32> },
}

impl ElytraStatus {
    pub fn of(inventory: &Inventory) -> Self {
        let Some(stack) = inventory.get_equipment(EquipmentSlot::Chest) else {
            return Self::Missing;
        };
        if stack.get_component::<Glider>().is_none() {
            return Self::Missing;
        }
        match remaining_durability(stack) {
            Some(remaining) if remaining <= 0 => Self::Broken,
            remaining => Self::Usable { remaining },
        }
    }

    pub fn is_usable(self) -> bool {
        matches!(self, Self::Usable { .. })
    }

    /// Whether the elytra is below the given durability threshold (or
    /// unusable).
    pub fn is_low(self, threshold: i32) -> bool {
        match self {
            Self::Usable { remaining: None } => false,
            Self::Usable {
                remaining: Some(remaining),
            } => remaining < threshold,
            _ => true,
        }
    }
}

/// Number of uses left before the item stops working, or `None` if it can't
/// be damaged.
fn remaining_durability(stack: &ItemStack) -> Option<i32> {
    if stack.get_component::<Unbreakable>().is_some() {
        return None;
    }
    let max = stack.get_component::<MaxDamage>()?.amount;
    let damage = stack.get_component::<Damage>().map_or(0, |d| d.amount);
    // ItemStack.nextDamageWillBreak: unusable once damage >= max - 1
    Some(max - 1 - damage)
}

/// Where a usable rocket can be found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RocketLocation {
    Offhand,
    /// Hotbar slot index, 0-8.
    Hotbar(u8),
    /// Index into the player menu (9-35).
    MainInventory(u16),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RocketInventory {
    pub count: u32,
    pub best: Option<RocketLocation>,
}

impl RocketInventory {
    /// Find usable rockets, preferring the offhand, then the selected hotbar
    /// slot, then the rest of the hotbar, then the main inventory.
    pub fn scan(inventory: &Inventory, allow_explosive: bool) -> Self {
        let player = inventory.inventory_menu.as_player();
        let usable = |stack: &ItemStack| is_usable_rocket(stack, allow_explosive);

        let mut result = Self::default();
        let mut consider = |stack: &ItemStack, location: RocketLocation| {
            if usable(stack) {
                result.count += stack.count().max(0) as u32;
                result.best.get_or_insert(location);
            }
        };

        consider(&player.offhand, RocketLocation::Offhand);
        let selected = inventory.selected_hotbar_slot;
        if let Some(stack) = player.inventory.get(HOTBAR_OFFSET + selected as usize) {
            consider(stack, RocketLocation::Hotbar(selected));
        }
        for slot in (0..9u8).filter(|&s| s != selected) {
            consider(
                &player.inventory[HOTBAR_OFFSET + slot as usize],
                RocketLocation::Hotbar(slot),
            );
        }
        for (i, stack) in player.inventory[..HOTBAR_OFFSET].iter().enumerate() {
            consider(
                stack,
                RocketLocation::MainInventory(MAIN_INVENTORY_START + i as u16),
            );
        }
        result
    }
}

pub fn is_usable_rocket(stack: &ItemStack, allow_explosive: bool) -> bool {
    stack.kind() == ItemKind::FireworkRocket
        && stack.count() > 0
        && (allow_explosive
            || stack
                .get_component::<Fireworks>()
                .is_none_or(|f| f.explosions.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elytra_durability() {
        let fresh = ItemStack::from(ItemKind::Elytra);
        assert_eq!(remaining_durability(&fresh), Some(431));

        let worn = ItemStack::from(ItemKind::Elytra).with_component(Damage { amount: 431 });
        assert_eq!(remaining_durability(&worn), Some(0));
    }

    #[test]
    fn rocket_detection() {
        let rockets = ItemStack::from((ItemKind::FireworkRocket, 16));
        assert!(is_usable_rocket(&rockets, false));
        assert!(!is_usable_rocket(&ItemStack::from(ItemKind::Stone), true));
    }

    #[test]
    fn finds_rockets_and_elytra() {
        let mut inventory = Inventory::default();
        let player = inventory.inventory_menu.as_player_mut();
        player.armor[1] = ItemStack::from(ItemKind::Elytra);
        player.inventory[3] = ItemStack::from((ItemKind::FireworkRocket, 10));
        player.inventory[HOTBAR_OFFSET + 4] = ItemStack::from((ItemKind::FireworkRocket, 5));

        let rockets = RocketInventory::scan(&inventory, false);
        assert_eq!(rockets.count, 15);
        assert_eq!(rockets.best, Some(RocketLocation::Hotbar(4)));
        assert!(ElytraStatus::of(&inventory).is_usable());
    }
}
