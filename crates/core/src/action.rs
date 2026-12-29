//! Leaf actions — the things a key can *do*. Executing them is platform work done by the app;
//! this module only describes them.
use crate::i18n::{tr, trf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// Keyboard shortcut such as `ctrl+shift+m`.
    Hotkey { keys: String },
    Media { key: MediaKey },
    /// File, folder, program or URL, with optional command-line arguments for programs.
    Open {
        target: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        args: String,
    },
    /// Types the text into the focused window, optionally pressing Enter after it (chat
    /// messages, search boxes, commands).
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        enter: bool,
    },
    Spotify { command: SpotifyCommand },
    /// Changes the deck brightness by `change` percentage points, or sets it to `level`
    /// when given (handled by the engine).
    Brightness {
        change: i8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<u8>,
    },
    /// Windows speaker volume and microphone. `amount` is the step of Volume +/− or the
    /// level of "Volume exato" (percent).
    Audio {
        command: AudioCommand,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<u8>,
    },
    /// Plays a sound file (wav, mp3, ogg, flac) at `volume` percent.
    Sound { path: String, #[serde(default = "full_volume")] volume: u8 },
    /// Stops every sound started by `Sound`.
    StopSounds,
    /// Common Windows commands.
    System { command: SystemCommand },
    Mouse { action: MouseAction },
    /// OBS Studio through obs-websocket.
    Obs { command: crate::obs::ObsCommand },
    /// Counts down on the key. A press starts or pauses it; a press after it ends resets it
    /// (handled by the engine).
    Timer {
        seconds: u32,
        /// Sound played when it reaches zero.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sound: Option<String>,
    },
    /// Turns the deck screen off until the next key press (handled by the engine).
    DeckSleep,
    /// Closes a program by its file name (e.g. `chrome.exe`), like clicking its X.
    CloseApp { exe: String },
    /// Discord voice control (mute, deafen, voice channels) through Discord's command channel.
    Discord { command: crate::discord::DiscordCommand },
    /// Native Microsoft PowerToys control (Awake live state + shortcuts).
    PowerToys {
        command: PowerToysCommand,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        off_icon: Option<String>,
    },
    /// An action of a Stream Deck / StreamDock plugin.
    Plugin {
        /// Plugin UUID, e.g. `com.hotspot.VolumeController`.
        plugin: String,
        /// Action UUID from the plugin manifest.
        action: String,
        /// Unique "context" of this key for the plugin.
        context: String,
        /// The action's settings (JSON object text).
        #[serde(default = "empty_settings")]
        settings: String,
    },
}

fn empty_settings() -> String {
    "{}".into()
}

fn full_volume() -> u8 {
    100
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerToysCommand {
    Awake,
    AlwaysOnTop,
    ColorPicker,
    TextExtractor,
    FancyZones,
    ScreenRuler,
    PastePlain,
}

impl PowerToysCommand {
    pub const ALL: [PowerToysCommand; 7] = [
        PowerToysCommand::Awake,
        PowerToysCommand::AlwaysOnTop,
        PowerToysCommand::ColorPicker,
        PowerToysCommand::TextExtractor,
        PowerToysCommand::FancyZones,
        PowerToysCommand::ScreenRuler,
        PowerToysCommand::PastePlain,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PowerToysCommand::Awake => "Awake",
            PowerToysCommand::AlwaysOnTop => "Always on Top",
            PowerToysCommand::ColorPicker => "Color Picker",
            PowerToysCommand::TextExtractor => "Text Extractor",
            PowerToysCommand::FancyZones => "FancyZones",
            PowerToysCommand::ScreenRuler => "Screen Ruler",
            PowerToysCommand::PastePlain => "Paste Plain",
        }
    }

    pub fn default_hotkey(self) -> &'static str {
        match self {
            PowerToysCommand::Awake => "",
            PowerToysCommand::AlwaysOnTop => "win+ctrl+t",
            PowerToysCommand::ColorPicker => "win+shift+c",
            PowerToysCommand::TextExtractor => "win+shift+t",
            PowerToysCommand::FancyZones => "win+shift+`",
            PowerToysCommand::ScreenRuler => "win+shift+m",
            PowerToysCommand::PastePlain => "win+ctrl+alt+v",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioCommand {
    VolumeUp,
    VolumeDown,
    ToggleMute,
    ToggleMic,
    /// Sets the speaker volume to the action's `amount`.
    SetVolume,
}

/// Default step of Volume +/− and default level of "Volume exato", in percent.
pub const VOLUME_STEP: u8 = 5;
pub const VOLUME_LEVEL: u8 = 50;

impl AudioCommand {
    pub const ALL: [AudioCommand; 5] =
        [AudioCommand::VolumeDown, AudioCommand::VolumeUp, AudioCommand::SetVolume, AudioCommand::ToggleMute, AudioCommand::ToggleMic];

    pub fn label(self) -> &'static str {
        match self {
            AudioCommand::VolumeUp => tr("Volume +"),
            AudioCommand::VolumeDown => tr("Volume −"),
            AudioCommand::ToggleMute => tr("Mudo"),
            AudioCommand::ToggleMic => tr("Microfone"),
            AudioCommand::SetVolume => tr("Volume exato"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemCommand {
    ShowDesktop,
    TaskManager,
    Explorer,
    Calculator,
    Settings,
    Screenshot,
    Lock,
    Sleep,
}

impl SystemCommand {
    pub const ALL: [SystemCommand; 8] = [
        SystemCommand::ShowDesktop,
        SystemCommand::TaskManager,
        SystemCommand::Explorer,
        SystemCommand::Calculator,
        SystemCommand::Settings,
        SystemCommand::Screenshot,
        SystemCommand::Lock,
        SystemCommand::Sleep,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SystemCommand::ShowDesktop => tr("Área de trabalho"),
            SystemCommand::TaskManager => tr("Gerenciador de Tarefas"),
            SystemCommand::Explorer => tr("Explorador de Arquivos"),
            SystemCommand::Calculator => tr("Calculadora"),
            SystemCommand::Settings => tr("Configurações"),
            SystemCommand::Screenshot => tr("Captura de tela"),
            SystemCommand::Lock => tr("Bloquear o PC"),
            SystemCommand::Sleep => tr("Suspender o PC"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MouseAction {
    LeftClick,
    RightClick,
    MiddleClick,
    DoubleClick,
    ScrollUp,
    ScrollDown,
    /// Moves the cursor to screen coordinates.
    MoveTo { x: i32, y: i32 },
}

impl MouseAction {
    pub const PRESETS: [MouseAction; 7] = [
        MouseAction::LeftClick,
        MouseAction::RightClick,
        MouseAction::MiddleClick,
        MouseAction::DoubleClick,
        MouseAction::ScrollUp,
        MouseAction::ScrollDown,
        MouseAction::MoveTo { x: 0, y: 0 },
    ];

    pub fn label(self) -> &'static str {
        match self {
            MouseAction::LeftClick => tr("Clique"),
            MouseAction::RightClick => tr("Clique direito"),
            MouseAction::MiddleClick => tr("Clique do meio"),
            MouseAction::DoubleClick => tr("Duplo clique"),
            MouseAction::ScrollUp => tr("Rolar para cima"),
            MouseAction::ScrollDown => tr("Rolar para baixo"),
            MouseAction::MoveTo { .. } => tr("Mover o cursor"),
        }
    }

    pub fn same_kind(self, other: MouseAction) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

impl Action {
    /// Short text for a key face (e.g. the current item of a carousel).
    pub fn label(&self) -> String {
        match self {
            Action::Hotkey { keys } if keys.is_empty() => tr("Atalho").into(),
            Action::Hotkey { keys } => keys.to_uppercase(),
            Action::Media { key } => key.label().into(),
            Action::Open { target, .. } => {
                let t = target.trim_end_matches(['\\', '/']);
                t.rsplit(['\\', '/']).next().unwrap_or(tr("Abrir")).to_string()
            }
            Action::Text { .. } => tr("Texto").into(),
            Action::Spotify { command } => command.label().into(),
            Action::Brightness { level: Some(v), .. } => trf("Brilho {}%", &[&v]),
            Action::Brightness { change, .. } => trf("Brilho {}", &[&format!("{change:+}")]),
            Action::Audio { command: AudioCommand::SetVolume, amount } => trf("Volume {}%", &[&(amount.unwrap_or(VOLUME_LEVEL))]),
            Action::Audio { command, .. } => command.label().into(),
            Action::Sound { path, .. } => {
                let name = path.rsplit(['\\', '/']).next().unwrap_or(tr("Som"));
                name.rsplit_once('.').map(|(n, _)| n).unwrap_or(name).to_string()
            }
            Action::StopSounds => tr("Parar sons").into(),
            Action::System { command } => command.label().into(),
            Action::Mouse { action } => action.label().into(),
            Action::Obs { command } => command.label(),
            Action::Plugin { action, .. } => action.rsplit('.').next().unwrap_or(tr("Plugin")).to_string(),
            Action::Timer { seconds, .. } => clock(*seconds as u64),
            Action::DeckSleep => tr("Desligar tela").into(),
            Action::CloseApp { exe } if exe.trim().is_empty() => tr("Fechar").into(),
            Action::Discord { command } => command.label().into(),
            Action::PowerToys { command, .. } => command.label().into(),
            Action::CloseApp { exe } => {
                let name = exe.trim().rsplit(['\\', '/']).next().unwrap_or(exe);
                trf("Fechar {}", &[&(name.rsplit_once('.').map(|(n, _)| n).unwrap_or(name))])
            }
        }
    }
}

/// "05:00" / "1:02:03" for a number of seconds.
pub fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKey {
    PlayPause,
    Next,
    Previous,
    Stop,
    VolumeUp,
    VolumeDown,
    Mute,
}

impl MediaKey {
    pub const ALL: [MediaKey; 7] = [
        MediaKey::PlayPause,
        MediaKey::Previous,
        MediaKey::Next,
        MediaKey::Stop,
        MediaKey::VolumeDown,
        MediaKey::VolumeUp,
        MediaKey::Mute,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MediaKey::PlayPause => "Play/Pause",
            MediaKey::Next => tr("Próxima"),
            MediaKey::Previous => tr("Anterior"),
            MediaKey::Stop => tr("Parar"),
            MediaKey::VolumeUp => tr("Volume +"),
            MediaKey::VolumeDown => tr("Volume −"),
            MediaKey::Mute => tr("Mudo"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotifyCommand {
    Open,
    PlayPause,
    Previous,
    Next,
    VolumeDown,
    VolumeUp,
    Mute,
    NowPlaying,
}

impl SpotifyCommand {
    pub const ALL: [SpotifyCommand; 8] = [
        SpotifyCommand::Open,
        SpotifyCommand::PlayPause,
        SpotifyCommand::Previous,
        SpotifyCommand::Next,
        SpotifyCommand::VolumeDown,
        SpotifyCommand::VolumeUp,
        SpotifyCommand::Mute,
        SpotifyCommand::NowPlaying,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SpotifyCommand::Open => tr("Abrir"),
            SpotifyCommand::PlayPause => "Play/Pause",
            SpotifyCommand::Previous => tr("Anterior"),
            SpotifyCommand::Next => tr("Próxima"),
            SpotifyCommand::VolumeDown => tr("Volume −"),
            SpotifyCommand::VolumeUp => tr("Volume +"),
            SpotifyCommand::Mute => tr("Mudo"),
            SpotifyCommand::NowPlaying => tr("Tocando agora"),
        }
    }
}

/// One step of a multi-action.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    Run { action: Action },
    Wait { ms: u32 },
}

/// Longest wait allowed inside a multi-action (keeps a typo from freezing a macro for hours).
pub const MAX_WAIT_MS: u32 = 60_000;

/// Navigation targets (built-in Stream Deck "Navigation" actions).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum Nav {
    NextPage,
    PreviousPage,
    Page { index: usize },
    Profile { id: String },
    /// Leaves the current folder (also placed automatically on key 1 inside folders).
    Back,
    /// Shows "page / pages" on the key; a press goes to the next page.
    Indicator,
}

/// How a multi-action runs its steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MultiMode {
    /// All steps in order (Elgato "Multi Action").
    #[default]
    Sequence,
    /// One random action from the list per press.
    Random,
    /// Each press runs the next action, looping (Fifine "Action Trigger").
    Cycle,
    /// The key shows one action at a time and advances by itself every `seconds`;
    /// a press runs the action shown (Fifine "Carousel").
    Carousel { seconds: u32 },
}

impl MultiMode {
    pub fn label(self) -> &'static str {
        match self {
            MultiMode::Sequence => tr("Sequência"),
            MultiMode::Random => tr("Aleatória"),
            MultiMode::Cycle => tr("Em ciclo"),
            MultiMode::Carousel { .. } => tr("Carrossel"),
        }
    }
}
