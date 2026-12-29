//! The engine: turns key presses, focus changes and edits into actions to run and faces to draw.
//!
//! It is a pure state machine — every input is handled synchronously and answered with a list
//! of [`Output`]s — so all behaviour is unit-tested without hardware or Windows.
use crate::i18n::{tr, trf};

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::action::{Action, AiProvider, AudioCommand, HerdrScope, MultiMode, Nav, SpotifyCommand, Step, MAX_WAIT_MS};
use crate::obs::{ObsCommand, ObsSettings, ObsStatus};
use crate::plugin::{PluginKey, PluginUpdate};
use crate::model::{Appearance, Behavior, KeySlot, Library, Page, TitlePos};
use crate::KEY_COUNT;

/// How long a key must stay down to count as "hold".
pub const HOLD_MS: u64 = 450;
/// Executables that must never trigger an automatic profile switch (our own editor).
const IGNORED_APPS: &[&str] = &["portfifine.exe"];

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub art: Arc<[u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FaceIcon {
    None,
    /// Image file chosen by the user.
    File(String),
    Spotify(SpotifyCommand),
    /// Album art bytes (JPEG/PNG).
    Art(Arc<[u8]>),
    Back,
    Folder,
    NextPage,
    PreviousPage,
    Profile,
    /// Built-in action: a line icon (`symbol::NAMES`) drawn in `tint` (0xRRGGBB).
    Symbol { name: String, tint: u32 },
}

/// One tile of a page background spread across the deck.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Background {
    pub path: String,
    pub col: usize,
    pub row: usize,
    pub cols: usize,
    pub rows: usize,
}

/// Everything needed to draw one key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyFace {
    pub title: String,
    pub color: u32,
    pub icon: FaceIcon,
    /// Drawn darker (e.g. paused track).
    pub dim: bool,
    #[serde(default)]
    pub title_pos: Option<TitlePos>,
    #[serde(default)]
    pub title_size: Option<u8>,
    #[serde(default)]
    pub title_color: Option<u32>,
    /// No dark edge or band behind the title.
    #[serde(default)]
    pub title_plain: bool,
    /// Page background tile drawn instead of the plain colour.
    #[serde(default)]
    pub background: Option<Background>,
}

impl KeyFace {
    pub fn blank() -> Self {
        Self::plain(String::new(), 0x000000, FaceIcon::None)
    }

    pub fn plain(title: String, color: u32, icon: FaceIcon) -> Self {
        Self { title, color, icon, dim: false, title_pos: None, title_size: None, title_color: None, title_plain: false, background: None }
    }
}

/// Windows audio state shown on audio keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AudioState {
    /// Speaker volume, 0–100.
    pub volume: u8,
    pub muted: bool,
    /// `None` when there is no microphone.
    pub mic_muted: Option<bool>,
}

/// Where the deck currently is.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Location {
    pub profile: usize,
    pub page: usize,
    /// Key indices of the folders opened, outermost first.
    pub folder: Vec<usize>,
}

/// Live AI quota remaining percentages (AGY native Windows + Claude Code WSL when running).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AiUsageState {
    pub agy_gemini_5h: Option<u8>,
    pub agy_gemini_week: Option<u8>,
    pub agy_claude_5h: Option<u8>,
    pub agy_claude_week: Option<u8>,
    pub claude_code_5h: Option<u8>,
    pub claude_code_week: Option<u8>,
    pub claude_wsl_off: bool,
}

/// Live Herdr agent counts across Windows and/or WSL sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HerdrState {
    pub win_blocked: u16,
    pub win_done: u16,
    pub win_working: u16,
    pub win_idle: u16,
    pub win_unknown: u16,
    pub wsl_blocked: u16,
    pub wsl_done: u16,
    pub wsl_working: u16,
    pub wsl_idle: u16,
    pub wsl_unknown: u16,
}

#[derive(Debug, Clone)]
pub enum Input {
    KeyDown(usize),
    KeyUp(usize),
    /// Periodic clock (≈ every 50 ms) used for hold detection.
    Tick,
    /// Executable name of the focused window.
    Foreground(String),
    NowPlaying(Option<NowPlaying>),
    Audio(AudioState),
    Herdr(HerdrState),
    AiUsage(AiUsageState),
    Discord(crate::discord::DiscordStatus),
    Obs(ObsStatus),
    Plugin(PluginUpdate),
    /// The deck reconnected: every face must be sent again.
    DeviceReset,
    Edit(Edit),
}

/// Changes requested by the editor. Key indices refer to the layout currently shown.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Edit {
    SetKey { key: usize, slot: Option<KeySlot> },
    SetBrightness(u8),
    /// Follow the Windows accent on supported side RGB strips.
    SetRgbSync(bool),
    /// Minutes without use before the screens turn off (0 = never).
    SetSleep(u32),
    SetLanguage(crate::i18n::Language),
    SetObs(ObsSettings),
    /// Turn the deck: 0, 90, 180 or 270 degrees clockwise.
    SetRotation(u16),
    /// Background of the page on screen (`None` removes it).
    SetBackground(Option<String>),
    /// Which deck to use (serial number) when several are connected.
    SetDevice(Option<String>),
    /// Back to a fresh library. Keeps the OBS connection, rotation and chosen deck.
    ResetSettings,
    /// A plugin (or its settings page) saved new settings for a key.
    SetPluginSettings { context: String, settings: String },
    SetPluginEnabled { plugin: String, enabled: bool },
    /// Re-read installed plugins (after installing one).
    ReloadPlugins,
    /// Stop and delete a plugin Portfifine installed.
    UninstallPlugin { uuid: String },
    Navigate(Nav),
    /// Enters the folder on `key` without running anything else.
    OpenFolder(usize),
    AddPage,
    RemovePage,
    AddProfile { name: String },
    /// Adds a ready-made profile (e.g. converted from Fifine/Elgato) and shows it.
    ImportProfile { profile: crate::model::Profile },
    RemoveProfile { id: String },
    /// Puts back a page removed with `RemovePage` (undo).
    RestorePage { profile: String, index: usize, page: Page },
    /// Puts back a profile removed with `RemoveProfile` (undo).
    RestoreProfile { index: usize, profile: crate::model::Profile },
    RenameProfile { id: String, name: String },
    /// Moves the page on screen one place left (-1) or right (+1).
    MovePage { delta: i32 },
    /// Copies the page on screen right after it and shows the copy.
    DuplicatePage,
    /// Moves a profile one place left (-1) or right (+1) in the list.
    MoveProfile { id: String, delta: i32 },
    /// Copies a profile (pages, keys, background) and shows the copy.
    DuplicateProfile { id: String },
    /// Replaces everything with a saved library (restoring a backup).
    LoadLibrary { library: Box<crate::model::Library> },
    SetProfileApps { id: String, apps: Vec<String> },
    SelectProfile { id: String },
    SetDefaultProfile { id: String },
    /// Runs a key's tap behaviour as if it were pressed (the editor's "test" button).
    Trigger(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// Draw this face on the key.
    Face(usize, KeyFace),
    /// Run these steps in order (a single action is a one-step list).
    Run(Vec<Step>),
    Brightness(u8),
    RgbSync(bool),
    /// Persist the library (JSON).
    Save(String),
    /// (Re)connect to OBS with these settings.
    ObsConfig(ObsSettings),
    /// The deck orientation changed (degrees clockwise).
    Rotation(u16),
    /// Preferred deck serial number changed.
    Device(Option<String>),
    /// The plugin keys now on screen (the host sends willAppear/willDisappear from the diff).
    PluginKeys(Vec<PluginKey>),
    /// A plugin key went down/up.
    PluginPress { key: PluginKey, down: bool },
    /// Plugins switched off by the user.
    DisabledPlugins(Vec<String>),
    ReloadPlugins,
    UninstallPlugin(String),
    /// Layout, location or library changed: the editor should refresh.
    Changed,
}

#[derive(Debug, Clone)]
struct Press {
    slot: KeySlot,
    at: Instant,
    /// Tap or hold already handled for this press.
    done: bool,
}

/// Read-only view for the editor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub library: Library,
    pub location: Location,
    pub view: Vec<Option<KeySlot>>,
    pub faces: Vec<KeyFace>,
    pub in_folder: bool,
    pub auto_switched: bool,
    pub asleep: bool,
    /// Background of the page on screen.
    #[serde(default)]
    pub background: Option<String>,
}

/// A timer key: how long it runs, what is left, and since when it runs (None = stopped).
#[derive(Debug, Clone, Copy)]
struct TimerState {
    total: Duration,
    left: Duration,
    started: Option<Instant>,
    /// The end sound already played for this run.
    rang: bool,
}

impl TimerState {
    fn remaining(&self, now: Instant) -> Duration {
        match self.started {
            Some(at) => self.left.saturating_sub(now.saturating_duration_since(at)),
            None => self.left,
        }
    }
}

pub struct Engine {
    lib: Library,
    loc: Location,
    /// Profile chosen by the user; restored when the auto-switched app loses focus.
    manual_profile: usize,
    auto_switched: bool,
    presses: Vec<Option<Press>>,
    toggles: HashMap<String, bool>,
    now_playing: Option<NowPlaying>,
    shown: Vec<Option<KeyFace>>,
    /// Current position of cycle / carousel multi-actions, by key id.
    cycles: HashMap<String, usize>,
    /// When each carousel last advanced.
    carousel_at: HashMap<String, Instant>,
    /// Timer keys by key id.
    timers: HashMap<String, TimerState>,
    /// Time of the input being handled (timer faces need it).
    now: Option<Instant>,
    audio: Option<AudioState>,
    herdr: Option<HerdrState>,
    ai_usage: Option<AiUsageState>,
    discord: crate::discord::DiscordStatus,
    obs: ObsStatus,
    /// What plugins set on their keys (title, image, state), by context.
    plugin_looks: HashMap<String, PluginLook>,
    /// Plugin keys last reported as visible.
    plugin_keys: Vec<PluginKey>,
    rng: u64,
    /// Last key press or edit; `None` until the first input arrives.
    last_activity: Option<Instant>,
    asleep: bool,
}

impl Engine {
    /// Builds the engine and returns the outputs needed to bring the deck up to date.
    pub fn new(mut lib: Library) -> (Self, Vec<Output>) {
        lib.normalize();
        let profile = lib.profile_index(&lib.default_profile).unwrap_or(0);
        let mut engine = Self {
            lib,
            loc: Location { profile, page: 0, folder: Vec::new() },
            manual_profile: profile,
            auto_switched: false,
            presses: vec![None; KEY_COUNT],
            toggles: HashMap::new(),
            now_playing: None,
            shown: vec![None; KEY_COUNT],
            last_activity: None,
            asleep: false,
            cycles: HashMap::new(),
            carousel_at: HashMap::new(),
            timers: HashMap::new(),
            now: None,
            audio: None,
            herdr: None,
            ai_usage: None,
            discord: Default::default(),
            obs: ObsStatus::default(),
            plugin_looks: HashMap::new(),
            plugin_keys: Vec::new(),
            rng: seed(),
        };
        let mut out = vec![
            Output::Rotation(engine.lib.rotation),
            Output::Device(engine.lib.device.clone()),
            Output::DisabledPlugins(engine.lib.disabled_plugins.clone()),
            Output::Brightness(engine.lib.brightness),
            Output::RgbSync(engine.lib.sync_rgb_with_windows),
            Output::ObsConfig(engine.lib.obs.clone()),
        ];
        engine.refresh(&mut out);
        (engine, out)
    }

    pub fn library(&self) -> &Library {
        &self.lib
    }

    pub fn location(&self) -> &Location {
        &self.loc
    }

    /// True when a visible key shows the current Spotify track (so it is worth polling).
    /// True when a visible key shows audio state (worth polling Windows for it).
    pub fn wants_audio(&self) -> bool {
        self.view().keys.iter().flatten().any(|s| matches!(s.tap, Some(Behavior::Action { action: Action::Audio { .. } })))
    }

    pub fn wants_herdr(&self) -> bool {
        self.view().keys.iter().flatten().any(|s| matches!(s.tap, Some(Behavior::Action { action: Action::Herdr { .. } })))
    }

    pub fn wants_agy_usage(&self) -> bool {
        self.view().keys.iter().flatten().any(|s| {
            matches!(
                s.tap,
                Some(Behavior::Action { action: Action::AiUsage { provider: AiProvider::AgyGemini | AiProvider::AgyClaude } })
            )
        })
    }

    pub fn wants_claude_usage(&self) -> bool {
        self.view().keys.iter().flatten().any(|s| {
            matches!(s.tap, Some(Behavior::Action { action: Action::AiUsage { provider: AiProvider::ClaudeCode } }))
        })
    }

    /// Makes random multi-actions predictable in tests.
    pub fn set_seed(&mut self, seed: u64) {
        self.rng = seed.max(1);
    }

    fn random(&mut self, n: usize) -> usize {
        // xorshift64
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng % n.max(1) as u64) as usize
    }

    pub fn wants_now_playing(&self) -> bool {
        self.view().keys.iter().flatten().any(|s| {
            s.tap == Some(Behavior::Action { action: Action::Spotify { command: SpotifyCommand::NowPlaying } })
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            library: self.lib.clone(),
            location: self.loc.clone(),
            view: self.view().keys.clone(),
            faces: (0..KEY_COUNT)
                .map(|k| {
                    let mut face = self.face(k);
                    if let FaceIcon::Art(_) = face.icon {
                        face.icon = FaceIcon::Art(Arc::from(Vec::new()));
                    }
                    face
                })
                .collect(),
            in_folder: !self.loc.folder.is_empty(),
            auto_switched: self.auto_switched,
            asleep: self.asleep,
            background: self.view().background.clone(),
        }
    }

    pub fn handle(&mut self, input: Input, now: Instant) -> Vec<Output> {
        let mut out = Vec::new();
        self.now = Some(now);
        let last = *self.last_activity.get_or_insert(now);
        match &input {
            // The press that wakes the deck only wakes it; its release is ignored too.
            Input::KeyDown(k) if self.asleep && *k < KEY_COUNT => {
                self.wake(now, &mut out);
                self.presses[*k] = Some(Press { slot: KeySlot::default(), at: now, done: true });
                return out;
            }
            Input::KeyDown(_) | Input::Edit(_) => {
                if self.asleep {
                    self.wake(now, &mut out);
                }
                self.last_activity = Some(now);
            }
            Input::Tick => {
                let limit = self.lib.sleep_minutes as u64 * 60;
                if limit > 0 && !self.asleep && now.duration_since(last).as_secs() >= limit {
                    self.asleep = true;
                    out.push(Output::Brightness(0));
                    out.push(Output::Changed);
                }
            }
            _ => {}
        }
        match input {
            Input::KeyDown(k) if k < KEY_COUNT => self.key_down(k, now, &mut out),
            Input::KeyUp(k) if k < KEY_COUNT => self.key_up(k, &mut out),
            Input::KeyDown(_) | Input::KeyUp(_) => {}
            Input::Tick => self.tick(now, &mut out),
            Input::Foreground(exe) => self.foreground(&exe, &mut out),
            Input::Plugin(update) => self.plugin_update(update, now, &mut out),
            Input::Obs(status) => {
                if self.obs != status {
                    self.obs = status;
                    self.refresh(&mut out);
                }
            }
            Input::Discord(status) => {
                if self.discord != status {
                    self.discord = status;
                    self.refresh(&mut out);
                }
            }
            Input::Audio(state) => {
                if self.audio != Some(state) {
                    self.audio = Some(state);
                    self.refresh(&mut out);
                }
            }
            Input::Herdr(state) => {
                if self.herdr != Some(state) {
                    self.herdr = Some(state);
                    self.refresh(&mut out);
                }
            }
            Input::AiUsage(state) => {
                if self.ai_usage != Some(state) {
                    self.ai_usage = Some(state);
                    self.refresh(&mut out);
                }
            }
            Input::NowPlaying(np) => {
                if self.now_playing != np {
                    self.now_playing = np;
                    self.refresh(&mut out);
                }
            }
            Input::DeviceReset => {
                self.shown = vec![None; KEY_COUNT];
                out.push(Output::Brightness(if self.asleep { 0 } else { self.lib.brightness }));
                self.refresh(&mut out);
            }
            Input::Edit(edit) => self.edit(edit, &mut out),
        }
        out
    }

    fn wake(&mut self, now: Instant, out: &mut Vec<Output>) {
        self.asleep = false;
        self.last_activity = Some(now);
        out.push(Output::Brightness(self.lib.brightness));
        out.push(Output::Changed);
    }

    // ---------- gestures ----------

    fn key_down(&mut self, k: usize, now: Instant, out: &mut Vec<Output>) {
        let Some(slot) = self.effective_slot(k) else {
            self.presses[k] = None;
            return;
        };
        // Plugin keys get their own keyDown/keyUp (the plugin decides what a press means).
        if let Some(key) = self.plugin_key(k, &slot) {
            self.presses[k] = Some(Press { slot: KeySlot::default(), at: now, done: true });
            out.push(Output::PluginPress { key, down: true });
            return;
        }
        let instant = slot.hold.is_none();
        self.presses[k] = Some(Press { slot: slot.clone(), at: now, done: instant });
        if instant {
            if let Some(tap) = &slot.tap {
                self.trigger(k, tap, out);
            }
        }
    }

    fn key_up(&mut self, k: usize, out: &mut Vec<Output>) {
        if let Some(slot) = self.effective_slot(k) {
            if let Some(key) = self.plugin_key(k, &slot) {
                self.presses[k] = None;
                out.push(Output::PluginPress { key, down: false });
                return;
            }
        }
        if let Some(press) = self.presses[k].take() {
            if !press.done {
                if let Some(tap) = &press.slot.tap {
                    self.trigger(k, tap, out);
                }
            }
        }
    }

    fn tick(&mut self, now: Instant, out: &mut Vec<Output>) {
        let hold = Duration::from_millis(HOLD_MS);
        let due: Vec<(usize, Behavior)> = self
            .presses
            .iter_mut()
            .enumerate()
            .filter_map(|(k, p)| {
                let p = p.as_mut()?;
                if p.done || now.duration_since(p.at) < hold {
                    return None;
                }
                p.done = true;
                Some((k, p.slot.hold.clone()?))
            })
            .collect();
        for (k, behavior) in due {
            self.trigger(k, &behavior, out);
        }
        self.advance_carousels(now, out);
        self.refresh_timers(out);
        let mut expired = false;
        for look in self.plugin_looks.values_mut() {
            if look.feedback.is_some_and(|(_, until)| now >= until) {
                look.feedback = None;
                expired = true;
            }
        }
        if expired {
            self.refresh(out);
        }
    }

    fn advance_carousels(&mut self, now: Instant, out: &mut Vec<Output>) {
        let mut changed = false;
        for k in 0..KEY_COUNT {
            let Some(Some(KeySlot { tap: Some(Behavior::Multi { steps, mode: MultiMode::Carousel { seconds } }), .. })) =
                self.view().keys.get(k).cloned()
            else {
                continue;
            };
            let items = runnable(&steps).len();
            if items < 2 {
                continue;
            }
            let id = self.toggle_id(k);
            let since = *self.carousel_at.entry(id.clone()).or_insert(now);
            if now.duration_since(since) >= Duration::from_secs(seconds.max(1) as u64) {
                let i = self.cycles.entry(id.clone()).or_insert(0);
                *i = (*i + 1) % items;
                self.carousel_at.insert(id, now);
                changed = true;
            }
        }
        if changed {
            self.refresh(out);
        }
    }

    /// Start, pause, or (after it ended) reset the timer on key `k`.
    fn press_timer(&mut self, k: usize, seconds: u32, out: &mut Vec<Output>) {
        let now = self.now.unwrap_or_else(Instant::now);
        let total = Duration::from_secs(seconds.max(1) as u64);
        let fresh = TimerState { total, left: total, started: None, rang: false };
        let state = self.timers.entry(self.toggle_id(k)).or_insert(fresh);
        if state.total != total {
            *state = fresh;
        }
        let left = state.remaining(now);
        if left.is_zero() {
            *state = fresh;
        } else if state.started.is_some() {
            state.left = left;
            state.started = None;
        } else {
            state.started = Some(now);
        }
        self.refresh(out);
    }

    /// Redraws timer keys whose shown time changed, and plays the end sound once.
    fn refresh_timers(&mut self, out: &mut Vec<Output>) {
        if !self.timers.values().any(|t| t.started.is_some()) {
            return;
        }
        let now = self.now.unwrap_or_else(Instant::now);
        for k in 0..KEY_COUNT {
            let Some(Some(KeySlot { tap: Some(Behavior::Action { action: Action::Timer { sound: Some(path), .. } }), .. })) =
                self.view().keys.get(k).cloned()
            else {
                continue;
            };
            let id = self.toggle_id(k);
            if let Some(t) = self.timers.get_mut(&id) {
                if t.started.is_some() && !t.rang && t.remaining(now).is_zero() {
                    t.rang = true;
                    out.push(Output::Run(vec![Step::Run { action: Action::Sound { path, volume: 100 } }]));
                }
            }
        }
        for k in 0..KEY_COUNT {
            let is_timer = matches!(
                self.view().keys.get(k),
                Some(Some(KeySlot { tap: Some(Behavior::Action { action: Action::Timer { .. } }), .. }))
            );
            if !is_timer {
                continue;
            }
            let face = self.face(k);
            if self.shown[k].as_ref() != Some(&face) {
                self.shown[k] = Some(face.clone());
                out.push(Output::Face(k, face));
            }
        }
    }

    fn trigger(&mut self, k: usize, behavior: &Behavior, out: &mut Vec<Output>) {
        match behavior {
            Behavior::Action { action: Action::Timer { seconds, .. } } => self.press_timer(k, *seconds, out),
            Behavior::Action { action } => self.run(vec![Step::Run { action: action.clone() }], out),
            Behavior::Multi { steps, mode } => {
                let items = runnable(steps);
                match mode {
                    MultiMode::Sequence => self.run(steps.clone(), out),
                    _ if items.is_empty() => {}
                    MultiMode::Random => {
                        let i = self.random(items.len());
                        self.run(vec![items[i].clone()], out);
                    }
                    MultiMode::Cycle => {
                        let id = self.toggle_id(k);
                        let i = self.cycles.get(&id).copied().unwrap_or(0) % items.len();
                        self.cycles.insert(id, (i + 1) % items.len());
                        self.run(vec![items[i].clone()], out);
                        self.refresh(out);
                    }
                    MultiMode::Carousel { .. } => {
                        let i = self.cycles.get(&self.toggle_id(k)).copied().unwrap_or(0) % items.len();
                        self.run(vec![items[i].clone()], out);
                    }
                }
            }
            Behavior::Toggle { first, second, .. } => {
                let id = self.toggle_id(k);
                let on = self.toggles.entry(id).or_insert(false);
                let steps = if *on { second.clone() } else { first.clone() };
                *on = !*on;
                self.run(steps, out);
                self.refresh(out);
            }
            Behavior::Folder { .. } => {
                self.loc.folder.push(k);
                self.after_move(out);
            }
            Behavior::Navigate { nav } => self.navigate(nav, out),
        }
    }

    /// Applies brightness steps here (they are deck state) and forwards the rest.
    fn run(&mut self, steps: Vec<Step>, out: &mut Vec<Output>) {
        let mut rest = Vec::with_capacity(steps.len());
        for step in steps {
            match step {
                Step::Run { action: Action::Brightness { change, level } } => {
                    let b = match level {
                        Some(v) => v.min(100),
                        None => (self.lib.brightness as i16 + change as i16).clamp(0, 100) as u8,
                    };
                    if b != self.lib.brightness {
                        self.lib.brightness = b;
                        out.push(Output::Brightness(b));
                        out.push(Output::Save(self.lib.to_json()));
                        out.push(Output::Changed);
                    }
                }
                Step::Run { action: Action::DeckSleep } => {
                    if !self.asleep {
                        self.asleep = true;
                        out.push(Output::Brightness(0));
                        out.push(Output::Changed);
                    }
                }
                // A timer needs its own key; inside a list of steps there is nothing to show it on.
                Step::Run { action: Action::Timer { .. } } => {}
                Step::Wait { ms } => rest.push(Step::Wait { ms: ms.min(MAX_WAIT_MS) }),
                other => rest.push(other),
            }
        }
        if rest.iter().any(|s| matches!(s, Step::Run { .. })) {
            out.push(Output::Run(rest));
        }
    }

    // ---------- navigation ----------

    fn navigate(&mut self, nav: &Nav, out: &mut Vec<Output>) {
        let pages = self.lib.profiles[self.loc.profile].pages.len();
        match nav {
            Nav::NextPage => {
                self.loc.folder.clear();
                self.loc.page = (self.loc.page + 1) % pages;
            }
            Nav::PreviousPage => {
                self.loc.folder.clear();
                self.loc.page = (self.loc.page + pages - 1) % pages;
            }
            Nav::Page { index } => {
                self.loc.folder.clear();
                self.loc.page = (*index).min(pages - 1);
            }
            Nav::Profile { id } => match self.lib.profile_index(id) {
                Some(i) => self.switch_profile(i, true),
                None => return,
            },
            Nav::Back => {
                if self.loc.folder.pop().is_none() {
                    return;
                }
            }
            Nav::Indicator => {
                if pages < 2 {
                    return;
                }
                self.loc.folder.clear();
                self.loc.page = (self.loc.page + 1) % pages;
            }
        }
        self.after_move(out);
    }

    fn switch_profile(&mut self, index: usize, manual: bool) {
        self.loc = Location { profile: index, page: 0, folder: Vec::new() };
        if manual {
            self.manual_profile = index;
            self.auto_switched = false;
        } else {
            self.auto_switched = index != self.manual_profile;
        }
    }

    fn foreground(&mut self, exe: &str, out: &mut Vec<Output>) {
        let exe = exe.trim().to_lowercase();
        if exe.is_empty() || IGNORED_APPS.contains(&exe.as_str()) {
            return;
        }
        let target = self.lib.profiles.iter().position(|p| p.apps.iter().any(|a| *a == exe));
        match target {
            Some(i) if i != self.loc.profile => self.switch_profile(i, false),
            Some(_) => return,
            None if self.auto_switched => self.switch_profile(self.manual_profile, false),
            None => return,
        }
        self.after_move(out);
    }

    fn after_move(&mut self, out: &mut Vec<Output>) {
        // Presses that started on the previous layout must not fire there later.
        for p in self.presses.iter_mut().flatten() {
            p.done = true;
        }
        self.refresh(out);
        out.push(Output::Changed);
    }

    // ---------- layout resolution ----------

    /// The page currently shown (inside folders if any). Repairs a stale folder path.
    fn view(&self) -> &Page {
        let mut page = &self.lib.profiles[self.loc.profile].pages[self.loc.page];
        for &k in &self.loc.folder {
            match page.keys.get(k).and_then(|s| s.as_ref()).and_then(|s| s.tap.as_ref()) {
                Some(Behavior::Folder { page: inner }) => page = inner,
                _ => break,
            }
        }
        page
    }

    fn view_mut(&mut self) -> Option<&mut Page> {
        let mut page = self.lib.profiles.get_mut(self.loc.profile)?.pages.get_mut(self.loc.page)?;
        for &k in &self.loc.folder {
            match page.keys.get_mut(k)?.as_mut()?.tap.as_mut()? {
                Behavior::Folder { page: inner } => page = inner,
                _ => return None,
            }
        }
        Some(page)
    }

    /// Drops folder levels that no longer exist (e.g. after an edit removed the folder).
    fn repair_location(&mut self) {
        let profile = self.loc.profile.min(self.lib.profiles.len() - 1);
        let page = self.loc.page.min(self.lib.profiles[profile].pages.len() - 1);
        self.loc.profile = profile;
        self.loc.page = page;
        let mut valid = 0;
        let mut cur = &self.lib.profiles[profile].pages[page];
        for &k in &self.loc.folder {
            match cur.keys.get(k).and_then(|s| s.as_ref()).and_then(|s| s.tap.as_ref()) {
                Some(Behavior::Folder { page: inner }) => {
                    cur = inner;
                    valid += 1;
                }
                _ => break,
            }
        }
        self.loc.folder.truncate(valid);
    }

    fn in_folder(&self) -> bool {
        !self.loc.folder.is_empty()
    }

    /// The slot that reacts to key `k`, including the automatic "Back" key in folders.
    fn effective_slot(&self, k: usize) -> Option<KeySlot> {
        if self.in_folder() && k == 0 {
            return Some(KeySlot { tap: Some(Behavior::Navigate { nav: Nav::Back }), ..Default::default() });
        }
        self.view().keys.get(k).cloned().flatten()
    }

    fn toggle_id(&self, k: usize) -> String {
        let p = &self.lib.profiles[self.loc.profile];
        format!("{}/{}/{:?}/{}", p.id, self.loc.page, self.loc.folder, k)
    }

    // ---------- faces ----------

    fn face(&self, k: usize) -> KeyFace {
        if self.in_folder() && k == 0 {
            return self.with_background(0, KeyFace::plain(tr("Voltar").into(), 0x1f2228, FaceIcon::Back));
        }
        let Some(slot) = self.view().keys.get(k).and_then(|s| s.as_ref()) else {
            return self.with_background(k, KeyFace::blank());
        };
        let toggled = matches!(slot.tap, Some(Behavior::Toggle { .. }))
            && self.toggles.get(&self.toggle_id(k)).copied().unwrap_or(false);
        let look: &Appearance = match (&slot.tap, toggled) {
            (Some(Behavior::Toggle { alt, .. }), true) => alt,
            _ => &slot.appearance,
        };
        let mut face = KeyFace::plain(look.title.clone(), look.color, FaceIcon::None);
        face.title_pos = look.title_pos;
        face.title_size = look.title_size;
        face.title_color = look.title_color;
        face.title_plain = look.title_plain;
        // Plugin keys keep going: the plugin's live title and image (setTitle / setImage) go on
        // top of, or replace, the picture (usually the action's default icon).
        let is_plugin = matches!(&slot.tap, Some(Behavior::Action { action: Action::Plugin { .. } }));
        let is_live_overlay = is_plugin
            || matches!(
                &slot.tap,
                Some(Behavior::Action { action: Action::Herdr { .. } | Action::AiUsage { .. } })
            );
        if let Some(path) = look.icon.as_ref().filter(|_| !is_live_overlay) {
            face.icon = FaceIcon::File(path.clone());
            return face;
        }
        face.icon = match &slot.tap {
            Some(Behavior::Action { action: Action::Spotify { command: SpotifyCommand::NowPlaying } }) => {
                match &self.now_playing {
                    Some(np) => {
                        if face.title.is_empty() {
                            face.title = if np.title.is_empty() { np.artist.clone() } else { np.title.clone() };
                        }
                        face.dim = !np.playing;
                        if np.art.is_empty() {
                            FaceIcon::Spotify(SpotifyCommand::NowPlaying)
                        } else {
                            FaceIcon::Art(np.art.clone())
                        }
                    }
                    None => FaceIcon::Spotify(SpotifyCommand::NowPlaying),
                }
            }
            Some(Behavior::Action { action: Action::Spotify { command } }) => FaceIcon::Spotify(*command),
            Some(Behavior::Folder { .. }) => FaceIcon::Folder,
            Some(Behavior::Navigate { nav: Nav::NextPage }) => FaceIcon::NextPage,
            Some(Behavior::Navigate { nav: Nav::PreviousPage }) => FaceIcon::PreviousPage,
            Some(Behavior::Navigate { nav: Nav::Profile { .. } }) => FaceIcon::Profile,
            Some(Behavior::Navigate { nav: Nav::Back }) => FaceIcon::Back,
            _ => FaceIcon::None,
        };
        if is_live_overlay {
            if let Some(path) = &look.icon {
                face.icon = FaceIcon::File(path.clone());
            }
        }
        // Built-in actions: their line icon, so a new key is never just a grey square. The
        // timer's picture is its countdown.
        let is_timer = matches!(&slot.tap, Some(Behavior::Action { action: Action::Timer { .. } }));
        if matches!(face.icon, FaceIcon::None) && !is_plugin && !is_timer {
            if let Some((name, tint)) = slot.tap.as_ref().and_then(crate::symbol::symbol) {
                face.icon = FaceIcon::Symbol { name: name.into(), tint };
            }
        }
        let auto_title = face.title.is_empty();
        match &slot.tap {
            Some(Behavior::Navigate { nav: Nav::Indicator }) if auto_title => {
                let pages = self.lib.profiles[self.loc.profile].pages.len();
                face.title = format!("{}/{}", self.loc.page + 1, pages);
            }
            Some(Behavior::Navigate { nav: Nav::Page { index } }) if auto_title => {
                face.title = trf("Pág. {}", &[&(index + 1)]);
            }
            Some(Behavior::Multi { steps, mode: MultiMode::Cycle | MultiMode::Carousel { .. } }) if auto_title => {
                let items = runnable(steps);
                if !items.is_empty() {
                    let i = self.cycles.get(&self.toggle_id(k)).copied().unwrap_or(0) % items.len();
                    if let Step::Run { action } = &items[i] {
                        face.title = action.label();
                    }
                }
            }
            Some(Behavior::Action { action: Action::Obs { command } }) => self.obs_face(command, auto_title, &mut face),
            Some(Behavior::Action { action: Action::Timer { seconds, .. } }) => {
                let total = Duration::from_secs((*seconds).max(1) as u64);
                let now = self.now.unwrap_or_else(Instant::now);
                let (left, running) = match self.timers.get(&self.toggle_id(k)) {
                    Some(t) if t.total == total => (t.remaining(now), t.started.is_some()),
                    _ => (total, false),
                };
                // Round up so a running "4:59.4" still reads 05:00 for its first second.
                let shown = left.as_secs() + u64::from(left.subsec_nanos() > 0);
                if auto_title {
                    face.title = crate::action::clock(shown);
                    face.title_pos = face.title_pos.or(Some(TitlePos::Middle));
                    face.title_size = face.title_size.or(Some(30));
                }
                if left.is_zero() {
                    face.color = 0xb83a3a;
                } else if !running && left < total {
                    face.dim = true;
                }
            }
            Some(Behavior::Action { action: Action::Plugin { context, .. } }) => {
                if let Some(look) = self.plugin_looks.get(context) {
                    if auto_title {
                        if let Some(t) = &look.title {
                            face.title = t.clone();
                            // StreamDock writes a plugin's title in the middle of the key: plugin
                            // pictures leave room for it there (e.g. the CPU chip's dark centre).
                            face.title_pos = face.title_pos.or(Some(TitlePos::Middle));
                        }
                    }
                    if let Some(img) = &look.image {
                        face.icon = FaceIcon::Art(img.clone());
                    }
                    if let Some((ok, _)) = look.feedback {
                        face.title = if ok { "✓".into() } else { "⚠".into() };
                        face.title_pos = Some(TitlePos::Middle);
                        face.title_size = Some(48);
                    }
                }
            }
            Some(Behavior::Action { action: Action::Herdr { scope } }) => {
                if let Some(h) = self.herdr {
                    let (blocked, done, working, idle, unknown) = match scope {
                        HerdrScope::All => (
                            h.win_blocked + h.wsl_blocked,
                            h.win_done + h.wsl_done,
                            h.win_working + h.wsl_working,
                            h.win_idle + h.wsl_idle,
                            h.win_unknown + h.wsl_unknown,
                        ),
                        HerdrScope::Windows => (h.win_blocked, h.win_done, h.win_working, h.win_idle, h.win_unknown),
                        HerdrScope::Wsl => (h.wsl_blocked, h.wsl_done, h.wsl_working, h.wsl_idle, h.wsl_unknown),
                    };
                    let total = blocked + done + working + idle + unknown;
                    if auto_title {
                        face.title_plain = true;
                        face.title_pos = face.title_pos.or(Some(TitlePos::Middle));
                        face.title = if unknown > 0 {
                            format!("blocked: {blocked}\ndone: {done}\nworking: {working}\nidle: {idle}\nunknown: {unknown}")
                        } else {
                            format!("blocked: {blocked}\ndone: {done}\nworking: {working}\nidle: {idle}")
                        };
                    } else if face.title.contains('{') || face.title.contains("\\n") || face.title.contains("/n") {
                        face.title = face
                            .title
                            .replace("{blocked}", &blocked.to_string())
                            .replace("{done}", &done.to_string())
                            .replace("{working}", &working.to_string())
                            .replace("{idle}", &idle.to_string())
                            .replace("{unknown}", &unknown.to_string())
                            .replace("{total}", &total.to_string())
                            .replace("\\n", "\n")
                            .replace("/n", "\n");
                    }
                }
            }
            Some(Behavior::Action { action: Action::AiUsage { provider } }) => {
                if let Some(u) = self.ai_usage {
                    let fmt = |v: Option<u8>| v.map(|n| format!("{n}%")).unwrap_or_else(|| "--%".into());
                    let (h5, wk, wsl_off) = match provider {
                        AiProvider::AgyGemini => (fmt(u.agy_gemini_5h), fmt(u.agy_gemini_week), false),
                        AiProvider::AgyClaude => (fmt(u.agy_claude_5h), fmt(u.agy_claude_week), false),
                        AiProvider::ClaudeCode => (fmt(u.claude_code_5h), fmt(u.claude_code_week), u.claude_wsl_off),
                    };
                    if auto_title {
                        face.title_plain = true;
                        face.title_pos = face.title_pos.or(Some(TitlePos::Middle));
                        face.title = if wsl_off {
                            "Claude\nWSL off".into()
                        } else {
                            format!("5h {h5}\nWeek {wk}")
                        };
                    } else if face.title.contains('{') || face.title.contains("\\n") || face.title.contains("/n") {
                        face.title = face
                            .title
                            .replace("{5h}", &h5)
                            .replace("{week}", &wk)
                            .replace("\\n", "\n")
                            .replace("/n", "\n");
                    }
                }
            }
            // Discord voice keys: red while muted/deafened, green otherwise (once connected).
            Some(Behavior::Action { action: Action::Discord { command } }) if self.discord.ready() => {
                use crate::discord::DiscordCommand;
                let state = match command {
                    DiscordCommand::ToggleMute => Some((self.discord.mute || self.discord.deaf, tr("MUTADO"), tr("MIC ON"))),
                    DiscordCommand::ToggleDeafen => Some((self.discord.deaf, tr("SURDO"), tr("ÁUDIO ON"))),
                    _ => None,
                };
                if let Some((off, off_text, on_text)) = state {
                    if auto_title {
                        face.title = if off { off_text } else { on_text }.into();
                    }
                    face.color = if off { 0xb83a3a } else { 0x2f8f57 };
                }
                match command {
                    // The channel's name; lit while you are in it.
                    DiscordCommand::JoinVoice { channel } => {
                        if auto_title {
                            if let Some(c) = self.discord.channel(channel) {
                                face.title = c.name.clone();
                            }
                        }
                        if self.discord.in_channel(channel) {
                            face.color = 0x2f8f57;
                        }
                    }
                    // The channel you are in (lit), or that you are in none.
                    DiscordCommand::LeaveVoice => match &self.discord.voice {
                        Some(v) => {
                            if auto_title && !v.name.is_empty() {
                                face.title = v.name.clone();
                            }
                            face.color = 0x2f8f57;
                        }
                        None => {
                            if auto_title {
                                face.title = tr("Fora de canal").into();
                            }
                            face.dim = false;
                        }
                    },
                    _ => {}
                }
            }
            Some(Behavior::Action { action: Action::Audio { command, .. } }) => {
                if let Some(a) = self.audio {
                    let (text, on) = match command {
                        AudioCommand::ToggleMic => match a.mic_muted {
                            Some(true) => (tr("MIC OFF").to_string(), false),
                            Some(false) => (tr("MIC ON").to_string(), true),
                            None => (tr("SEM MIC").to_string(), false),
                        },
                        AudioCommand::ToggleMute if a.muted => ("MUDO".to_string(), false),
                        AudioCommand::ToggleMute => (trf("SOM {}%", &[&a.volume]), true),
                        AudioCommand::VolumeUp => (trf("VOL+ {}%", &[&a.volume]), !a.muted),
                        AudioCommand::VolumeDown => (trf("VOL− {}%", &[&a.volume]), !a.muted),
                        AudioCommand::SetVolume => (trf("VOL {}%", &[&a.volume]), !a.muted),
                    };
                    if auto_title {
                        face.title = text;
                    }
                    if matches!(command, AudioCommand::ToggleMic | AudioCommand::ToggleMute) {
                        face.color = if on { 0x2f8f57 } else { 0xb83a3a };
                    }
                }
            }
            _ => {}
        }
        // Under the icon, what the key does ("CTRL+C", "Calculadora", the app's name…), unless
        // the user wrote a title or the key shows a live state.
        if auto_title && face.title.is_empty() {
            if let (FaceIcon::Symbol { .. }, Some(Behavior::Action { action })) = (&face.icon, &slot.tap) {
                face.title = action.label();
            }
        }
        self.with_background(k, face)
    }

    /// Puts the page background behind keys that have no picture of their own.
    fn with_background(&self, k: usize, mut face: KeyFace) -> KeyFace {
        let Some(path) = &self.view().background else { return face };
        if matches!(face.icon, FaceIcon::File(_) | FaceIcon::Spotify(_) | FaceIcon::Art(_)) {
            return face;
        }
        let (cols, rows) = crate::layout::grid(self.lib.rotation);
        face.background = Some(Background { path: path.clone(), col: k % cols, row: k / cols, cols, rows });
        face
    }

    /// OBS keys: title from the command, colour from the live state.
    fn obs_face(&self, command: &ObsCommand, auto_title: bool, face: &mut KeyFace) {
        const LIVE: u32 = 0xc0392b;
        const ON: u32 = 0x2f8f57;
        const OFF: u32 = 0x2b2f38;
        const PAUSED: u32 = 0xd68a1e;
        const OFFLINE: u32 = 0x1d1f24;
        let o = &self.obs;
        let (title, color): (String, u32) = match command {
            ObsCommand::ToggleRecord if o.record_paused => ("PAUSADO".into(), PAUSED),
            ObsCommand::ToggleRecord if o.recording => (tr("● REC").into(), LIVE),
            ObsCommand::ToggleRecord => ("REC".into(), OFF),
            ObsCommand::ToggleRecordPause if o.record_paused => ("RETOMAR".into(), PAUSED),
            ObsCommand::ToggleRecordPause => ("PAUSAR".into(), if o.recording { ON } else { OFF }),
            ObsCommand::ToggleStream if o.streaming => (tr("AO VIVO").into(), LIVE),
            ObsCommand::ToggleStream => ("LIVE".into(), OFF),
            ObsCommand::ToggleVirtualCam => ("CAM".into(), if o.virtual_cam { ON } else { OFF }),
            ObsCommand::ToggleReplayBuffer => ("REPLAY".into(), if o.replay_buffer { ON } else { OFF }),
            ObsCommand::SaveReplay => (tr("SALVAR REPLAY").into(), if o.replay_buffer { ON } else { OFF }),
            ObsCommand::ToggleStudioMode => (tr("ESTÚDIO").into(), if o.studio_mode { ON } else { OFF }),
            ObsCommand::Screenshot => ("PRINT".into(), OFF),
            ObsCommand::SetScene { scene } => {
                (command.label(), if !scene.is_empty() && o.scene == *scene { 0x2f6fd6 } else { OFF })
            }
            ObsCommand::ToggleSource { scene, source } => {
                let visible = o.item(scene, source).map(|i| i.enabled);
                (command.label(), if visible == Some(true) { ON } else { OFF })
            }
            ObsCommand::ToggleMute { input } => {
                let muted = o.input(input).map(|i| i.muted);
                (command.label(), if muted == Some(true) { LIVE } else { ON })
            }
        };
        if auto_title {
            face.title = title;
        }
        face.color = if o.connected { color } else { OFFLINE };
    }

    /// Plugin context and info for key `k`, if it is a plugin key.
    fn plugin_key(&self, k: usize, slot: &KeySlot) -> Option<PluginKey> {
        let Some(Behavior::Action { action: Action::Plugin { plugin, action, context, settings } }) = &slot.tap else {
            return None;
        };
        let cols = crate::layout::grid(self.lib.rotation).0;
        Some(PluginKey {
            plugin: plugin.clone(),
            action: action.clone(),
            context: context.clone(),
            settings: settings.clone(),
            column: k % cols,
            row: k / cols,
            state: self.plugin_looks.get(context).map(|l| l.state).unwrap_or(0),
        })
    }

    /// Tells the host which plugin keys are on screen (only when that changes).
    fn report_plugin_keys(&mut self, out: &mut Vec<Output>) {
        let keys: Vec<PluginKey> = (0..KEY_COUNT)
            .filter_map(|k| self.effective_slot(k).and_then(|s| self.plugin_key(k, &s)))
            .collect();
        if keys != self.plugin_keys {
            self.plugin_keys = keys.clone();
            out.push(Output::PluginKeys(keys));
        }
    }

    fn plugin_update(&mut self, update: PluginUpdate, now: Instant, out: &mut Vec<Output>) {
        match update {
            PluginUpdate::Title { context, title } => self.plugin_looks.entry(context).or_default().title = title,
            PluginUpdate::Image { context, image } => self.plugin_looks.entry(context).or_default().image = image,
            PluginUpdate::State { context, state } => {
                self.plugin_looks.entry(context).or_default().state = state.min(1);
                self.report_plugin_keys(out);
            }
            PluginUpdate::Feedback { context, ok } => {
                self.plugin_looks.entry(context).or_default().feedback = Some((ok, now + Duration::from_millis(1500)));
            }
        }
        self.refresh(out);
    }

    /// Emits faces that differ from what the deck is showing.
    fn refresh(&mut self, out: &mut Vec<Output>) {
        self.report_plugin_keys(out);
        for k in 0..KEY_COUNT {
            let face = self.face(k);
            if self.shown[k].as_ref() != Some(&face) {
                self.shown[k] = Some(face.clone());
                out.push(Output::Face(k, face));
            }
        }
    }

    // ---------- edits ----------

    fn edit(&mut self, edit: Edit, out: &mut Vec<Output>) {
        match edit {
            Edit::SetKey { key, slot } => {
                if key >= KEY_COUNT || (self.in_folder() && key == 0) {
                    return; // key 1 inside a folder is the reserved Back key
                }
                let mut slot = slot;
                if let Some(s) = slot.as_mut() {
                    for b in [&mut s.tap, &mut s.hold].into_iter().flatten() {
                        if let Behavior::Folder { page } = b {
                            page.normalize();
                        }
                    }
                }
                let Some(page) = self.view_mut() else { return };
                page.keys[key] = slot;
                self.repair_location();
            }
            Edit::SetBrightness(b) => {
                self.lib.brightness = b.min(100);
                out.push(Output::Brightness(self.lib.brightness));
            }
            Edit::SetRgbSync(enabled) => {
                self.lib.sync_rgb_with_windows = enabled;
                out.push(Output::RgbSync(enabled));
            }
            Edit::SetSleep(minutes) => self.lib.sleep_minutes = minutes,
            Edit::SetLanguage(language) => {
                self.lib.language = language;
                crate::i18n::apply(language);
                // Key texts written by the engine ("Voltar", "MIC OFF"…) change language too.
                self.shown = vec![None; KEY_COUNT];
            }
            Edit::SetRotation(degrees) => {
                self.lib.rotation = crate::layout::normalize(degrees);
                out.push(Output::Rotation(self.lib.rotation));
                // Every key moves: redraw them all.
                self.shown = vec![None; KEY_COUNT];
            }
            Edit::SetPluginSettings { context, settings } => {
                let Some(current) = self.lib.plugin_settings_mut(&context) else { return };
                if *current == settings {
                    return;
                }
                *current = settings;
                out.push(Output::Save(self.lib.to_json()));
                self.report_plugin_keys(out);
                return;
            }
            Edit::ReloadPlugins => {
                out.push(Output::ReloadPlugins);
                return;
            }
            Edit::UninstallPlugin { uuid } => {
                out.push(Output::UninstallPlugin(uuid));
                return;
            }
            Edit::SetPluginEnabled { plugin, enabled } => {
                self.lib.disabled_plugins.retain(|p| *p != plugin);
                if !enabled {
                    self.lib.disabled_plugins.push(plugin);
                }
                out.push(Output::DisabledPlugins(self.lib.disabled_plugins.clone()));
            }
            Edit::SetDevice(serial) => {
                self.lib.device = serial;
                out.push(Output::Device(self.lib.device.clone()));
            }
            Edit::ResetSettings => {
                let old = std::mem::take(&mut self.lib);
                self.lib.obs = old.obs;
                self.lib.rotation = old.rotation;
                self.lib.language = old.language;
                self.lib.device = old.device;
                out.push(Output::RgbSync(self.lib.sync_rgb_with_windows));
                self.loc = Location::default();
                self.manual_profile = 0;
                self.auto_switched = false;
                self.toggles.clear();
                self.cycles.clear();
                self.carousel_at.clear();
                self.shown = vec![None; KEY_COUNT];
                out.push(Output::Brightness(self.lib.brightness));
            }
            Edit::SetBackground(path) => {
                let Some(page) = self.view_mut() else { return };
                page.background = path.filter(|p| !p.trim().is_empty());
            }
            Edit::SetObs(settings) => {
                self.lib.obs = settings;
                out.push(Output::ObsConfig(self.lib.obs.clone()));
            }
            Edit::Navigate(nav) => {
                self.navigate(&nav, out);
                return;
            }
            Edit::OpenFolder(k) => {
                if matches!(self.effective_slot(k).and_then(|s| s.tap), Some(Behavior::Folder { .. })) {
                    self.loc.folder.push(k);
                    self.after_move(out);
                }
                return;
            }
            Edit::Trigger(k) => {
                if let Some(tap) = self.effective_slot(k).and_then(|s| s.tap) {
                    self.trigger(k, &tap, out);
                }
                return;
            }
            Edit::AddPage => {
                let pages = &mut self.lib.profiles[self.loc.profile].pages;
                pages.insert(self.loc.page + 1, Page::default());
                self.loc.page += 1;
                self.loc.folder.clear();
            }
            Edit::RemovePage => {
                let pages = &mut self.lib.profiles[self.loc.profile].pages;
                if pages.len() <= 1 {
                    return;
                }
                pages.remove(self.loc.page);
                self.loc.page = self.loc.page.min(pages.len() - 1);
                self.loc.folder.clear();
            }
            Edit::AddProfile { name } => {
                let id = self.lib.new_profile_id();
                let name = if name.trim().is_empty() { trf("Perfil {}", &[&(self.lib.profiles.len() + 1)]) } else { name };
                self.lib.profiles.push(crate::model::Profile::new(id, name));
                self.switch_profile(self.lib.profiles.len() - 1, true);
            }
            Edit::ImportProfile { mut profile } => {
                profile.id = self.lib.new_profile_id();
                profile.apps.clear();
                self.lib.profiles.push(profile);
                self.lib.normalize();
                self.switch_profile(self.lib.profiles.len() - 1, true);
            }
            Edit::RemoveProfile { id } => {
                let Some(i) = self.lib.profile_index(&id) else { return };
                if self.lib.profiles.len() <= 1 {
                    return;
                }
                let current_id = self.lib.profiles[self.loc.profile].id.clone();
                let manual_id = self.lib.profiles[self.manual_profile].id.clone();
                self.lib.profiles.remove(i);
                self.lib.normalize();
                let fallback = self.lib.profile_index(&self.lib.default_profile).unwrap_or(0);
                self.manual_profile = self.lib.profile_index(&manual_id).unwrap_or(fallback);
                match self.lib.profile_index(&current_id) {
                    Some(cur) => self.loc.profile = cur,
                    None => self.switch_profile(self.manual_profile, true),
                }
            }
            Edit::RestorePage { profile, index, page } => {
                let Some(p) = self.lib.profile_index(&profile) else { return };
                let pages = &mut self.lib.profiles[p].pages;
                let index = index.min(pages.len());
                pages.insert(index, page);
                self.loc.profile = p;
                self.loc.page = index;
                self.loc.folder.clear();
            }
            Edit::RestoreProfile { index, mut profile } => {
                if self.lib.profile_index(&profile.id).is_some() {
                    profile.id = self.lib.new_profile_id();
                }
                let index = index.min(self.lib.profiles.len());
                self.lib.profiles.insert(index, profile);
                self.lib.normalize();
                // Switching manually also points `manual_profile` at the restored profile.
                self.switch_profile(index, true);
            }
            Edit::MovePage { delta } => {
                let pages = &mut self.lib.profiles[self.loc.profile].pages;
                let to = self.loc.page as i64 + delta as i64;
                if to < 0 || to >= pages.len() as i64 {
                    return;
                }
                pages.swap(self.loc.page, to as usize);
                self.loc.page = to as usize;
                self.loc.folder.clear();
            }
            Edit::DuplicatePage => {
                let pages = &mut self.lib.profiles[self.loc.profile].pages;
                let mut copy = pages[self.loc.page].clone();
                copy.renew_plugin_contexts();
                pages.insert(self.loc.page + 1, copy);
                self.loc.page += 1;
                self.loc.folder.clear();
            }
            Edit::MoveProfile { id, delta } => {
                let Some(i) = self.lib.profile_index(&id) else { return };
                let to = i as i64 + delta as i64;
                if to < 0 || to >= self.lib.profiles.len() as i64 {
                    return;
                }
                let to = to as usize;
                let (current, manual) = (self.loc.profile, self.manual_profile);
                self.lib.profiles.swap(i, to);
                let follow = |x: usize| if x == i { to } else if x == to { i } else { x };
                self.loc.profile = follow(current);
                self.manual_profile = follow(manual);
            }
            Edit::DuplicateProfile { id } => {
                let Some(i) = self.lib.profile_index(&id) else { return };
                let mut copy = self.lib.profiles[i].clone();
                copy.id = self.lib.new_profile_id();
                copy.name = format!("{} (cópia)", copy.name);
                // Auto-switching by app stays with the original.
                copy.apps.clear();
                for page in &mut copy.pages {
                    page.renew_plugin_contexts();
                }
                self.lib.profiles.insert(i + 1, copy);
                self.lib.normalize();
                if self.manual_profile > i {
                    self.manual_profile += 1;
                }
                self.switch_profile(i + 1, true);
            }
            Edit::LoadLibrary { library } => {
                self.lib = *library;
                self.lib.normalize();
                self.loc = Location::default();
                self.manual_profile = self.lib.profile_index(&self.lib.default_profile).unwrap_or(0);
                self.loc.profile = self.manual_profile;
                self.auto_switched = false;
                self.toggles.clear();
                self.cycles.clear();
                self.carousel_at.clear();
                self.shown = vec![None; KEY_COUNT];
                out.push(Output::Brightness(self.lib.brightness));
                out.push(Output::Rotation(self.lib.rotation));
                out.push(Output::RgbSync(self.lib.sync_rgb_with_windows));
            }
            Edit::RenameProfile { id, name } => {
                let Some(i) = self.lib.profile_index(&id) else { return };
                if !name.trim().is_empty() {
                    self.lib.profiles[i].name = name;
                }
            }
            Edit::SetProfileApps { id, apps } => {
                let Some(i) = self.lib.profile_index(&id) else { return };
                self.lib.profiles[i].apps =
                    apps.into_iter().map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty()).collect();
            }
            Edit::SelectProfile { id } => {
                let Some(i) = self.lib.profile_index(&id) else { return };
                self.switch_profile(i, true);
            }
            Edit::SetDefaultProfile { id } => {
                if self.lib.profile_index(&id).is_none() {
                    return;
                }
                self.lib.default_profile = id;
            }
        }
        out.push(Output::Save(self.lib.to_json()));
        self.refresh(out);
        out.push(Output::Changed);
    }
}

/// What a plugin set on one of its keys.
#[derive(Debug, Clone, Default)]
struct PluginLook {
    title: Option<String>,
    image: Option<Arc<[u8]>>,
    state: u8,
    /// ✓/⚠ shown until the instant.
    feedback: Option<(bool, Instant)>,
}

/// The action steps of a multi-action (waits are only meaningful in sequences).
fn runnable(steps: &[Step]) -> Vec<Step> {
    steps.iter().filter(|s| matches!(s, Step::Run { .. })).cloned().collect()
}

fn seed() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x9E37_79B9_7F4A_7C15) | 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::MediaKey;
    use crate::model::Profile;

    fn hotkey(keys: &str) -> Action {
        Action::Hotkey { keys: keys.into() }
    }

    fn runs(out: &[Output]) -> Vec<Vec<Step>> {
        out.iter().filter_map(|o| if let Output::Run(s) = o { Some(s.clone()) } else { None }).collect()
    }

    fn faces(out: &[Output]) -> Vec<usize> {
        out.iter().filter_map(|o| if let Output::Face(k, _) = o { Some(*k) } else { None }).collect()
    }

    fn one(action: Action) -> Vec<Step> {
        vec![Step::Run { action }]
    }

    fn engine_with(slots: Vec<(usize, KeySlot)>) -> Engine {
        let mut lib = Library::default();
        for (k, s) in slots {
            lib.profiles[0].pages[0].keys[k] = Some(s);
        }
        Engine::new(lib).0
    }

    #[test]
    fn rgb_sync_is_dispatched_saved_reset_and_restored() {
        let t = Instant::now();
        let (mut engine, startup) = Engine::new(Library::default());
        assert!(startup.contains(&Output::RgbSync(false)));
        let enabled = engine.handle(Input::Edit(Edit::SetRgbSync(true)), t);
        assert!(enabled.contains(&Output::RgbSync(true)));
        let json = enabled
            .iter()
            .find_map(|output| match output {
                Output::Save(json) => Some(json),
                _ => None,
            })
            .unwrap();
        assert!(Library::from_json(json).unwrap().sync_rgb_with_windows);
        let saved = engine.library().clone();
        let reset = engine.handle(Input::Edit(Edit::ResetSettings), t);
        assert!(reset.contains(&Output::RgbSync(false)));
        assert!(!engine.library().sync_rgb_with_windows);
        let restored = engine.handle(Input::Edit(Edit::LoadLibrary { library: Box::new(saved.clone()) }), t);
        assert!(restored.contains(&Output::RgbSync(true)));
        let (_, startup) = Engine::new(saved);
        assert!(startup.contains(&Output::RgbSync(true)));
        let disabled = engine.handle(Input::Edit(Edit::SetRgbSync(false)), t);
        assert!(disabled.contains(&Output::RgbSync(false)));
        assert!(!engine.library().sync_rgb_with_windows);
    }

    #[test]
    fn startup_draws_every_key_once() {
        let (_, out) = Engine::new(Library::default());
        assert_eq!(faces(&out).len(), KEY_COUNT);
        assert!(out.contains(&Output::Brightness(80)));
    }

    #[test]
    fn tap_without_hold_fires_on_key_down() {
        let mut e = engine_with(vec![(3, KeySlot::with_action("A", hotkey("ctrl+a")))]);
        let t = Instant::now();
        assert_eq!(runs(&e.handle(Input::KeyDown(3), t)), vec![one(hotkey("ctrl+a"))]);
        assert!(runs(&e.handle(Input::KeyUp(3), t)).is_empty(), "no second run on release");
    }

    #[test]
    fn hold_and_tap_are_told_apart() {
        let mut slot = KeySlot::with_action("", hotkey("ctrl+c"));
        slot.hold = Some(Behavior::Action { action: hotkey("ctrl+v") });
        let mut e = engine_with(vec![(0, slot)]);
        let t = Instant::now();

        // Short press → tap on release.
        assert!(runs(&e.handle(Input::KeyDown(0), t)).is_empty());
        assert_eq!(runs(&e.handle(Input::KeyUp(0), t + Duration::from_millis(200))), vec![one(hotkey("ctrl+c"))]);

        // Long press → hold fires once while still down, nothing on release.
        e.handle(Input::KeyDown(0), t);
        assert!(runs(&e.handle(Input::Tick, t + Duration::from_millis(300))).is_empty());
        assert_eq!(runs(&e.handle(Input::Tick, t + Duration::from_millis(HOLD_MS))), vec![one(hotkey("ctrl+v"))]);
        assert!(runs(&e.handle(Input::Tick, t + Duration::from_millis(900))).is_empty());
        assert!(runs(&e.handle(Input::KeyUp(0), t + Duration::from_millis(950))).is_empty());
    }

    #[test]
    fn folders_open_show_back_and_return() {
        let mut inner = Page::default();
        inner.keys[6] = Some(KeySlot::with_action("In", hotkey("f6")));
        let folder = KeySlot {
            appearance: Appearance { title: "Pasta".into(), ..Default::default() },
            tap: Some(Behavior::Folder { page: inner }),
            hold: None,
        };
        let mut e = engine_with(vec![(2, folder), (6, KeySlot::with_action("Out", hotkey("f1")))]);
        let t = Instant::now();

        let out = e.handle(Input::KeyDown(2), t);
        assert!(out.contains(&Output::Changed));
        assert_eq!(e.location().folder, vec![2]);
        let snap = e.snapshot();
        assert_eq!(snap.faces[0].icon, FaceIcon::Back);
        assert_eq!(snap.faces[6].title, "In");
        // Only keys that changed are redrawn: back key, folder key (now blank) and key 6.
        let mut drawn = faces(&out);
        drawn.sort();
        assert_eq!(drawn, vec![0, 2, 6]);

        e.handle(Input::KeyUp(2), t);
        assert_eq!(runs(&e.handle(Input::KeyDown(6), t)), vec![one(hotkey("f6"))]);
        e.handle(Input::KeyUp(6), t);

        e.handle(Input::KeyDown(0), t); // Back
        assert!(e.location().folder.is_empty());
        assert_eq!(e.snapshot().faces[6].title, "Out");
    }

    #[test]
    fn back_key_inside_folder_cannot_be_overwritten() {
        let folder = KeySlot { tap: Some(Behavior::Folder { page: Page::default() }), ..Default::default() };
        let mut e = engine_with(vec![(1, folder)]);
        e.handle(Input::Edit(Edit::OpenFolder(1)), Instant::now());
        let out = e.handle(
            Input::Edit(Edit::SetKey { key: 0, slot: Some(KeySlot::with_action("x", hotkey("a"))) }),
            Instant::now(),
        );
        assert!(out.is_empty());
        assert_eq!(e.snapshot().faces[0].icon, FaceIcon::Back);
    }

    #[test]
    fn pages_wrap_around() {
        let mut lib = Library::default();
        lib.profiles[0].pages.push(Page::default());
        let (mut e, _) = Engine::new(lib);
        let t = Instant::now();
        e.handle(Input::Edit(Edit::Navigate(Nav::NextPage)), t);
        assert_eq!(e.location().page, 1);
        e.handle(Input::Edit(Edit::Navigate(Nav::NextPage)), t);
        assert_eq!(e.location().page, 0);
        e.handle(Input::Edit(Edit::Navigate(Nav::PreviousPage)), t);
        assert_eq!(e.location().page, 1);
    }

    #[test]
    fn discord_keys_show_mute_and_deafen() {
        use crate::discord::{DiscordCommand, DiscordState, DiscordStatus};
        let key = |command| KeySlot { tap: Some(Behavior::Action { action: Action::Discord { command } }), ..Default::default() };
        let mut e = engine_with(vec![(0, key(DiscordCommand::ToggleMute)), (1, key(DiscordCommand::ToggleDeafen))]);
        let t = Instant::now();
        assert_eq!(e.snapshot().faces[0].title, tr("Mutar no Discord"), "not connected: the action's name");
        e.handle(Input::Discord(DiscordStatus { state: DiscordState::Ready, mute: true, ..Default::default() }), t);
        let f = e.snapshot().faces;
        assert_eq!((f[0].title.as_str(), f[0].color), (tr("MUTADO"), 0xb83a3a));
        assert_eq!((f[1].title.as_str(), f[1].color), (tr("ÁUDIO ON"), 0x2f8f57));
        e.handle(Input::Discord(DiscordStatus { state: DiscordState::Ready, mute: false, deaf: true, ..Default::default() }), t);
        let f = e.snapshot().faces;
        assert_eq!(f[0].color, 0xb83a3a, "deafened also means muted");
        assert_eq!(f[1].title, tr("SURDO"));
    }

    #[test]
    fn discord_channel_keys_show_the_channel() {
        use crate::discord::{DiscordChannel, DiscordCommand, DiscordState, DiscordStatus};
        let key = |command| KeySlot { tap: Some(Behavior::Action { action: Action::Discord { command } }), ..Default::default() };
        let mut e = engine_with(vec![
            (0, key(DiscordCommand::JoinVoice { channel: "7".into() })),
            (1, key(DiscordCommand::JoinVoice { channel: "8".into() })),
            (2, key(DiscordCommand::LeaveVoice)),
        ]);
        let t = Instant::now();
        let geral = DiscordChannel { id: "7".into(), name: "Geral".into(), server: "Amigos".into() };
        let jogos = DiscordChannel { id: "8".into(), name: "Jogos".into(), server: "Amigos".into() };
        let mut s = DiscordStatus { state: DiscordState::Ready, channels: vec![geral.clone(), jogos], ..Default::default() };
        e.handle(Input::Discord(s.clone()), t);
        let f = e.snapshot().faces;
        assert_eq!(f[0].title, "Geral", "join keys show the channel's name");
        assert_ne!(f[0].color, 0x2f8f57, "not lit while you are elsewhere");
        assert_eq!(f[2].title, tr("Fora de canal"));
        s.voice = Some(geral);
        e.handle(Input::Discord(s), t);
        let f = e.snapshot().faces;
        assert_eq!(f[0].color, 0x2f8f57, "lit while you are in it");
        assert_ne!(f[1].color, 0x2f8f57);
        assert_eq!((f[2].title.as_str(), f[2].color), ("Geral", 0x2f8f57), "leave shows where you are");
    }

    #[test]
    fn go_to_page_and_switch_profile_keys_work() {
        let nav = |nav: Nav| KeySlot { tap: Some(Behavior::Navigate { nav }), ..Default::default() };
        let mut lib = Library::default();
        lib.profiles[0].pages[0].keys = vec![None; KEY_COUNT];
        lib.profiles[0].pages[0].keys[0] = Some(nav(Nav::Page { index: 1 }));
        lib.profiles[0].pages[0].keys[1] = Some(nav(Nav::Page { index: 9 }));
        lib.profiles[0].pages[0].keys[2] = Some(nav(Nav::Profile { id: "obs".into() }));
        lib.profiles[0].pages[0].keys[3] = Some(nav(Nav::Profile { id: String::new() }));
        lib.profiles[0].pages.push(Page::default());
        lib.profiles[0].pages.push(Page::default());
        lib.profiles.push(Profile::new("obs", "OBS"));
        let (mut e, _) = Engine::new(lib);
        let t = Instant::now();
        let press = |e: &mut Engine, k: usize| {
            e.handle(Input::KeyDown(k), t);
            e.handle(Input::KeyUp(k), t);
        };
        press(&mut e, 0);
        assert_eq!(e.location().page, 1, "goes to the chosen page");
        e.handle(Input::Edit(Edit::Navigate(Nav::Page { index: 0 })), t);
        press(&mut e, 1);
        assert_eq!(e.location().page, 2, "a page that no longer exists goes to the last one");
        e.handle(Input::Edit(Edit::Navigate(Nav::Page { index: 0 })), t);
        press(&mut e, 3);
        assert_eq!(e.location().profile, 0, "no profile chosen yet: nothing happens");
        press(&mut e, 2);
        assert_eq!(e.location().profile, 1, "switches to the chosen profile");
    }

    #[test]
    fn smart_profiles_follow_the_focused_app() {
        let mut lib = Library::default();
        let mut obs = Profile::new("obs", "OBS");
        obs.apps = vec!["obs64.exe".into()];
        lib.profiles.push(obs);
        let (mut e, _) = Engine::new(lib);
        let t = Instant::now();

        e.handle(Input::Foreground("OBS64.EXE".into()), t);
        assert_eq!(e.location().profile, 1);
        assert!(e.snapshot().auto_switched);

        // Our own editor taking focus must not undo the switch.
        assert!(e.handle(Input::Foreground("portfifine.exe".into()), t).is_empty());
        assert_eq!(e.location().profile, 1);

        e.handle(Input::Foreground("explorer.exe".into()), t);
        assert_eq!(e.location().profile, 0, "returns to the manually chosen profile");
        assert!(!e.snapshot().auto_switched);
    }

    #[test]
    fn toggles_alternate_steps_and_appearance() {
        let slot = KeySlot {
            appearance: Appearance { title: "Mic ON".into(), ..Default::default() },
            tap: Some(Behavior::Toggle {
                first: one(Action::Media { key: MediaKey::Mute }),
                second: one(hotkey("ctrl+u")),
                alt: Appearance { title: "Mic OFF".into(), color: 0xd64545, ..Default::default() },
            }),
            hold: None,
        };
        let mut e = engine_with(vec![(5, slot)]);
        let t = Instant::now();
        assert_eq!(runs(&e.handle(Input::KeyDown(5), t)), vec![one(Action::Media { key: MediaKey::Mute })]);
        assert_eq!(e.snapshot().faces[5].title, "Mic OFF");
        e.handle(Input::KeyUp(5), t);
        assert_eq!(runs(&e.handle(Input::KeyDown(5), t)), vec![one(hotkey("ctrl+u"))]);
        assert_eq!(e.snapshot().faces[5].title, "Mic ON");
    }

    #[test]
    fn multi_action_keeps_order_and_caps_waits() {
        let steps = vec![
            Step::Run { action: Action::Open { target: "obs".into(), args: String::new() } },
            Step::Wait { ms: 999_999 },
            Step::Run { action: Action::Brightness { change: 30, level: None } },
            Step::Run { action: hotkey("ctrl+f1") },
        ];
        let slot = KeySlot { tap: Some(Behavior::Multi { steps, mode: Default::default() }), ..Default::default() };
        let mut e = engine_with(vec![(0, slot)]);
        let out = e.handle(Input::KeyDown(0), Instant::now());
        assert!(out.contains(&Output::Brightness(100)), "brightness is applied by the engine and clamped");
        assert_eq!(
            runs(&out),
            vec![vec![
                Step::Run { action: Action::Open { target: "obs".into(), args: String::new() } },
                Step::Wait { ms: MAX_WAIT_MS },
                Step::Run { action: hotkey("ctrl+f1") },
            ]]
        );
    }

    #[test]
    fn now_playing_redraws_only_its_key() {
        let mut e = engine_with(vec![
            (4, KeySlot::with_action("", Action::Spotify { command: SpotifyCommand::NowPlaying })),
            (5, KeySlot::with_action("x", hotkey("a"))),
        ]);
        let np = NowPlaying { title: "Song".into(), artist: "Band".into(), playing: false, art: Arc::from(vec![1u8, 2, 3]) };
        let out = e.handle(Input::NowPlaying(Some(np.clone())), Instant::now());
        assert_eq!(faces(&out), vec![4]);
        let face = &e.snapshot().faces[4];
        assert_eq!(face.title, "Song");
        assert!(face.dim);
        assert!(e.handle(Input::NowPlaying(Some(np)), Instant::now()).is_empty(), "same track → nothing to send");
    }

    #[test]
    fn editing_saves_and_redraws_the_key() {
        let mut e = engine_with(vec![]);
        let out = e.handle(
            Input::Edit(Edit::SetKey { key: 7, slot: Some(KeySlot::with_action("New", hotkey("f7"))) }),
            Instant::now(),
        );
        assert!(out.iter().any(|o| matches!(o, Output::Save(_))));
        assert_eq!(faces(&out), vec![7]);
        assert!(out.contains(&Output::Changed));
    }

    #[test]
    fn sleeps_after_inactivity_and_first_press_only_wakes() {
        let mut lib = Library::default();
        lib.sleep_minutes = 5;
        lib.profiles[0].pages[0].keys[0] = Some(KeySlot::with_action("A", hotkey("a")));
        let (mut e, _) = Engine::new(lib);
        let t = Instant::now();
        e.handle(Input::Tick, t);
        assert!(e.handle(Input::Tick, t + Duration::from_secs(299)).is_empty());

        let out = e.handle(Input::Tick, t + Duration::from_secs(300));
        assert!(out.contains(&Output::Brightness(0)));
        assert!(e.snapshot().asleep);

        let later = t + Duration::from_secs(400);
        let out = e.handle(Input::KeyDown(0), later);
        assert!(out.contains(&Output::Brightness(80)));
        assert!(runs(&out).is_empty(), "waking press must not run the action");
        assert!(runs(&e.handle(Input::KeyUp(0), later)).is_empty());
        assert_eq!(runs(&e.handle(Input::KeyDown(0), later)), vec![one(hotkey("a"))]);
    }

    #[test]
    fn sleep_disabled_by_default() {
        let (mut e, _) = Engine::new(Library::default());
        let t = Instant::now();
        e.handle(Input::Tick, t);
        assert!(e.handle(Input::Tick, t + Duration::from_secs(86_400)).is_empty());
    }

    #[test]
    fn imported_profiles_get_a_fresh_id_and_are_shown() {
        let mut e = engine_with(vec![]);
        let mut p = Profile::new("default", "Da Fifine"); // id clashes on purpose
        p.pages[0].keys[2] = Some(KeySlot::with_action("x", hotkey("f2")));
        p.pages.push(Page { keys: vec![], background: None }); // short page gets normalised
        let out = e.handle(Input::Edit(Edit::ImportProfile { profile: p }), Instant::now());
        assert!(out.iter().any(|o| matches!(o, Output::Save(_))));
        let lib = e.library();
        assert_eq!(lib.profiles.len(), 2);
        assert_ne!(lib.profiles[1].id, "default");
        assert_eq!(lib.profiles[1].pages[1].keys.len(), KEY_COUNT);
        assert_eq!(e.location().profile, 1);
        assert_eq!(e.snapshot().faces[2].title, "x");
    }

    fn multi(mode: MultiMode, keys: &[&str]) -> KeySlot {
        let steps = keys
            .iter()
            .flat_map(|k| [Step::Run { action: hotkey(k) }, Step::Wait { ms: 10 }])
            .collect();
        KeySlot { tap: Some(Behavior::Multi { steps, mode }), ..Default::default() }
    }

    #[test]
    fn cycle_runs_the_next_action_each_press_and_shows_it() {
        let mut e = engine_with(vec![(0, multi(MultiMode::Cycle, &["f1", "f2", "f3"]))]);
        let t = Instant::now();
        assert_eq!(e.snapshot().faces[0].title, "F1");
        let mut ran = Vec::new();
        for _ in 0..4 {
            ran.extend(runs(&e.handle(Input::KeyDown(0), t)));
            e.handle(Input::KeyUp(0), t);
        }
        assert_eq!(ran, vec![one(hotkey("f1")), one(hotkey("f2")), one(hotkey("f3")), one(hotkey("f1"))]);
        assert_eq!(e.snapshot().faces[0].title, "F2", "face shows what runs next");
    }

    #[test]
    fn random_runs_exactly_one_action_from_the_list() {
        let mut e = engine_with(vec![(0, multi(MultiMode::Random, &["f1", "f2", "f3"]))]);
        e.set_seed(42);
        let t = Instant::now();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..30 {
            let r = runs(&e.handle(Input::KeyDown(0), t));
            e.handle(Input::KeyUp(0), t);
            assert_eq!(r.len(), 1);
            assert_eq!(r[0].len(), 1, "only one action, no waits");
            seen.insert(format!("{:?}", r[0][0]));
        }
        assert_eq!(seen.len(), 3, "all actions eventually picked");
    }

    #[test]
    fn carousel_advances_by_itself_and_runs_what_is_shown() {
        let mut e = engine_with(vec![(0, multi(MultiMode::Carousel { seconds: 2 }, &["f1", "f2"]))]);
        let t = Instant::now();
        e.handle(Input::Tick, t);
        assert_eq!(e.snapshot().faces[0].title, "F1");
        assert!(faces(&e.handle(Input::Tick, t + Duration::from_millis(1900))).is_empty());
        assert_eq!(faces(&e.handle(Input::Tick, t + Duration::from_secs(2))), vec![0]);
        assert_eq!(e.snapshot().faces[0].title, "F2");
        assert_eq!(runs(&e.handle(Input::KeyDown(0), t + Duration::from_secs(3))), vec![one(hotkey("f2"))]);
    }

    #[test]
    fn page_indicator_shows_position_and_goes_next() {
        let mut lib = Library::default();
        lib.profiles[0].pages.push(Page::default());
        lib.profiles[0].pages.push(Page::default());
        let ind = KeySlot { tap: Some(Behavior::Navigate { nav: Nav::Indicator }), ..Default::default() };
        lib.profiles[0].pages[0].keys[14] = Some(ind.clone());
        lib.profiles[0].pages[1].keys[14] = Some(ind);
        let (mut e, _) = Engine::new(lib);
        assert_eq!(e.snapshot().faces[14].title, "1/3");
        e.handle(Input::KeyDown(14), Instant::now());
        assert_eq!(e.location().page, 1);
        assert_eq!(e.snapshot().faces[14].title, "2/3");
    }

    #[test]
    fn audio_keys_show_live_state() {
        let mic = KeySlot::with_action("", Action::Audio { command: AudioCommand::ToggleMic, amount: None });
        let vol = KeySlot::with_action("", Action::Audio { command: AudioCommand::VolumeUp, amount: None });
        let mut e = engine_with(vec![(0, mic), (1, vol)]);
        assert!(e.wants_audio());
        let t = Instant::now();
        let out = e.handle(Input::Audio(AudioState { volume: 40, muted: false, mic_muted: Some(true) }), t);
        assert_eq!(faces(&out), vec![0, 1]);
        assert_eq!(e.snapshot().faces[0].title, "MIC OFF");
        assert_eq!(e.snapshot().faces[0].color, 0xb83a3a);
        assert_eq!(e.snapshot().faces[1].title, "VOL+ 40%");
        let out = e.handle(Input::Audio(AudioState { volume: 40, muted: false, mic_muted: Some(false) }), t);
        assert_eq!(faces(&out), vec![0], "only the mic key changes");
        assert_eq!(e.snapshot().faces[0].title, "MIC ON");
    }

    #[test]
    fn obs_keys_follow_live_state() {
        let rec = KeySlot::with_action("", Action::Obs { command: ObsCommand::ToggleRecord });
        let scene = KeySlot::with_action("", Action::Obs { command: ObsCommand::SetScene { scene: "Jogo".into() } });
        let mut e = engine_with(vec![(0, rec), (1, scene)]);
        let t = Instant::now();
        assert_eq!(e.snapshot().faces[0].color, 0x1d1f24, "grey while OBS is offline");
        let mut status = ObsStatus { connected: true, scene: "Jogo".into(), ..Default::default() };
        e.handle(Input::Obs(status.clone()), t);
        assert_eq!(e.snapshot().faces[0].title, "REC");
        assert_eq!(e.snapshot().faces[1].title, "Jogo");
        assert_eq!(e.snapshot().faces[1].color, 0x2f6fd6, "current scene highlighted");
        status.recording = true;
        status.scene = "Chat".into();
        let out = e.handle(Input::Obs(status), t);
        assert_eq!(faces(&out), vec![0, 1]);
        assert_eq!(e.snapshot().faces[0].title, "● REC");
        assert_eq!(e.snapshot().faces[0].color, 0xc0392b);
    }

    #[test]
    fn obs_settings_are_saved_and_sent_to_the_client() {
        let (mut e, startup) = Engine::new(Library::default());
        assert!(startup.iter().any(|o| matches!(o, Output::ObsConfig(s) if !s.enabled)));
        let settings = ObsSettings { enabled: true, password: "x".into(), ..Default::default() };
        let out = e.handle(Input::Edit(Edit::SetObs(settings.clone())), Instant::now());
        assert!(out.contains(&Output::ObsConfig(settings.clone())));
        assert!(out.iter().any(|o| matches!(o, Output::Save(j) if j.contains("\"obs\""))));
        assert_eq!(e.library().obs, settings);
    }

    #[test]
    fn page_background_is_split_into_tiles_behind_plain_keys() {
        let mut e = engine_with(vec![(3, KeySlot::with_action("A", hotkey("a")))]);
        let t = Instant::now();
        let out = e.handle(Input::Edit(Edit::SetBackground(Some("bg.gif".into()))), t);
        assert_eq!(faces(&out).len(), KEY_COUNT, "every key gets its tile");
        let snap = e.snapshot();
        assert_eq!(snap.background.as_deref(), Some("bg.gif"));
        let tile = snap.faces[7].background.clone().unwrap();
        assert_eq!((tile.col, tile.row, tile.cols, tile.rows), (2, 1, 5, 3));
        assert_eq!(snap.faces[3].title, "A", "title stays on top of the tile");
        e.handle(Input::Edit(Edit::SetBackground(None)), t);
        assert!(e.snapshot().faces.iter().all(|f| f.background.is_none()));
    }

    #[test]
    fn rotation_is_saved_announced_and_redraws_everything() {
        let mut e = engine_with(vec![]);
        let out = e.handle(Input::Edit(Edit::SetRotation(90)), Instant::now());
        assert!(out.contains(&Output::Rotation(90)));
        assert_eq!(faces(&out).len(), KEY_COUNT);
        assert_eq!(e.library().rotation, 90);
        e.handle(Input::Edit(Edit::SetBackground(Some("x.png".into()))), Instant::now());
        let tile = e.snapshot().faces[4].background.clone().unwrap();
        assert_eq!((tile.cols, tile.rows), (3, 5), "portrait grid when turned 90°");
        assert_eq!((tile.col, tile.row), (1, 1));
    }

    #[test]
    fn title_options_reach_the_face() {
        let mut slot = KeySlot::with_action("Oi", hotkey("a"));
        slot.appearance.title_pos = Some(TitlePos::Top);
        slot.appearance.title_size = Some(30);
        slot.appearance.title_color = Some(0xffcc00);
        let e = engine_with(vec![(0, slot)]);
        let f = &e.snapshot().faces[0];
        assert_eq!((f.title_pos, f.title_size, f.title_color), (Some(TitlePos::Top), Some(30), Some(0xffcc00)));
    }

    #[test]
    fn reset_keeps_connection_settings_and_clears_the_rest() {
        let mut lib = Library::default();
        lib.rotation = 180;
        lib.obs.password = "x".into();
        lib.device = Some("ABC".into());
        lib.profiles.push(Profile::new("p2", "Jogo"));
        lib.profiles[0].pages[0].keys[0] = Some(KeySlot::with_action("A", hotkey("a")));
        let (mut e, _) = Engine::new(lib);
        let out = e.handle(Input::Edit(Edit::ResetSettings), Instant::now());
        assert!(out.iter().any(|o| matches!(o, Output::Save(_))));
        assert_eq!(faces(&out).len(), KEY_COUNT);
        let l = e.library();
        assert_eq!((l.rotation, l.obs.password.as_str(), l.device.as_deref()), (180, "x", Some("ABC")));
        assert_eq!(l.profiles.len(), 1);
        assert!(l.profiles[0].pages[0].keys.iter().all(Option::is_none));
    }

    #[test]
    fn visit_paths_finds_every_file_in_a_profile() {
        let mut p = Profile::new("p", "P");
        p.pages[0].background = Some("bg.gif".into());
        let mut folder = Page::default();
        folder.keys[3] = Some(KeySlot {
            appearance: Appearance { icon: Some("in-folder.png".into()), ..Default::default() },
            tap: Some(Behavior::Multi {
                steps: vec![Step::Run { action: Action::Sound { path: "boom.mp3".into(), volume: 100 } }],
                mode: MultiMode::Sequence,
            }),
            hold: None,
        });
        p.pages[0].keys[1] = Some(KeySlot { tap: Some(Behavior::Folder { page: folder }), ..Default::default() });
        p.pages[0].keys[2] = Some(KeySlot {
            tap: Some(Behavior::Toggle {
                first: vec![],
                second: vec![],
                alt: Appearance { icon: Some("off.svg".into()), ..Default::default() },
            }),
            ..Default::default()
        });
        let mut seen = Vec::new();
        p.visit_paths(&mut |path| {
            seen.push(path.clone());
            path.insert_str(0, "X/");
        });
        seen.sort();
        assert_eq!(seen, vec!["bg.gif", "boom.mp3", "in-folder.png", "off.svg"]);
        assert_eq!(p.pages[0].background.as_deref(), Some("X/bg.gif"), "paths can be rewritten");
    }

    fn plugin_slot(context: &str) -> KeySlot {
        KeySlot::with_action(
            "",
            Action::Plugin { plugin: "com.x".into(), action: "com.x.act".into(), context: context.into(), settings: "{}".into() },
        )
    }

    #[test]
    fn plugin_keys_report_visibility_and_presses() {
        let mut lib = Library::default();
        lib.profiles[0].pages[0].keys[6] = Some(plugin_slot("ctx1"));
        lib.profiles[0].pages.push(Page::default());
        let (mut e, startup) = Engine::new(lib);
        let visible = startup.iter().find_map(|o| if let Output::PluginKeys(k) = o { Some(k.clone()) } else { None }).unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!((visible[0].context.as_str(), visible[0].column, visible[0].row), ("ctx1", 1, 1));
        let t = Instant::now();
        let out = e.handle(Input::KeyDown(6), t);
        assert!(matches!(&out[..], [Output::PluginPress { down: true, .. }]), "{out:?}");
        assert!(runs(&out).is_empty(), "plugins handle the press themselves");
        let out = e.handle(Input::KeyUp(6), t);
        assert!(matches!(&out[..], [Output::PluginPress { down: false, .. }]));
        // Leaving the page hides it.
        let out = e.handle(Input::Edit(Edit::Navigate(Nav::NextPage)), t);
        assert!(out.iter().any(|o| matches!(o, Output::PluginKeys(k) if k.is_empty())));
    }

    #[test]
    fn plugins_change_title_image_and_settings() {
        let mut e = engine_with(vec![(0, plugin_slot("c"))]);
        let t = Instant::now();
        e.handle(Input::Plugin(PluginUpdate::Title { context: "c".into(), title: Some("42%".into()) }), t);
        e.handle(Input::Plugin(PluginUpdate::Image { context: "c".into(), image: Some(Arc::from(vec![1u8, 2])) }), t);
        let f = &e.snapshot().faces[0];
        assert_eq!(f.title, "42%");
        assert!(matches!(f.icon, FaceIcon::Art(_)));
        e.handle(Input::Plugin(PluginUpdate::Feedback { context: "c".into(), ok: true }), t);
        assert_eq!(e.snapshot().faces[0].title, "✓");
        e.handle(Input::Tick, t + Duration::from_secs(2));
        assert_eq!(e.snapshot().faces[0].title, "42%", "feedback disappears");
        let out = e.handle(Input::Edit(Edit::SetPluginSettings { context: "c".into(), settings: r#"{"v":1}"#.into() }), t);
        assert!(out.iter().any(|o| matches!(o, Output::Save(_))));
        assert!(out.iter().any(|o| matches!(o, Output::PluginKeys(k) if k[0].settings == r#"{"v":1}"#)));
    }

    #[test]
    fn disabling_a_plugin_is_saved_and_announced() {
        let mut e = engine_with(vec![]);
        let out = e.handle(Input::Edit(Edit::SetPluginEnabled { plugin: "com.x".into(), enabled: false }), Instant::now());
        assert!(out.contains(&Output::DisabledPlugins(vec!["com.x".into()])));
        let out = e.handle(Input::Edit(Edit::SetPluginEnabled { plugin: "com.x".into(), enabled: true }), Instant::now());
        assert!(out.contains(&Output::DisabledPlugins(vec![])));
    }

    #[test]
    fn old_multi_actions_without_mode_still_load() {
        let json = r#"{"type":"multi","steps":[{"step":"wait","ms":5}]}"#;
        let b: Behavior = serde_json::from_str(json).unwrap();
        assert_eq!(b, Behavior::Multi { steps: vec![Step::Wait { ms: 5 }], mode: MultiMode::Sequence });
    }

    #[test]
    fn removing_the_current_profile_falls_back_to_default() {
        let mut e = engine_with(vec![]);
        let t = Instant::now();
        e.handle(Input::Edit(Edit::AddProfile { name: "Jogo".into() }), t);
        assert_eq!(e.location().profile, 1);
        let id = e.library().profiles[1].id.clone();
        e.handle(Input::Edit(Edit::RemoveProfile { id }), t);
        assert_eq!(e.library().profiles.len(), 1);
        assert_eq!(e.location().profile, 0);
    }

    #[test]
    fn removed_pages_and_profiles_can_be_restored() {
        let mut e = engine_with(vec![]);
        let t = Instant::now();
        e.handle(Input::Edit(Edit::AddPage), t);
        e.handle(Input::Edit(Edit::SetKey { key: 3, slot: Some(KeySlot { tap: None, ..Default::default() }) }), t);
        let profile_id = e.library().profiles[0].id.clone();
        let page = e.library().profiles[0].pages[1].clone();
        e.handle(Input::Edit(Edit::RemovePage), t);
        assert_eq!(e.library().profiles[0].pages.len(), 1);
        e.handle(Input::Edit(Edit::RestorePage { profile: profile_id, index: 1, page: page.clone() }), t);
        assert_eq!(e.library().profiles[0].pages.len(), 2);
        assert_eq!(e.library().profiles[0].pages[1], page);
        assert_eq!(e.location().page, 1);

        e.handle(Input::Edit(Edit::AddProfile { name: "Jogo".into() }), t);
        let removed = e.library().profiles[1].clone();
        e.handle(Input::Edit(Edit::RemoveProfile { id: removed.id.clone() }), t);
        e.handle(Input::Edit(Edit::RestoreProfile { index: 1, profile: removed.clone() }), t);
        assert_eq!(e.library().profiles.len(), 2);
        assert_eq!(e.library().profiles[1].id, removed.id);
        assert_eq!(e.library().profiles[1].name, "Jogo");
        assert_eq!(e.location().profile, 1);
    }

    #[test]
    fn pages_and_profiles_can_be_moved_and_duplicated() {
        let mut e = engine_with(vec![]);
        let t = Instant::now();
        let plugin_key = KeySlot {
            tap: Some(Behavior::Action {
                action: Action::Plugin { plugin: "p".into(), action: "p.a".into(), context: "ctx-1".into(), settings: "{}".into() },
            }),
            ..Default::default()
        };
        e.handle(Input::Edit(Edit::SetKey { key: 2, slot: Some(plugin_key) }), t);
        e.handle(Input::Edit(Edit::DuplicatePage), t);
        let pages = &e.library().profiles[0].pages;
        assert_eq!(pages.len(), 2);
        assert_eq!(e.location().page, 1, "shows the copy");
        let context = |page: &Page| match &page.keys[2].as_ref().unwrap().tap {
            Some(Behavior::Action { action: Action::Plugin { context, .. } }) => context.clone(),
            other => panic!("{other:?}"),
        };
        assert_ne!(context(&pages[0]), context(&pages[1]), "the copy gets its own plugin context");

        e.handle(Input::Edit(Edit::SetKey { key: 0, slot: Some(KeySlot::default()) }), t);
        e.handle(Input::Edit(Edit::MovePage { delta: -1 }), t);
        assert_eq!(e.location().page, 0, "follows the moved page");
        e.handle(Input::Edit(Edit::MovePage { delta: -1 }), t);
        assert_eq!(e.location().page, 0, "cannot move past the start");

        let first = e.library().profiles[0].id.clone();
        e.handle(Input::Edit(Edit::DuplicateProfile { id: first.clone() }), t);
        assert_eq!(e.library().profiles.len(), 2);
        assert!(e.library().profiles[1].name.ends_with("(cópia)"));
        assert_eq!(e.location().profile, 1);
        e.handle(Input::Edit(Edit::MoveProfile { id: first.clone(), delta: 1 }), t);
        assert_eq!(e.library().profiles[1].id, first);
        assert_eq!(e.location().profile, 0, "the copy is still the one shown");
    }

    #[test]
    fn a_saved_library_can_be_loaded_back() {
        let mut e = engine_with(vec![]);
        let t = Instant::now();
        let saved = e.library().clone();
        e.handle(Input::Edit(Edit::AddProfile { name: "Novo".into() }), t);
        e.handle(Input::Edit(Edit::ResetSettings), t);
        e.handle(Input::Edit(Edit::LoadLibrary { library: Box::new(saved.clone()) }), t);
        assert_eq!(*e.library(), saved);
        assert_eq!(e.location().profile, 0);
    }

    #[test]
    fn timer_counts_down_pauses_and_resets() {
        let mut e = engine_with(vec![]);
        let t = Instant::now();
        let timer = KeySlot { tap: Some(Behavior::Action { action: Action::Timer { seconds: 60, sound: None } }), ..Default::default() };
        e.handle(Input::Edit(Edit::SetKey { key: 0, slot: Some(timer) }), t);
        assert_eq!(e.snapshot().faces[0].title, "01:00");
        let press = |e: &mut Engine, at: Instant| {
            e.handle(Input::KeyDown(0), at);
            e.handle(Input::KeyUp(0), at);
        };
        press(&mut e, t);
        e.handle(Input::Tick, t + Duration::from_secs(10));
        assert_eq!(e.snapshot().faces[0].title, "00:50");
        press(&mut e, t + Duration::from_secs(10));
        e.handle(Input::Tick, t + Duration::from_secs(30));
        assert_eq!(e.snapshot().faces[0].title, "00:50", "paused");
        assert!(e.snapshot().faces[0].dim);
        press(&mut e, t + Duration::from_secs(30));
        e.handle(Input::Tick, t + Duration::from_secs(90));
        assert_eq!(e.snapshot().faces[0].title, "00:00");
        assert_eq!(e.snapshot().faces[0].color, 0xb83a3a, "ended");
        press(&mut e, t + Duration::from_secs(91));
        assert_eq!(e.snapshot().faces[0].title, "01:00", "reset");
    }

    #[test]
    fn deck_sleep_key_turns_the_screen_off_until_the_next_press() {
        let mut e = engine_with(vec![]);
        let t = Instant::now();
        let sleep = KeySlot { tap: Some(Behavior::Action { action: Action::DeckSleep }), ..Default::default() };
        e.handle(Input::Edit(Edit::SetKey { key: 1, slot: Some(sleep) }), t);
        let mut out = e.handle(Input::KeyDown(1), t);
        out.extend(e.handle(Input::KeyUp(1), t));
        assert!(out.iter().any(|o| matches!(o, Output::Brightness(0))));
        assert!(e.snapshot().asleep);
        e.handle(Input::KeyDown(3), t + Duration::from_secs(5));
        assert!(!e.snapshot().asleep);
    }

    #[test]
    fn built_in_keys_show_their_icon_and_what_they_do() {
        let calc = KeySlot {
            tap: Some(Behavior::Action { action: Action::System { command: crate::SystemCommand::Calculator } }),
            ..Default::default()
        };
        let mut titled = calc.clone();
        titled.appearance.title = "Contas".into();
        let timer = KeySlot { tap: Some(Behavior::Action { action: Action::Timer { seconds: 60, sound: None } }), ..Default::default() };
        let e = engine_with(vec![(0, calc), (1, titled), (2, timer), (3, KeySlot::default())]);
        let f = e.snapshot().faces;
        assert!(matches!(&f[0].icon, FaceIcon::Symbol { name, .. } if name == "calculator"), "{:?}", f[0].icon);
        assert_eq!(f[0].title, tr("Calculadora"), "the action's name under the icon");
        assert_eq!(f[1].title, "Contas", "the user's title wins");
        assert_eq!(f[2].icon, FaceIcon::None, "the timer shows its clock instead");
        assert_eq!(f[3].icon, FaceIcon::None, "a key with no action stays plain");
    }

    #[test]
    fn timer_plays_its_sound_once_when_it_ends() {
        let mut e = engine_with(vec![]);
        let t = Instant::now();
        let timer = KeySlot {
            tap: Some(Behavior::Action { action: Action::Timer { seconds: 5, sound: Some("fim.mp3".into()) } }),
            ..Default::default()
        };
        e.handle(Input::Edit(Edit::SetKey { key: 0, slot: Some(timer) }), t);
        e.handle(Input::KeyDown(0), t);
        e.handle(Input::KeyUp(0), t);
        let sound = |out: &[Output]| out.iter().filter(|o| matches!(o, Output::Run(s) if matches!(s.as_slice(), [Step::Run { action: Action::Sound { .. } }]))).count();
        assert_eq!(sound(&e.handle(Input::Tick, t + Duration::from_secs(4))), 0);
        assert_eq!(sound(&e.handle(Input::Tick, t + Duration::from_secs(5))), 1, "rings at zero");
        assert_eq!(sound(&e.handle(Input::Tick, t + Duration::from_secs(6))), 0, "only once");
    }

    #[test]
    fn brightness_can_be_set_to_an_exact_level() {
        let mut e = engine_with(vec![]);
        let t = Instant::now();
        let key = KeySlot::with_action("", Action::Brightness { change: 0, level: Some(25) });
        e.handle(Input::Edit(Edit::SetKey { key: 0, slot: Some(key) }), t);
        let mut out = e.handle(Input::KeyDown(0), t);
        out.extend(e.handle(Input::KeyUp(0), t));
        assert!(out.iter().any(|o| matches!(o, Output::Brightness(25))));
        assert_eq!(e.library().brightness, 25);
    }

    #[test]
    fn plugin_titles_show_over_the_default_picture() {
        let mut e = engine_with(vec![]);
        let t = Instant::now();
        let key = KeySlot {
            appearance: Appearance { icon: Some("cpu.jpg".into()), ..Default::default() },
            tap: Some(Behavior::Action {
                action: Action::Plugin { plugin: "p".into(), action: "p.cpu".into(), context: "c1".into(), settings: "{}".into() },
            }),
            hold: None,
        };
        e.handle(Input::Edit(Edit::SetKey { key: 0, slot: Some(key) }), t);
        e.handle(Input::Plugin(PluginUpdate::Title { context: "c1".into(), title: Some("13%".into()) }), t);
        let f = &e.snapshot().faces[0];
        assert_eq!(f.title, "13%", "the plugin's text is shown");
        assert_eq!(f.title_pos, Some(TitlePos::Middle), "in the middle, like StreamDock");
        assert_eq!(f.icon, FaceIcon::File("cpu.jpg".into()), "over the default picture");
        e.handle(Input::Plugin(PluginUpdate::Image { context: "c1".into(), image: Some(Arc::from(&b"png"[..])) }), t);
        assert!(matches!(e.snapshot().faces[0].icon, FaceIcon::Art(_)), "a drawn image replaces it");
    }
}
