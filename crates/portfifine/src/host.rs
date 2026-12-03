//! Plugin host compatible with the Elgato Stream Deck / Mirabox StreamDock SDK.
//!
//! A local WebSocket server (127.0.0.1, random port). Each enabled plugin runs as its own
//! process started with `-port -pluginUUID -registerEvent -info`; it registers with
//! `{"event":"registerPlugin","uuid":…}`. Settings pages (Property Inspectors) connect the same
//! way with `registerPropertyInspector`. The host translates between plugin messages and the
//! engine: key presses and visibility go to plugins, titles/images/settings come back.

use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use deckcore::ipc::Event;
use deckcore::{Edit, Input, PluginInfo, PluginKey, PluginKind, PluginUpdate};
use serde_json::{json, Value};
use tungstenite::{Message, WebSocket};

use crate::hub::Hub;
use crate::plugins;

const DEVICE_ID: &str = "portfifine-d6";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const READ_TICK: Duration = Duration::from_millis(40);
const SUPERVISE_EVERY: Duration = Duration::from_secs(2);
/// A plugin that keeps crashing is left stopped after this many restarts in 5 minutes.
const MAX_RESTARTS: u32 = 3;

/// Outgoing text messages for one WebSocket connection.
type Outbox = Sender<String>;

#[derive(Default)]
struct State {
    plugins: Vec<PluginInfo>,
    disabled: Vec<String>,
    children: HashMap<String, Child>,
    /// Connected plugins by plugin UUID.
    conns: HashMap<String, Outbox>,
    /// Connected settings pages by key context: (plugin UUID, outbox).
    inspectors: HashMap<String, (String, Outbox)>,
    /// Plugin keys on screen, by context.
    visible: HashMap<String, PluginKey>,
    /// Settings pages that connected before their key reached the screen (the editor opens the
    /// page the moment an action is dropped, a moment before the engine reports the key).
    waiting: HashMap<String, Outbox>,
    /// Keys whose settings page was already run in the background this session.
    primed: std::collections::HashSet<String>,
    global: HashMap<String, Value>,
    restarts: HashMap<String, (u32, Instant)>,
    /// Last list sent to the editor: supervise runs every tick, the editor only needs changes.
    published: Option<Vec<PluginInfo>>,
}

pub struct Host {
    port: u16,
    state: Mutex<State>,
    inputs: Sender<Input>,
    hub: Arc<Hub>,
}

impl Host {
    pub fn start(inputs: Sender<Input>, hub: Arc<Hub>) -> std::io::Result<Arc<Self>> {
        Self::start_with(inputs, hub, true)
    }

    /// `scan = false` starts an empty host (tests must not launch the real plugins).
    fn start_with(inputs: Sender<Input>, hub: Arc<Hub>, scan: bool) -> std::io::Result<Arc<Self>> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let host = Arc::new(Self {
            port: listener.local_addr()?.port(),
            state: Mutex::new(State { global: load_globals(), ..Default::default() }),
            inputs,
            hub,
        });
        {
            let host = host.clone();
            thread::Builder::new().name("plugin-host".into()).spawn(move || {
                for stream in listener.incoming().flatten() {
                    let host = host.clone();
                    let _ = thread::Builder::new().name("plugin-conn".into()).spawn(move || host.connection(stream));
                }
            })?;
        }
        {
            let host = host.clone();
            thread::Builder::new().name("plugin-supervisor".into()).spawn(move || loop {
                thread::sleep(SUPERVISE_EVERY);
                host.supervise();
            })?;
        }
        if scan {
            host.reload();
        }
        winsys::log::info(format!("plugin host listening on 127.0.0.1:{}", host.port));
        Ok(host)
    }

    // ---------- registry & processes ----------

    /// Re-reads installed plugins and starts/stops processes to match.
    pub fn reload(&self) {
        let mut found = plugins::scan();
        {
            let mut st = self.state.lock().unwrap();
            for p in &mut found {
                p.enabled = !st.disabled.contains(&p.uuid);
            }
            st.plugins = found;
        }
        self.supervise();
    }

    pub fn set_disabled(&self, disabled: Vec<String>) {
        {
            let mut st = self.state.lock().unwrap();
            st.disabled = disabled;
            let disabled = st.disabled.clone();
            for p in &mut st.plugins {
                p.enabled = !disabled.contains(&p.uuid);
            }
        }
        self.supervise();
    }

    /// Starts enabled plugins that are not running, stops disabled ones, publishes the list.
    fn supervise(&self) {
        let mut st = self.state.lock().unwrap();
        // Reap exited processes.
        let exited: Vec<String> = st
            .children
            .iter_mut()
            .filter_map(|(id, c)| matches!(c.try_wait(), Ok(Some(_))).then(|| id.clone()))
            .collect();
        for id in &exited {
            st.children.remove(id);
            st.conns.remove(id);
            winsys::log::warn(format!("plugin {id} exited"));
        }
        let plugins = st.plugins.clone();
        for p in &plugins {
            let running = st.children.contains_key(&p.uuid);
            if !p.enabled {
                if let Some(mut c) = st.children.remove(&p.uuid) {
                    let _ = c.kill();
                    st.conns.remove(&p.uuid);
                    winsys::log::info(format!("plugin {} stopped (disabled)", p.uuid));
                }
                continue;
            }
            if running || p.kind == PluginKind::Unsupported {
                continue;
            }
            let (count, since) = st.restarts.get(&p.uuid).copied().unwrap_or((0, Instant::now()));
            let count = if since.elapsed() > Duration::from_secs(300) { 0 } else { count };
            if count >= MAX_RESTARTS {
                continue;
            }
            match self.launch(p) {
                Ok(child) => {
                    st.children.insert(p.uuid.clone(), child);
                    st.restarts.insert(p.uuid.clone(), (count + 1, if count == 0 { Instant::now() } else { since }));
                }
                Err(e) => winsys::log::warn(format!("plugin {} failed to start: {e}", p.uuid)),
            }
        }
        // Status text for the editor.
        let snapshot: Vec<PluginInfo> = st
            .plugins
            .iter()
            .map(|p| {
                let mut p = p.clone();
                p.status = if !p.enabled {
                    "Desativado".into()
                } else if p.kind == PluginKind::Unsupported {
                    "Não suportado (sem programa para Windows neste plugin)".into()
                } else if p.kind == PluginKind::Node && plugins::node_exe().is_none() {
                    "Precisa do Node.js instalado".into()
                } else if st.conns.contains_key(&p.uuid) {
                    "Rodando".into()
                } else if st.children.contains_key(&p.uuid) {
                    "Iniciando…".into()
                } else if st.restarts.get(&p.uuid).is_some_and(|(n, _)| *n >= MAX_RESTARTS) {
                    "Parou várias vezes — desative e ative para tentar de novo".into()
                } else {
                    "Parado".into()
                };
                p
            })
            .collect();
        if st.published.as_ref() == Some(&snapshot) {
            return;
        }
        st.published = Some(snapshot.clone());
        drop(st);
        self.hub.send(Event::Plugins { plugins: snapshot, port: self.port });
    }

    fn launch(&self, p: &PluginInfo) -> std::io::Result<Child> {
        let (program, lead) = plugins::command(p).ok_or_else(|| std::io::Error::other("no runnable code"))?;
        let info = json!({
            "application": {"font": "Segoe UI", "language": deckcore::i18n::current().code(), "platform": "windows", "platformVersion": "10.0", "version": "6.5.0"},
            "plugin": {"uuid": p.uuid, "version": p.version},
            "devicePixelRatio": 1,
            "colors": {
                "buttonPressedBackgroundColor": "#303030FF", "buttonPressedBorderColor": "#646464FF",
                "buttonPressedTextColor": "#969696FF", "disabledColor": "#007AFF59", "highlightColor": "#007AFFFF",
                "mouseDownColor": "#2EA8FFFF"
            },
            "devices": [{"id": DEVICE_ID, "name": "AmpliGame D6", "size": {"columns": 5, "rows": 3}, "type": 0}],
        });
        winsys::log::info(format!("starting plugin {} ({})", p.uuid, program.display()));
        Command::new(&program)
            .args(lead)
            .args(["-port", &self.port.to_string(), "-pluginUUID", &p.uuid, "-registerEvent", "registerPlugin", "-info", &info.to_string()])
            .current_dir(Path::new(&p.dir))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
    }

    /// Stops every plugin process (on quit).
    pub fn shutdown(&self) {
        let mut st = self.state.lock().unwrap();
        for (_, mut c) in st.children.drain() {
            let _ = c.kill();
        }
    }

    /// Stops a plugin and deletes it if Portfifine installed it.
    pub fn uninstall(&self, uuid: &str) {
        let dir = {
            let mut st = self.state.lock().unwrap();
            if let Some(mut c) = st.children.remove(uuid) {
                let _ = c.kill();
            }
            st.conns.remove(uuid);
            st.plugins.iter().find(|p| p.uuid == uuid).map(|p| PathBuf::from(&p.dir)).filter(|d| crate::plugins::is_own(d))
        };
        if let Some(dir) = dir {
            thread::sleep(Duration::from_millis(300)); // let the process release its files
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => winsys::log::info(format!("plugin {uuid} uninstalled")),
                Err(e) => self.hub.send(Event::Log { message: deckcore::i18n::trf("Não foi possível remover o plugin: {}", &[&e]) }),
            }
        }
        self.reload();
    }

    // ---------- engine → plugins ----------

    /// Sends willAppear / willDisappear / didReceiveSettings from the visible-key diff.
    pub fn set_visible(self: &Arc<Self>, keys: Vec<PluginKey>) {
        let mut st = self.state.lock().unwrap();
        let new: HashMap<String, PluginKey> = keys.into_iter().map(|k| (k.context.clone(), k)).collect();
        // Keys that never had their settings page run: StreamDock always loads that page, and
        // most plugins only draw their own screen once it has saved its defaults.
        let unprimed: Vec<PluginKey> = new
            .values()
            .filter(|k| !st.visible.contains_key(&k.context) && empty_settings(&k.settings) && !st.primed.contains(&k.context))
            .cloned()
            .collect();
        for key in unprimed {
            let host = self.clone();
            let _ = thread::Builder::new().name("plugin-prime".into()).spawn(move || host.prime_settings(key));
        }
        let mut sends: Vec<(String, String)> = Vec::new();
        for (ctx, old) in &st.visible {
            if !new.contains_key(ctx) {
                sends.push((old.plugin.clone(), key_event("willDisappear", old)));
            }
        }
        for (ctx, key) in &new {
            match st.visible.get(ctx) {
                None => {
                    sends.push((key.plugin.clone(), key_event("willAppear", key)));
                    sends.push((key.plugin.clone(), title_event(key)));
                }
                Some(old) if old.settings != key.settings => {
                    sends.push((key.plugin.clone(), key_event("didReceiveSettings", key)));
                    if let Some((_, pi)) = st.inspectors.get(ctx) {
                        let _ = pi.send(key_event("didReceiveSettings", key));
                    }
                }
                _ => {}
            }
        }
        st.visible = new;
        // Pages that were waiting for their key.
        let ready: Vec<String> = st.waiting.keys().filter(|c| st.visible.contains_key(*c)).cloned().collect();
        for ctx in ready {
            if let (Some(tx), Some(key)) = (st.waiting.remove(&ctx), st.visible.get(&ctx).cloned()) {
                let _ = tx.send(key_event("didReceiveSettings", &key));
                sends.push((key.plugin.clone(), key_event("propertyInspectorDidAppear", &key)));
                st.inspectors.insert(ctx, (key.plugin.clone(), tx));
            }
        }
        for (plugin, msg) in sends {
            if let Some(tx) = st.conns.get(&plugin) {
                let _ = tx.send(msg);
            }
        }
    }

    /// Runs the key's settings page hidden for a few seconds so it saves its default settings
    /// (unless the editor opened it already).
    fn prime_settings(&self, key: PluginKey) {
        thread::sleep(Duration::from_secs(2));
        let (page, version) = {
            let mut st = self.state.lock().unwrap();
            let open = st.inspectors.contains_key(&key.context) || st.waiting.contains_key(&key.context);
            let still_empty = st.visible.get(&key.context).is_some_and(|k| empty_settings(&k.settings));
            if open || !still_empty || !st.primed.insert(key.context.clone()) {
                return;
            }
            let plugin = st.plugins.iter().find(|p| p.uuid == key.plugin);
            let page = plugin.and_then(|p| p.actions.iter().find(|a| a.uuid == key.action)).and_then(|a| a.inspector.clone());
            (page, plugin.map(|p| p.version.clone()).unwrap_or_default())
        };
        let (Some(page), Some(exe)) = (page, winsys::sibling_exe("portfifine-inspector.exe")) else { return };
        let info = json!({
            "application": {"font": "Segoe UI", "language": deckcore::i18n::current().code(), "platform": "windows", "platformVersion": "10.0", "version": "6.5.0"},
            "plugin": {"uuid": key.plugin, "version": version},
            "devicePixelRatio": 1,
            "devices": [{"id": DEVICE_ID, "name": "AmpliGame D6", "size": {"columns": 5, "rows": 3}, "type": 0}],
        });
        let action_info = json!({
            "action": key.action, "context": key.context, "device": DEVICE_ID,
            "payload": {"settings": {}, "coordinates": {"column": key.column, "row": key.row}}
        });
        winsys::log::info(format!("loading the settings page of {} in the background for its defaults", key.action));
        let child = Command::new(exe)
            .args(["--hidden", "--html", &page, "--port", &self.port.to_string(), "--context", &key.context])
            .args(["--info", &info.to_string(), "--action-info", &action_info.to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        if let Ok(mut child) = child {
            thread::sleep(Duration::from_secs(8));
            let _ = child.kill();
        }
    }

    pub fn press(&self, key: &PluginKey, down: bool) {
        let st = self.state.lock().unwrap();
        match st.conns.get(&key.plugin) {
            Some(tx) => {
                let _ = tx.send(key_event(if down { "keyDown" } else { "keyUp" }, key));
            }
            None if down => {
                let name = st.plugins.iter().find(|p| p.uuid == key.plugin).map(|p| p.name.clone()).unwrap_or(key.plugin.clone());
                drop(st);
                self.hub.send(Event::Log { message: deckcore::i18n::trf("O plugin \"{}\" não está rodando", &[&name]) });
            }
            None => {}
        }
    }

    // ---------- connections ----------

    fn connection(self: Arc<Self>, stream: TcpStream) {
        let _ = stream.set_nodelay(true);
        let Ok(mut ws) = tungstenite::accept(stream) else { return };
        let _ = ws.get_mut().set_read_timeout(Some(Duration::from_secs(10)));
        // Some plugins send messages (e.g. logMessage) before registering: skip a few of those.
        let mut hello = Value::Null;
        for _ in 0..32 {
            match read_json(&mut ws) {
                Ok(v) if matches!(v["event"].as_str(), Some("registerPlugin" | "registerPropertyInspector")) => {
                    hello = v;
                    break;
                }
                Ok(v) if v["event"] == "logMessage" => {
                    winsys::log::info(format!("[plugin] {}", v["payload"]["message"].as_str().unwrap_or_default()))
                }
                Ok(_) => {}
                Err(why) => {
                    winsys::log::warn(format!("plugin connection dropped before registering: {why}"));
                    return;
                }
            }
        }
        let uuid = hello["uuid"].as_str().unwrap_or_default().to_string();
        let (tx, rx) = mpsc::channel::<String>();
        let role = match hello["event"].as_str() {
            Some("registerPlugin") => Role::Plugin(uuid.clone()),
            Some("registerPropertyInspector") => Role::Inspector(uuid.clone()),
            _ => {
                winsys::log::warn(format!("plugin connection sent an unknown first message: {}", clip(&hello.to_string())));
                return;
            }
        };
        let _ = ws.get_mut().set_read_timeout(Some(READ_TICK));
        self.on_register(&role, tx);
        self.serve(&mut ws, &role, rx);
        self.on_close(&role);
    }

    fn on_register(&self, role: &Role, tx: Outbox) {
        let mut st = self.state.lock().unwrap();
        match role {
            Role::Plugin(uuid) => {
                winsys::log::info(format!("plugin {uuid} registered"));
                let _ = tx.send(
                    json!({"event": "deviceDidConnect", "device": DEVICE_ID,
                           "deviceInfo": {"name": "AmpliGame D6", "type": 0, "size": {"columns": 5, "rows": 3}}})
                    .to_string(),
                );
                for key in st.visible.values().filter(|k| &k.plugin == uuid) {
                    let _ = tx.send(key_event("willAppear", key));
                    let _ = tx.send(title_event(key));
                }
                st.conns.insert(uuid.clone(), tx);
            }
            Role::Inspector(context) => {
                let Some(key) = st.visible.get(context).cloned() else {
                    st.waiting.insert(context.clone(), tx);
                    return;
                };
                if let Some(plugin) = st.conns.get(&key.plugin) {
                    let _ = plugin.send(key_event("propertyInspectorDidAppear", &key));
                }
                // Many pages stay hidden until they get the settings (StreamDock sends them).
                let _ = tx.send(key_event("didReceiveSettings", &key));
                st.inspectors.insert(context.clone(), (key.plugin.clone(), tx));
            }
        }
        drop(st);
        if matches!(role, Role::Plugin(_)) {
            self.supervise();
        }
    }

    fn on_close(&self, role: &Role) {
        let mut st = self.state.lock().unwrap();
        match role {
            Role::Plugin(uuid) => {
                st.conns.remove(uuid);
            }
            Role::Inspector(context) => {
                st.waiting.remove(context);
                st.inspectors.remove(context);
                if let Some(key) = st.visible.get(context) {
                    if let Some(plugin) = st.conns.get(&key.plugin) {
                        let _ = plugin.send(key_event("propertyInspectorDidDisappear", key));
                    }
                }
            }
        }
    }

    fn serve(&self, ws: &mut WebSocket<TcpStream>, role: &Role, rx: Receiver<String>) {
        // PORTFIFINE_PLUGIN_TRACE=1 logs every message (for diagnosing a plugin).
        let trace = std::env::var_os("PORTFIFINE_PLUGIN_TRACE").is_some();
        let who = match role {
            Role::Plugin(u) => u.clone(),
            Role::Inspector(c) => format!("pi:{c}"),
        };
        loop {
            match ws.read() {
                Ok(Message::Text(t)) => {
                    if trace {
                        winsys::log::info(format!("[trace {who} >] {}", clip(t.as_str())));
                    }
                    if let Some(msg) = parse(t.as_bytes()) {
                        self.handle(role, &msg);
                    }
                }
                Ok(Message::Binary(b)) => {
                    if let Some(msg) = parse(&b) {
                        self.handle(role, &msg);
                    }
                }
                Ok(Message::Close(_)) => return,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => return,
            }
            while let Ok(out) = rx.try_recv() {
                if trace {
                    winsys::log::info(format!("[trace {who} <] {}", clip(&out)));
                }
                if ws.send(Message::text(out)).is_err() {
                    return;
                }
            }
        }
    }

    /// One message from a plugin or a settings page.
    fn handle(&self, role: &Role, msg: &Value) {
        let event = msg["event"].as_str().unwrap_or_default();
        let context = msg["context"].as_str().unwrap_or_default().to_string();
        let payload = &msg["payload"];
        let plugin_of_role = match role {
            Role::Plugin(uuid) => uuid.clone(),
            Role::Inspector(ctx) => self.state.lock().unwrap().inspectors.get(ctx).map(|(p, _)| p.clone()).unwrap_or_default(),
        };
        match event {
            "setTitle" => {
                let title = payload["title"].as_str().map(String::from);
                self.engine(Input::Plugin(PluginUpdate::Title { context, title }));
            }
            "setImage" => {
                let dir = self.plugin_dir(&plugin_of_role);
                let image = payload["image"].as_str().and_then(|s| decode_image(s, dir.as_deref())).map(Into::into);
                self.engine(Input::Plugin(PluginUpdate::Image { context, image }));
            }
            "setState" => {
                let state = payload["state"].as_u64().unwrap_or(0) as u8;
                self.engine(Input::Plugin(PluginUpdate::State { context, state }));
            }
            "showOk" => self.engine(Input::Plugin(PluginUpdate::Feedback { context, ok: true })),
            "showAlert" => self.engine(Input::Plugin(PluginUpdate::Feedback { context, ok: false })),
            "setSettings" => {
                let settings = if payload.is_object() { payload.to_string() } else { "{}".into() };
                self.engine(Input::Edit(Edit::SetPluginSettings { context, settings }));
            }
            "getSettings" => {
                let st = self.state.lock().unwrap();
                if let Some(key) = st.visible.get(&context) {
                    let reply = key_event("didReceiveSettings", key);
                    match role {
                        Role::Plugin(uuid) => st.conns.get(uuid).map(|t| t.send(reply)),
                        Role::Inspector(ctx) => st.inspectors.get(ctx).map(|(_, t)| t.send(reply)),
                    };
                }
            }
            "setGlobalSettings" => {
                let mut st = self.state.lock().unwrap();
                st.global.insert(plugin_of_role.clone(), payload.clone());
                save_globals(&st.global);
                let note = json!({"event": "didReceiveGlobalSettings", "payload": {"settings": payload}}).to_string();
                match role {
                    // A page changed it: tell the plugin. The plugin changed it: tell its pages.
                    Role::Inspector(_) => {
                        if let Some(t) = st.conns.get(&plugin_of_role) {
                            let _ = t.send(note);
                        }
                    }
                    Role::Plugin(_) => {
                        for (p, t) in st.inspectors.values() {
                            if *p == plugin_of_role {
                                let _ = t.send(note.clone());
                            }
                        }
                    }
                }
            }
            "getGlobalSettings" => {
                let st = self.state.lock().unwrap();
                let settings = st.global.get(&plugin_of_role).cloned().unwrap_or_else(|| json!({}));
                let reply = json!({"event": "didReceiveGlobalSettings", "payload": {"settings": settings}}).to_string();
                match role {
                    Role::Plugin(uuid) => st.conns.get(uuid).map(|t| t.send(reply)),
                    Role::Inspector(ctx) => st.inspectors.get(ctx).map(|(_, t)| t.send(reply)),
                };
            }
            "sendToPropertyInspector" => {
                let st = self.state.lock().unwrap();
                if let Some((_, t)) = st.inspectors.get(&context) {
                    let _ = t.send(
                        json!({"action": msg["action"], "event": "sendToPropertyInspector", "context": context, "payload": payload})
                            .to_string(),
                    );
                }
            }
            "sendToPlugin" => {
                let st = self.state.lock().unwrap();
                if let Some(t) = st.conns.get(&plugin_of_role) {
                    let _ = t.send(
                        json!({"action": msg["action"], "event": "sendToPlugin", "context": context, "payload": payload}).to_string(),
                    );
                }
            }
            "openUrl" => {
                if let Some(url) = payload["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://")) {
                    let _ = Command::new("explorer").arg(url).spawn();
                }
            }
            "logMessage" => winsys::log::info(format!("[{plugin_of_role}] {}", payload["message"].as_str().unwrap_or_default())),
            _ => {} // switchToProfile, setFeedback (dials) … not applicable to the D6
        }
    }

    fn engine(&self, input: Input) {
        let _ = self.inputs.send(input);
    }

    fn plugin_dir(&self, uuid: &str) -> Option<PathBuf> {
        self.state.lock().unwrap().plugins.iter().find(|p| p.uuid == uuid).map(|p| PathBuf::from(&p.dir))
    }
}

enum Role {
    Plugin(String),
    /// A settings page, identified by the key context it edits.
    Inspector(String),
}

/// JSON from a text or binary frame; some plugins send binary frames or a trailing NUL.
fn parse(bytes: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(bytes);
    serde_json::from_str(text.trim_matches(|c: char| c == ' ' || c.is_whitespace())).ok()
}

fn clip(s: &str) -> String {
    s.chars().take(300).collect()
}

fn read_json(ws: &mut WebSocket<TcpStream>) -> Result<Value, String> {
    loop {
        let bytes: Vec<u8> = match ws.read().map_err(|e| e.to_string())? {
            Message::Text(t) => t.as_bytes().to_vec(),
            Message::Binary(b) => b.to_vec(),
            Message::Close(c) => return Err(format!("closed ({c:?})")),
            _ => continue,
        };
        return parse(&bytes).ok_or_else(|| format!("not JSON: {}", clip(&String::from_utf8_lossy(&bytes))));
    }
}

/// `{}` (or nothing): a key whose settings page never ran.
fn empty_settings(settings: &str) -> bool {
    matches!(serde_json::from_str::<Value>(settings), Ok(Value::Object(m)) if m.is_empty()) || settings.trim().is_empty()
}

/// `titleParametersDidChange` with the default title style: some plugins only draw their key
/// once they get it (e.g. Calendar), and StreamDock sends it right after `willAppear`.
fn title_event(key: &PluginKey) -> String {
    let settings: Value = serde_json::from_str(&key.settings).unwrap_or_else(|_| json!({}));
    json!({
        "action": key.action,
        "event": "titleParametersDidChange",
        "context": key.context,
        "device": DEVICE_ID,
        "payload": {
            "settings": settings,
            "coordinates": {"column": key.column, "row": key.row},
            "state": key.state,
            "title": "",
            "titleParameters": {
                "fontFamily": "",
                "fontSize": 12,
                "fontStyle": "Regular",
                "fontUnderline": false,
                "showTitle": true,
                "titleAlignment": "middle",
                "titleColor": "#ffffff"
            }
        }
    })
    .to_string()
}

/// keyDown / keyUp / willAppear / didReceiveSettings … for one key.
fn key_event(event: &str, key: &PluginKey) -> String {
    let settings: Value = serde_json::from_str(&key.settings).unwrap_or_else(|_| json!({}));
    json!({
        "action": key.action,
        "event": event,
        "context": key.context,
        "device": DEVICE_ID,
        "payload": {
            "settings": settings,
            "coordinates": {"column": key.column, "row": key.row},
            "state": key.state,
            "isInMultiAction": false,
            "controller": "Keypad"
        }
    })
    .to_string()
}

/// `setImage` payloads: data URIs (base64 or plain SVG), raw SVG, or a file path in the plugin.
pub fn decode_image(image: &str, plugin_dir: Option<&Path>) -> Option<Vec<u8>> {
    let image = image.trim();
    if image.is_empty() {
        return None;
    }
    if let Some(rest) = image.strip_prefix("data:") {
        let (meta, data) = rest.split_once(',')?;
        return if meta.ends_with(";base64") {
            B64.decode(data.trim()).ok()
        } else {
            Some(percent_decode(data).into_bytes())
        };
    }
    if image.starts_with("<svg") || image.starts_with("<?xml") {
        return Some(image.as_bytes().to_vec());
    }
    let path = plugin_dir.map(|d| d.join(image)).unwrap_or_else(|| PathBuf::from(image));
    ["", ".png", ".svg", ".jpg"]
        .iter()
        .map(|ext| PathBuf::from(format!("{}{ext}", path.display())))
        .find(|p| p.is_file())
        .and_then(|p| std::fs::read(p).ok())
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn globals_path() -> Option<PathBuf> {
    winsys::app_dir().map(|d| d.join("plugin-settings.json"))
}

fn load_globals() -> HashMap<String, Value> {
    globals_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_globals(global: &HashMap<String, Value>) {
    if let (Some(path), Ok(text)) = (globals_path(), serde_json::to_string_pretty(global)) {
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> PluginKey {
        PluginKey {
            plugin: "com.x".into(),
            action: "com.x.a".into(),
            context: "ctx".into(),
            settings: r#"{"v":3}"#.into(),
            column: 2,
            row: 1,
            state: 0,
        }
    }

    #[test]
    fn key_events_follow_the_sdk_shape() {
        let v: Value = serde_json::from_str(&key_event("keyDown", &key())).unwrap();
        assert_eq!(v["event"], "keyDown");
        assert_eq!(v["context"], "ctx");
        assert_eq!(v["payload"]["settings"]["v"], 3);
        assert_eq!(v["payload"]["coordinates"]["column"], 2);
        assert_eq!(v["payload"]["controller"], "Keypad");
    }

    #[test]
    fn decodes_set_image_payloads() {
        assert_eq!(decode_image("data:image/png;base64,AQID", None), Some(vec![1, 2, 3]));
        let svg = decode_image("data:image/svg+xml;charset=utf8,%3Csvg%3E%3C/svg%3E", None).unwrap();
        assert_eq!(String::from_utf8(svg).unwrap(), "<svg></svg>");
        assert!(decode_image("<svg xmlns='x'/>", None).is_some());
        assert_eq!(decode_image("", None), None);
    }

    /// Full round trip with a fake plugin: register, receive willAppear and keyDown,
    /// send setTitle/setSettings back.
    #[test]
    fn talks_to_a_plugin_over_websocket() {
        let (in_tx, in_rx) = mpsc::channel();
        let host = Host::start_with(in_tx, Hub::new(), false).unwrap();
        host.set_visible(vec![key()]);

        let (mut ws, _) = tungstenite::client(
            format!("ws://127.0.0.1:{}", host.port).as_str(),
            TcpStream::connect(("127.0.0.1", host.port)).unwrap(),
        )
        .unwrap();
        ws.send(Message::text(json!({"event": "logMessage", "payload": {"message": "OnOpen"}}).to_string())).unwrap();
        ws.send(Message::binary(json!({"event": "registerPlugin", "uuid": "com.x"}).to_string().into_bytes())).unwrap();
        let next = |ws: &mut WebSocket<TcpStream>| -> Value { serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap() };
        assert_eq!(next(&mut ws)["event"], "deviceDidConnect");
        assert_eq!(next(&mut ws)["event"], "willAppear");
        // Then the default title style, which some plugins wait for before drawing.
        assert_eq!(next(&mut ws)["event"], "titleParametersDidChange");

        // Wait until the host has the connection, then press the key.
        let deadline = Instant::now() + Duration::from_secs(3);
        while !host.state.lock().unwrap().conns.contains_key("com.x") && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        host.press(&key(), true);
        let down = next(&mut ws);
        assert_eq!((down["event"].as_str(), down["context"].as_str()), (Some("keyDown"), Some("ctx")));

        ws.send(Message::text(json!({"event": "setTitle", "context": "ctx", "payload": {"title": "50%"}}).to_string())).unwrap();
        ws.send(Message::text(json!({"event": "setSettings", "context": "ctx", "payload": {"v": 4}}).to_string())).unwrap();
        let first = in_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(first, Input::Plugin(PluginUpdate::Title { ref title, .. }) if title.as_deref() == Some("50%")));
        let second = in_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(second, Input::Edit(Edit::SetPluginSettings { ref settings, .. }) if settings == r#"{"v":4}"#));

        // Settings changed by the engine come back to the plugin as didReceiveSettings.
        let mut changed = key();
        changed.settings = r#"{"v":4}"#.into();
        host.set_visible(vec![changed]);
        assert_eq!(next(&mut ws)["event"], "didReceiveSettings");
    }
    /// Runs the real installed plugins and shows what one of them sends for a key:
    /// `PLUGIN_PROBE=<plugin uuid>;<action uuid> cargo test -p portfifine probe_real_plugin -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn probe_real_plugin() {
        let spec = std::env::var("PLUGIN_PROBE").expect("PLUGIN_PROBE=<plugin>;<action>");
        let (plugin, action) = spec.split_once(';').expect("plugin;action");
        let (in_tx, in_rx) = mpsc::channel();
        let host = Host::start_with(in_tx, Hub::new(), true).unwrap();
        let probe = PluginKey {
            plugin: plugin.into(),
            action: action.into(),
            context: "probe-ctx".into(),
            settings: std::env::var("PLUGIN_SETTINGS").unwrap_or_else(|_| "{}".into()),
            column: 0,
            row: 0,
            state: 0,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !host.state.lock().unwrap().conns.contains_key(plugin) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(100));
        }
        println!("connected: {}", host.state.lock().unwrap().conns.contains_key(plugin));
        host.set_visible(vec![probe.clone()]);
        let mut images = 0;
        let end = Instant::now() + Duration::from_secs(12);
        while Instant::now() < end {
            match in_rx.recv_timeout(Duration::from_millis(500)) {
                Ok(Input::Plugin(PluginUpdate::Image { image, .. })) => {
                    images += 1;
                    if images <= 3 {
                        let bytes = image.as_ref().map(|b| b.len()).unwrap_or(0);
                        println!("setImage #{images}: {bytes} bytes");
                        if let Some(b) = image {
                            let _ = std::fs::write(std::env::temp_dir().join(format!("probe-{images}.png")), &b[..]);
                        }
                    }
                }
                Ok(other) => println!("{other:?}"),
                Err(_) => {}
            }
        }
        println!("setImage total: {images}");
        host.press(&probe, true);
        host.press(&probe, false);
        thread::sleep(Duration::from_secs(std::env::var("PLUGIN_AFTER").ok().and_then(|v| v.parse().ok()).unwrap_or(3)));
        while let Ok(m) = in_rx.try_recv() {
            if !matches!(m, Input::Plugin(PluginUpdate::Image { .. })) {
                println!("after press: {m:?}");
            }
        }
        host.shutdown();
    }
}
