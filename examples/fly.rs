//! A bot that flies to coordinates sent in chat: `fly <x> <y> <z>`, or `land`
//! to stop.

use azalea::{Vec3, prelude::*};
use azalea_flight::{ElytraFlightClientExt, ElytraFlightPlugin};

#[tokio::main]
async fn main() -> AppExit {
    let account = Account::microsoft("DecDuck").await.unwrap();

    ClientBuilder::new()
        .add_plugins(ElytraFlightPlugin)
        .set_handler(handle)
        .start(account, "decduck3.com:30030")
        .await
}

#[derive(Clone, Component, Default)]
pub struct State;

async fn handle(bot: Client, event: Event, _state: State) -> anyhow::Result<()> {
    let Event::Chat(m) = event else {
        return Ok(());
    };
    let (Some(sender), content) = m.split_sender_and_content() else {
        return Ok(());
    };
    if sender == bot.username() {
        return Ok(());
    }

    let mut words = content.split_whitespace();
    match words.next() {
        Some("fly") => {
            let coords: Vec<f64> = words.filter_map(|w| w.parse().ok()).collect();
            let [x, y, z] = coords[..] else {
                bot.chat("usage: fly <x> <y> <z>");
                return Ok(());
            };
            bot.chat(format!("flying to {x} {y} {z}"));
            let outcome = bot.elytra_fly_to(Vec3::new(x, y, z)).await;
            bot.chat(format!("{outcome:?}"));
        }
        Some("land") => bot.stop_elytra_flight(),
        _ => {}
    }
    Ok(())
}
