//! Read-only: reports Windows accent changes for 30 seconds; never opens HID.
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

#[path = "../src/rgb.rs"]
mod rgb;

fn main() -> Result<()> {
    let mut sync = rgb::WindowsAccentSync::new(true);
    sync.configure(true)?;
    let mut displayed = None;
    let deadline = Instant::now() + Duration::from_secs(30);
    println!("Subscribed to Windows accent changes (30s, no HID writes)");
    while Instant::now() < deadline {
        sync.update(|color| {
            if displayed != Some(color) {
                println!("Windows accent: #{:02X}{:02X}{:02X}", color[0], color[1], color[2]);
                displayed = Some(color);
            }
            Ok(())
        })?;
        thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}
