//! Thread that owns the deck: reconnects automatically, renders and pushes key faces, plays
//! animations (GIF keys and backgrounds) within the USB budget measured on the D6, handles the
//! deck orientation and reports key events in logical (as-seen) positions.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use deck::{encode_key_image_for_revision, Deck, DeckEvent, KeyPos, Revision, KEY_COUNT};
use deckcore::{layout, KeyFace};

use crate::keyart;

#[path = "rgb.rs"]
mod rgb;

pub enum Command {
    /// Face for a logical key position.
    Face(usize, KeyFace),
    Brightness(u8),
    RgbSync(bool),
    /// Deck turned clockwise by this many degrees.
    Rotation(u16),
    /// Serial number of the deck to use when several are connected.
    Device(Option<String>),
}

pub enum Signal {
    Connected {
        serial: Option<String>,
        devices: Vec<String>,
        firmware: Option<String>,
        model: String,
        side_rgb: bool,
    },
    /// The deck cannot be opened; `fifine` = the official app is running and holds it.
    Unavailable {
        fifine: bool,
        /// Product ids of D6-like decks that [`deck::SPECS`] doesn't list.
        unknown: Vec<u16>,
    },
    /// Listing the USB devices is taking too long: Windows has a stuck device.
    Slow,
    /// Key event at a logical (as-seen) position.
    Key {
        index: usize,
        down: bool,
    },
}

/// After this long without an answer from Windows' HID enumeration, tell the user why.
const SLOW_AFTER: Duration = Duration::from_secs(6);
const KEEP_ALIVE_EVERY: Duration = Duration::from_secs(10);
const RETRY_EVERY: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(15);
/// USB budget: key updates and bytes per second for animations.
const MAX_UPDATES_PER_SEC: f64 = 60.0;
const MAX_BYTES_PER_SEC: f64 = 1_500_000.0;
const ANIMATION_QUALITY: u8 = 75;
const STILL_QUALITY: u8 = 90;

/// Pre-encoded animation playing on one physical key.
struct Animation {
    frames: Vec<(Vec<u8>, Duration)>,
    index: usize,
    next_at: Instant,
}

/// Token buckets limiting how much animation traffic goes to the deck.
struct Budget {
    updates: f64,
    bytes: f64,
    at: Instant,
}

impl Budget {
    fn new() -> Self {
        // Start at the burst cap (a quarter second of credit), never a full second at once.
        Self { updates: MAX_UPDATES_PER_SEC / 4.0, bytes: MAX_BYTES_PER_SEC / 4.0, at: Instant::now() }
    }

    fn refill(&mut self, now: Instant) {
        let dt = now.duration_since(self.at).as_secs_f64();
        self.at = now;
        self.updates = (self.updates + dt * MAX_UPDATES_PER_SEC).min(MAX_UPDATES_PER_SEC / 4.0);
        self.bytes = (self.bytes + dt * MAX_BYTES_PER_SEC).min(MAX_BYTES_PER_SEC / 4.0);
    }

    fn take(&mut self, bytes: usize) -> bool {
        if self.updates >= 1.0 && self.bytes >= bytes as f64 {
            self.updates -= 1.0;
            self.bytes -= bytes as f64;
            true
        } else {
            false
        }
    }
}

/// Animations are built off the deck thread (decoding and encoding take a while).
struct Built {
    physical: usize,
    generation: u64,
    frames: Vec<(Vec<u8>, Duration)>,
}

/// Starts the deck thread. `on_signal` runs on that thread, so key presses reach the engine
/// without passing through the UI.
pub fn spawn(on_signal: impl Fn(Signal) + Send + Sync + 'static) -> Sender<Command> {
    let (tx, rx) = mpsc::channel();
    let signal = Arc::new(on_signal);
    let for_watchdog = signal.clone();
    // Opening the deck first lists every HID device, which can block for a minute or more when
    // one of them is stuck. A watchdog says so while the deck thread is still waiting.
    let watchdog = move |done: Arc<AtomicBool>| {
        let signal = for_watchdog.clone();
        let _ = thread::Builder::new().name("deck-watchdog".into()).spawn(move || {
            thread::sleep(SLOW_AFTER);
            if !done.load(Ordering::Relaxed) {
                signal(Signal::Slow);
            }
        });
    };
    thread::Builder::new()
        .name("deck".into())
        .spawn(move || run(rx, move |s| signal(s), watchdog))
        .expect("spawning deck thread");
    tx
}

fn run(commands: Receiver<Command>, on_signal: impl Fn(Signal), watchdog: impl Fn(Arc<AtomicBool>)) {
    let mut brightness = 80u8;
    let mut sync_rgb = false;
    let mut rotation = 0u16;
    let mut preferred: Option<String> = None;
    let mut connected = false;
    // What we last reported while offline, to only signal changes.
    let mut reported: Option<(bool, Vec<u16>)> = None;
    let (built_tx, built) = mpsc::channel::<Built>();
    let mut generations = [0u64; KEY_COUNT as usize];
    loop {
        let done = Arc::new(AtomicBool::new(false));
        watchdog(done.clone());
        let opened = Deck::open_preferred(preferred.as_deref());
        done.store(true, Ordering::Relaxed);
        let deck = match opened {
            Ok(d) => d,
            Err(e) => {
                let fifine = winsys::process::is_running(winsys::process::FIFINE_EXE);
                let unknown = deck::unrecognized();
                if connected || reported.as_ref() != Some(&(fifine, unknown.clone())) {
                    winsys::log::warn(format!("deck unavailable (fifine running: {fifine}, unknown ids: {unknown:04x?}): {e:#}"));
                    on_signal(Signal::Unavailable { fifine, unknown: unknown.clone() });
                    connected = false;
                    reported = Some((fifine, unknown));
                }
                // Offline: faces are re-sent by the engine on reconnect.
                let deadline = Instant::now() + RETRY_EVERY;
                while Instant::now() < deadline {
                    match commands.recv_timeout(Duration::from_millis(100)) {
                        Ok(Command::Brightness(b)) => brightness = b,
                        Ok(Command::RgbSync(enabled)) => sync_rgb = enabled,
                        Ok(Command::Rotation(r)) => rotation = r,
                        Ok(Command::Device(d)) => preferred = d,
                        Ok(Command::Face(..)) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                continue;
            }
        };

        let mut animations: Vec<Option<Animation>> = (0..KEY_COUNT).map(|_| None).collect();
        let mut budget = Budget::new();
        let mut rgb = rgb::WindowsAccentSync::new(deck.revision().supports_side_rgb());
        if let Err(error) = rgb.configure(sync_rgb) {
            winsys::log::warn(format!("configuring side RGB: {error}"));
        }
        let session = (|| -> anyhow::Result<bool> {
            deck.init(brightness)?;
            connected = true;
            reported = None;
            winsys::log::info(format!(
                "deck connected ({:?}, {} byte output, serial {:?})",
                deck.revision(),
                deck.revision().output_payload(),
                deck.serial()
            ));
            on_signal(Signal::Connected {
                serial: deck.serial().map(Into::into),
                devices: deck::list_serials(),
                firmware: deck::firmware_version(deck.serial()),
                model: deck.revision().name().to_string(),
                side_rgb: deck.revision().supports_side_rgb(),
            });

            let mut last_ka = Instant::now();
            loop {
                if let Some(ev) = deck.read_event(POLL)? {
                    let (pos, down) = match ev {
                        DeckEvent::Pressed(p) => (p, true),
                        DeckEvent::Released(p) => (p, false),
                    };
                    on_signal(Signal::Key { index: layout::to_logical(rotation, pos.index()), down });
                }

                // Coalesce: only the newest face per key is rendered and sent.
                let mut faces: BTreeMap<usize, KeyFace> = BTreeMap::new();
                loop {
                    match commands.try_recv() {
                        Ok(Command::Face(k, face)) => {
                            faces.insert(k, face);
                        }
                        Ok(Command::Brightness(b)) => {
                            let prev = brightness;
                            brightness = b;
                            if b == 0 && prev > 0 {
                                deck.sleep()?;
                            } else if b > 0 && prev == 0 {
                                deck.wake(b)?;
                                if sync_rgb {
                                    let _ = rgb.configure(false);
                                    let _ = rgb.configure(true);
                                }
                            } else {
                                deck.set_brightness(b)?;
                            }
                        }
                        Ok(Command::RgbSync(enabled)) => {
                            sync_rgb = enabled;
                            if let Err(error) = rgb.configure(enabled) {
                                winsys::log::warn(format!("configuring side RGB: {error}"));
                            }
                        }
                        Ok(Command::Device(d)) => {
                            preferred = d;
                            // Switch now if the chosen deck is connected and is not this one.
                            if let Some(want) = &preferred {
                                if deck.serial() != Some(want.as_str()) && deck::list_serials().contains(want) {
                                    return Ok(false);
                                }
                            }
                        }
                        Ok(Command::Rotation(r)) => {
                            rotation = r;
                            // The engine re-sends every face after a rotation.
                            animations.iter_mut().for_each(|a| *a = None);
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return Ok(true),
                    }
                }
                let turn = layout::image_turn(rotation);
                let mut dirty = false;
                if brightness > 0 {
                    for (k, face) in &faces {
                        let physical = layout::to_physical(rotation, *k);
                        generations[physical] += 1;
                        animations[physical] = None;
                        let jpeg =
                            encode_key_image_for_revision(&keyart::render(face), STILL_QUALITY, turn, deck.revision())?;
                        deck.set_key_jpeg(KeyPos::from_index(physical), &jpeg)?;
                        dirty = true;
                        if is_animated(face) {
                            spawn_builder(
                                face.clone(),
                                physical,
                                generations[physical],
                                turn,
                                deck.revision(),
                                built_tx.clone(),
                            );
                        }
                    }
                }

                // Animations that finished building.
                while let Ok(b) = built.try_recv() {
                    if b.generation == generations[b.physical] && !b.frames.is_empty() {
                        animations[b.physical] =
                            Some(Animation { frames: b.frames, index: 0, next_at: Instant::now() });
                    }
                }

                // Play due frames within the budget (paused while the screen is off).
                let now = Instant::now();
                budget.refill(now);
                if brightness > 0 {
                    let mut due: Vec<usize> = (0..KEY_COUNT as usize)
                        .filter(|&p| animations[p].as_ref().is_some_and(|a| a.next_at <= now))
                        .collect();
                    due.sort_by_key(|&p| animations[p].as_ref().map(|a| a.next_at));
                    for p in due {
                        let a = animations[p].as_mut().unwrap();
                        let (jpeg, delay) = &a.frames[a.index];
                        if !budget.take(jpeg.len()) {
                            break; // over budget: these keys simply wait for the next round
                        }
                        deck.set_key_jpeg(KeyPos::from_index(p), jpeg)?;
                        a.index = (a.index + 1) % a.frames.len();
                        a.next_at = (a.next_at + *delay).max(now);
                        dirty = true;
                    }
                }
                if dirty {
                    deck.flush()?;
                }

                if brightness > 0 {
                    // Keep RGB outside the entire LCD batch; it never adds image commits or pauses.
                    rgb.update(|color| deck.set_side_rgb(color))?;

                    if last_ka.elapsed() >= KEEP_ALIVE_EVERY {
                        deck.keep_alive()?;
                        last_ka = Instant::now();
                    }
                }
            }
        })();
        drop(rgb); // Release colour notifications before the reconnect delay.

        match session {
            Ok(true) => return, // app is shutting down
            Ok(false) | Err(_) => {
                if let Err(e) = &session {
                    winsys::log::warn(format!("deck session ended: {e:#}"));
                }
                if connected {
                    on_signal(Signal::Unavailable { fifine: false, unknown: Vec::new() });
                    connected = false;
                }
                thread::sleep(RETRY_EVERY);
            }
        }
    }
}

fn is_gif(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".gif")
}

fn is_animated(face: &KeyFace) -> bool {
    matches!(&face.icon, deckcore::FaceIcon::File(p) if is_gif(p))
        || face.background.as_ref().is_some_and(|b| is_gif(&b.path))
}

/// Renders and encodes every frame of an animated face on a short-lived thread.
fn spawn_builder(face: KeyFace, physical: usize, generation: u64, turn: u16, revision: Revision, tx: Sender<Built>) {
    let _ = thread::Builder::new().name("anim-build".into()).spawn(move || {
        let Some(frames) = keyart::render_animation(&face) else { return };
        let frames = frames
            .iter()
            .filter_map(|(img, d)| {
                encode_key_image_for_revision(img, ANIMATION_QUALITY, turn, revision).ok().map(|j| (j, *d))
            })
            .collect();
        let _ = tx.send(Built { physical, generation, frames });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_caps_updates_and_bytes() {
        let mut b = Budget::new();
        let start = b.at;
        // Burst: at most a quarter second of credit.
        let burst = (0..100).take_while(|_| b.take(1000)).count();
        assert_eq!(burst, (MAX_UPDATES_PER_SEC / 4.0) as usize);
        // One second later the rate is back to the cap, not more.
        b.refill(start + Duration::from_secs(1));
        let next = (0..100).take_while(|_| b.take(1000)).count();
        assert_eq!(next, (MAX_UPDATES_PER_SEC / 4.0) as usize);
        // Big frames hit the byte limit first.
        b.refill(start + Duration::from_secs(2));
        let big = (0..100).take_while(|_| b.take(200_000)).count();
        assert!(big <= 2, "{big}");
    }
}
