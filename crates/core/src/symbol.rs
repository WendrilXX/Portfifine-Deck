//! The default picture of built-in keys: a line icon in the colour of its family (system blue,
//! audio green, OBS red…), shared by the physical deck and the editor's preview.
//!
//! Names are the editor's line icons (`crates/editor/assets/icons/<name>.svg`).

use crate::action::{Action, AudioCommand, MediaKey, MouseAction, MultiMode, Nav, SpotifyCommand, SystemCommand};
use crate::model::Behavior;
use crate::obs::ObsCommand;

/// Icon colours by family.
pub mod tint {
    pub const SYSTEM: u32 = 0x6f9dff;
    pub const AUDIO: u32 = 0x3ecf8e;
    pub const MEDIA: u32 = 0x5fd4c4;
    pub const OBS: u32 = 0xff6b6b;
    pub const DECK: u32 = 0xf2c14e;
    pub const INPUT: u32 = 0xe6e8ee;
    pub const MOUSE: u32 = 0xb59cff;
    pub const TIME: u32 = 0xf2a33a;
    pub const FLOW: u32 = 0xb59cff;
    pub const CLOSE: u32 = 0xff7a7a;
    pub const DISCORD: u32 = 0x8c9eff;
}

/// Every icon name `symbol` can return (each must exist as an SVG).
pub const NAMES: &[&str] = &[
    "keyboard", "open", "type", "sun", "sun-dim", "monitor", "activity", "folder", "calculator", "settings",
    "screenshot", "lock", "moon", "volume", "volume-low", "volume-x", "mic", "speaker", "stop", "timer", "power",
    "play", "skip-next", "skip-prev", "music", "record", "pause", "broadcast", "video", "replay", "layers",
    "clapper", "eye", "scroll", "cursor", "mouse", "shuffle", "repeat", "carousel", "list", "toggle",
    "arrow-left", "arrow-right", "headphones", "phone", "phone-off",
];

/// Line icon and colour for an action.
pub fn action_symbol(action: &Action) -> Option<(&'static str, u32)> {
    use tint::*;
    Some(match action {
        Action::Hotkey { .. } => ("keyboard", INPUT),
        Action::Text { .. } => ("type", INPUT),
        Action::Open { .. } => ("open", SYSTEM),
        Action::CloseApp { .. } => ("power", CLOSE),
        Action::Brightness { change, level } => (if level.is_some() || *change >= 0 { "sun" } else { "sun-dim" }, DECK),
        Action::DeckSleep => ("moon", DECK),
        Action::Timer { .. } => ("timer", TIME),
        Action::System { command } => (
            match command {
                SystemCommand::ShowDesktop => "monitor",
                SystemCommand::TaskManager => "activity",
                SystemCommand::Explorer => "folder",
                SystemCommand::Calculator => "calculator",
                SystemCommand::Settings => "settings",
                SystemCommand::Screenshot => "screenshot",
                SystemCommand::Lock => "lock",
                SystemCommand::Sleep => "moon",
            },
            SYSTEM,
        ),
        Action::Audio { command, .. } => (
            match command {
                AudioCommand::VolumeUp | AudioCommand::SetVolume => "volume",
                AudioCommand::VolumeDown => "volume-low",
                AudioCommand::ToggleMute => "volume-x",
                AudioCommand::ToggleMic => "mic",
            },
            AUDIO,
        ),
        Action::Sound { .. } => ("speaker", AUDIO),
        Action::StopSounds => ("stop", AUDIO),
        Action::Media { key } => (
            match key {
                MediaKey::PlayPause => "play",
                MediaKey::Next => "skip-next",
                MediaKey::Previous => "skip-prev",
                MediaKey::Stop => "stop",
                MediaKey::VolumeUp => "volume",
                MediaKey::VolumeDown => "volume-low",
                MediaKey::Mute => "volume-x",
            },
            MEDIA,
        ),
        Action::Spotify { command } => (
            match command {
                SpotifyCommand::Open | SpotifyCommand::NowPlaying => "music",
                SpotifyCommand::PlayPause => "play",
                SpotifyCommand::Previous => "skip-prev",
                SpotifyCommand::Next => "skip-next",
                SpotifyCommand::VolumeDown => "volume-low",
                SpotifyCommand::VolumeUp => "volume",
                SpotifyCommand::Mute => "volume-x",
            },
            AUDIO,
        ),
        Action::Obs { command } => (
            match command {
                ObsCommand::ToggleRecord => "record",
                ObsCommand::ToggleRecordPause => "pause",
                ObsCommand::ToggleStream => "broadcast",
                ObsCommand::ToggleVirtualCam => "video",
                ObsCommand::ToggleReplayBuffer | ObsCommand::SaveReplay => "replay",
                ObsCommand::ToggleStudioMode => "layers",
                ObsCommand::Screenshot => "screenshot",
                ObsCommand::SetScene { .. } => "clapper",
                ObsCommand::ToggleSource { .. } => "eye",
                ObsCommand::ToggleMute { .. } => "volume-x",
            },
            OBS,
        ),
        Action::Mouse { action } => (
            match action {
                MouseAction::ScrollUp | MouseAction::ScrollDown => "scroll",
                MouseAction::MoveTo { .. } => "cursor",
                _ => "mouse",
            },
            MOUSE,
        ),
        Action::Discord { command } => (
            match command {
                crate::discord::DiscordCommand::ToggleMute => "mic",
                crate::discord::DiscordCommand::ToggleDeafen => "headphones",
                crate::discord::DiscordCommand::LeaveVoice => "phone-off",
                crate::discord::DiscordCommand::JoinVoice { .. } => "phone",
            },
            DISCORD,
        ),
        Action::Herdr { .. } => ("activity", SYSTEM),
        Action::AiUsage { .. } => ("zap", SYSTEM),
        Action::Plugin { .. } => return None,
    })
}

/// Line icon and colour for what a key does, or `None` when it draws something else
/// (plugins, folders and page navigation have their own pictures).
pub fn symbol(behavior: &Behavior) -> Option<(&'static str, u32)> {
    match behavior {
        Behavior::Action { action } => action_symbol(action),
        Behavior::Multi { mode: MultiMode::Random, .. } => Some(("shuffle", tint::FLOW)),
        Behavior::Multi { mode: MultiMode::Cycle, .. } => Some(("repeat", tint::FLOW)),
        Behavior::Multi { mode: MultiMode::Carousel { .. }, .. } => Some(("carousel", tint::FLOW)),
        Behavior::Multi { .. } => Some(("list", tint::FLOW)),
        Behavior::Toggle { .. } => Some(("toggle", tint::FLOW)),
        Behavior::Folder { .. } | Behavior::Navigate { .. } => None,
    }
}

/// Icon for navigation keys (Back, next/previous page, profile), so they match the rest.
pub fn nav_symbol(nav: &Nav) -> Option<(&'static str, u32)> {
    match nav {
        Nav::Back | Nav::PreviousPage => Some(("arrow-left", tint::INPUT)),
        Nav::NextPage => Some(("arrow-right", tint::INPUT)),
        Nav::Profile { .. } => Some(("layers", tint::INPUT)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_returned_name_is_listed() {
        let actions = [
            Action::Hotkey { keys: "ctrl+c".into() },
            Action::Text { text: String::new(), enter: false },
            Action::Open { target: String::new(), args: String::new() },
            Action::CloseApp { exe: String::new() },
            Action::Brightness { change: -10, level: None },
            Action::Brightness { change: 10, level: None },
            Action::DeckSleep,
            Action::Timer { seconds: 60, sound: None },
            Action::Sound { path: String::new(), volume: 100 },
            Action::StopSounds,
            Action::Discord { command: crate::discord::DiscordCommand::ToggleMute },
            Action::Discord { command: crate::discord::DiscordCommand::ToggleDeafen },
            Action::Discord { command: crate::discord::DiscordCommand::LeaveVoice },
            Action::Discord { command: crate::discord::DiscordCommand::JoinVoice { channel: String::new() } },
        ];
        let mut names: Vec<&str> = actions.iter().filter_map(|a| action_symbol(a).map(|s| s.0)).collect();
        names.extend(SystemCommand::ALL.iter().filter_map(|c| action_symbol(&Action::System { command: *c }).map(|s| s.0)));
        names.extend(MediaKey::ALL.iter().filter_map(|k| action_symbol(&Action::Media { key: *k }).map(|s| s.0)));
        names.extend(SpotifyCommand::ALL.iter().filter_map(|c| action_symbol(&Action::Spotify { command: *c }).map(|s| s.0)));
        for c in [AudioCommand::VolumeUp, AudioCommand::VolumeDown, AudioCommand::ToggleMute, AudioCommand::ToggleMic, AudioCommand::SetVolume] {
            names.push(action_symbol(&Action::Audio { command: c, amount: None }).unwrap().0);
        }
        for n in &names {
            assert!(NAMES.contains(n), "{n} missing from NAMES");
        }
        assert_eq!(symbol(&Behavior::Navigate { nav: Nav::NextPage }), None);
        assert_eq!(nav_symbol(&Nav::NextPage).unwrap().0, "arrow-right");
    }
}
