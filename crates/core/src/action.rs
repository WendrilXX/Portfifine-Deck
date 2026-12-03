//! Leaf actions — the things a key can *do*. Executing them is platform work done by the app;
//! this module only describes them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// Keyboard shortcut such as `ctrl+shift+m`.
    Hotkey { keys: String },
    Media { key: MediaKey },
    /// File, folder, program or URL.
    Open { target: String },
    /// Types the text into the focused window.
    Text { text: String },
    Spotify { command: SpotifyCommand },
    /// Changes the deck brightness by `change` percentage points (handled by the engine).
    Brightness { change: i8 },
    /// Windows speaker volume and microphone.
    Audio { command: AudioCommand },
    /// Plays a sound file (wav, mp3, ogg, flac) at `volume` percent.
    Sound { path: String, #[serde(default = "full_volume")] volume: u8 },
    /// Stops every sound started by `Sound`.
    StopSounds,
    /// Common Windows commands.
    System { command: SystemCommand },
    Mouse { action: MouseAction },
    /// OBS Studio through obs-websocket.
    Obs { command: crate::obs::ObsCommand },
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
pub enum AudioCommand {
    VolumeUp,
    VolumeDown,
    ToggleMute,
    ToggleMic,
}

impl AudioCommand {
    pub const ALL: [AudioCommand; 4] =
        [AudioCommand::VolumeDown, AudioCommand::VolumeUp, AudioCommand::ToggleMute, AudioCommand::ToggleMic];

    pub fn label(self) -> &'static str {
        match self {
            AudioCommand::VolumeUp => "Volume +",
            AudioCommand::VolumeDown => "Volume −",
            AudioCommand::ToggleMute => "Mudo",
            AudioCommand::ToggleMic => "Microfone",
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
            SystemCommand::ShowDesktop => "Área de trabalho",
            SystemCommand::TaskManager => "Gerenciador de Tarefas",
            SystemCommand::Explorer => "Explorador de Arquivos",
            SystemCommand::Calculator => "Calculadora",
            SystemCommand::Settings => "Configurações",
            SystemCommand::Screenshot => "Captura de tela",
            SystemCommand::Lock => "Bloquear o PC",
            SystemCommand::Sleep => "Suspender o PC",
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
            MouseAction::LeftClick => "Clique",
            MouseAction::RightClick => "Clique direito",
            MouseAction::MiddleClick => "Clique do meio",
            MouseAction::DoubleClick => "Duplo clique",
            MouseAction::ScrollUp => "Rolar para cima",
            MouseAction::ScrollDown => "Rolar para baixo",
            MouseAction::MoveTo { .. } => "Mover o cursor",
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
            Action::Hotkey { keys } if keys.is_empty() => "Atalho".into(),
            Action::Hotkey { keys } => keys.to_uppercase(),
            Action::Media { key } => key.label().into(),
            Action::Open { target } => {
                let t = target.trim_end_matches(['\\', '/']);
                t.rsplit(['\\', '/']).next().unwrap_or("Abrir").to_string()
            }
            Action::Text { .. } => "Texto".into(),
            Action::Spotify { command } => command.label().into(),
            Action::Brightness { change } => format!("Brilho {change:+}"),
            Action::Audio { command } => command.label().into(),
            Action::Sound { path, .. } => {
                let name = path.rsplit(['\\', '/']).next().unwrap_or("Som");
                name.rsplit_once('.').map(|(n, _)| n).unwrap_or(name).to_string()
            }
            Action::StopSounds => "Parar sons".into(),
            Action::System { command } => command.label().into(),
            Action::Mouse { action } => action.label().into(),
            Action::Obs { command } => command.label(),
            Action::Plugin { action, .. } => action.rsplit('.').next().unwrap_or("Plugin").to_string(),
        }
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
            MediaKey::Next => "Próxima",
            MediaKey::Previous => "Anterior",
            MediaKey::Stop => "Parar",
            MediaKey::VolumeUp => "Volume +",
            MediaKey::VolumeDown => "Volume −",
            MediaKey::Mute => "Mudo",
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
            SpotifyCommand::Open => "Abrir",
            SpotifyCommand::PlayPause => "Play/Pause",
            SpotifyCommand::Previous => "Anterior",
            SpotifyCommand::Next => "Próxima",
            SpotifyCommand::VolumeDown => "Volume −",
            SpotifyCommand::VolumeUp => "Volume +",
            SpotifyCommand::Mute => "Mudo",
            SpotifyCommand::NowPlaying => "Tocando agora",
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
            MultiMode::Sequence => "Sequência",
            MultiMode::Random => "Aleatória",
            MultiMode::Cycle => "Em ciclo",
            MultiMode::Carousel { .. } => "Carrossel",
        }
    }
}
