//! Prints the real facade exposition for collector parser/linter checks.
use rnet_game::{GameRuntime, GameRuntimeConfig};

fn main() {
    let runtime = GameRuntime::new(GameRuntimeConfig::production()).expect("game runtime");
    print!("{}", runtime.prometheus_snapshot());
}
