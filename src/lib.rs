//! Elytra flight for [azalea](https://github.com/azalea-rs/azalea) bots.
//!
//! Add [`ElytraFlightPlugin`] to your client and call
//! [`ElytraFlightClientExt::elytra_fly_to`]. The bot needs an elytra in its
//! chest slot and firework rockets somewhere in its inventory.
//!
//! A flight goes through these phases:
//!
//! 1. **Taking off**: jump, open the elytra, and fire a rocket while looking
//!    up.
//! 2. **Cruising**: fly towards the target at
//!    [`ElytraFlightOpts::cruise_height`] above the terrain ahead, using
//!    rockets whenever speed drops. Every tick the path ahead is swept for
//!    blocks, and the closest clear heading is chosen if it's blocked.
//! 3. **Approaching**: near the target, pick a safe spot to land, glide (or
//!    circle) down to it and pull up just before touching down so the bot
//!    doesn't take fall damage.
//!
//! If the elytra gets low on durability, or the rockets run out while the
//! target is too far to glide to, the bot switches to an **emergency
//! landing** at the closest safe spot it can reach.
//!
//! Land is always preferred over water. If the bot ends up in water anyway, it
//! bobs to the surface and takes off again, or swims to the nearest shore if it
//! has no rockets left.
//!
//! ```no_run
//! use azalea::prelude::*;
//! use azalea_flight::{ElytraFlightClientExt, ElytraFlightPlugin, FlightOutcome};
//!
//! # async fn example() {
//! # let account = Account::offline("bot");
//! ClientBuilder::new()
//!     .add_plugins(ElytraFlightPlugin)
//!     .set_handler(handle)
//!     .start(account, "localhost")
//!     .await;
//! # }
//!
//! async fn handle(bot: Client, event: Event, _state: azalea::NoState) -> anyhow::Result<()> {
//!     if let Event::Spawn = event {
//!         match bot.elytra_fly_to(azalea::Vec3::new(1000., 80., -500.)).await {
//!             FlightOutcome::Arrived { .. } => bot.chat("made it!"),
//!             other => bot.chat(format!("{other:?}")),
//!         }
//!     }
//!     Ok(())
//! }
//! ```

mod boost;
mod client;
mod flight;
pub mod inventory;
mod opts;
pub mod steering;
pub mod terrain;

use azalea::{
    app::{App, Plugin, Update},
    core::tick::GameTick,
    ecs::prelude::*,
    physics::{PhysicsSystems, ai_step, travel::travel},
};

pub use crate::{
    boost::{apply_firework_boost, boosted_velocity},
    client::ElytraFlightClientExt,
    flight::{
        ElytraFlight, ElytraFlightFinishedEvent, FlightError, FlightOutcome, FlightPhase,
        LandingReason, LastElytraFlightOutcome, StartElytraFlightEvent, StopElytraFlightEvent,
    },
    opts::ElytraFlightOpts,
};

/// Adds elytra flight, and simulates the boost from firework rockets attached
/// to local players (azalea doesn't do this on its own).
pub struct ElytraFlightPlugin;

impl Plugin for ElytraFlightPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<StartElytraFlightEvent>()
            .add_message::<StopElytraFlightEvent>()
            .add_message::<ElytraFlightFinishedEvent>()
            .add_systems(
                Update,
                (flight::handle_start_events, flight::handle_stop_events).chain(),
            )
            .add_systems(
                GameTick,
                (
                    flight::tick_elytra_flight.before(PhysicsSystems),
                    apply_firework_boost
                        .in_set(PhysicsSystems)
                        .after(ai_step)
                        .before(travel),
                ),
            );
    }
}
