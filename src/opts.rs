/// Tuning knobs for an elytra flight.
///
/// Distances are in blocks, speeds in blocks per tick (multiply by 20 for
/// blocks per second) and angles in degrees.
#[derive(Clone, Debug)]
pub struct ElytraFlightOpts {
    /// Height above the terrain ahead that the bot tries to cruise at.
    pub cruise_height: f64,
    /// Start a safety landing once the elytra has this many durability points
    /// left. Elytras lose roughly one point per second of flight.
    pub min_elytra_durability: i32,
    /// Fire a rocket when the flight speed drops below this.
    pub boost_speed_threshold: f64,
    /// Whether rockets that have firework stars (and therefore hurt the player
    /// when they explode) may be used.
    pub allow_explosive_rockets: bool,
    /// Hotbar slot (0-8) that rockets are moved into when they're only in the
    /// main inventory.
    pub rocket_hotbar_slot: u8,
    /// Extra space kept between the bot's hitbox and any block.
    pub obstacle_margin: f64,
    /// How far ahead obstacles are checked, in ticks of travel at the current
    /// speed. Clamped to `min_lookahead..=max_lookahead` blocks.
    pub lookahead_ticks: f64,
    pub min_lookahead: f64,
    pub max_lookahead: f64,
    /// Maximum change in yaw per tick.
    pub max_yaw_rate: f32,
    /// Maximum change in pitch per tick.
    pub max_pitch_rate: f32,
    /// Horizontal distance from the target at which cruising ends and the
    /// landing approach starts.
    pub approach_distance: f64,
    /// Landing within this horizontal distance of the target counts as
    /// arriving.
    pub arrival_radius: f64,
    /// Conservative horizontal blocks travelled per block of altitude lost
    /// when gliding without rockets. Used to decide whether a spot can be
    /// reached without boosting.
    pub glide_ratio: f64,
    /// How far around the target (or the bot, for emergency landings) to look
    /// for a safe place to land.
    pub landing_search_radius: i32,
    /// Give up after this many launches, counting relaunches after
    /// unexpectedly touching the ground mid-flight.
    pub max_takeoff_attempts: u32,
}

impl Default for ElytraFlightOpts {
    fn default() -> Self {
        Self {
            cruise_height: 24.0,
            min_elytra_durability: 30,
            boost_speed_threshold: 1.0,
            allow_explosive_rockets: false,
            rocket_hotbar_slot: 8,
            obstacle_margin: 1.0,
            lookahead_ticks: 30.0,
            min_lookahead: 10.0,
            max_lookahead: 80.0,
            max_yaw_rate: 20.0,
            max_pitch_rate: 12.0,
            approach_distance: 48.0,
            arrival_radius: 12.0,
            glide_ratio: 6.0,
            landing_search_radius: 24,
            max_takeoff_attempts: 3,
        }
    }
}
