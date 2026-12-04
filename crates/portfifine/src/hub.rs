//! Connection point between the background core and the editor process.
//!
//! Listens on 127.0.0.1 (random port), publishes `{port, token}` in `ipc.json`, accepts one
//! editor at a time, replays the latest state to it, and forwards its edits to the engine.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufReader, BufWriter};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::process::Command;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use deckcore::ipc::{read_message, write_message, Endpoint, Event, Request};
use deckcore::{Input, Snapshot};

pub const EDITOR_EXE: &str = "portfifine-editor.exe";
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct State {
    /// Writer half of the connected editor, tagged with a connection number.
    client: Option<(u64, BufWriter<TcpStream>)>,
    next_id: u64,
    snapshot: Option<Snapshot>,
    link: Option<Event>,
    fifine: Option<Event>,
    obs: Option<Event>,
    discord: Option<Event>,
    plugins: Option<Event>,
}

pub struct Hub {
    state: Mutex<State>,
    token: String,
    /// Takes the editor's Discord requests (credentials never go through the engine).
    discord: Mutex<Option<crate::discord::DiscordHandle>>,
}

impl Hub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(State::default()), token: random_token(), discord: Mutex::new(None) })
    }

    pub fn set_discord(&self, handle: crate::discord::DiscordHandle) {
        *self.discord.lock().unwrap() = Some(handle);
    }

    /// Sends an event to the editor (if one is connected) and remembers the latest state.
    pub fn send(&self, event: Event) {
        let mut st = self.state.lock().unwrap();
        match &event {
            Event::Snapshot { snapshot } => st.snapshot = Some((**snapshot).clone()),
            Event::Connected { .. } | Event::Disconnected { .. } => st.link = Some(event.clone()),
            Event::Fifine { .. } => st.fifine = Some(event.clone()),
            Event::Obs { .. } => st.obs = Some(event.clone()),
            Event::Discord { .. } => st.discord = Some(event.clone()),
            Event::Plugins { .. } => st.plugins = Some(event.clone()),
            _ => {}
        }
        if let Some((_, w)) = st.client.as_mut() {
            if write_message(w, &event).is_err() {
                st.client = None;
            }
        }
    }

    pub fn editor_connected(&self) -> bool {
        self.state.lock().unwrap().client.is_some()
    }

    /// Focuses the open editor, or starts it.
    pub fn open_editor(&self) {
        if self.editor_connected() {
            self.send(Event::Focus);
            return;
        }
        match winsys::sibling_exe(EDITOR_EXE) {
            Some(exe) if exe.exists() => {
                if let Err(e) = Command::new(&exe).spawn() {
                    winsys::log::warn(format!("could not start editor: {e}"));
                }
            }
            _ => winsys::log::warn(format!("{EDITOR_EXE} not found next to the core")),
        }
    }

    /// Starts listening and writes `ipc.json`. Edits from the editor go to `inputs`.
    pub fn serve(self: &Arc<Self>, inputs: Sender<Input>) -> std::io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let endpoint = Endpoint { port: listener.local_addr()?.port(), token: self.token.clone() };
        write_endpoint(&endpoint)?;

        let hub = self.clone();
        thread::Builder::new().name("ipc".into()).spawn(move || {
            for stream in listener.incoming().flatten() {
                let (hub, inputs) = (hub.clone(), inputs.clone());
                let _ = thread::Builder::new().name("ipc-client".into()).spawn(move || hub.client(stream, inputs));
            }
        })?;
        Ok(())
    }

    fn client(&self, stream: TcpStream, inputs: Sender<Input>) {
        let _ = stream.set_nodelay(true);
        let Ok(read_half) = stream.try_clone() else { return };
        // Timeouts are per handle on Windows: set them on the handle that reads.
        let _ = read_half.set_read_timeout(Some(HELLO_TIMEOUT));
        let mut reader = BufReader::new(read_half);
        match read_message::<Request>(&mut reader) {
            Ok(Some(Request::Hello { token })) if token == self.token => {}
            _ => {
                winsys::log::warn("rejected an IPC connection without the right token");
                return;
            }
        }
        let _ = reader.get_ref().set_read_timeout(None);
        winsys::log::info("editor connected");

        // Register as the active editor (replacing any previous one) and replay the state.
        let id = {
            let mut st = self.state.lock().unwrap();
            st.next_id += 1;
            let id = st.next_id;
            let mut writer = BufWriter::new(stream);
            let mut replay: Vec<Event> = Vec::new();
            if let Some(s) = &st.snapshot {
                replay.push(Event::Snapshot { snapshot: Box::new(s.clone()) });
            }
            if let Some(link) = &st.link {
                replay.push(link.clone());
            }
            if let Some(plugins) = &st.plugins {
                replay.push(plugins.clone());
            }
            if let Some(obs) = &st.obs {
                replay.push(obs.clone());
            }
            if let Some(discord) = &st.discord {
                replay.push(discord.clone());
            }
            if let Some(fifine) = &st.fifine {
                replay.push(fifine.clone());
            }
            if replay.iter().any(|e| write_message(&mut writer, e).is_err()) {
                return;
            }
            st.client = Some((id, writer));
            id
        };

        while let Ok(Some(request)) = read_message::<Request>(&mut reader) {
            match request {
                Request::Edit { edit } => {
                    if inputs.send(Input::Edit(edit)).is_err() {
                        break;
                    }
                }
                Request::Discord { request } => {
                    if let Some(d) = self.discord.lock().unwrap().as_ref() {
                        d.request(request);
                    }
                }
                Request::Hello { .. } => {}
            }
        }

        let mut st = self.state.lock().unwrap();
        if st.client.as_ref().is_some_and(|(cid, _)| *cid == id) {
            st.client = None;
            winsys::log::info("editor disconnected");
        }
    }
}

fn write_endpoint(endpoint: &Endpoint) -> std::io::Result<()> {
    let dir = winsys::app_dir().ok_or_else(|| std::io::Error::other("APPDATA not set"))?;
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("ipc.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(endpoint)?)?;
    std::fs::rename(tmp, dir.join("ipc.json"))
}

/// 128 random bits from the OS-seeded hasher keys (no extra crate needed).
fn random_token() -> String {
    let part = || {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        h.write_u32(std::process::id());
        h.finish()
    };
    format!("{:016x}{:016x}", part(), part())
}
