//! Messages between the background core (`portfifine.exe`) and the editor
//! (`portfifine-editor.exe`): newline-delimited JSON over a localhost TCP socket.
//!
//! The core listens on 127.0.0.1 on a random port and writes the port plus a random token to
//! `%APPDATA%\Portfifine\ipc.json`. The editor must present the token in its first message,
//! so only processes that can read the user's profile folder can drive the deck.

use std::io::{self, BufRead, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::engine::{Edit, Snapshot};

/// Editor → core.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Hello {
        token: String,
        #[serde(default)]
        headless: bool,
    },
    Edit { edit: Edit },
    /// Discord credentials and authorization: handled by the core's Discord client, never saved
    /// in the library.
    Discord { request: crate::discord::DiscordRequest },
}

/// Core → editor.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Snapshot { snapshot: Box<Snapshot> },
    Connected {
        serial: Option<String>,
        /// Serial numbers of every connected deck.
        #[serde(default)]
        devices: Vec<String>,
        /// Firmware version reported by the deck (e.g. `V3.D6.1.009`).
        #[serde(default)]
        firmware: Option<String>,
        /// Hardware model in use (e.g. `AmpliGame D6 (rev. 1)`).
        #[serde(default)]
        model: Option<String>,
        /// The deck in use has a side RGB strip Portfifine can drive.
        #[serde(default)]
        side_rgb: bool,
    },
    /// The deck is not available; `fifine` = the fifine Control Deck app is holding it.
    Disconnected {
        #[serde(default)]
        fifine: bool,
        /// USB product ids of decks that look like a D6 but that this version doesn't know.
        #[serde(default)]
        unknown: Vec<u16>,
        /// Windows is taking unusually long to list USB devices (a stuck device); the search
        /// is still going on.
        #[serde(default)]
        slow: bool,
    },
    Key { index: usize, down: bool },
    /// Whether the fifine Control Deck app is running (it drives the same deck at the same time).
    Fifine { running: bool },
    /// OBS connection and live state (scenes, sources and audio inputs for the editor).
    Obs { status: crate::obs::ObsStatus },
    /// Discord connection and voice state.
    Discord { status: crate::discord::DiscordStatus },
    /// Installed plugins with their status, and the port settings pages connect to.
    Plugins { plugins: Vec<crate::plugin::PluginInfo>, port: u16 },
    Log { message: String },
    /// Bring the editor window to the front (the user asked to open it again).
    Focus,
    /// The core is exiting; the editor should close too.
    Shutdown,
}

/// Where the core is listening (contents of `ipc.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
}

pub fn parse_endpoint(text: &str) -> Result<Endpoint, serde_json::Error> {
    serde_json::from_str(text)
}

pub fn write_message<T: Serialize>(w: &mut impl Write, msg: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(msg).map_err(io::Error::other)?;
    line.push(b'\n');
    w.write_all(&line)?;
    w.flush()
}

/// Reads one message; `Ok(None)` when the other side closed the connection.
pub fn read_message<T: DeserializeOwned>(r: &mut impl BufRead) -> io::Result<Option<T>> {
    let mut line = String::new();
    if r.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    serde_json::from_str(&line).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;
    use crate::model::{KeySlot, Library};
    use crate::action::Action;

    #[test]
    fn messages_round_trip_over_a_stream() {
        let (engine, _) = Engine::new(Library::default());
        let mut buf = Vec::new();
        write_message(&mut buf, &Request::Hello { token: "abc".into(), headless: false }).unwrap();
        write_message(
            &mut buf,
            &Request::Edit {
                edit: Edit::SetKey { key: 3, slot: Some(KeySlot::with_action("x", Action::Text { text: "oi".into(), enter: false })) },
            },
        )
        .unwrap();
        write_message(&mut buf, &Event::Snapshot { snapshot: Box::new(engine.snapshot()) }).unwrap();

        let mut r = io::BufReader::new(&buf[..]);
        assert!(matches!(read_message::<Request>(&mut r).unwrap(), Some(Request::Hello { token, .. }) if token == "abc"));
        assert!(matches!(
            read_message::<Request>(&mut r).unwrap(),
            Some(Request::Edit { edit: Edit::SetKey { key: 3, .. } })
        ));
        match read_message::<Event>(&mut r).unwrap() {
            Some(Event::Snapshot { snapshot }) => assert_eq!(snapshot.faces.len(), crate::KEY_COUNT),
            other => panic!("unexpected {other:?}"),
        }
        assert!(read_message::<Event>(&mut r).unwrap().is_none());
    }
}
