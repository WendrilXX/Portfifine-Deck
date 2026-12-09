//! Read-only by default; --writes N benchmarks USB submissions; --feedback SECONDS
//! paints numbered keys and echoes press/release without executing any configured actions.
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use deck::{encode_key_image_for_revision, Deck, DeckEvent, KeyPos, KEY_COUNT};
use hidapi::HidApi;
use image::{Rgb, RgbImage};

const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

fn tile(number: u8, down: bool) -> RgbImage {
    let mut img = RgbImage::from_pixel(128, 128, Rgb(if down { [25, 180, 70] } else { [20, 45, 100] }));
    // A white border checks cropping; a red corner marks the top left.
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        if x < 3 || y < 3 || x >= 125 || y >= 125 {
            *pixel = Rgb([255, 255, 255]);
        }
        if x < 14 && y < 14 {
            *pixel = Rgb([255, 40, 40]);
        }
    }
    let text = number.to_string();
    let left = (128 - (text.len() as u32 * 24 - 6)) / 2;
    for (i, digit) in text.bytes().enumerate() {
        for (row, bits) in DIGITS[(digit - b'0') as usize].iter().enumerate() {
            for col in 0..3 {
                if bits & (1 << (2 - col)) != 0 {
                    for dy in 0..6 {
                        for dx in 0..6 {
                            img.put_pixel(
                                left + i as u32 * 24 + col * 6 + dx,
                                48 + row as u32 * 6 + dy,
                                Rgb([255, 255, 255]),
                            );
                        }
                    }
                }
            }
        }
    }
    img
}

fn stats(label: &str, values: &mut [f64]) {
    if values.is_empty() {
        println!("{label}: no samples");
        return;
    }
    values.sort_by(f64::total_cmp);
    let percentile = |p: f64| values[((values.len() as f64 * p).ceil() as usize).saturating_sub(1)];
    println!(
        "{label}: n={} p50={:.3}ms p95={:.3}ms max={:.3}ms",
        values.len(),
        percentile(0.5),
        percentile(0.95),
        values[values.len() - 1]
    );
}

fn exercise(deck: &Deck, mode: &str, count: u64) -> Result<()> {
    if !(1..=3600).contains(&count) {
        bail!("count/seconds must be in 1..=3600");
    }
    let frames: Vec<_> = (0..KEY_COUNT)
        .map(|k| [false, true].map(|down| encode_key_image_for_revision(&tile(k + 1, down), 90, 0, deck.revision())))
        .map(|[up, down]| Ok([up?, down?]))
        .collect::<Result<_>>()?;
    deck.init(65)?;
    for (i, frames) in frames.iter().enumerate() {
        deck.set_key_jpeg(KeyPos::from_index(i), &frames[0])?;
        deck.flush()?;
    }
    let mut timings = Vec::new();
    if mode == "--writes" {
        for i in 0..count {
            let start = Instant::now();
            deck.set_key_jpeg(KeyPos::from_index(7), &frames[7][i as usize % 2])?;
            deck.flush()?;
            timings.push(start.elapsed().as_secs_f64() * 1000.0);
            std::thread::sleep(Duration::from_millis(20));
        }
        stats("USB image+commit submission (not LCD visibility)", &mut timings);
        return Ok(());
    }
    // Discard reports queued before the interactive window starts.
    for _ in 0..1024 {
        if deck.read_event(Duration::ZERO)?.is_none() {
            break;
        }
    }
    println!("READY: feedback for {count}s. Press keys 1..15, hold, release, repeat rapidly.");
    println!("Timing starts AFTER the host receives a key report; firmware/USB input/LCD refresh are excluded.");
    let start = Instant::now();
    let mut keep_alive = start;
    let mut presses = [0; KEY_COUNT as usize];
    let mut releases = [0; KEY_COUNT as usize];
    while start.elapsed() < Duration::from_secs(count) {
        if let Some(event) = deck.read_event(Duration::from_millis(15))? {
            let received = Instant::now();
            let (pos, down) = match event {
                DeckEvent::Pressed(p) => (p, true),
                DeckEvent::Released(p) => (p, false),
            };
            if down {
                presses[pos.index()] += 1;
            } else {
                releases[pos.index()] += 1;
            }
            deck.set_key_jpeg(pos, &frames[pos.index()][usize::from(down)])?;
            deck.flush()?;
            let ms = received.elapsed().as_secs_f64() * 1000.0;
            timings.push(ms);
            println!(
                "t={:.3}s key={} {} feedback_submit_ms={ms:.3}",
                start.elapsed().as_secs_f64(),
                pos.index() + 1,
                if down { "DOWN" } else { "UP" }
            );
        }
        if keep_alive.elapsed() >= Duration::from_secs(8) {
            deck.keep_alive()?;
            keep_alive = Instant::now();
        }
    }
    stats("Host report receipt -> USB feedback submission", &mut timings);
    println!("presses={presses:?}\nreleases={releases:?}");
    if presses.iter().sum::<u32>() == 0 {
        bail!("no key presses received; interactive input remains unverified");
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.is_empty() && (args.len() != 2 || !matches!(args[0].as_str(), "--writes" | "--feedback")) {
        bail!("usage: d6_probe [--writes COUNT | --feedback SECONDS]");
    }
    let api = HidApi::new()?;
    for info in api.device_list().filter(|d| d.vendor_id() == deck::VENDOR_ID) {
        println!(
            "USB {:04x}:{:04x} usage={:04x}:{:04x} interface={} product={:?}",
            info.vendor_id(),
            info.product_id(),
            info.usage_page(),
            info.usage(),
            info.interface_number(),
            info.product_string()
        );
        if info.usage_page() == deck::CONTROL_USAGE_PAGE {
            let dev = info.open_device(&api)?;
            let mut descriptor = [0; 4096];
            match dev.get_report_descriptor(&mut descriptor) {
                Ok(n) => println!("report_descriptor={:02x?}", &descriptor[..n]),
                Err(e) => println!("report_descriptor unavailable: {e}"),
            }
        }
    }
    let deck = Deck::open()?;
    println!("PASS: Portfifine opened the connected D6 without writing to it");
    println!(
        "revision={:?} output_payload={} image={}px",
        deck.revision(),
        deck.revision().output_payload(),
        deck.revision().image_size()
    );
    if args.len() == 2 {
        exercise(&deck, &args[0], args[1].parse().context("invalid count/seconds")?)?;
    }
    Ok(())
}
