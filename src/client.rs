use std::future::Future;

use azalea::{Client, Vec3};
use tokio::sync::broadcast::error::RecvError;

use crate::{
    ElytraFlightOpts,
    flight::{
        ElytraFlight, FlightError, FlightOutcome, FlightPhase, LastElytraFlightOutcome,
        StartElytraFlightEvent, StopElytraFlightEvent,
    },
};

/// Elytra flight methods for [`Client`]. Requires [`ElytraFlightPlugin`].
///
/// [`ElytraFlightPlugin`]: crate::ElytraFlightPlugin
pub trait ElytraFlightClientExt {
    /// Start flying to `target` without waiting for the flight to end.
    fn start_elytra_flight(&self, target: Vec3);
    fn start_elytra_flight_with_opts(&self, target: Vec3, opts: ElytraFlightOpts);
    /// Fly to `target` and wait until the bot has landed.
    fn elytra_fly_to(&self, target: Vec3) -> impl Future<Output = FlightOutcome> + Send;
    fn elytra_fly_to_with_opts(
        &self,
        target: Vec3,
        opts: ElytraFlightOpts,
    ) -> impl Future<Output = FlightOutcome> + Send;
    /// Land somewhere safe nearby and end the flight.
    fn stop_elytra_flight(&self);
    /// End the flight immediately, even in mid-air.
    fn force_stop_elytra_flight(&self);
    /// The current phase, or `None` if not flying.
    fn elytra_flight_phase(&self) -> Option<FlightPhase>;
}

impl ElytraFlightClientExt for Client {
    fn start_elytra_flight(&self, target: Vec3) {
        self.start_elytra_flight_with_opts(target, ElytraFlightOpts::default());
    }

    fn start_elytra_flight_with_opts(&self, target: Vec3, opts: ElytraFlightOpts) {
        let mut ecs = self.ecs.write();
        // removed here so waiters don't see the previous flight's outcome
        if let Ok(mut entity) = ecs.get_entity_mut(self.entity) {
            entity.remove::<LastElytraFlightOutcome>();
        }
        ecs.write_message(StartElytraFlightEvent {
            entity: self.entity,
            target,
            opts,
        });
    }

    fn elytra_fly_to(&self, target: Vec3) -> impl Future<Output = FlightOutcome> + Send {
        self.elytra_fly_to_with_opts(target, ElytraFlightOpts::default())
    }

    fn elytra_fly_to_with_opts(
        &self,
        target: Vec3,
        opts: ElytraFlightOpts,
    ) -> impl Future<Output = FlightOutcome> + Send {
        let client = self.clone();
        async move {
            let mut ticks = client.get_tick_broadcaster();
            client.start_elytra_flight_with_opts(target, opts);
            loop {
                if let Err(RecvError::Closed) = ticks.recv().await {
                    return FlightOutcome::Failed(FlightError::Disconnected);
                }
                let ecs = client.ecs.read();
                let Ok(entity) = ecs.get_entity(client.entity) else {
                    return FlightOutcome::Failed(FlightError::Disconnected);
                };
                if let Some(outcome) = entity.get::<LastElytraFlightOutcome>() {
                    return outcome.0.clone();
                }
            }
        }
    }

    fn stop_elytra_flight(&self) {
        self.ecs.write().write_message(StopElytraFlightEvent {
            entity: self.entity,
            force: false,
        });
    }

    fn force_stop_elytra_flight(&self) {
        self.ecs.write().write_message(StopElytraFlightEvent {
            entity: self.entity,
            force: true,
        });
    }

    fn elytra_flight_phase(&self) -> Option<FlightPhase> {
        self.component::<ElytraFlight>().ok().map(|f| f.phase())
    }
}
