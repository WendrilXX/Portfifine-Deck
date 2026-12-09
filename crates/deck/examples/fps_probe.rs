//! Measures how many key images per second the deck accepts over USB.
//! Run with the Portfifine core closed:  cargo run --release -p deck --example fps_probe

use std::time::{Duration, Instant};

use deck::{encode_key_image_for_revision, Deck, KeyPos, KEY_COUNT, KEY_IMAGE_SIZE};
use image::{Rgb, RgbImage};

fn flat(i: u32) -> RgbImage {
    RgbImage::from_pixel(KEY_IMAGE_SIZE, KEY_IMAGE_SIZE, Rgb([(i * 37 % 255) as u8, (i * 91 % 255) as u8, 120]))
}

/// High-detail image (worst case for JPEG size).
fn noisy(seed: u32) -> RgbImage {
    let mut s = seed.wrapping_mul(2654435761).max(1);
    RgbImage::from_fn(KEY_IMAGE_SIZE, KEY_IMAGE_SIZE, |_, _| {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        Rgb([s as u8, (s >> 8) as u8, (s >> 16) as u8])
    })
}

fn run(deck: &Deck, frames: &[Vec<u8>], keys: &[KeyPos], label: &str) -> anyhow::Result<f64> {
    let secs = Duration::from_secs(4);
    let start = Instant::now();
    let mut n = 0usize;
    while start.elapsed() < secs {
        for k in keys {
            deck.set_key_jpeg(*k, &frames[n % frames.len()])?;
        }
        deck.flush()?;
        n += 1;
    }
    let rate = n as f64 / start.elapsed().as_secs_f64();
    let avg = frames.iter().map(Vec::len).sum::<usize>() / frames.len();
    println!(
        "{label:<34} {rate:6.1} atualizações/s  (JPEG médio {:.1} KB, {:.0} KB/s)",
        avg as f64 / 1024.0,
        rate * keys.len() as f64 * avg as f64 / 1024.0
    );
    Ok(rate)
}

fn main() -> anyhow::Result<()> {
    let deck = Deck::open()?;
    deck.init(60)?;
    let encode = |img: &RgbImage| encode_key_image_for_revision(img, 90, 0, deck.revision()).unwrap();
    let flat_frames: Vec<_> = (0..8).map(|i| encode(&flat(i))).collect();
    let noisy_frames: Vec<_> = (0..8).map(|i| encode(&noisy(i + 1))).collect();
    let one = [KeyPos::from_index(7)];
    let all: Vec<KeyPos> = (0..KEY_COUNT as usize).map(KeyPos::from_index).collect();
    run(&deck, &flat_frames, &one, "1 tecla, imagem lisa")?;
    run(&deck, &noisy_frames, &one, "1 tecla, imagem detalhada")?;
    run(&deck, &flat_frames, &all, "15 teclas, imagem lisa")?;
    run(&deck, &noisy_frames, &all, "15 teclas, imagem detalhada")?;
    deck.init(60)?;
    Ok(())
}
