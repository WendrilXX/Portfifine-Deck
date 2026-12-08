//! Discord voice control through Discord's local command channel (RPC), shared by the core,
//! which talks to Discord, and the editor, which shows the state and takes the credentials.
//! See the Discord section of `docs/ARCHITECTURE.md`.

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// What a Discord key does.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DiscordCommand {
    ToggleMute,
    ToggleDeafen,
    /// Leaves the voice channel you are in.
    LeaveVoice,
    /// Joins a voice channel by id (Discord: right click → Copy Channel ID, with developer mode on).
    JoinVoice { channel: String },
}

impl DiscordCommand {
    pub const SIMPLE: [DiscordCommand; 3] = [DiscordCommand::ToggleMute, DiscordCommand::ToggleDeafen, DiscordCommand::LeaveVoice];

    pub fn label(&self) -> &'static str {
        match self {
            DiscordCommand::ToggleMute => tr("Mutar no Discord"),
            DiscordCommand::ToggleDeafen => tr("Ensurdecer no Discord"),
            DiscordCommand::LeaveVoice => tr("Sair do canal de voz"),
            DiscordCommand::JoinVoice { .. } => tr("Entrar no canal de voz"),
        }
    }
}

/// Where the connection to Discord stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscordState {
    /// No Client ID / Client Secret saved yet.
    #[default]
    NotConfigured,
    /// Discord is not running (no command channel).
    Closed,
    /// Discord runs as administrator, so Windows won't let a normal program reach it.
    Elevated,
    Connecting,
    /// Connected, but Portfifine was never authorized (or the authorization was revoked).
    NeedsAuthorization,
    /// Discord is showing its "Authorize" window.
    WaitingForApproval,
    Ready,
}

/// A voice channel.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct DiscordChannel {
    pub id: String,
    pub name: String,
    /// Server (guild) name.
    #[serde(default)]
    pub server: String,
}

/// Live state for the editor and the keys.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct DiscordStatus {
    pub state: DiscordState,
    /// The saved Client ID (not secret), to fill the field in the editor.
    #[serde(default)]
    pub client_id: String,
    /// Name of the Discord account Portfifine is authorized on.
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub deaf: bool,
    /// Last problem (wrong secret, authorization refused…), shown in the editor.
    #[serde(default)]
    pub error: Option<String>,
    /// Voice channels of every server, for picking one in the editor.
    #[serde(default)]
    pub channels: Vec<DiscordChannel>,
    /// The voice channel you are in.
    #[serde(default)]
    pub voice: Option<DiscordChannel>,
}

impl DiscordStatus {
    pub fn ready(&self) -> bool {
        self.state == DiscordState::Ready
    }

    pub fn channel(&self, id: &str) -> Option<&DiscordChannel> {
        self.channels.iter().find(|c| c.id == id)
    }

    /// Whether you are in this voice channel now.
    pub fn in_channel(&self, id: &str) -> bool {
        self.voice.as_ref().is_some_and(|v| v.id == id)
    }
}

/// Editor → core requests that must not go through the engine: the secret never reaches
/// `library.json` or the logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DiscordRequest {
    /// Saves the app's credentials (encrypted) and connects.
    SetCredentials { client_id: String, client_secret: String },
    /// Asks Discord to show its "Authorize" window.
    Authorize,
    /// Forgets credentials and authorization.
    Forget,
    /// Reads the list of voice channels again.
    RefreshChannels,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_round_trip_as_json() {
        for c in [DiscordCommand::ToggleMute, DiscordCommand::JoinVoice { channel: "123".into() }] {
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(serde_json::from_str::<DiscordCommand>(&json).unwrap(), c, "{json}");
        }
        let r = DiscordRequest::SetCredentials { client_id: "1".into(), client_secret: "s".into() };
        assert_eq!(serde_json::from_str::<DiscordRequest>(&serde_json::to_string(&r).unwrap()).unwrap(), r);
    }
}
