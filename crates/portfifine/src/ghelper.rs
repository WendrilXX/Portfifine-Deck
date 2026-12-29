//! Native ASUS G-Helper integration (live active-mode state from `%APPDATA%\GHelper\config.json`).

use std::path::PathBuf;

use deckcore::GHelperState;
use serde_json::Value;

fn config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("GHelper").join("config.json"))
}

pub fn read_state() -> Option<GHelperState> {
    let text = std::fs::read_to_string(config_path()?).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    Some(GHelperState {
        performance_mode: v["performance_mode"].as_u64().map(|n| n as u8),
        gpu_mode: v["gpu_mode"].as_u64().map(|n| n as u8),
    })
}
