//! Background services wired around the engine: deck, executor, focus watcher and Spotify.
//! Everything the editor needs to know goes out through the [`Hub`].
use deckcore::i18n::{tr, trf};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use deckcore::ipc::Event;
use deckcore::{Engine, Input, Output};

use crate::actions::Executor;
use crate::device::{self, Command, Signal};
use crate::host::Host;
use crate::hub::Hub;
use crate::obs::ObsHandle;
use crate::spotify::{self, Spotify};
use crate::storage;

const TICK: Duration = Duration::from_millis(40);
const FOREGROUND_POLL: Duration = Duration::from_millis(500);
const NOW_PLAYING_POLL: Duration = Duration::from_millis(1000);
const AUDIO_POLL: Duration = Duration::from_millis(500);
const FIFINE_POLL: Duration = Duration::from_secs(3);

/// Starts every service; returns the engine's input queue and the plugin host.
pub fn start(hub: Arc<Hub>) -> (Sender<Input>, Option<Arc<Host>>) {
    let (engine, startup) = Engine::new(storage::load());
    hub.send(Event::Snapshot { snapshot: Box::new(engine.snapshot()) });
    let (in_tx, in_rx) = mpsc::channel::<Input>();
    let spotify: Arc<Mutex<Option<Spotify>>> = Arc::new(Mutex::new(None));

    let host = match Host::start(in_tx.clone(), hub.clone()) {
        Ok(h) => Some(h),
        Err(e) => {
            winsys::log::warn(format!("plugin host unavailable: {e}"));
            None
        }
    };
    let host_for_engine = host.clone();

    let obs = {
        let (inputs, hub) = (in_tx.clone(), hub.clone());
        ObsHandle::spawn(move |status| {
            let _ = inputs.send(Input::Obs(status.clone()));
            hub.send(Event::Obs { status });
        })
    };

    let discord = {
        let (inputs, hub2) = (in_tx.clone(), hub.clone());
        let handle = crate::discord::DiscordHandle::spawn(move |status| {
            let _ = inputs.send(Input::Discord(status.clone()));
            hub2.send(Event::Discord { status });
        });
        hub.set_discord(handle.clone());
        handle
    };

    let executor = {
        let hub = hub.clone();
        Executor::spawn(spotify.clone(), obs.clone(), discord, move |message| {
            winsys::log::warn(format!("action failed: {message}"));
            hub.send(Event::Log { message })
        })
    };

    let commands = {
        let (inputs, hub) = (in_tx.clone(), hub.clone());
        device::spawn(move |signal| match signal {
            Signal::Connected { serial, devices, firmware, model, side_rgb } => {
                let _ = inputs.send(Input::DeviceReset);
                if let Some(f) = &firmware {
                    winsys::log::info(format!("deck firmware {f}"));
                }
                hub.send(Event::Connected { serial, devices, firmware, model: Some(model), side_rgb });
            }
            Signal::Unavailable { fifine, unknown } => {
                hub.send(Event::Disconnected { fifine, unknown, slow: false });
            }
            Signal::Slow => {
                winsys::log::warn("listing USB devices is taking over 6 s: a device is stuck");
                hub.send(Event::Disconnected { fifine: false, unknown: Vec::new(), slow: true });
            }
            Signal::Key { index, down } => {
                let _ = inputs.send(if down { Input::KeyDown(index) } else { Input::KeyUp(index) });
                hub.send(Event::Key { index, down });
            }
        })
    };

    let wants_now_playing = Arc::new(AtomicBool::new(engine.wants_now_playing()));
    let wants_audio = Arc::new(AtomicBool::new(engine.wants_audio()));
    let wants_herdr = Arc::new(AtomicBool::new(engine.wants_herdr()));
    let wants_agy_usage = Arc::new(AtomicBool::new(engine.wants_agy_usage()));
    let wants_claude_usage = Arc::new(AtomicBool::new(engine.wants_claude_usage()));

    // Engine thread.
    {
        let run = executor.sender();
        let wants = wants_now_playing.clone();
        let wants_audio = wants_audio.clone();
        let wants_herdr = wants_herdr.clone();
        let wants_agy_usage = wants_agy_usage.clone();
        let wants_claude_usage = wants_claude_usage.clone();
        let hub = hub.clone();
        thread::Builder::new()
            .name("engine".into())
            .spawn(move || {
                let mut engine = engine;
                let dispatch = |engine: &Engine, outputs: Vec<Output>| {
                    let mut changed = false;
                    for o in outputs {
                        match o {
                            Output::Face(k, face) => {
                                let _ = commands.send(Command::Face(k, face));
                            }
                            Output::ObsConfig(settings) => obs.configure(settings),
                            Output::PluginKeys(keys) => {
                                if let Some(h) = &host_for_engine {
                                    h.set_visible(keys);
                                }
                            }
                            Output::PluginPress { key, down } => {
                                if let Some(h) = &host_for_engine {
                                    h.press(&key, down);
                                }
                            }
                            Output::DisabledPlugins(list) => {
                                if let Some(h) = &host_for_engine {
                                    h.set_disabled(list);
                                }
                            }
                            Output::ReloadPlugins => {
                                if let Some(h) = &host_for_engine {
                                    h.reload();
                                }
                            }
                            Output::UninstallPlugin(uuid) => {
                                if let Some(h) = host_for_engine.clone() {
                                    thread::spawn(move || h.uninstall(&uuid));
                                }
                            }
                            Output::Device(d) => {
                                let _ = commands.send(Command::Device(d));
                            }
                            Output::Rotation(r) => {
                                let _ = commands.send(Command::Rotation(r));
                            }
                            Output::Brightness(b) => {
                                let _ = commands.send(Command::Brightness(b));
                            }
                            Output::RgbSync(enabled) => {
                                let _ = commands.send(Command::RgbSync(enabled));
                            }
                            Output::Run(steps) => {
                                let _ = run.send(steps);
                            }
                            Output::Save(json) => {
                                if let Err(e) = storage::save(&json) {
                                    winsys::log::warn(format!("could not save the library: {e}"));
                                    hub.send(Event::Log { message: trf("Não foi possível salvar: {}", &[&e]) });
                                }
                            }
                            Output::Changed => changed = true,
                        }
                    }
                    if changed {
                        hub.send(Event::Snapshot { snapshot: Box::new(engine.snapshot()) });
                    }
                    wants.store(engine.wants_now_playing(), Ordering::Relaxed);
                    wants_audio.store(engine.wants_audio(), Ordering::Relaxed);
                    wants_herdr.store(engine.wants_herdr(), Ordering::Relaxed);
                    wants_agy_usage.store(engine.wants_agy_usage(), Ordering::Relaxed);
                    wants_claude_usage.store(engine.wants_claude_usage(), Ordering::Relaxed);
                };
                dispatch(&engine, startup);
                let mut last_tick = Instant::now();
                loop {
                    let input = match in_rx.recv_timeout(TICK) {
                        Ok(i) => i,
                        Err(RecvTimeoutError::Timeout) => Input::Tick,
                        Err(RecvTimeoutError::Disconnected) => return,
                    };
                    let now = Instant::now();
                    let out = engine.handle(input, now);
                    dispatch(&engine, out);
                    // Keep hold detection running even while inputs keep arriving.
                    if now.duration_since(last_tick) >= TICK {
                        let out = engine.handle(Input::Tick, now);
                        dispatch(&engine, out);
                        last_tick = now;
                    }
                }
            })
            .expect("spawning engine thread");
    }

    spawn_foreground_watcher(in_tx.clone());
    spawn_fifine_watcher(hub.clone(), in_tx.clone());
    spawn_now_playing(spotify, in_tx.clone(), wants_now_playing);
    spawn_audio_watcher(in_tx.clone(), wants_audio);
    spawn_herdr_watcher(in_tx.clone(), wants_herdr);
    spawn_ai_usage_watcher(in_tx.clone(), wants_agy_usage, wants_claude_usage);

    (in_tx, host)
}

/// The official app can open the deck at the same time as us and paint over our keys.
/// Tells the editor while it runs, and repaints everything once it is gone.
fn spawn_fifine_watcher(hub: Arc<Hub>, inputs: Sender<Input>) {
    thread::Builder::new()
        .name("fifine-watch".into())
        .spawn(move || {
            let mut last: Option<bool> = None;
            loop {
                let running = winsys::process::is_running(winsys::process::FIFINE_EXE);
                if last != Some(running) {
                    if running {
                        winsys::log::warn("fifine Control Deck is running and may drive the deck too");
                        // "Detectar e avisar": ask to close it (can be turned off in Sistema).
                        if winsys::fifine_prompt_enabled() {
                            let _ = thread::Builder::new().name("fifine-prompt".into()).spawn(|| {
                                let close = winsys::ask_yes_no(
                                    "Portfifine",
                                    tr("O app da Fifine (fifine Control Deck) abriu.\n\nOs dois controlando o D6 ao mesmo tempo fazem as teclas piscarem e trocarem de imagem.\n\nFechar o app da Fifine agora?"),
                                );
                                if close {
                                    let n = winsys::process::terminate(winsys::process::FIFINE_EXE);
                                    winsys::log::info(format!("closed {n} fifine Control Deck process(es) from the prompt"));
                                }
                            });
                        }
                    } else if last.is_some() {
                        winsys::log::info("fifine Control Deck closed; repainting the deck");
                        if inputs.send(Input::DeviceReset).is_err() {
                            return;
                        }
                    }
                    hub.send(Event::Fifine { running });
                    last = Some(running);
                }
                thread::sleep(FIFINE_POLL);
            }
        })
        .expect("spawning fifine watcher");
}

/// Reports the focused window's executable whenever it changes (Smart Profiles).
fn spawn_foreground_watcher(inputs: Sender<Input>) {
    thread::Builder::new()
        .name("foreground".into())
        .spawn(move || {
            let mut last = String::new();
            loop {
                thread::sleep(FOREGROUND_POLL);
                let Some(exe) = foreground_exe() else { continue };
                if exe != last {
                    last = exe.clone();
                    if inputs.send(Input::Foreground(exe)).is_err() {
                        return;
                    }
                }
            }
        })
        .expect("spawning foreground thread");
}

fn foreground_exe() -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\').next().map(|s| s.to_lowercase())
    }
}

/// Polls Spotify only while a "now playing" key is on screen.
/// Polls Windows audio (volume, mute, mic) only while an audio key is on screen, so the keys
/// also follow changes made elsewhere (keyboard, Discord, Windows mixer).
fn spawn_audio_watcher(inputs: Sender<Input>, wanted: Arc<AtomicBool>) {
    thread::Builder::new()
        .name("audio-watch".into())
        .spawn(move || {
            crate::audio::init_thread();
            let mut last = None;
            loop {
                thread::sleep(AUDIO_POLL);
                if !wanted.load(Ordering::Relaxed) {
                    last = None;
                    continue;
                }
                let state = crate::audio::state();
                if state.is_some() && state != last {
                    last = state;
                    if inputs.send(Input::Audio(state.unwrap())).is_err() {
                        return;
                    }
                }
            }
        })
        .expect("spawning audio watcher");
}

fn spawn_now_playing(spotify: Arc<Mutex<Option<Spotify>>>, inputs: Sender<Input>, wanted: Arc<AtomicBool>) {
    thread::Builder::new()
        .name("now-playing".into())
        .spawn(move || loop {
            thread::sleep(NOW_PLAYING_POLL);
            if !wanted.load(Ordering::Relaxed) {
                continue;
            }
            let now = {
                let mut guard = spotify.lock().unwrap();
                match spotify::ensure_loaded(&mut guard) {
                    Ok(()) => guard.as_ref().unwrap().now_playing(),
                    Err(_) => None,
                }
            };
            if inputs.send(Input::NowPlaying(now)).is_err() {
                return;
            }
        })
        .expect("spawning now-playing thread");
}

fn spawn_herdr_watcher(inputs: Sender<Input>, wanted: Arc<AtomicBool>) {
    thread::Builder::new()
        .name("herdr-watch".into())
        .spawn(move || {
            let mut last = None;
            loop {
                if wanted.load(Ordering::Relaxed) {
                    let state = crate::ai_agents::read_herdr();
                    if last != Some(state) {
                        last = Some(state);
                        if inputs.send(Input::Herdr(state)).is_err() {
                            return;
                        }
                    }
                } else {
                    last = None;
                }
                thread::sleep(Duration::from_secs(3));
            }
        })
        .expect("spawning herdr watcher");
}

fn spawn_ai_usage_watcher(inputs: Sender<Input>, want_agy: Arc<AtomicBool>, want_claude: Arc<AtomicBool>) {
    thread::Builder::new()
        .name("ai-usage-watch".into())
        .spawn(move || {
            let mut last_agy_fetch: Option<Instant> = None;
            let mut last_claude_fetch: Option<Instant> = None;
            let mut state = deckcore::AiUsageState::default();
            loop {
                let agy_visible = want_agy.load(Ordering::Relaxed);
                let claude_visible = want_claude.load(Ordering::Relaxed);
                let fetch_agy = agy_visible && last_agy_fetch.is_none_or(|t| t.elapsed() >= Duration::from_secs(180));
                let fetch_claude = claude_visible && last_claude_fetch.is_none_or(|t| t.elapsed() >= Duration::from_secs(180));
                if fetch_agy || fetch_claude {
                    let next = crate::ai_agents::read_ai_usage(fetch_agy, fetch_claude, state);
                    if fetch_agy {
                        last_agy_fetch = Some(Instant::now());
                    }
                    if fetch_claude {
                        last_claude_fetch = Some(Instant::now());
                    }
                    if next != state {
                        state = next;
                        if inputs.send(Input::AiUsage(state)).is_err() {
                            return;
                        }
                    }
                }
                thread::sleep(Duration::from_secs(2));
            }
        })
        .expect("spawning ai-usage watcher");
}
