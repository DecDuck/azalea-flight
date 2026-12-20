//! The flight state machine and the ECS systems that drive it.

use azalea::{
    Vec3,
    client_inventory::LastSentSelectedHotbarSlot,
    core::entity_id::MinecraftEntityId,
    ecs::{message::Messages, prelude::*},
    entity::{
        Dead, HasClientLoaded, Jumping, LocalEntity, LookDirection, Physics, Position,
        inventory::Inventory,
        metadata::{AttachedToTarget, FallFlying, FireworkRocket},
    },
    interact::BlockStatePredictionHandler,
    local_player::WorldHolder,
    movement::StartWalkEvent,
    pathfinder::StopPathfindingEvent,
    physics::client_movement::{ClientMovementState, WalkDirection},
    world::World,
};
use tracing::debug;

// the derive macros refer to `bevy_ecs` by name
use crate::{
    ElytraFlightOpts,
    boost::{FireResult, RocketUser, is_attached_to},
    inventory::{ElytraStatus, RocketInventory},
    steering::{Heading, avoid_obstacles, step_angle},
    terrain::{GLIDING_HALF_SIZE, LandingSite, ceiling_y, find_landing_site, floor_y},
};
use azalea::ecs as bevy_ecs;

/// Pitch used while launching, looking up so the first rocket gains altitude.
const TAKEOFF_PITCH: f32 = -45.0;
/// Below this speed a glider without a boost starts losing control.
const STALL_SPEED: f64 = 0.35;
/// Fastest we want to be going when lining up to land.
const MAX_APPROACH_SPEED: f64 = 1.2;
/// Steepest descent towards a landing site before circling instead.
const MAX_APPROACH_ANGLE: f64 = 35.0;
const SPIRAL_RADIUS: f64 = 10.0;
/// Height above the ground at which the bot pulls up to slow its descent.
const FLARE_HEIGHT: f64 = 4.0;
/// Vanilla resets fall distance while gliding only when falling slower than
/// 0.5 blocks/tick, so stay above this when touching down.
const SAFE_SINK_RATE: f64 = -0.4;
/// How long to wait for a rocket entity to show up after using one.
const BOOST_CONFIRM_TICKS: u32 = 20;
/// How long to wait for the server to end gliding after touching the ground.
const GROUNDED_WAIT_TICKS: u32 = 10;
const SITE_SEARCH_COOLDOWN: u32 = 20;
/// How far to look for land when the only nearby spots are water.
const LAND_SEARCH_RADIUS: i32 = 96;
/// Score penalty for water landing sites, in blocks of extra distance.
const WATER_PENALTY: f64 = 64.0;
/// Time in water allowed for each attempt to take off from it.
const WATER_TAKEOFF_TICKS: u32 = 200;
/// Give up swimming to shore after this long.
const MAX_SWIM_TICKS: u32 = 3000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlightPhase {
    /// Jumping and opening the elytra.
    TakingOff,
    /// Flying towards the target at cruise height, boosting with rockets.
    Cruising,
    /// Close to the target, gliding down to a landing site near it.
    Approaching,
    /// Landing somewhere safe nearby without reaching the target.
    EmergencyLanding(LandingReason),
    /// In water without a way to take off again, swimming to the nearest shore.
    SwimmingToShore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandingReason {
    /// The elytra went below [`ElytraFlightOpts::min_elytra_durability`].
    LowDurability,
    /// Ran out of rockets too far from the target to glide there.
    OutOfRockets,
    /// [`StopElytraFlightEvent`] was sent without `force`.
    Cancelled,
    /// Touched the ground somewhere unexpected, or no safe landing spot could
    /// be found near the target.
    Obstructed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FlightOutcome {
    /// Landed within [`ElytraFlightOpts::arrival_radius`] of the target.
    Arrived {
        position: Vec3,
    },
    /// Landed safely, but not at the target.
    Landed {
        position: Vec3,
        reason: LandingReason,
    },
    /// Stopped with `force`, wherever the bot was.
    Cancelled,
    Failed(FlightError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlightError {
    /// No elytra (or other glider) in the chest slot.
    NoElytra,
    /// The elytra is too damaged to glide.
    ElytraBroken,
    /// Taking off from the ground requires rockets.
    NoRockets,
    TakeoffFailed,
    Died,
    /// The client isn't in a world yet.
    NotInWorld,
    Disconnected,
}

/// Start flying `entity` to `target`. Replaces any flight in progress.
#[derive(Message, Clone, Debug)]
pub struct StartElytraFlightEvent {
    pub entity: Entity,
    pub target: Vec3,
    pub opts: ElytraFlightOpts,
}

/// Stop the current flight. Unless `force` is set, the bot first lands
/// somewhere safe.
#[derive(Message, Clone, Debug)]
pub struct StopElytraFlightEvent {
    pub entity: Entity,
    pub force: bool,
}

/// Sent when a flight ends for any reason.
#[derive(Message, Clone, Debug)]
pub struct ElytraFlightFinishedEvent {
    pub entity: Entity,
    pub outcome: FlightOutcome,
}

/// The outcome of the most recent flight. Removed when a new flight starts.
#[derive(Component, Clone, Debug)]
pub struct LastElytraFlightOutcome(pub FlightOutcome);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TakeoffStage {
    Jump,
    /// Jump released, waiting to leave the ground.
    Rising(u32),
    /// Press jump in mid-air to open the elytra.
    Deploy,
    Deployed(u32),
    /// Holding jump in water to bob out of it.
    WaterRise,
}

/// Present on clients that are currently flying with [`ElytraFlightPlugin`].
///
/// [`ElytraFlightPlugin`]: crate::ElytraFlightPlugin
#[derive(Component, Debug)]
pub struct ElytraFlight {
    target: Vec3,
    opts: ElytraFlightOpts,
    phase: FlightPhase,
    takeoff: TakeoffStage,
    takeoffs: u32,
    landing_site: Option<LandingSite>,
    site_search_cooldown: u32,
    awaiting_boost: u32,
    gliding_ticks: u32,
    grounded_ticks: u32,
    jumped_last_tick: bool,
    /// Set by [`StopElytraFlightEvent`], `Some(force)`.
    stop_requested: Option<bool>,
    /// Phase to continue with once airborne again.
    resume_phase: FlightPhase,
    /// Why the most recent emergency landing started.
    reason: Option<LandingReason>,
    /// Set after ending up in water, so it isn't picked as a landing spot again.
    avoid_water: bool,
    water_ticks: u32,
}

/// Snapshot of the bot used for one tick of decisions.
struct BotState {
    pos: Vec3,
    velocity: Vec3,
    yaw: f32,
    on_ground: bool,
    in_fluid: bool,
    fall_flying: bool,
    dead: bool,
    elytra: ElytraStatus,
    rockets: RocketInventory,
}

#[derive(Default)]
struct Decision {
    jump: bool,
    walk_forward: bool,
    heading: Option<Heading>,
    fire_rocket: bool,
    finish: Option<FlightOutcome>,
}

/// What the flight wants to steer towards this tick.
struct Steer {
    heading: Heading,
    /// How much free space is needed in front of the heading.
    room: f64,
    want_rocket: bool,
}

impl ElytraFlight {
    fn new(target: Vec3, opts: ElytraFlightOpts, already_gliding: bool) -> Self {
        Self {
            target,
            opts,
            phase: if already_gliding {
                FlightPhase::Cruising
            } else {
                FlightPhase::TakingOff
            },
            takeoff: TakeoffStage::Jump,
            takeoffs: 0,
            landing_site: None,
            site_search_cooldown: 0,
            awaiting_boost: 0,
            gliding_ticks: 0,
            grounded_ticks: 0,
            jumped_last_tick: false,
            stop_requested: None,
            resume_phase: FlightPhase::Cruising,
            reason: None,
            avoid_water: false,
            water_ticks: 0,
        }
    }

    pub fn target(&self) -> Vec3 {
        self.target
    }
    pub fn opts(&self) -> &ElytraFlightOpts {
        &self.opts
    }
    pub fn phase(&self) -> FlightPhase {
        self.phase
    }
    /// Where the bot is planning to land, once it has picked a spot.
    pub fn landing_site(&self) -> Option<Vec3> {
        self.landing_site.map(|s| s.pos)
    }

    fn set_phase(&mut self, phase: FlightPhase) {
        if self.phase != phase {
            debug!("elytra flight: {:?} -> {:?}", self.phase, phase);
            if let FlightPhase::EmergencyLanding(reason) = phase {
                self.reason = Some(reason);
            }
            self.phase = phase;
            self.landing_site = None;
            self.site_search_cooldown = 0;
        }
    }

    fn glide_reachable(&self, from: Vec3, to: Vec3) -> bool {
        from.horizontal_distance_to(to) <= (from.y - to.y) * self.opts.glide_ratio
    }

    fn tick(&mut self, world: &World, s: &BotState, boost_attached: bool) -> Decision {
        if boost_attached {
            self.awaiting_boost = 0;
        } else {
            self.awaiting_boost = self.awaiting_boost.saturating_sub(1);
        }
        let boosting = boost_attached || self.awaiting_boost > 0;
        let mut d = Decision::default();

        if s.dead {
            d.finish = Some(FlightOutcome::Failed(FlightError::Died));
            return d;
        }
        if let Some(force) = self.stop_requested.take() {
            if force || (s.on_ground && !s.fall_flying) {
                d.finish = Some(FlightOutcome::Cancelled);
                return d;
            }
            self.set_phase(FlightPhase::EmergencyLanding(LandingReason::Cancelled));
        }
        if s.in_fluid
            && !matches!(
                self.phase,
                FlightPhase::TakingOff | FlightPhase::SwimmingToShore
            )
        {
            self.enter_water(s);
        }
        match self.phase {
            FlightPhase::TakingOff => {
                self.tick_takeoff(s, &mut d);
                return d;
            }
            FlightPhase::SwimmingToShore => {
                self.tick_swim(world, s, &mut d);
                return d;
            }
            _ => {}
        }

        if s.on_ground {
            if s.fall_flying && self.grounded_ticks < GROUNDED_WAIT_TICKS {
                // the server ends gliding, give it a moment
                self.grounded_ticks += 1;
                return d;
            }
            self.grounded_ticks = 0;
            let can_relaunch = s.rockets.count > 0 && s.elytra.is_usable();
            if self.phase == FlightPhase::Cruising && can_relaunch {
                self.relaunch(s.pos, &mut d);
            } else {
                d.finish = Some(self.landed_outcome(s.pos));
            }
            return d;
        }
        self.grounded_ticks = 0;

        if !s.fall_flying {
            // knocked out of gliding in mid-air, keep tapping jump to reopen
            self.gliding_ticks = 0;
            d.jump = s.elytra.is_usable() && !self.jumped_last_tick;
            self.jumped_last_tick = d.jump;
            return d;
        }
        self.jumped_last_tick = false;
        self.gliding_ticks += 1;

        self.update_phase(s, boosting);

        let speed = s.velocity.length();
        let lookahead = (speed * self.opts.lookahead_ticks)
            .max(self.opts.min_lookahead)
            .min(self.opts.max_lookahead);
        let steer = match self.phase {
            FlightPhase::Cruising => self.cruise(world, s, boosting, lookahead),
            _ => self.land(world, s, lookahead),
        };

        let center = s.pos.up(GLIDING_HALF_SIZE);
        d.heading = Some(avoid_obstacles(
            world,
            center,
            steer.heading,
            steer.room,
            self.opts.obstacle_margin,
        ));
        d.fire_rocket =
            steer.want_rocket && !boosting && self.gliding_ticks >= 3 && s.rockets.count > 0;
        d
    }

    fn tick_takeoff(&mut self, s: &BotState, d: &mut Decision) {
        if s.fall_flying {
            self.gliding_ticks = 0;
            self.set_phase(self.resume_phase);
            return;
        }
        let yaw = Heading::towards(self.target - s.pos).yaw;
        d.heading = Some(Heading::new(yaw, TAKEOFF_PITCH));

        if s.in_fluid {
            // swim up; at the surface the bot bobs out of the water for a moment
            d.jump = true;
            self.takeoff = TakeoffStage::WaterRise;
            self.water_ticks += 1;
            if self.water_ticks >= WATER_TAKEOFF_TICKS {
                self.water_ticks = 0;
                if self.takeoffs >= self.opts.max_takeoff_attempts {
                    self.set_phase(FlightPhase::SwimmingToShore);
                } else {
                    self.takeoffs += 1;
                }
            }
            return;
        }
        if self.takeoff == TakeoffStage::WaterRise {
            // let go of jump so that the next press opens the elytra
            self.takeoff = TakeoffStage::Deploy;
            return;
        }
        if s.on_ground && s.rockets.count == 0 {
            d.finish = Some(FlightOutcome::Failed(FlightError::NoRockets));
            return;
        }

        self.takeoff = match self.takeoff {
            TakeoffStage::Jump if s.on_ground => {
                d.jump = true;
                TakeoffStage::Rising(0)
            }
            TakeoffStage::Jump => TakeoffStage::Deploy,
            TakeoffStage::Rising(t) if !s.on_ground && t >= 1 => TakeoffStage::Deploy,
            TakeoffStage::Rising(t) if t > 10 => return self.retry_takeoff(d),
            TakeoffStage::Rising(t) => TakeoffStage::Rising(t + 1),
            TakeoffStage::Deploy => {
                d.jump = true;
                TakeoffStage::Deployed(0)
            }
            TakeoffStage::Deployed(t) if t >= 3 && s.on_ground => return self.retry_takeoff(d),
            TakeoffStage::Deployed(t) if t >= 3 => TakeoffStage::Deploy,
            TakeoffStage::Deployed(t) => TakeoffStage::Deployed(t + 1),
            TakeoffStage::WaterRise => TakeoffStage::Deploy,
        };
    }

    fn enter_water(&mut self, s: &BotState) {
        self.avoid_water = true;
        self.water_ticks = 0;
        let can_fly = s.rockets.count > 0
            && s.elytra.is_usable()
            && self.takeoffs < self.opts.max_takeoff_attempts;
        if can_fly {
            self.takeoffs += 1;
            self.resume_phase = self.phase;
            self.takeoff = TakeoffStage::WaterRise;
            self.set_phase(FlightPhase::TakingOff);
        } else {
            self.set_phase(FlightPhase::SwimmingToShore);
        }
    }

    fn tick_swim(&mut self, world: &World, s: &BotState, d: &mut Decision) {
        let near_shore = self
            .landing_site
            .is_some_and(|shore| shore.pos.horizontal_distance_to(s.pos) < 2.0);
        self.water_ticks += 1;
        if (s.on_ground && (!s.in_fluid || near_shore)) || self.water_ticks > MAX_SWIM_TICKS {
            d.finish = Some(self.landed_outcome(s.pos));
            return;
        }
        // keeps the bot at the surface, and climbs it out at the shore
        d.jump = true;

        self.site_search_cooldown = self.site_search_cooldown.saturating_sub(1);
        if self.landing_site.is_none() && self.site_search_cooldown == 0 {
            let start_y = s.pos.y.floor() as i32 + 3;
            self.landing_site =
                find_landing_site(world, s.pos, LAND_SEARCH_RADIUS, start_y, |site| {
                    (!site.water).then(|| site.pos.horizontal_distance_to(s.pos))
                });
            if self.landing_site.is_none() {
                self.site_search_cooldown = SITE_SEARCH_COOLDOWN;
            }
        }
        if let Some(shore) = self.landing_site {
            d.heading = Some(Heading::new(Heading::towards(shore.pos - s.pos).yaw, 0.0));
            d.walk_forward = true;
        }
    }

    fn retry_takeoff(&mut self, d: &mut Decision) {
        self.takeoffs += 1;
        if self.takeoffs >= self.opts.max_takeoff_attempts {
            d.finish = Some(FlightOutcome::Failed(FlightError::TakeoffFailed));
        } else {
            self.takeoff = TakeoffStage::Jump;
        }
    }

    fn relaunch(&mut self, position: Vec3, d: &mut Decision) {
        self.takeoffs += 1;
        if self.takeoffs >= self.opts.max_takeoff_attempts {
            self.phase = FlightPhase::EmergencyLanding(LandingReason::Obstructed);
            d.finish = Some(self.landed_outcome(position));
            return;
        }
        self.takeoff = TakeoffStage::Jump;
        self.resume_phase = FlightPhase::Cruising;
        self.set_phase(FlightPhase::TakingOff);
    }

    fn landed_outcome(&self, position: Vec3) -> FlightOutcome {
        let reason = match self.phase {
            FlightPhase::EmergencyLanding(reason) => Some(reason),
            _ => self.reason,
        };
        if reason == Some(LandingReason::Cancelled) {
            return FlightOutcome::Landed {
                position,
                reason: LandingReason::Cancelled,
            };
        }
        if position.horizontal_distance_to(self.target) <= self.opts.arrival_radius {
            return FlightOutcome::Arrived { position };
        }
        FlightOutcome::Landed {
            position,
            reason: reason.unwrap_or(LandingReason::Obstructed),
        }
    }

    fn update_phase(&mut self, s: &BotState, boosting: bool) {
        let low_durability = s.elytra.is_low(self.opts.min_elytra_durability);
        let out_of_rockets = s.rockets.count == 0 && !boosting;
        let target_reachable = self.glide_reachable(s.pos, self.target);
        match self.phase {
            FlightPhase::Cruising => {
                if low_durability {
                    self.set_phase(FlightPhase::EmergencyLanding(LandingReason::LowDurability));
                } else if out_of_rockets {
                    self.set_phase(if target_reachable {
                        FlightPhase::Approaching
                    } else {
                        FlightPhase::EmergencyLanding(LandingReason::OutOfRockets)
                    });
                } else if s.pos.horizontal_distance_to(self.target) < self.opts.approach_distance {
                    self.set_phase(FlightPhase::Approaching);
                }
            }
            FlightPhase::Approaching => {
                if low_durability && !target_reachable {
                    self.set_phase(FlightPhase::EmergencyLanding(LandingReason::LowDurability));
                } else if out_of_rockets && !target_reachable {
                    self.set_phase(FlightPhase::EmergencyLanding(LandingReason::OutOfRockets));
                }
            }
            _ => {}
        }
    }

    fn cruise(&self, world: &World, s: &BotState, boosting: bool, lookahead: f64) -> Steer {
        let to_target = self.target - s.pos;
        let yaw = Heading::towards(to_target).yaw;
        let forward = Heading::new(yaw, 0.0).direction();

        let desired_y = cruise_altitude(
            world,
            s.pos,
            forward,
            lookahead,
            self.target.y,
            self.opts.cruise_height,
        );
        let altitude_error = desired_y - s.pos.y;
        // climbing steeply without a rocket stalls the elytra
        let max_climb = if boosting { 45.0 } else { 20.0 };
        let climb = (altitude_error * 2.0).clamp(-25.0, max_climb) as f32;

        let speed = s.velocity.length();
        Steer {
            heading: Heading::new(yaw, -climb),
            room: lookahead,
            want_rocket: speed < self.opts.boost_speed_threshold
                || (altitude_error > 8.0 && s.velocity.y < 0.1),
        }
    }

    fn land(&mut self, world: &World, s: &BotState, lookahead: f64) -> Steer {
        let can_boost = s.rockets.count > 0
            && self.phase != FlightPhase::EmergencyLanding(LandingReason::OutOfRockets);

        if let Some(site) = self.landing_site
            && !can_boost
            && !self.glide_reachable(s.pos, site.pos)
            && site.pos.horizontal_distance_to(s.pos) > 4.0
        {
            self.landing_site = None;
        }
        self.site_search_cooldown = self.site_search_cooldown.saturating_sub(1);
        if self.landing_site.is_none() && self.site_search_cooldown == 0 {
            self.landing_site = self.search_landing_site(world, s, can_boost);
            match self.landing_site {
                Some(site) => debug!("elytra flight: landing at {:?}", site.pos),
                None => self.site_search_cooldown = SITE_SEARCH_COOLDOWN,
            }
        }

        let speed = s.velocity.length();
        let bx = s.pos.x.floor() as i32;
        let bz = s.pos.z.floor() as i32;
        let height_above_ground =
            floor_y(world, bx, bz, s.pos.y.floor() as i32).map(|floor| s.pos.y - floor as f64);
        let near_ground = height_above_ground.is_some_and(|h| h < FLARE_HEIGHT);
        let flare_pitch = if s.velocity.y < SAFE_SINK_RATE {
            -25.0
        } else if speed > 0.7 {
            -10.0
        } else {
            0.0
        };

        let Some(site) = self.landing_site else {
            return self.land_without_site(s, can_boost, near_ground, flare_pitch, lookahead);
        };

        let to = site.pos - s.pos;
        let horizontal = to.horizontal_distance();
        let descent_angle = (-to.y).atan2(horizontal).to_degrees();
        let min_descent_angle = (1.0 / self.opts.glide_ratio).atan().to_degrees();
        let toward = Heading::towards(to).yaw;
        let mut want_rocket = false;

        let heading = if near_ground && (horizontal < 12.0 || !can_boost) {
            let yaw = if horizontal > 1.0 { toward } else { s.yaw };
            Heading::new(yaw, flare_pitch)
        } else if descent_angle > MAX_APPROACH_ANGLE {
            // too high to glide straight in
            let fast = speed > MAX_APPROACH_SPEED;
            if horizontal < SPIRAL_RADIUS * 2.0 {
                let around = (s.pos.z - site.pos.z).atan2(s.pos.x - site.pos.x) + 0.6;
                let aim = site.pos + Vec3::new(around.cos(), 0.0, around.sin()) * SPIRAL_RADIUS;
                Heading::new(
                    Heading::towards(aim - s.pos).yaw,
                    if fast { 10.0 } else { 25.0 },
                )
            } else {
                Heading::new(toward, if fast { 5.0 } else { 20.0 })
            }
        } else if descent_angle < min_descent_angle {
            // too low to glide there
            if can_boost {
                want_rocket = speed < self.opts.boost_speed_threshold + 0.2;
                Heading::new(toward, -10.0)
            } else {
                Heading::new(toward, 0.0)
            }
        } else {
            let mut pitch = descent_angle as f32;
            if speed > MAX_APPROACH_SPEED {
                pitch -= 10.0;
            }
            if speed < STALL_SPEED {
                pitch = pitch.max(15.0);
            }
            Heading::new(toward, pitch)
        };

        Steer {
            heading,
            // the site itself is on the ground, don't treat it as an obstacle
            room: (to.length() - 2.0).min(lookahead).max(2.0),
            want_rocket,
        }
    }

    fn land_without_site(
        &mut self,
        s: &BotState,
        can_boost: bool,
        near_ground: bool,
        flare_pitch: f32,
        lookahead: f64,
    ) -> Steer {
        let speed = s.velocity.length();
        if self.phase == FlightPhase::Approaching {
            if s.pos.horizontal_distance_to(self.target) > 8.0 && !near_ground {
                // the area around the target may not be loaded yet, keep
                // going at the current height
                return Steer {
                    heading: Heading::new(Heading::towards(self.target - s.pos).yaw, 0.0),
                    room: lookahead,
                    want_rocket: can_boost && speed < self.opts.boost_speed_threshold,
                };
            }
            self.set_phase(FlightPhase::EmergencyLanding(LandingReason::Obstructed));
        }

        // nowhere known to land, glide straight ahead and pull up near the
        // ground
        let yaw = if s.velocity.horizontal_distance() > 0.05 {
            Heading::towards(s.velocity).yaw
        } else {
            s.yaw
        };
        let pitch = if near_ground {
            flare_pitch
        } else if speed < STALL_SPEED {
            20.0
        } else {
            8.0
        };
        Steer {
            heading: Heading::new(yaw, pitch),
            room: lookahead,
            want_rocket: false,
        }
    }

    fn search_landing_site(
        &self,
        world: &World,
        s: &BotState,
        can_boost: bool,
    ) -> Option<LandingSite> {
        let start_y = s.pos.y.floor() as i32;
        let radius = self.opts.landing_search_radius;
        let avoid_water = self.avoid_water;
        let reachable = |site: &LandingSite| {
            (!site.water || !avoid_water)
                && (can_boost
                    || self.glide_reachable(s.pos, site.pos)
                    || site.pos.horizontal_distance_to(s.pos) < 4.0)
        };
        let water_penalty = |site: &LandingSite| if site.water { WATER_PENALTY } else { 0.0 };

        let nearby = if self.phase == FlightPhase::Approaching {
            let target = self.target;
            find_landing_site(world, target, radius, start_y, |site| {
                reachable(site).then(|| {
                    site.pos.horizontal_distance_to(target)
                        + (site.pos.y - target.y).abs() * 0.5
                        + water_penalty(site)
                })
            })
        } else {
            // emergency: prefer somewhere ahead so we don't have to turn around
            let horizontal_velocity = s.velocity.with_y(0.0);
            let forward = if horizontal_velocity.length() > 0.05 {
                horizontal_velocity * (1.0 / horizontal_velocity.length())
            } else {
                Vec3::ZERO
            };
            let center = s.pos + forward * (radius as f64 * 0.5);
            find_landing_site(world, center, radius, start_y, |site| {
                if !reachable(site) {
                    return None;
                }
                let offset = (site.pos - s.pos).with_y(0.0);
                let behind = if offset.dot(forward) < 0.0 { 16.0 } else { 0.0 };
                Some(offset.length() + behind + water_penalty(site))
            })
        };
        if nearby.is_some_and(|site| !site.water) {
            return nearby;
        }

        // bots can't swim well, so land further away rather than in water
        find_landing_site(world, s.pos, LAND_SEARCH_RADIUS, start_y, |site| {
            (!site.water && reachable(site)).then(|| site.pos.horizontal_distance_to(s.pos))
        })
        .or(nearby)
    }
}

/// Altitude to cruise at: `cruise_height` above the highest ground along the
/// path ahead (and above the target), but below any ceiling.
fn cruise_altitude(
    world: &World,
    pos: Vec3,
    forward: Vec3,
    distance: f64,
    target_y: f64,
    cruise_height: f64,
) -> f64 {
    const SAMPLES: u32 = 8;
    let start_y = pos.y.floor() as i32;
    let mut highest = target_y;
    let mut unknown = false;
    for i in 0..=SAMPLES {
        let p = pos + forward * (distance * i as f64 / SAMPLES as f64);
        match floor_y(world, p.x.floor() as i32, p.z.floor() as i32, start_y) {
            Some(floor) => highest = highest.max(floor as f64),
            None => unknown = true,
        }
    }
    let mut desired = highest + cruise_height;
    if unknown {
        // unloaded chunks or the void ahead, don't descend into the unknown
        desired = desired.max(pos.y);
    }
    if let Some(ceiling) = ceiling_y(
        world,
        pos.x.floor() as i32,
        pos.z.floor() as i32,
        start_y,
        48,
    ) {
        desired = desired.min(ceiling as f64 - 3.0);
    }
    desired
}

pub(crate) fn handle_start_events(
    mut commands: Commands,
    mut events: MessageReader<StartElytraFlightEvent>,
    query: Query<(&Inventory, &FallFlying)>,
    mut finished: MessageWriter<ElytraFlightFinishedEvent>,
    mut walk: MessageWriter<StartWalkEvent>,
    stop_pathfinding: Option<ResMut<Messages<StopPathfindingEvent>>>,
) {
    let mut stop_pathfinding = stop_pathfinding;
    for event in events.read() {
        let entity = event.entity;
        let Ok(mut entity_commands) = commands.get_entity(entity) else {
            continue;
        };
        entity_commands.remove::<LastElytraFlightOutcome>();

        let error = match query.get(entity) {
            Err(_) => Some(FlightError::NotInWorld),
            Ok((inventory, fall_flying)) => match ElytraStatus::of(inventory) {
                ElytraStatus::Missing => Some(FlightError::NoElytra),
                ElytraStatus::Broken => Some(FlightError::ElytraBroken),
                _ => {
                    entity_commands.insert(ElytraFlight::new(
                        event.target,
                        event.opts.clone(),
                        **fall_flying,
                    ));
                    None
                }
            },
        };

        if let Some(error) = error {
            let outcome = FlightOutcome::Failed(error);
            entity_commands.insert(LastElytraFlightOutcome(outcome.clone()));
            finished.write(ElytraFlightFinishedEvent { entity, outcome });
            continue;
        }

        // the pathfinder and walking would fight us for control
        walk.write(StartWalkEvent {
            entity,
            direction: WalkDirection::None,
        });
        if let Some(messages) = stop_pathfinding.as_mut() {
            messages.write(StopPathfindingEvent {
                entity,
                force: true,
            });
        }
    }
}

// acted on in `tick_elytra_flight` so `Update` doesn't touch movement components
pub(crate) fn handle_stop_events(
    mut events: MessageReader<StopElytraFlightEvent>,
    mut query: Query<&mut ElytraFlight>,
) {
    for event in events.read() {
        if let Ok(mut flight) = query.get_mut(event.entity) {
            flight.stop_requested = Some(event.force || flight.stop_requested == Some(true));
        }
    }
}

fn finish(
    commands: &mut Commands,
    finished: &mut MessageWriter<ElytraFlightFinishedEvent>,
    entity: Entity,
    jumping: &mut Jumping,
    outcome: FlightOutcome,
) {
    debug!("elytra flight finished: {outcome:?}");
    **jumping = false;
    commands
        .entity(entity)
        .remove::<ElytraFlight>()
        .insert(LastElytraFlightOutcome(outcome.clone()));
    finished.write(ElytraFlightFinishedEvent { entity, outcome });
}

#[allow(clippy::type_complexity)]
pub(crate) fn tick_elytra_flight(
    mut commands: Commands,
    mut bots: Query<
        (
            Entity,
            &mut ElytraFlight,
            &Position,
            &Physics,
            &mut LookDirection,
            &mut Jumping,
            &FallFlying,
            &Inventory,
            &MinecraftEntityId,
            &WorldHolder,
            Option<&LastSentSelectedHotbarSlot>,
            &mut BlockStatePredictionHandler,
            &mut ClientMovementState,
            Has<Dead>,
        ),
        (With<LocalEntity>, With<HasClientLoaded>),
    >,
    fireworks: Query<&AttachedToTarget, With<FireworkRocket>>,
    mut finished: MessageWriter<ElytraFlightFinishedEvent>,
) {
    for (
        entity,
        mut flight,
        position,
        physics,
        mut look,
        mut jumping,
        fall_flying,
        inventory,
        &id,
        world_holder,
        last_sent_slot,
        mut prediction,
        mut movement,
        dead,
    ) in &mut bots
    {
        let state = BotState {
            pos: **position,
            velocity: physics.velocity,
            yaw: look.y_rot(),
            on_ground: physics.on_ground(),
            in_fluid: physics.is_in_water() || physics.is_in_lava(),
            fall_flying: **fall_flying,
            dead,
            elytra: ElytraStatus::of(inventory),
            rockets: RocketInventory::scan(inventory, flight.opts.allow_explosive_rockets),
        };
        let boost_attached = fireworks.iter().any(|a| is_attached_to(a, id));
        let decision = {
            let world = world_holder.shared.read();
            flight.tick(&world, &state, boost_attached)
        };

        let walk = if decision.walk_forward {
            WalkDirection::Forward
        } else {
            WalkDirection::None
        };
        if movement.move_direction != walk {
            movement.move_direction = walk;
        }
        if let Some(outcome) = decision.finish {
            finish(&mut commands, &mut finished, entity, &mut jumping, outcome);
            continue;
        }

        if **jumping != decision.jump {
            **jumping = decision.jump;
        }
        if let Some(heading) = decision.heading {
            let yaw = step_angle(look.y_rot(), heading.yaw, flight.opts.max_yaw_rate);
            let pitch = step_angle(look.x_rot(), heading.pitch, flight.opts.max_pitch_rate);
            let new_look = LookDirection::new(yaw, pitch);
            if new_look != *look {
                look.update(new_look);
            }
        }
        if decision.fire_rocket {
            let mut user = RocketUser {
                entity,
                inventory,
                last_sent_slot,
                prediction: &mut prediction,
                look: *look,
            };
            if user.fire(&mut commands, state.rockets, flight.opts.rocket_hotbar_slot)
                == FireResult::Fired
            {
                flight.awaiting_boost = BOOST_CONFIRM_TICKS;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::RocketLocation;

    fn bot(pos: Vec3) -> BotState {
        BotState {
            pos,
            velocity: Vec3::new(0., 0., 1.2),
            yaw: 0.,
            on_ground: false,
            in_fluid: false,
            fall_flying: true,
            dead: false,
            elytra: ElytraStatus::Usable {
                remaining: Some(400),
            },
            rockets: RocketInventory {
                count: 16,
                best: Some(RocketLocation::Hotbar(0)),
            },
        }
    }

    fn flight(target: Vec3, gliding: bool) -> ElytraFlight {
        ElytraFlight::new(target, ElytraFlightOpts::default(), gliding)
    }

    #[test]
    fn takeoff_sequence() {
        let world = World::default();
        let mut f = flight(Vec3::new(500., 70., 0.), false);
        let mut s = bot(Vec3::new(0., 64., 0.));
        s.fall_flying = false;
        s.on_ground = true;
        s.velocity = Vec3::ZERO;

        assert!(f.tick(&world, &s, false).jump, "jumps off the ground");
        s.on_ground = false;
        assert!(!f.tick(&world, &s, false).jump, "releases jump");
        assert!(!f.tick(&world, &s, false).jump);
        assert!(
            f.tick(&world, &s, false).jump,
            "presses jump mid-air to deploy"
        );

        s.fall_flying = true;
        f.tick(&world, &s, false);
        assert_eq!(f.phase(), FlightPhase::Cruising);
    }

    #[test]
    fn fires_rockets_when_slow() {
        let world = World::default();
        let mut f = flight(Vec3::new(1000., 64., 0.), true);
        let mut s = bot(Vec3::new(0., 100., 0.));
        s.velocity = Vec3::new(0., 0., 0.3);
        let fired = (0..5).any(|_| f.tick(&world, &s, false).fire_rocket);
        assert!(fired);
        assert!(
            !f.tick(&world, &s, true).fire_rocket,
            "no rocket while boosting"
        );
    }

    #[test]
    fn lands_when_out_of_rockets_far_away() {
        let world = World::default();
        let mut f = flight(Vec3::new(5000., 64., 0.), true);
        let mut s = bot(Vec3::new(0., 100., 0.));
        s.rockets = RocketInventory::default();
        f.tick(&world, &s, false);
        assert_eq!(
            f.phase(),
            FlightPhase::EmergencyLanding(LandingReason::OutOfRockets)
        );
    }

    #[test]
    fn glides_to_target_without_rockets_when_in_range() {
        let world = World::default();
        let mut f = flight(Vec3::new(100., 64., 0.), true);
        let mut s = bot(Vec3::new(0., 100., 0.));
        s.rockets = RocketInventory::default();
        f.tick(&world, &s, false);
        assert_eq!(f.phase(), FlightPhase::Approaching);
    }

    #[test]
    fn lands_when_elytra_is_low() {
        let world = World::default();
        let mut f = flight(Vec3::new(5000., 64., 0.), true);
        let mut s = bot(Vec3::new(0., 100., 0.));
        s.elytra = ElytraStatus::Usable { remaining: Some(5) };
        f.tick(&world, &s, false);
        assert_eq!(
            f.phase(),
            FlightPhase::EmergencyLanding(LandingReason::LowDurability)
        );
    }

    #[test]
    fn arrival_after_touchdown() {
        let world = World::default();
        let target = Vec3::new(10., 64., 10.);
        let mut f = flight(target, true);
        f.phase = FlightPhase::Approaching;
        let mut s = bot(Vec3::new(12., 64., 9.));
        s.on_ground = true;
        // waits for the server to end gliding first
        assert!(f.tick(&world, &s, false).finish.is_none());
        s.fall_flying = false;
        let outcome = f.tick(&world, &s, false).finish;
        assert!(
            matches!(outcome, Some(FlightOutcome::Arrived { .. })),
            "{outcome:?}"
        );
    }

    #[test]
    fn redeploys_after_falling_out_of_glide() {
        let world = World::default();
        let mut f = flight(Vec3::new(1000., 64., 0.), true);
        let mut s = bot(Vec3::new(0., 100., 0.));
        s.fall_flying = false;
        let presses: Vec<bool> = (0..4).map(|_| f.tick(&world, &s, false).jump).collect();
        assert_eq!(presses, [true, false, true, false]);
    }

    #[test]
    fn takes_off_from_water() {
        let world = World::default();
        let mut f = flight(Vec3::new(1000., 64., 0.), true);
        f.stop_requested = Some(false);
        let mut s = bot(Vec3::new(0., 62., 0.));
        s.fall_flying = false;
        s.in_fluid = true;

        assert!(f.tick(&world, &s, false).jump, "swims up");
        assert_eq!(f.phase(), FlightPhase::TakingOff);
        assert!(f.tick(&world, &s, false).jump);

        s.in_fluid = false;
        assert!(
            !f.tick(&world, &s, false).jump,
            "releases jump out of the water"
        );
        assert!(f.tick(&world, &s, false).jump, "opens the elytra");

        s.fall_flying = true;
        f.tick(&world, &s, false);
        assert_eq!(
            f.phase(),
            FlightPhase::EmergencyLanding(LandingReason::Cancelled),
            "goes back to landing, somewhere other than water"
        );
        assert!(f.avoid_water);
    }

    #[test]
    fn swims_without_rockets() {
        let world = World::default();
        let mut f = flight(Vec3::new(1000., 64., 0.), true);
        let mut s = bot(Vec3::new(0., 62., 0.));
        s.fall_flying = false;
        s.in_fluid = true;
        s.rockets = RocketInventory::default();

        let d = f.tick(&world, &s, false);
        assert_eq!(f.phase(), FlightPhase::SwimmingToShore);
        assert!(d.jump, "stays afloat");
        assert!(d.finish.is_none());

        s.in_fluid = false;
        s.on_ground = true;
        let outcome = f.tick(&world, &s, false).finish;
        assert!(
            matches!(outcome, Some(FlightOutcome::Landed { .. })),
            "{outcome:?}"
        );
    }
}
