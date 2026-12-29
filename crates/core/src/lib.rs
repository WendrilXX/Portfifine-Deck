//! Platform-independent core of Portfifine: the data model (`library.json`) and the
//! [`Engine`] state machine. See `docs/ARCHITECTURE.md`.

pub mod action;
pub mod discord;
pub mod engine;
pub mod hotkey;
pub mod i18n;
pub mod ipc;
pub mod layout;
pub mod model;
pub mod obs;
pub mod plugin;
pub mod symbol;

pub use action::{Action, AiProvider, AudioCommand, HerdrScope, MediaKey, MouseAction, MultiMode, Nav, SpotifyCommand, Step, SystemCommand};
pub use discord::{DiscordChannel, DiscordCommand, DiscordRequest, DiscordState, DiscordStatus};
pub use engine::{AiUsageState, AudioState, Background, Edit, Engine, FaceIcon, HerdrState, Input, KeyFace, Location, NowPlaying, Output, Snapshot, HOLD_MS};
pub use model::{Appearance, Behavior, KeySlot, Library, Page, Profile, TitlePos};
pub use obs::{ObsCommand, ObsInput, ObsItem, ObsSettings, ObsStatus};
pub use plugin::{PluginActionInfo, PluginInfo, PluginKey, PluginKind, PluginUpdate};

/// Keys on the fifine AmpliGame D6 (3 rows × 5 columns).
pub const KEY_COUNT: usize = 15;
pub const COLS: usize = 5;
pub const ROWS: usize = 3;
