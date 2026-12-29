//! Native Microsoft PowerToys integration (Awake live state + toggle from `settings.json`).

use std::path::PathBuf;

use deckcore::PowerToysState;
use serde_json::Value;

fn awake_settings_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("Microsoft").join("PowerToys").join("Awake").join("settings.json"))
}

pub fn read_state() -> Option<PowerToysState> {
    let text = std::fs::read_to_string(awake_settings_path()?).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let mode = v["properties"]["mode"].as_u64().unwrap_or(0);
    let keep = v["properties"]["keepDisplayOn"].as_bool().unwrap_or(false);
    Some(PowerToysState { awake: mode == 1 && keep })
}

/// Toggles PowerToys Awake between Indefinite + KeepDisplayOn (ON) and Passive (OFF).
pub fn toggle_awake() -> Result<PowerToysState, String> {
    let path = awake_settings_path().ok_or("LOCALAPPDATA not set")?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("PowerToys Awake settings not found ({e})"))?;
    let mut v: Value = serde_json::from_str(&text).map_err(|e| format!("Invalid Awake settings.json ({e})"))?;
    let is_on = v["properties"]["mode"].as_u64() == Some(1) && v["properties"]["keepDisplayOn"].as_bool() == Some(true);
    let next_on = !is_on;
    v["properties"]["mode"] = Value::from(if next_on { 1 } else { 0 });
    v["properties"]["keepDisplayOn"] = Value::from(next_on);
    let out = serde_json::to_string(&v).map_err(|e| e.to_string())?;
    std::fs::write(&path, out).map_err(|e| format!("Failed to save Awake settings.json ({e})"))?;
    Ok(PowerToysState { awake: next_on })
}
