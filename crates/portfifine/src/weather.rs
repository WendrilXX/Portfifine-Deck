//! Native weather via Open-Meteo (free HTTPS API, no API key required).

use std::time::Duration;

use deckcore::WeatherState;
use serde_json::Value;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .user_agent(concat!("Portfifine/", env!("CARGO_PKG_VERSION")))
        .build()
}

pub fn geocode(city: &str) -> Result<(f64, f64, String), String> {
    let resp = agent()
        .get("https://geocoding-api.open-meteo.com/v1/search")
        .query("name", city.trim())
        .query("count", "1")
        .query("language", "es")
        .call()
        .map_err(|e| format!("weather geocode error: {e}"))?;
    let text = resp.into_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let first = v["results"].as_array().and_then(|a| a.first()).ok_or("city not found")?;
    let lat = first["latitude"].as_f64().ok_or("missing latitude")?;
    let lon = first["longitude"].as_f64().ok_or("missing longitude")?;
    let name = first["name"].as_str().unwrap_or(city).to_string();
    Ok((lat, lon, name))
}

pub fn fetch(lat: f64, lon: f64, city: &str) -> Result<WeatherState, String> {
    let resp = agent()
        .get("https://api.open-meteo.com/v1/forecast")
        .query("latitude", &lat.to_string())
        .query("longitude", &lon.to_string())
        .query("current", "temperature_2m,apparent_temperature,relative_humidity_2m,weather_code")
        .query("timezone", "auto")
        .call()
        .map_err(|e| format!("weather fetch error: {e}"))?;
    let text = resp.into_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let temp = v["current"]["temperature_2m"].as_f64().ok_or("missing temperature")?.round() as i16;
    let feels_c = v["current"]["apparent_temperature"].as_f64().map(|f| f.round() as i16);
    let humidity = v["current"]["relative_humidity_2m"].as_f64().map(|h| h.round().clamp(0.0, 100.0) as u8);
    let code = v["current"]["weather_code"].as_u64().unwrap_or(0);
    let (condition, summary) = wmo_info(code);
    Ok(WeatherState {
        city: city.to_string(),
        temp_c: temp,
        summary: summary.to_string(),
        condition: condition.to_string(),
        humidity,
        feels_c,
    })
}

fn wmo_info(code: u64) -> (&'static str, &'static str) {
    match code {
        0 => ("clear", "Despejado"),
        1 | 2 => ("partly_cloudy", "Parcial"),
        3 => ("cloudy", "Nublado"),
        45 | 48 => ("fog", "Niebla"),
        51..=57 => ("drizzle", "Llovizna"),
        61..=67 => ("rain", "Lluvia"),
        71..=77 => ("snow", "Nieve"),
        80..=82 => ("showers", "Chubascos"),
        85 | 86 => ("snow", "Nevadas"),
        95..=99 => ("storm", "Tormenta"),
        _ => ("clear", "Clima"),
    }
}
