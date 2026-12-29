//! Driver for both Fifine D6 revisions (3142:0007 and 3142:0060).
//!
//! The hardware is a Mirabox/HotSpotek "Stream Dock" with 15 LCD keys (3 rows x 5 columns).
//! The revisions share the following framing and key layout:
//!
//! * the control channel is the HID interface with usage page `0xFFA0`;
//! * output payloads are 512 bytes on PID 0007, 1024 on PID 0060; input is 512 bytes;
//! * Windows output reports include an additional zero report-id byte;
//! * LCD commands start with `CRT\0\0`; side RGB uses `CRT` without NULs; JPEGs are rotated 180 degrees;
//! * PID 0007 uses the vendor application's 100x100 key canvas; PID 0060 retains its measured 128 px format;
//! * input reports look like `ACK\0\0OK\0\0 <key> <state>` with state 1 = pressed, 0 = released;
//! * the two directions number the keys differently (both left to right):
//!   image ids 1..=15 start at the **bottom** row, input ids 1..=15 start at the **top** row.
//!
//! Callers work with [`KeyPos`] (row 0 = top row, as the user sees it); the device numbering
//! is handled by [`KeyPos::image_id`] and [`KeyPos::from_input_id`].

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use hidapi::{HidApi, HidDevice};
use image::{codecs::jpeg::JpegEncoder, imageops, RgbImage};

pub const VENDOR_ID: u16 = 0x3142;
pub const PRODUCT_ID: u16 = 0x0060;
pub const PRODUCT_ID_REV1: u16 = 0x0007;
pub const CONTROL_USAGE_PAGE: u16 = 0xFFA0;

/// How one hardware revision of the D6 talks and draws. **Adding a revision is one row in
/// [`SPECS`]**: everything else (finding the device, packet sizes, image size, the editor's
/// "model" line) follows from it. See `docs/D6_REVISIONS.md` for how to measure the values.
#[derive(Debug, PartialEq, Eq)]
pub struct Spec {
    pub product_id: u16,
    /// Shown in the editor.
    pub name: &'static str,
    /// Output report payload in bytes, without the leading report-id byte. Commands and JPEG
    /// chunks both use it; read it from the device's HID report descriptor.
    pub output_payload: usize,
    /// Native side RGB packet verified on this revision (requires rear-button PC mode).
    pub side_rgb: bool,
    /// Side of the square JPEG sent to each key.
    pub image_size: u32,
    /// Pictures move this many pixels right (the screens sit off-centre under the key caps).
    pub screen_offset_x: i32,
}

/// PID 0007, firmware V2.D6.00.002. The 512-byte payload comes from its report descriptor.
/// FIFINE Control Deck Utilities::getDeviceSize("D6") returns the 100x100 key-image canvas,
/// verified with numbered tiles on this device. This is not the entire LCD panel's resolution.
/// No horizontal correction is known for it (the 7 px of PID 0060 was measured on that device only).
static D6_REV1: Spec = Spec {
    product_id: 0x0007,
    name: "AmpliGame D6 (rev. 1)",
    output_payload: 512,
    side_rgb: true,
    image_size: 100,
    screen_offset_x: 0,
};
/// PID 0060: measured on a real device (1024-byte payload, 128 px images, 7 px to the right).
static D6_REV2: Spec = Spec {
    product_id: 0x0060,
    name: "AmpliGame D6 (rev. 2)",
    output_payload: 1024,
    side_rgb: false,
    image_size: KEY_IMAGE_SIZE,
    screen_offset_x: SCREEN_OFFSET_X,
};

/// Every revision Portfifine knows.
pub static SPECS: [&Spec; 2] = [&D6_REV1, &D6_REV2];

/// Wire and image parameters belong to the connected device, not a global override.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Revision(&'static Spec);

impl std::fmt::Debug for Revision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (USB {:04x}:{:04x})", self.0.name, VENDOR_ID, self.0.product_id)
    }
}

impl Revision {
    /// The revision that uses this USB product id, if Portfifine knows it.
    pub fn from_product_id(pid: u16) -> Option<Self> {
        SPECS.iter().find(|s| s.product_id == pid).map(|s| Revision(s))
    }

    /// The original D6 (PID 0060): what the plain `encode_key_image*` helpers produce.
    pub const LEGACY: Revision = Revision(&D6_REV2);

    pub fn name(self) -> &'static str {
        self.0.name
    }

    pub fn product_id(self) -> u16 {
        self.0.product_id
    }

    pub fn output_payload(self) -> usize {
        self.0.output_payload
    }

    pub fn supports_side_rgb(self) -> bool {
        self.0.side_rgb
    }

    pub fn image_size(self) -> u32 {
        self.0.image_size
    }

    fn screen_offset_x(self) -> i32 {
        self.0.screen_offset_x
    }
}

/// The deck's control interface: Fifine/Mirabox vendor id, vendor usage page, usage 1.
fn looks_like_deck(vendor_id: u16, usage_page: u16, usage: u16) -> bool {
    vendor_id == VENDOR_ID && usage_page == CONTROL_USAGE_PAGE && usage == 1
}

fn is_deck(info: &hidapi::DeviceInfo) -> bool {
    looks_like_deck(info.vendor_id(), info.usage_page(), info.usage())
        && Revision::from_product_id(info.product_id()).is_some()
}

/// USB product ids of decks that look like a D6 but that [`SPECS`] doesn't list, so the editor
/// can tell the user instead of just "not found" (and they can report the id).
pub fn unrecognized() -> Vec<u16> {
    let Ok(api) = HidApi::new() else { return Vec::new() };
    let mut pids: Vec<u16> = api
        .device_list()
        .filter(|d| {
            looks_like_deck(d.vendor_id(), d.usage_page(), d.usage())
                && Revision::from_product_id(d.product_id()).is_none()
        })
        .map(|d| d.product_id())
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

pub const ROWS: u8 = 3;
pub const COLS: u8 = 5;
pub const KEY_COUNT: u8 = ROWS * COLS;
/// Canonical artwork size; encoding scales it to the connected revision.
pub const KEY_IMAGE_SIZE: u32 = 128;

/// Largest output payload of any revision in [`SPECS`] (without the report-id byte).
const OUT_PAYLOAD: usize = max_payload();

const fn max_payload() -> usize {
    let mut max = 0;
    let mut i = 0;
    while i < SPECS.len() {
        if SPECS[i].output_payload > max {
            max = SPECS[i].output_payload;
        }
        i += 1;
    }
    max
}
/// Input report payload size (without the report-id byte).
const IN_PAYLOAD: usize = 512;
const JPEG_QUALITY: u8 = 90;

/// A key position as the user sees the deck: row 0 is the top row, col 0 the left column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyPos {
    pub row: u8,
    pub col: u8,
}

impl KeyPos {
    pub fn new(row: u8, col: u8) -> Self {
        assert!(row < ROWS && col < COLS, "key position out of range");
        Self { row, col }
    }

    /// Index in reading order (0 = top-left, 14 = bottom-right).
    pub fn index(self) -> usize {
        (self.row * COLS + self.col) as usize
    }

    pub fn from_index(index: usize) -> Self {
        Self::new((index / COLS as usize) as u8, (index % COLS as usize) as u8)
    }

    pub fn all() -> impl Iterator<Item = KeyPos> {
        (0..KEY_COUNT as usize).map(Self::from_index)
    }

    /// Key number used when sending images and clear commands (rows counted from the bottom).
    pub fn image_id(self) -> u8 {
        (ROWS - 1 - self.row) * COLS + self.col + 1
    }

    /// Key number reported in input events (rows counted from the top).
    pub fn input_id(self) -> u8 {
        self.row * COLS + self.col + 1
    }

    pub fn from_input_id(id: u8) -> Option<Self> {
        if id == 0 || id > KEY_COUNT {
            return None;
        }
        Some(Self::from_index((id - 1) as usize))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeckEvent {
    Pressed(KeyPos),
    Released(KeyPos),
}

/// Parses one input report payload (without the report-id byte).
pub fn parse_input(data: &[u8]) -> Option<DeckEvent> {
    if data.len() < 11 || &data[..3] != b"ACK" {
        return None;
    }
    let pos = KeyPos::from_input_id(data[9])?;
    Some(match data[10] {
        0 => DeckEvent::Released(pos),
        _ => DeckEvent::Pressed(pos),
    })
}

/// Builds a `CRT\0\0<cmd>` command payload.
fn crt(cmd: &[u8]) -> Vec<u8> {
    let mut v = b"CRT\0\0".to_vec();
    v.extend_from_slice(cmd);
    v
}

pub mod commands {
    use super::crt;

    /// Native lampControlD6 framing: no NUL bytes after CRT.
    pub fn side_rgb(color: [u8; 3]) -> Vec<u8> {
        let mut payload = b"CRT\x41\x64\x12".to_vec();
        for _ in 0..18 {
            payload.extend_from_slice(&color);
        }
        payload
    }

    pub fn wake() -> Vec<u8> {
        crt(b"DIS")
    }
    pub fn sleep() -> Vec<u8> {
        crt(b"HAN")
    }
    pub fn brightness(percent: u8) -> Vec<u8> {
        crt(&[b'L', b'I', b'G', 0, 0, percent.min(100)])
    }
    pub fn clear_all() -> Vec<u8> {
        crt(&[b'C', b'L', b'E', 0, 0, 0, 0xff])
    }
    pub fn clear_key(image_id: u8) -> Vec<u8> {
        crt(&[b'C', b'L', b'E', 0, 0, 0, image_id])
    }
    /// Commits pending images to the screens.
    pub fn flush() -> Vec<u8> {
        crt(b"STP")
    }
    pub fn keep_alive() -> Vec<u8> {
        crt(b"CONNECT")
    }
    /// Header announcing `len` bytes of JPEG data for `image_id`.
    pub fn image_header(image_id: u8, len: usize) -> Vec<u8> {
        let mut cmd = b"BAT".to_vec();
        cmd.extend_from_slice(&(len as u32).to_be_bytes());
        cmd.push(image_id);
        crt(&cmd)
    }
}

/// Converts any RGB image to the JPEG the device expects (128x128, rotated 180 degrees).
pub fn encode_key_image(img: &RgbImage) -> Result<Vec<u8>> {
    encode_key_image_with(img, JPEG_QUALITY, 0)
}

/// Like [`encode_key_image`] with a JPEG quality and an extra clockwise turn (0/90/180/270)
/// for decks mounted sideways. Animations use a lower quality to save USB bandwidth.
pub fn encode_key_image_with(img: &RgbImage, quality: u8, turn: u16) -> Result<Vec<u8>> {
    encode_key_image_for_revision(img, quality, turn, Revision::LEGACY)
}

/// Encodes the canonical 128 px artwork for the connected hardware revision.
pub fn encode_key_image_for_revision(img: &RgbImage, quality: u8, turn: u16, revision: Revision) -> Result<Vec<u8>> {
    let turned = match turn % 360 {
        90 => imageops::rotate90(img),
        180 => imageops::rotate180(img),
        270 => imageops::rotate270(img),
        _ => img.clone(),
    };
    let img = &turned;
    let size = revision.image_size();
    let sized = if img.dimensions() == (size, size) {
        img.clone()
    } else {
        imageops::resize(img, size, size, imageops::FilterType::Lanczos3)
    };
    let sized = shift_right(&sized, revision.screen_offset_x());
    let rotated = imageops::rotate180(&sized);
    let mut out = Vec::with_capacity(8 * 1024);
    JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rotated).context("encoding key image")?;
    Ok(out)
}

/// The D6's screens sit a little to the left under the key caps: pictures move this many pixels
/// right to look centred (measured with a frame-and-cross test picture). Applied after the turn,
/// in the device's own frame, so it stays right when the deck is mounted sideways.
pub const SCREEN_OFFSET_X: i32 = 7;

/// Moves the picture `dx` pixels to the right; the uncovered edge repeats the nearest column so
/// no dark seam appears.
fn shift_right(img: &RgbImage, dx: i32) -> RgbImage {
    if dx == 0 {
        return img.clone();
    }
    let w = img.width() as i32;
    RgbImage::from_fn(img.width(), img.height(), |x, y| *img.get_pixel((x as i32 - dx).clamp(0, w - 1) as u32, y))
}

pub struct Deck {
    dev: HidDevice,
    serial: Option<String>,
    revision: Revision,
}

/// Serial numbers of every connected deck.
/// The firmware version (e.g. `V3.D6.1.009`), read the way the fifine app does: a Windows
/// input-report request (`HidD_GetInputReport`) on the control interface. Read-only; works
/// while the deck is open elsewhere. `serial` picks the deck when several are connected.
pub fn firmware_version(serial: Option<&str>) -> Option<String> {
    use windows_sys::Win32::Devices::HumanInterfaceDevice::HidD_GetInputReport;
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileA, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};

    let api = HidApi::new().ok()?;
    let info = api.device_list().find(|d| is_deck(d) && serial.is_none_or(|s| d.serial_number() == Some(s)))?;
    let mut buf = vec![0u8; 513];
    let ok = unsafe {
        let h = CreateFileA(
            info.path().as_ptr() as *const u8,
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let ok = HidD_GetInputReport(h, buf.as_mut_ptr() as *mut _, buf.len() as u32) != 0;
        CloseHandle(h);
        ok
    };
    if ok {
        parse_version(&buf)
    } else {
        None
    }
}

/// The version text inside an input report: the first run of printable characters that
/// starts with a letter (the report begins with its id byte).
fn parse_version(buf: &[u8]) -> Option<String> {
    buf.split(|&b| !(0x21..0x7f).contains(&b))
        .find(|run| run.len() >= 3 && run[0].is_ascii_alphabetic())
        .map(|run| String::from_utf8_lossy(run).into_owned())
}

pub fn list_serials() -> Vec<String> {
    let Ok(api) = HidApi::new() else { return Vec::new() };
    let mut serials: Vec<String> =
        api.device_list().filter(|d| is_deck(d)).map(|d| d.serial_number().unwrap_or("").to_string()).collect();
    serials.dedup();
    serials
}

impl Deck {
    /// Opens the first connected deck. Fails if the fifine app is holding the device.
    pub fn open() -> Result<Self> {
        Self::open_preferred(None)
    }

    /// Opens the deck with this serial number if it is connected, otherwise the first one.
    pub fn open_preferred(serial: Option<&str>) -> Result<Self> {
        let api = HidApi::new().context("initialising hidapi")?;
        let matches = |d: &&hidapi::DeviceInfo| is_deck(d);
        let info = serial
            .and_then(|s| api.device_list().filter(matches).find(|d| d.serial_number() == Some(s)))
            .or_else(|| api.device_list().find(matches))
            .ok_or_else(|| anyhow!("Fifine Control Deck not found (USB 3142:0007 or 3142:0060)"))?;
        let revision = Revision::from_product_id(info.product_id()).expect("matched D6 revision");
        let serial = info.serial_number().map(str::to_owned);
        let dev = info
            .open_device(&api)
            .context("could not open the deck; close the fifine Control Deck app if it is running")?;
        Ok(Self { dev, serial, revision })
    }

    pub fn serial(&self) -> Option<&str> {
        self.serial.as_deref()
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    fn write(&self, payload: &[u8]) -> Result<()> {
        let report = output_report(self.revision, payload)?;
        self.dev.write(&report[..self.revision.output_payload() + 1]).context("writing to the deck")?;
        Ok(())
    }

    /// Wakes the screens, sets brightness and clears every key.
    pub fn init(&self, brightness: u8) -> Result<()> {
        self.write(&commands::wake())?;
        self.write(&commands::brightness(brightness))?;
        self.write(&commands::clear_all())?;
        self.write(&commands::flush())
    }

    pub fn set_brightness(&self, percent: u8) -> Result<()> {
        self.write(&commands::brightness(percent))
    }

    pub fn sleep(&self) -> Result<()> {
        self.write(&commands::brightness(0))?;
        self.write(&commands::clear_all())?;
        self.write(&commands::flush())?;
        self.write(&commands::sleep())?;
        if self.revision.supports_side_rgb() {
            let _ = self.set_side_rgb([0, 0, 0]);
        }
        Ok(())
    }

    pub fn wake(&self, brightness: u8) -> Result<()> {
        self.write(&commands::wake())?;
        self.write(&commands::brightness(brightness))
    }

    /// Sets a persistent side RGB colour. Enter PC mode with two short rear-button presses.
    pub fn set_side_rgb(&self, color: [u8; 3]) -> Result<()> {
        if !self.revision.supports_side_rgb() {
            bail!("native side RGB has not been verified for {:?}", self.revision);
        }
        self.write(&commands::side_rgb(color))
    }

    pub fn keep_alive(&self) -> Result<()> {
        self.write(&commands::keep_alive())
    }

    /// Sends an already encoded JPEG (see [`encode_key_image`]). Call [`Deck::flush`] after a batch.
    pub fn set_key_jpeg(&self, pos: KeyPos, jpeg: &[u8]) -> Result<()> {
        self.write(&commands::image_header(pos.image_id(), jpeg.len()))?;
        for chunk in jpeg.chunks(self.revision.output_payload()) {
            self.write(chunk)?;
        }
        Ok(())
    }

    pub fn set_key_image(&self, pos: KeyPos, img: &RgbImage) -> Result<()> {
        self.set_key_jpeg(pos, &encode_key_image_for_revision(img, JPEG_QUALITY, 0, self.revision)?)
    }

    pub fn clear_key(&self, pos: KeyPos) -> Result<()> {
        self.write(&commands::clear_key(pos.image_id()))
    }

    pub fn flush(&self) -> Result<()> {
        self.write(&commands::flush())
    }

    /// Waits up to `timeout` for a key event. Unknown reports are skipped.
    pub fn read_event(&self, timeout: Duration) -> Result<Option<DeckEvent>> {
        let mut buf = [0u8; IN_PAYLOAD + 1];
        let n = self.dev.read_timeout(&mut buf, timeout.as_millis() as i32).context("reading from the deck")?;
        if n == 0 {
            return Ok(None);
        }
        // Windows hidapi keeps the report-id byte in front; skip it when present.
        let data = if buf[0] == 0 { &buf[1..n] } else { &buf[..n] };
        Ok(parse_input(data))
    }
}

fn output_report(revision: Revision, payload: &[u8]) -> Result<[u8; OUT_PAYLOAD + 1]> {
    if payload.len() > revision.output_payload() {
        bail!("payload of {} bytes exceeds the {:?} report size", payload.len(), revision);
    }
    let mut report = [0; OUT_PAYLOAD + 1];
    report[1..1 + payload.len()].copy_from_slice(payload);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_rgb_has_native_framing_and_a_verified_revision_gate() {
        let rev1 = Revision::from_product_id(PRODUCT_ID_REV1).unwrap();
        assert!(rev1.supports_side_rgb());
        assert!(!Revision::LEGACY.supports_side_rgb());
        let color = [20, 40, 80];
        let payload = commands::side_rgb(color);
        assert_eq!(payload.len(), 60);
        assert_eq!(&payload[..6], b"CRT\x41\x64\x12");
        assert!(payload[6..].as_chunks::<3>().0.iter().all(|c| *c == color));
        let report = output_report(rev1, &payload).unwrap();
        assert_eq!(rev1.output_payload() + 1, 513);
        assert_eq!(report[0], 0);
        assert_eq!(&report[1..61], payload);
        assert!(report[61..513].iter().all(|&b| b == 0));
    }

    #[test]
    fn pictures_shift_right_without_a_dark_seam() {
        // Left half red, right half blue.
        let img = RgbImage::from_fn(8, 2, |x, _| if x < 4 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) });
        let moved = shift_right(&img, 2);
        assert_eq!(moved.get_pixel(0, 0).0, [255, 0, 0], "the uncovered edge repeats the first column");
        assert_eq!(moved.get_pixel(5, 0).0, [255, 0, 0], "the red half now reaches column 5");
        assert_eq!(moved.get_pixel(6, 0).0, [0, 0, 255]);
        assert!(encode_key_image(&img).is_ok());
    }

    #[test]
    fn firmware_text_is_found_in_the_report() {
        let mut report = vec![0u8; 64];
        report[1..12].copy_from_slice(b"V3.D6.1.009");
        assert_eq!(super::parse_version(&report).as_deref(), Some("V3.D6.1.009"));
        assert_eq!(super::parse_version(&[0u8; 16]), None);
    }

    #[test]
    fn image_ids_count_from_bottom_row() {
        // Observed on hardware: image 11..15 shows on the top row, 1..5 on the bottom row.
        assert_eq!(KeyPos::new(0, 0).image_id(), 11);
        assert_eq!(KeyPos::new(0, 4).image_id(), 15);
        assert_eq!(KeyPos::new(1, 0).image_id(), 6);
        assert_eq!(KeyPos::new(2, 0).image_id(), 1);
        assert_eq!(KeyPos::new(2, 4).image_id(), 5);
    }

    #[test]
    fn input_ids_count_from_top_row() {
        // Observed on hardware: pressing the top-left key reports 1, bottom-right reports 15.
        assert_eq!(KeyPos::from_input_id(1), Some(KeyPos::new(0, 0)));
        assert_eq!(KeyPos::from_input_id(6), Some(KeyPos::new(1, 0)));
        assert_eq!(KeyPos::from_input_id(15), Some(KeyPos::new(2, 4)));
        assert_eq!(KeyPos::from_input_id(0), None);
        assert_eq!(KeyPos::from_input_id(16), None);
        for pos in KeyPos::all() {
            assert_eq!(KeyPos::from_input_id(pos.input_id()), Some(pos));
        }
    }

    #[test]
    fn parses_reports_captured_from_hardware() {
        let press = hex("41 43 4b 00 00 4f 4b 00 00 0b 01 00 00 00 00 00");
        let release = hex("41 43 4b 00 00 4f 4b 00 00 05 00 00 00 00 00 00");
        assert_eq!(parse_input(&press), Some(DeckEvent::Pressed(KeyPos::new(2, 0))));
        assert_eq!(parse_input(&release), Some(DeckEvent::Released(KeyPos::new(0, 4))));
        assert_eq!(parse_input(b"garbage-report"), None);
    }

    #[test]
    fn image_header_layout() {
        let h = commands::image_header(7, 0x1234);
        assert_eq!(h, b"CRT\0\0BAT\0\0\x12\x34\x07");
    }

    #[test]
    fn key_image_is_jpeg() {
        let img = RgbImage::from_pixel(120, 120, image::Rgb([200, 30, 30]));
        let jpg = encode_key_image(&img).unwrap();
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
    }

    #[test]
    fn the_spec_table_is_consistent() {
        // Unique ids, and values the driver can actually use.
        let mut pids: Vec<u16> = SPECS.iter().map(|s| s.product_id).collect();
        pids.sort_unstable();
        pids.dedup();
        assert_eq!(pids.len(), SPECS.len(), "one row per product id");
        for s in SPECS {
            assert!((64..=OUT_PAYLOAD).contains(&s.output_payload), "{}: payload", s.name);
            assert!((32..=KEY_IMAGE_SIZE).contains(&s.image_size), "{}: image size", s.name);
            assert!(s.screen_offset_x.abs() < 32, "{}: offset", s.name);
            assert!(!s.name.is_empty());
            // The longest command (a key image header) must fit one report.
            assert!(commands::image_header(15, 100_000).len() <= s.output_payload, "{}: commands", s.name);
        }
        assert_eq!(OUT_PAYLOAD, 1024, "the largest payload sizes the report buffer");
    }

    #[test]
    fn decks_are_told_apart_from_other_fifine_hardware() {
        assert!(looks_like_deck(0x3142, 0xFFA0, 1));
        assert!(!looks_like_deck(0x3142, 0x0001, 6), "the deck's keyboard interface");
        assert!(!looks_like_deck(0x3142, 0xFF00, 0x55aa), "the microphone's vendor interface");
        assert!(!looks_like_deck(0x046d, 0xFFA0, 1), "another vendor");
        assert_eq!(format!("{:?}", Revision::LEGACY), "AmpliGame D6 (rev. 2) (USB 3142:0060)");
    }

    #[test]
    fn revisions_preserve_distinct_packet_sizes() {
        let rev1 = Revision::from_product_id(0x0007).unwrap();
        let rev2 = Revision::from_product_id(0x0060).unwrap();
        assert_eq!(rev2, Revision::LEGACY);
        assert_eq!(Revision::from_product_id(0xa008), None); // Fifine microphone
        for (revision, size) in [(rev1, 512), (rev2, 1024)] {
            assert_eq!(revision.output_payload(), size);
            let payload = vec![0x5a; size];
            let report = output_report(revision, &payload).unwrap();
            assert_eq!(report[0], 0);
            assert_eq!(&report[1..size + 1], &payload);
            assert!(output_report(revision, &vec![0; size + 1]).is_err());
        }
    }

    #[test]
    fn both_revisions_encode_their_own_image_dimensions() {
        let img = RgbImage::from_pixel(128, 128, image::Rgb([30, 80, 120]));
        let rev1 = Revision::from_product_id(0x0007).unwrap();
        for (revision, size) in [(rev1, 100), (Revision::LEGACY, 128)] {
            let jpeg = encode_key_image_for_revision(&img, 90, 0, revision).unwrap();
            let decoded = image::load_from_memory(&jpeg).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (size, size));
        }
        assert_eq!(
            encode_key_image(&img).unwrap(),
            encode_key_image_for_revision(&img, 90, 0, Revision::LEGACY).unwrap()
        );
    }

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }
}
