//! Read-only queries against the world used for flight planning.

use std::collections::HashSet;

use azalea::{
    BlockPos, Vec3,
    block::{
        BlockState,
        fluid_state::{FluidKind, FluidState},
    },
    physics::collision::BlockWithShape,
    registry::builtin::BlockKind,
    world::World,
};

/// Half the width/height of the player's hitbox while gliding (0.6 blocks).
pub const GLIDING_HALF_SIZE: f64 = 0.3;

/// Whether a block would stop or hurt a gliding player. Fluids count since
/// touching them ends elytra flight.
pub fn blocks_flight(state: BlockState) -> bool {
    !state.is_collision_shape_empty() || !FluidState::from(state).is_empty()
}

fn is_hazard(state: BlockState) -> bool {
    matches!(
        BlockKind::from(state),
        BlockKind::Lava
            | BlockKind::Fire
            | BlockKind::SoulFire
            | BlockKind::Cactus
            | BlockKind::MagmaBlock
            | BlockKind::Campfire
            | BlockKind::SoulCampfire
            | BlockKind::SweetBerryBush
            | BlockKind::PowderSnow
            | BlockKind::PointedDripstone
            | BlockKind::WitherRose
    )
}

/// How far a gliding hitbox can travel from `from` along the unit vector `dir`
/// before touching a block, up to `max`.
///
/// Unloaded blocks are treated as empty.
pub fn clear_distance(world: &World, from: Vec3, dir: Vec3, max: f64, margin: f64) -> f64 {
    const STEP: f64 = 0.5;
    let mut checked = HashSet::new();
    let mut travelled = 0.0;
    while travelled <= max {
        let center = from + dir * travelled;
        // ramp the margin up so blocks right next to us (like the ground
        // during takeoff) don't make every direction look blocked
        let half = GLIDING_HALF_SIZE + margin * (travelled / 4.0).min(1.0);
        let lo = Vec3::new(center.x - half, center.y - half, center.z - half).to_block_pos_floor();
        let hi = Vec3::new(center.x + half, center.y + half, center.z + half).to_block_pos_floor();
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    let pos = BlockPos::new(x, y, z);
                    if checked.insert(pos) && world.get_block_state(pos).is_some_and(blocks_flight)
                    {
                        return (travelled - STEP).max(0.0);
                    }
                }
            }
        }
        travelled += STEP;
    }
    max
}

fn world_y_range(world: &World) -> (i32, i32) {
    let min_y = world.chunks.min_y();
    (min_y, min_y + world.chunks.height() as i32)
}

/// The Y of the first open block above the ground in this column, searching
/// down from `start_y` (or up, if `start_y` is inside terrain).
///
/// Returns `None` if the column isn't loaded or has no ground (the void).
pub fn floor_y(world: &World, x: i32, z: i32, start_y: i32) -> Option<i32> {
    let (min_y, max_y) = world_y_range(world);
    let start_y = start_y.clamp(min_y, max_y - 1);
    let at = |y: i32| world.get_block_state(BlockPos::new(x, y, z));

    if blocks_flight(at(start_y)?) {
        for y in start_y + 1..max_y {
            if !blocks_flight(at(y)?) {
                return Some(y);
            }
        }
        return Some(max_y);
    }
    for y in (min_y..start_y).rev() {
        if blocks_flight(at(y)?) {
            return Some(y + 1);
        }
    }
    None
}

/// The Y of the first blocking block above `start_y` in this column, looking
/// at most `max_up` blocks up.
pub fn ceiling_y(world: &World, x: i32, z: i32, start_y: i32, max_up: i32) -> Option<i32> {
    let (_, max_y) = world_y_range(world);
    (start_y + 1..(start_y + max_up).min(max_y)).find(|&y| {
        world
            .get_block_state(BlockPos::new(x, y, z))
            .is_some_and(blocks_flight)
    })
}

#[derive(Clone, Copy, Debug)]
pub struct LandingSite {
    /// Where the bot's feet will be after landing.
    pub pos: Vec3,
    /// Landing in water, which is always safe from fall damage.
    pub water: bool,
}

/// Check whether the top of this column is a safe place to land.
pub fn landing_site(world: &World, x: i32, z: i32, start_y: i32) -> Option<LandingSite> {
    let floor = floor_y(world, x, z, start_y)?;
    if floor > start_y {
        // the column is covered at our height
        return None;
    }
    let at = |y: i32| world.get_block_state(BlockPos::new(x, y, z));
    let ground = at(floor - 1)?;
    let feet = at(floor)?;
    let head = at(floor + 1)?;
    if is_hazard(ground) || is_hazard(feet) || is_hazard(head) || blocks_flight(head) {
        return None;
    }
    let water = match FluidState::from(ground).kind {
        FluidKind::Lava => return None,
        FluidKind::Water => true,
        FluidKind::Empty => false,
    };
    Some(LandingSite {
        pos: Vec3::new(x as f64 + 0.5, floor as f64, z as f64 + 0.5),
        water,
    })
}

/// Find the landing site around `center` with the lowest score. Sites for
/// which `score` returns `None` are skipped.
pub fn find_landing_site(
    world: &World,
    center: Vec3,
    radius: i32,
    start_y: i32,
    mut score: impl FnMut(&LandingSite) -> Option<f64>,
) -> Option<LandingSite> {
    let step = (radius / 12).max(1) as usize;
    let cx = center.x.floor() as i32;
    let cz = center.z.floor() as i32;
    let mut best: Option<(f64, LandingSite)> = None;
    for dx in (-radius..=radius).step_by(step) {
        for dz in (-radius..=radius).step_by(step) {
            if dx * dx + dz * dz > radius * radius {
                continue;
            }
            let Some(site) = landing_site(world, cx + dx, cz + dz, start_y) else {
                continue;
            };
            let Some(s) = score(&site) else {
                continue;
            };
            if best.as_ref().is_none_or(|(b, _)| s < *b) {
                best = Some((s, site));
            }
        }
    }
    best.map(|(_, site)| site)
}
