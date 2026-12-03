//! OBS Studio (obs-websocket v5) types: the commands a key can send, the live state the keys
//! show, and the connection settings. The client itself lives in the app.
use crate::i18n::tr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ObsCommand {
    ToggleRecord,
    ToggleRecordPause,
    ToggleStream,
    ToggleVirtualCam,
    ToggleReplayBuffer,
    SaveReplay,
    ToggleStudioMode,
    /// Saves a PNG of the program output to the Pictures folder.
    Screenshot,
    SetScene { scene: String },
    ToggleSource { scene: String, source: String },
    ToggleMute { input: String },
}

impl ObsCommand {
    /// Commands that need no extra choice, in catalog order.
    pub const SIMPLE: [ObsCommand; 8] = [
        ObsCommand::ToggleRecord,
        ObsCommand::ToggleRecordPause,
        ObsCommand::ToggleStream,
        ObsCommand::ToggleVirtualCam,
        ObsCommand::ToggleReplayBuffer,
        ObsCommand::SaveReplay,
        ObsCommand::ToggleStudioMode,
        ObsCommand::Screenshot,
    ];

    pub fn label(&self) -> String {
        match self {
            ObsCommand::ToggleRecord => tr("Gravar").into(),
            ObsCommand::ToggleRecordPause => tr("Pausar gravação").into(),
            ObsCommand::ToggleStream => tr("Transmitir").into(),
            ObsCommand::ToggleVirtualCam => tr("Câmera virtual").into(),
            ObsCommand::ToggleReplayBuffer => tr("Replay buffer").into(),
            ObsCommand::SaveReplay => tr("Salvar replay").into(),
            ObsCommand::ToggleStudioMode => tr("Modo estúdio").into(),
            ObsCommand::Screenshot => tr("Captura do OBS").into(),
            ObsCommand::SetScene { scene } if scene.is_empty() => tr("Cena").into(),
            ObsCommand::SetScene { scene } => scene.clone(),
            ObsCommand::ToggleSource { source, .. } if source.is_empty() => tr("Fonte").into(),
            ObsCommand::ToggleSource { source, .. } => source.clone(),
            ObsCommand::ToggleMute { input } if input.is_empty() => tr("Áudio").into(),
            ObsCommand::ToggleMute { input } => input.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// The obs-websocket password (Tools → WebSocket Server Settings in OBS).
    #[serde(default)]
    pub password: String,
}

fn default_host() -> String {
    "localhost".into()
}

fn default_port() -> u16 {
    4455
}

impl Default for ObsSettings {
    fn default() -> Self {
        Self { enabled: false, host: default_host(), port: default_port(), password: String::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObsItem {
    pub scene: String,
    pub source: String,
    pub id: i64,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObsInput {
    pub name: String,
    pub muted: bool,
}

/// Everything the keys and the editor need to know about OBS.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ObsStatus {
    pub connected: bool,
    /// OBS version when connected.
    pub version: String,
    /// Why it is not connected (shown in the editor).
    pub error: Option<String>,
    pub recording: bool,
    pub record_paused: bool,
    pub streaming: bool,
    pub virtual_cam: bool,
    pub replay_buffer: bool,
    pub studio_mode: bool,
    pub scene: String,
    pub scenes: Vec<String>,
    pub items: Vec<ObsItem>,
    /// Inputs that have audio (can be muted).
    pub inputs: Vec<ObsInput>,
}

impl ObsStatus {
    pub fn item(&self, scene: &str, source: &str) -> Option<&ObsItem> {
        self.items.iter().find(|i| i.scene == scene && i.source == source)
    }

    pub fn input(&self, name: &str) -> Option<&ObsInput> {
        self.inputs.iter().find(|i| i.name == name)
    }
}
