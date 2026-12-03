//! Finds the real key image size: paints keys with frames of different sizes.
//! Run with the Portfifine core closed:  cargo run -p deck --example size_probe
//!
//! Each key shows its size in the middle and a 3 px frame (red top, green right,
//! blue bottom, yellow left). The right size is the one whose frame touches all four
//! edges of the screen without being cut.

use std::time::Duration;

use deck::{Deck, KeyPos};
use image::{codecs::jpeg::JpegEncoder, imageops, Rgb, RgbImage};

const SIZES: [u32; 15] = [72, 80, 85, 88, 90, 92, 94, 96, 98, 100, 104, 108, 112, 120, 128];

fn frame(size: u32) -> RgbImage {
    let mut img = RgbImage::from_pixel(size, size, Rgb([40, 40, 40]));
    let t = 3;
    for y in 0..size {
        for x in 0..size {
            let c = if y < t {
                Some([255, 0, 0])
            } else if x >= size - t {
                Some([0, 255, 0])
            } else if y >= size - t {
                Some([0, 80, 255])
            } else if x < t {
                Some([255, 220, 0])
            } else {
                None
            };
            if let Some(c) = c {
                img.put_pixel(x, y, Rgb(c));
            }
        }
    }
    // Draw the size as a bar code of white blocks: tens then units (readable without fonts).
    let (tens, units) = (size / 10, size % 10);
    for (row, count) in [(size / 2 - 8, tens), (size / 2 + 4, units)] {
        for i in 0..count {
            let x0 = 8 + i * 6;
            for y in row..row + 5 {
                for x in x0..(x0 + 4).min(size - 4) {
                    img.put_pixel(x, y, Rgb([255, 255, 255]));
                }
            }
        }
    }
    img
}

fn jpeg(img: &RgbImage) -> Vec<u8> {
    let rotated = imageops::rotate180(img);
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 95).encode_image(&rotated).unwrap();
    out
}

fn main() -> anyhow::Result<()> {
    // Optional: sizes on the command line replace the default list.
    let custom: Vec<u32> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let sizes: Vec<u32> = if custom.is_empty() { SIZES.to_vec() } else { custom };
    let deck = Deck::open()?;
    deck.init(80)?;
        for (i, size) in sizes.iter().enumerate().take(15) {
        deck.set_key_jpeg(KeyPos::from_index(i), &jpeg(&frame(*size)))?;
    }
    deck.flush()?;
    println!("Tamanhos por tecla (da superior esquerda à inferior direita):");
    for row in sizes.chunks(5) {
        println!("  {}", row.iter().map(|s| format!("{s:>4}")).collect::<String>());
    }
    println!("Mantendo por 60 s…");
    for _ in 0..6 {
        std::thread::sleep(Duration::from_secs(10));
        deck.keep_alive()?;
    }
    Ok(())
}
