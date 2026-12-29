//! Renders the image shown on a physical key from the engine's [`KeyFace`]: page background
//! tile, key image (PNG/JPEG/SVG/GIF, Spotify art), glyphs and the title. Animated GIFs (as key
//! image or page background) produce a list of frames.

use std::fs::File;
use std::io::BufReader;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ab_glyph::{point, Font, FontVec, PxScale, ScaleFont};
use deck::KEY_IMAGE_SIZE;
use deckcore::{Background, FaceIcon, KeyFace, TitlePos};
use image::{imageops, AnimationDecoder, Rgb, RgbImage, Rgba, RgbaImage};

use crate::spotify;

const FONT_CANDIDATES: &[&str] = &[
    r"C:\Windows\Fonts\segoeuib.ttf",
    r"C:\Windows\Fonts\arialbd.ttf",
    r"C:\Windows\Fonts\arial.ttf",
];
/// Longest animation kept in memory per GIF.
const MAX_FRAMES: usize = 120;
/// Fastest frame rate sent to the deck (USB budget measured on the D6).
pub const MIN_FRAME: Duration = Duration::from_millis(67);
const GIF_CACHE: usize = 6;
/// Largest single GIF kept decoded in memory, and the whole cache.
const MAX_CACHED_GIF_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;

const K: u32 = KEY_IMAGE_SIZE;

fn font() -> Option<&'static FontVec> {
    static FONT: OnceLock<Option<FontVec>> = OnceLock::new();
    FONT.get_or_init(|| {
        FONT_CANDIDATES
            .iter()
            .find_map(|p| std::fs::read(p).ok().and_then(|b| FontVec::try_from_vec(b).ok()))
    })
    .as_ref()
}

/// Scales a measurement designed for an 85 px key to the real key size.
fn s(v: f32) -> f32 {
    v * K as f32 / 85.0
}

fn su(v: u32) -> u32 {
    s(v as f32).round() as u32
}

fn rgb(c: u32) -> Rgb<u8> {
    Rgb([(c >> 16) as u8, (c >> 8) as u8, c as u8])
}

// ---------- GIF frames (cached) ----------

type Frames = Arc<Vec<(RgbaImage, Duration)>>;

fn is_gif(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".gif")
}

/// Decoded GIF frames, each scaled to `w`×`h` ("cover"), cached by path and size.
fn gif_frames(path: &str, w: u32, h: u32) -> Option<Frames> {
    static CACHE: OnceLock<Mutex<Vec<((String, u32, u32), Frames)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let key = (path.to_string(), w, h);
    if let Some((_, f)) = cache.lock().unwrap().iter().find(|(k, _)| *k == key) {
        return Some(f.clone());
    }
    let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(File::open(path).ok()?)).ok()?;
    let mut frames = Vec::new();
    for frame in decoder.into_frames().take(MAX_FRAMES) {
        let frame = frame.ok()?;
        let (n, d) = frame.delay().numer_denom_ms();
        let ms = if d == 0 { 100 } else { n / d };
        let delay = Duration::from_millis(if ms == 0 { 100 } else { ms as u64 }).max(MIN_FRAME);
        frames.push((cover(frame.buffer(), w, h), delay));
    }
    if frames.is_empty() {
        return None;
    }
    let frames: Frames = Arc::new(frames);
    // Decoded frames are big (a 640×384 background is ~1 MB per frame): only cache what fits.
    let bytes = |f: &Frames| f.len() * (w * h * 4) as usize;
    if bytes(&frames) <= MAX_CACHED_GIF_BYTES {
        let mut c = cache.lock().unwrap();
        c.push((key, frames.clone()));
        while c.len() > GIF_CACHE || c.iter().map(|(k, f)| f.len() * (k.1 * k.2 * 4) as usize).sum::<usize>() > MAX_CACHE_BYTES {
            c.remove(0);
        }
    }
    Some(frames)
}

/// Scales to fill `w`×`h`, cropping the overflow (CSS "cover").
fn cover(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (iw, ih) = img.dimensions();
    let scale = (w as f32 / iw as f32).max(h as f32 / ih as f32);
    let (sw, sh) = (((iw as f32 * scale).ceil() as u32).max(w), ((ih as f32 * scale).ceil() as u32).max(h));
    let scaled = imageops::resize(img, sw, sh, imageops::FilterType::Triangle);
    imageops::crop_imm(&scaled, (sw - w) / 2, (sh - h) / 2, w, h).to_image()
}

fn tile(full: &RgbaImage, b: &Background) -> RgbaImage {
    imageops::crop_imm(full, b.col as u32 * K, b.row as u32 * K, K, K).to_image()
}

/// Background tile for a key: (still tile, animated tiles).
fn background_tile(b: &Background) -> (Option<RgbaImage>, Option<Vec<(RgbaImage, Duration)>>) {
    let (w, h) = (b.cols as u32 * K, b.rows as u32 * K);
    if is_gif(&b.path) {
        if let Some(frames) = gif_frames(&b.path, w, h) {
            let tiles: Vec<_> = frames.iter().map(|(f, d)| (tile(f, b), *d)).collect();
            let first = tiles.first().map(|(t, _)| t.clone());
            return (first, (tiles.len() > 1).then_some(tiles));
        }
    }
    let full = image::open(&b.path).ok().map(|i| cover(&i.to_rgba8(), w, h));
    (full.map(|f| tile(&f, b)), None)
}

// ---------- built-in icons ----------

/// The editor's line icons, embedded so the deck draws the same pictures.
fn symbol_svg(name: &str) -> Option<&'static str> {
    macro_rules! svg {
        ($f:literal) => {
            include_str!(concat!("../../editor/assets/icons/", $f, ".svg"))
        };
    }
    Some(match name {
        "keyboard" => svg!("keyboard"),
        "open" => svg!("open"),
        "type" => svg!("type"),
        "sun" => svg!("sun"),
        "sun-dim" => svg!("sun-dim"),
        "monitor" => svg!("monitor"),
        "activity" => svg!("activity"),
        "folder" => svg!("folder"),
        "calculator" => svg!("calculator"),
        "settings" => svg!("settings"),
        "screenshot" => svg!("screenshot"),
        "lock" => svg!("lock"),
        "moon" => svg!("moon"),
        "volume" => svg!("volume"),
        "volume-low" => svg!("volume-low"),
        "volume-x" => svg!("volume-x"),
        "mic" => svg!("mic"),
        "speaker" => svg!("speaker"),
        "stop" => svg!("stop"),
        "timer" => svg!("timer"),
        "power" => svg!("power"),
        "play" => svg!("play"),
        "skip-next" => svg!("skip-next"),
        "skip-prev" => svg!("skip-prev"),
        "music" => svg!("music"),
        "record" => svg!("record"),
        "pause" => svg!("pause"),
        "broadcast" => svg!("broadcast"),
        "video" => svg!("video"),
        "replay" => svg!("replay"),
        "layers" => svg!("layers"),
        "clapper" => svg!("clapper"),
        "eye" => svg!("eye"),
        "scroll" => svg!("scroll"),
        "cursor" => svg!("cursor"),
        "mouse" => svg!("mouse"),
        "shuffle" => svg!("shuffle"),
        "repeat" => svg!("repeat"),
        "carousel" => svg!("carousel"),
        "list" => svg!("list"),
        "toggle" => svg!("toggle"),
        "arrow-left" => svg!("arrow-left"),
        "arrow-right" => svg!("arrow-right"),
        "headphones" => svg!("headphones"),
        "phone" => svg!("phone"),
        "phone-off" => svg!("phone-off"),
        _ => return None,
    })
}

/// Draws a line icon in `tint`, `size` px wide, centred at (`K`/2, `center_y`).
fn draw_symbol(img: &mut RgbImage, name: &str, tint: u32, size: u32, center_y: f32) {
    use resvg::{tiny_skia, usvg};
    let Some(svg) = symbol_svg(name) else { return };
    let svg = svg.replace("stroke=\"#000\"", &format!("stroke=\"#{tint:06x}\""));
    let Ok(tree) = usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default()) else { return };
    let Some(mut pixmap) = tiny_skia::Pixmap::new(size, size) else { return };
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let left = (K - size) / 2;
    let top = (center_y - size as f32 / 2.0).max(0.0) as u32;
    let data = pixmap.data();
    for y in 0..size {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            let a = data[i + 3] as f32 / 255.0;
            if a <= 0.0 || left + x >= K || top + y >= K {
                continue;
            }
            // Premultiplied: colour + background × (1 − alpha).
            let d = img.get_pixel_mut(left + x, top + y);
            for c in 0..3 {
                d.0[c] = (data[i + c] as f32 + d.0[c] as f32 * (1.0 - a)).min(255.0) as u8;
            }
        }
    }
}

// ---------- public API ----------

/// A still image for the key (first frame of animations).
pub fn render(face: &KeyFace) -> RgbImage {
    let bg = face.background.as_ref().and_then(|b| background_tile(b).0);
    let icon = icon_image(face).map(|(still, _)| still);
    compose(face, bg.as_ref(), icon.as_ref())
}

/// Frames for animated keys (GIF image or GIF background); `None` for still keys.
pub fn render_animation(face: &KeyFace) -> Option<Vec<(RgbImage, Duration)>> {
    if let Some((_, Some(frames))) = icon_image(face) {
        let bg = face.background.as_ref().and_then(|b| background_tile(b).0);
        return Some(frames.iter().map(|(f, d)| (compose(face, bg.as_ref(), Some(f)), *d)).collect());
    }
    let (_, Some(tiles)) = face.background.as_ref().map(background_tile)? else { return None };
    let icon = icon_image(face).map(|(still, _)| still);
    Some(tiles.iter().map(|(t, d)| (compose(face, Some(t), icon.as_ref()), *d)).collect())
}

/// The key's own picture as RGBA (with transparency), plus GIF frames if animated.
fn icon_image(face: &KeyFace) -> Option<(RgbaImage, Option<Frames>)> {
    match &face.icon {
        FaceIcon::Spotify(cmd) => decode_rgba(spotify::icon(*cmd)).map(|i| (i, None)),
        FaceIcon::Art(bytes) => decode_rgba(bytes).map(|i| (i, None)),
        FaceIcon::File(path) if is_gif(path) => {
            let frames = gif_frames(path, K, K)?;
            let first = frames[0].0.clone();
            Some((first, (frames.len() > 1).then_some(frames)))
        }
        FaceIcon::File(path) if path.to_ascii_lowercase().ends_with(".svg") => {
            svg_rgba(&std::fs::read(path).ok()?).map(|i| (i, None))
        }
        FaceIcon::File(path) => decode_rgba(&std::fs::read(path).ok()?).map(|i| (i, None)),
        _ => None,
    }
}

fn decode_rgba(bytes: &[u8]) -> Option<RgbaImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    Some(imageops::resize(&img, K, K, imageops::FilterType::Lanczos3))
}

fn svg_rgba(bytes: &[u8]) -> Option<RgbaImage> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let size = K as f32;
    let (w, h) = (tree.size().width(), tree.size().height());
    let scale = size / w.max(h);
    let transform =
        tiny_skia::Transform::from_scale(scale, scale).post_translate((size - w * scale) / 2.0, (size - h * scale) / 2.0);
    let mut pixmap = tiny_skia::Pixmap::new(K, K)?;
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    // tiny-skia stores premultiplied alpha.
    let data = pixmap.data();
    Some(RgbaImage::from_fn(K, K, |x, y| {
        let i = ((y * K + x) * 4) as usize;
        let a = data[i + 3];
        let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255) / a as u32).min(255) as u8 };
        Rgba([un(data[i]), un(data[i + 1]), un(data[i + 2]), a])
    }))
}

/// Draws a key: background (tile or colour) → picture → glyph → dim → title.
fn compose(face: &KeyFace, bg: Option<&RgbaImage>, picture: Option<&RgbaImage>) -> RgbImage {
    let mut img = RgbImage::from_pixel(K, K, rgb(face.color));
    if let Some(t) = bg {
        over(&mut img, t);
    }
    if let Some(p) = picture {
        over(&mut img, p);
    }
    let has_picture = picture.is_some() || bg.is_some();
    let has_title = !face.title.is_empty();
    // Line icons sit a little higher when a title goes under them.
    let (icon_px, icon_y) = if has_title { (su(42), K as f32 * 0.40) } else { (su(50), K as f32 / 2.0) };
    match &face.icon {
        FaceIcon::Symbol { name, tint } => draw_symbol(&mut img, name, *tint, icon_px, icon_y),
        FaceIcon::Back | FaceIcon::PreviousPage => draw_symbol(&mut img, "arrow-left", 0xffffff, icon_px, icon_y),
        FaceIcon::NextPage => draw_symbol(&mut img, "arrow-right", 0xffffff, icon_px, icon_y),
        FaceIcon::Profile => draw_symbol(&mut img, "layers", 0xffffff, icon_px, icon_y),
        FaceIcon::Folder => draw_symbol(&mut img, "folder", 0xf2c14e, icon_px, icon_y),
        _ => {}
    }
    if face.dim {
        dim_with_pause(&mut img);
    }
    if has_title {
        let has_icon = !matches!(face.icon, FaceIcon::None);
        title(&mut img, face, has_picture || has_icon, has_picture);
    }
    img
}

/// Alpha-blends `top` over `img`.
fn over(img: &mut RgbImage, top: &RgbaImage) {
    for (x, y, p) in top.enumerate_pixels() {
        let a = p.0[3] as f32 / 255.0;
        if a <= 0.0 {
            continue;
        }
        let d = img.get_pixel_mut(x, y);
        for c in 0..3 {
            d.0[c] = (p.0[c] as f32 * a + d.0[c] as f32 * (1.0 - a)) as u8;
        }
    }
}

/// Darkens the image and draws a pause symbol (paused track).
fn dim_with_pause(img: &mut RgbImage) {
    for p in img.pixels_mut() {
        for c in &mut p.0 {
            *c = (*c as f32 * 0.45) as u8;
        }
    }
    let (w, h, gap) = (su(8), su(26), su(8));
    let top = (K as f32 * 0.42) as u32 - h / 2;
    let left = (K - (2 * w + gap)) / 2;
    for x0 in [left, left + w + gap] {
        for y in top..top + h {
            for x in x0..x0 + w {
                img.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
    }
}

/// Title placement: under the icon or picture, big and centred on plain keys. `shade`: there is
/// a photo or background behind, so the text gets a dark band or edge to stay readable.
fn title(img: &mut RgbImage, face: &KeyFace, over_picture: bool, shade: bool) {
    let color = face.title_color.unwrap_or(0xffffff);
    let pos = face.title_pos.unwrap_or(if over_picture { TitlePos::Bottom } else { TitlePos::Middle });
    match pos {
        TitlePos::Middle => {
            let auto = if over_picture {
                s(18.0)
            } else if face.title.chars().count() <= 2 {
                s(44.0)
            } else {
                s(26.0)
            };
            let px = face.title_size.map(|v| v as f32).unwrap_or(auto);
            draw_text(img, &face.title, K as f32 / 2.0, px, color, shade && !face.title_plain);
        }
        TitlePos::Top | TitlePos::Bottom => {
            let px = face.title_size.map(|v| v as f32).unwrap_or(s(13.0));
            let line_count = face.title.split('\n').count().max(1) as f32;
            let band = ((px * (1.25 * line_count + 0.30)).round() as u32).clamp(su(14), (K * 2) / 3);
            let y0 = if pos == TitlePos::Top { 0 } else { K - band };
            if shade && !face.title_plain {
                for y in y0..y0 + band {
                    for x in 0..K {
                        for c in &mut img.get_pixel_mut(x, y).0 {
                            *c = (*c as f32 * 0.3) as u8;
                        }
                    }
                }
            }
            draw_text(img, &face.title, y0 as f32 + band as f32 / 2.0, px, color, false);
        }
    }
}

/// Draws single- or multi-line (`\n`) text centred horizontally at `center_y`, shrinking it to fit
/// the key width and height. `outline` adds a dark edge so text stays readable over pictures.
fn draw_text(img: &mut RgbImage, label: &str, center_y: f32, start_px: f32, color: u32, outline: bool) {
    let Some(font) = font() else { return };
    if label.is_empty() {
        return;
    }
    let lines: Vec<&str> = label.split('\n').collect();
    let size = K as f32;
    let max_w = size * 0.86;
    let max_h = size * 0.86;
    let layout_line = |text: &str, px: f32| {
        let sf = font.as_scaled(PxScale::from(px));
        let mut x = 0.0;
        let mut glyphs = Vec::new();
        let mut prev = None;
        for ch in text.chars() {
            let id = sf.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, id);
            }
            glyphs.push(id.with_scale_and_position(px, point(x, sf.ascent())));
            x += sf.h_advance(id);
            prev = Some(id);
        }
        (glyphs, x, sf.ascent() - sf.descent())
    };
    let layout_all = |px: f32| {
        let mut items = Vec::with_capacity(lines.len());
        let mut max_line_w: f32 = 0.0;
        let mut line_h: f32 = 0.0;
        for line in &lines {
            let (glyphs, w, h) = layout_line(line, px);
            max_line_w = max_line_w.max(w);
            line_h = line_h.max(h);
            items.push((glyphs, w));
        }
        let step = line_h * 1.15;
        let total_h = if lines.len() <= 1 { line_h } else { line_h + step * (lines.len() - 1) as f32 };
        (items, max_line_w, line_h, step, total_h)
    };
    let mut px = start_px;
    let (mut laid, mut width, mut _line_h, mut step, mut total_h) = layout_all(px);
    while (width > max_w || total_h > max_h) && px > s(8.0) {
        px -= 1.0;
        (laid, width, _line_h, step, total_h) = layout_all(px);
    }
    let top_y = center_y - total_h / 2.0;
    let fill = rgb(color).0;
    let passes: &[(i32, i32, [u8; 3])] = if outline {
        &[(-1, 0, [0, 0, 0]), (1, 0, [0, 0, 0]), (0, -1, [0, 0, 0]), (0, 1, [0, 0, 0]), (0, 0, [255, 255, 255])]
    } else {
        &[(0, 0, [255, 255, 255])]
    };
    for (idx, (glyphs, line_w)) in laid.iter().enumerate() {
        let off_x = ((size - *line_w) / 2.0).max(size * 0.07);
        let off_y = top_y + idx as f32 * step;
        for &(dx, dy, shade) in passes {
            let ink = if (dx, dy) == (0, 0) { fill } else { shade };
            for g in glyphs.iter().cloned() {
                let Some(outlined) = font.outline_glyph(g) else { continue };
                let b = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    let x = (off_x + b.min.x) as i32 + gx as i32 + dx;
                    let y = (off_y + b.min.y) as i32 + gy as i32 + dy;
                    if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
                        return;
                    }
                    let p = img.get_pixel_mut(x as u32, y as u32);
                    for c in 0..3 {
                        p.0[c] = (p.0[c] as f32 * (1.0 - cov) + ink[c] as f32 * cov) as u8;
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(icon: FaceIcon) -> KeyFace {
        KeyFace::plain(String::new(), 0x0000ff, icon)
    }

    fn temp(name: &str) -> String {
        std::env::temp_dir().join(format!("pf-keyart-{}-{name}", std::process::id())).to_string_lossy().into_owned()
    }

    fn write_gif(path: &str, frames: &[[u8; 3]], delay_ms: u32) {
        let mut enc = image::codecs::gif::GifEncoder::new(File::create(path).unwrap());
        for c in frames {
            let img = RgbaImage::from_pixel(16, 16, Rgba([c[0], c[1], c[2], 255]));
            enc.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(delay_ms, 1))).unwrap();
        }
    }

    #[test]
    fn renders_svg_icons_over_the_key_colour() {
        let path = temp("half.svg");
        std::fs::write(&path, br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect x="0" y="0" width="5" height="10" fill="#ff0000"/></svg>"##).unwrap();
        let img = render(&face(FaceIcon::File(path.clone())));
        assert_eq!(img.dimensions(), (K, K));
        assert_eq!(img.get_pixel(5, 60).0, [255, 0, 0], "left half is the red rect");
        assert_eq!(img.get_pixel(120, 60).0, [0, 0, 255], "right half shows the key colour");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn transparent_png_pixels_take_the_key_colour() {
        let path = temp("clear.png");
        RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 0])).save(&path).unwrap();
        let mut f = face(FaceIcon::File(path.clone()));
        f.color = 0x00ff00;
        assert_eq!(render(&f).get_pixel(40, 40).0, [0, 255, 0]);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn gif_keys_animate_with_a_frame_rate_cap() {
        let path = temp("anim.gif");
        write_gif(&path, &[[255, 0, 0], [0, 255, 0], [0, 0, 255]], 10);
        let frames = render_animation(&face(FaceIcon::File(path.clone()))).expect("animated");
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[1].0.get_pixel(64, 64).0, [0, 255, 0]);
        assert!(frames.iter().all(|(_, d)| *d >= MIN_FRAME), "10 ms frames are slowed to the USB budget");
        let still = face(FaceIcon::None);
        assert!(render_animation(&still).is_none());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn background_is_cut_into_the_right_tile() {
        // 5×3 image of distinct colours: each key must get its own colour.
        let path = temp("grid.png");
        let img = RgbaImage::from_fn(5, 3, |x, y| Rgba([(x * 50) as u8, (y * 100) as u8, 7, 255]));
        img.save(&path).unwrap();
        let mut f = KeyFace::blank();
        f.background = Some(Background { path: path.clone(), col: 3, row: 2, cols: 5, rows: 3 });
        let px = render(&f).get_pixel(64, 64).0;
        assert!(px[0].abs_diff(150) < 12 && px[1].abs_diff(200) < 12, "got {px:?}");
        let _ = std::fs::remove_file(path);
    }

    /// Writes a sheet of sample keys to look at:
    /// `KEYART_SHEET=out.png cargo test -p portfifine keyart_sheet -- --ignored`
    #[test]
    #[ignore]
    fn keyart_sheet() {
        use deckcore::{symbol::action_symbol, Action, AudioCommand, MediaKey, SystemCommand};
        let samples: Vec<(Action, &str)> = vec![
            (Action::Hotkey { keys: "ctrl+c".into() }, ""),
            (Action::System { command: SystemCommand::Calculator }, ""),
            (Action::Media { key: MediaKey::PlayPause }, ""),
            (Action::Audio { command: AudioCommand::ToggleMic, amount: None }, "MIC ON"),
            (Action::Open { target: "https://github.com".into(), args: String::new() }, ""),
            (Action::Obs { command: deckcore::ObsCommand::ToggleRecord }, "Gravar"),
            (Action::Brightness { change: 10, level: None }, ""),
            (Action::System { command: SystemCommand::Lock }, "Bloquear"),
        ];
        let mut sheet = RgbImage::from_pixel((K + 8) * 5 + 8, (K + 8) * 2 + 8, Rgb([14, 15, 18]));
        for (i, (action, title)) in samples.iter().enumerate() {
            let (name, tint) = action_symbol(action).unwrap();
            let mut f = KeyFace::plain(if title.is_empty() { action.label() } else { title.to_string() }, deckcore::model::DEFAULT_COLOR, FaceIcon::Symbol { name: name.into(), tint });
            if i == 7 {
                f.title.clear();
            }
            let key = render(&f);
            imageops::overlay(&mut sheet, &key, (8 + (i as u32 % 5) * (K + 8)) as i64, (8 + (i as u32 / 5) * (K + 8)) as i64);
        }
        let mut back = KeyFace::plain("Voltar".into(), 0x1f2228, FaceIcon::Back);
        back.title.clear();
        imageops::overlay(&mut sheet, &render(&back), (8 + 3 * (K + 8)) as i64, (8 + (K + 8)) as i64);
        imageops::overlay(&mut sheet, &render(&KeyFace::plain("Pasta".into(), deckcore::model::DEFAULT_COLOR, FaceIcon::Folder)), (8 + 4 * (K + 8)) as i64, (8 + (K + 8)) as i64);
        sheet.save(std::env::var("KEYART_SHEET").unwrap_or_else(|_| temp("sheet.png"))).unwrap();
    }

    #[test]
    fn every_built_in_icon_is_embedded_and_drawn() {
        for name in deckcore::symbol::NAMES {
            assert!(symbol_svg(name).is_some(), "{name}.svg not embedded");
        }
        let f = KeyFace::plain(String::new(), 0x000000, FaceIcon::Symbol { name: "record".into(), tint: 0xff0000 });
        let img = render(&f);
        let red = img.pixels().filter(|p| p.0[0] > 200 && p.0[1] < 80).count();
        assert!(red > 50, "the tinted icon is drawn ({red} red pixels)");
    }

    #[test]
    fn title_color_and_position_are_applied() {
        let mut f = KeyFace::plain("AB".into(), 0x000000, FaceIcon::None);
        f.title_color = Some(0xff0000);
        f.title_pos = Some(TitlePos::Top);
        f.title_size = Some(30);
        let img = render(&f);
        let red_top = (0..K / 3).any(|y| (0..K).any(|x| img.get_pixel(x, y).0[0] > 200 && img.get_pixel(x, y).0[1] < 60));
        let red_bottom = (2 * K / 3..K).any(|y| (0..K).any(|x| img.get_pixel(x, y).0[0] > 200));
        assert!(red_top && !red_bottom);
    }
}
