//! Angle helpers and obstacle-avoiding heading selection.

use azalea::{
    Vec3,
    entity::{LookDirection, view_vector},
    world::World,
};

use crate::terrain::clear_distance;

pub const MIN_PITCH: f32 = -60.0;
pub const MAX_PITCH: f32 = 50.0;

/// A look direction in degrees. Positive pitch looks down, like Minecraft.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heading {
    pub yaw: f32,
    pub pitch: f32,
}

impl Heading {
    pub fn new(yaw: f32, pitch: f32) -> Self {
        Self {
            yaw,
            pitch: pitch.clamp(MIN_PITCH, MAX_PITCH),
        }
    }

    /// Heading pointing from the origin along `delta`.
    pub fn towards(delta: Vec3) -> Self {
        let horizontal = delta.horizontal_distance();
        let yaw = (-delta.x).atan2(delta.z).to_degrees() as f32;
        let pitch = -(delta.y.atan2(horizontal).to_degrees()) as f32;
        Self::new(yaw, pitch)
    }

    pub fn direction(self) -> Vec3 {
        view_vector(LookDirection::new(self.yaw, self.pitch))
    }
}

/// Wrap an angle to `(-180, 180]`.
pub fn wrap_degrees(angle: f32) -> f32 {
    let a = angle.rem_euclid(360.0);
    if a > 180.0 { a - 360.0 } else { a }
}

/// Move `current` towards `target` by at most `max_step` degrees, taking the
/// short way around.
pub fn step_angle(current: f32, target: f32, max_step: f32) -> f32 {
    current + wrap_degrees(target - current).clamp(-max_step, max_step)
}

const YAW_OFFSETS: [f32; 16] = [
    0., 15., -15., 30., -30., 45., -45., 60., -60., 90., -90., 120., -120., 150., -150., 180.,
];
const PITCH_OFFSETS: [f32; 5] = [0., -15., -30., 15., -45.];

/// Pick the heading closest to `desired` that has `required` blocks of free
/// space in front of it. If none does, return the one with the most room.
pub fn avoid_obstacles(
    world: &World,
    center: Vec3,
    desired: Heading,
    required: f64,
    margin: f64,
) -> Heading {
    let clear =
        |heading: Heading| clear_distance(world, center, heading.direction(), required, margin);

    let mut best = (clear(desired), desired);
    if best.0 >= required {
        return desired;
    }

    let mut candidates = Vec::with_capacity(YAW_OFFSETS.len() * PITCH_OFFSETS.len());
    for &dyaw in &YAW_OFFSETS {
        for &dpitch in &PITCH_OFFSETS {
            if dyaw == 0. && dpitch == 0. {
                continue;
            }
            // climbing is usually the cheapest way around terrain
            let pitch_cost = if dpitch < 0. { 0.8 } else { 1.5 };
            let cost = dyaw.abs() + dpitch.abs() * pitch_cost;
            candidates.push((
                cost,
                Heading::new(desired.yaw + dyaw, desired.pitch + dpitch),
            ));
        }
    }
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));

    for (_, heading) in candidates {
        let distance = clear(heading);
        if distance >= required {
            return heading;
        }
        if distance > best.0 + 0.5 {
            best = (distance, heading);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_round_trip() {
        for delta in [
            Vec3::new(1., 0., 0.),
            Vec3::new(0., 0., -1.),
            Vec3::new(-3., 2., 5.),
            Vec3::new(0.5, -1., -1.),
        ] {
            let dir = Heading::towards(delta).direction();
            let expected = delta * (1. / delta.length());
            assert!(dir.distance_to(expected) < 1e-4, "{delta:?} -> {dir:?}");
        }
    }

    #[test]
    fn angle_stepping() {
        assert_eq!(wrap_degrees(190.), -170.);
        assert_eq!(step_angle(170., -170., 5.), 175.);
        assert_eq!(step_angle(10., 12., 5.), 12.);
    }
}
