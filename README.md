# azalea-flight

Elytra flight for [azalea](https://github.com/azalea-rs/azalea) bots. Give the bot an elytra and some firework rockets, and it will:

- take off from the ground (or from water),
- cruise to the target above the terrain, boosting with rockets,
- steer around obstacles,
- land safely near the target, or land early if the elytra is worn out or the rockets run out.

## Usage

```toml
[dependencies]
azalea = "0.17"
azalea-flight = { git = "..." }
```

```rust
use azalea::{Vec3, prelude::*};
use azalea_flight::{ElytraFlightClientExt, ElytraFlightPlugin, FlightOutcome};

ClientBuilder::new()
    .add_plugins(ElytraFlightPlugin)
    .set_handler(handle)
    .start(Account::offline("flier"), "localhost")
    .await;

// in your handler
match bot.elytra_fly_to(Vec3::new(1000., 80., -500.)).await {
    FlightOutcome::Arrived { position } => bot.chat(format!("landed at {position:?}")),
    other => bot.chat(format!("{other:?}")),
}
```

The bot needs an elytra in its chest slot. Rockets can be in the offhand, hotbar or main inventory.

Other methods on `Client`:

| Method | |
| --- | --- |
| `start_elytra_flight(target)` | Start flying without waiting |
| `stop_elytra_flight()` | Land somewhere safe nearby, then stop |
| `force_stop_elytra_flight()` | Stop immediately, even in mid-air |
| `elytra_flight_phase()` | Current phase, or `None` if not flying |

Use the `_with_opts` variants to pass `ElytraFlightOpts`, which controls cruise height, the elytra durability threshold, how often rockets are used, turn rates and more.

From ECS systems, send `StartElytraFlightEvent` / `StopElytraFlightEvent` and read `ElytraFlightFinishedEvent`.

## Example

```sh
cargo run --example fly
```

The bot joins `localhost`. Say `fly <x> <y> <z>` in chat to send it somewhere, or `land` to stop.

## Notes

- Requires nightly Rust, like azalea. The toolchain is pinned in `rust-toolchain.toml`.
- Azalea doesn't simulate firework boosts on its own, so `ElytraFlightPlugin` does.
- Unloaded chunks are treated as empty air, so flying faster than the server sends chunks can be risky.
- Landing is accurate to `arrival_radius` (12 blocks by default). Use the pathfinder to reach the exact block.

## License

MIT
