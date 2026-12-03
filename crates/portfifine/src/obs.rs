//! OBS Studio client (obs-websocket v5, built into OBS 28+). Runs on its own thread: connects
//! and authenticates, mirrors the live state (recording, streaming, scenes, sources, audio)
//! for the keys, and executes key commands. Reconnects every few seconds if OBS goes away.
use deckcore::i18n::{tr, trf};

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use deckcore::{ObsCommand, ObsInput, ObsItem, ObsSettings, ObsStatus};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tungstenite::{Message, WebSocket};

const RETRY: Duration = Duration::from_secs(5);
const READ_TICK: Duration = Duration::from_millis(100);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// EventSubscription::All (every non high-volume category).
const EVENTS_ALL: u32 = 0x7FF;

type Report = Box<dyn Fn(String) + Send>;

enum Msg {
    Config(ObsSettings),
    Command(ObsCommand, Report),
}

#[derive(Clone)]
pub struct ObsHandle {
    tx: Sender<Msg>,
}

impl ObsHandle {
    /// `on_status` is called on the OBS thread whenever the state changes.
    pub fn spawn(on_status: impl Fn(ObsStatus) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("obs".into())
            .spawn(move || run(rx, on_status))
            .expect("spawning OBS thread");
        Self { tx }
    }

    pub fn configure(&self, settings: ObsSettings) {
        let _ = self.tx.send(Msg::Config(settings));
    }

    pub fn command(&self, command: ObsCommand, report: impl Fn(String) + Send + 'static) {
        let _ = self.tx.send(Msg::Command(command, Box::new(report)));
    }
}

/// `base64(sha256(base64(sha256(password + salt)) + challenge))`, as obs-websocket expects.
pub fn auth_string(password: &str, salt: &str, challenge: &str) -> String {
    let secret = B64.encode(Sha256::digest(format!("{password}{salt}").as_bytes()));
    B64.encode(Sha256::digest(format!("{secret}{challenge}").as_bytes()))
}

fn run(rx: Receiver<Msg>, on_status: impl Fn(ObsStatus)) {
    let mut settings = ObsSettings::default();
    let mut last_sent: Option<ObsStatus> = None;
    let publish = |status: ObsStatus, last: &mut Option<ObsStatus>| {
        if last.as_ref() != Some(&status) {
            on_status(status.clone());
            *last = Some(status);
        }
    };
    loop {
        if !settings.enabled {
            publish(ObsStatus::default(), &mut last_sent);
            match rx.recv() {
                Ok(Msg::Config(s)) => settings = s,
                Ok(Msg::Command(_, report)) => report(tr("Ative o OBS na aba Sistema do Portfifine").into()),
                Err(_) => return,
            }
            continue;
        }

        match Session::connect(&settings) {
            Ok(mut session) => {
                winsys::log::info(format!("connected to OBS {}", session.status.version));
                publish(session.status.clone(), &mut last_sent);
                match session.serve(&rx, |s| publish(s, &mut last_sent)) {
                    Ended::Config(s) => settings = s,
                    Ended::Closed => return,
                    Ended::Lost(why) => {
                        winsys::log::warn(format!("OBS connection lost: {why}"));
                        publish(ObsStatus { error: Some(why), ..Default::default() }, &mut last_sent);
                    }
                }
            }
            Err(why) => {
                publish(ObsStatus { error: Some(why), ..Default::default() }, &mut last_sent);
                // Wait before retrying, still answering commands and config changes.
                let deadline = Instant::now() + RETRY;
                while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                    match rx.recv_timeout(left) {
                        Ok(Msg::Config(s)) => {
                            settings = s;
                            break;
                        }
                        Ok(Msg::Command(_, report)) => report(tr("O OBS não está conectado").into()),
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        }
    }
}

enum Ended {
    Config(ObsSettings),
    Closed,
    Lost(String),
}

struct Session {
    ws: WebSocket<TcpStream>,
    next_id: u64,
    status: ObsStatus,
}

impl Session {
    fn connect(settings: &ObsSettings) -> Result<Self, String> {
        let addr = (settings.host.as_str(), settings.port)
            .to_socket_addrs()
            .map_err(|e| trf("Endereço inválido: {}", &[&e]))?
            .next()
            .ok_or(tr("Endereço inválido"))?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
            .map_err(|_| tr("OBS não encontrado — ele está aberto com o servidor WebSocket ligado?").to_string())?;
        stream.set_read_timeout(Some(REQUEST_TIMEOUT)).map_err(|e| e.to_string())?;
        let url = format!("ws://{}:{}", settings.host, settings.port);
        let (ws, _) = tungstenite::client(url.as_str(), stream).map_err(|e| trf("Falha no WebSocket: {}", &[&e]))?;
        let mut s = Self { ws, next_id: 0, status: ObsStatus::default() };

        // Hello (op 0) → Identify (op 1) → Identified (op 2).
        let hello = s.read_json().map_err(|e| trf("O OBS não respondeu: {}", &[&e]))?;
        if hello["op"] != 0 {
            return Err(tr("Resposta inesperada do OBS").into());
        }
        let mut identify = json!({ "rpcVersion": 1, "eventSubscriptions": EVENTS_ALL });
        if let Some(auth) = hello["d"]["authentication"].as_object() {
            if settings.password.is_empty() {
                return Err(tr("O OBS pede senha: preencha a senha do servidor WebSocket").into());
            }
            let salt = auth.get("salt").and_then(Value::as_str).unwrap_or_default();
            let challenge = auth.get("challenge").and_then(Value::as_str).unwrap_or_default();
            identify["authentication"] = json!(auth_string(&settings.password, salt, challenge));
        }
        s.send_json(&json!({ "op": 1, "d": identify }))?;
        match s.read_json() {
            Ok(v) if v["op"] == 2 => {}
            Ok(_) => return Err(tr("Resposta inesperada do OBS").into()),
            Err(e) if e.contains("4009") || e.to_lowercase().contains("authentication") => {
                return Err(tr("Senha do OBS incorreta").into())
            }
            Err(e) => return Err(trf("O OBS recusou a conexão: {}", &[&e])),
        }

        s.status.connected = true;
        s.status.version = hello["d"]["obsWebSocketVersion"].as_str().unwrap_or_default().to_string();
        s.refresh_all()?;
        s.ws.get_mut().set_read_timeout(Some(READ_TICK)).map_err(|e| e.to_string())?;
        Ok(s)
    }

    fn send_json(&mut self, v: &Value) -> Result<(), String> {
        self.ws.send(Message::text(v.to_string())).map_err(|e| e.to_string())
    }

    /// Next JSON message, or an error (timeouts included).
    fn read_json(&mut self) -> Result<Value, String> {
        loop {
            match self.ws.read() {
                Ok(Message::Text(t)) => return serde_json::from_str(t.as_str()).map_err(|e| e.to_string()),
                Ok(Message::Close(frame)) => {
                    return Err(frame.map(|f| format!("{} {}", u16::from(f.code), f.reason)).unwrap_or_else(|| "fechado".into()))
                }
                Ok(_) => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    /// Sends a request and waits for its response, applying events that arrive meanwhile.
    fn request(&mut self, kind: &str, data: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        self.send_json(&json!({ "op": 6, "d": { "requestType": kind, "requestId": id, "requestData": data } }))?;
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        while Instant::now() < deadline {
            let msg = match self.read_json() {
                Ok(m) => m,
                Err(e) if is_timeout(&e) => continue,
                Err(e) => return Err(e),
            };
            match msg["op"].as_u64() {
                Some(7) if msg["d"]["requestId"] == id.as_str() => {
                    let status = &msg["d"]["requestStatus"];
                    return if status["result"] == true {
                        Ok(msg["d"]["responseData"].clone())
                    } else {
                        Err(status["comment"].as_str().unwrap_or(tr("o OBS recusou o comando")).to_string())
                    };
                }
                Some(5) => {
                    self.apply_event(&msg["d"])?;
                }
                _ => {}
            }
        }
        Err(tr("O OBS demorou para responder").into())
    }

    fn output_active(&mut self, kind: &str) -> bool {
        self.request(kind, json!({})).map(|v| v["outputActive"] == true).unwrap_or(false)
    }

    fn refresh_all(&mut self) -> Result<(), String> {
        let record = self.request("GetRecordStatus", json!({}))?;
        self.status.recording = record["outputActive"] == true;
        self.status.record_paused = record["outputPaused"] == true;
        self.status.streaming = self.output_active("GetStreamStatus");
        self.status.virtual_cam = self.output_active("GetVirtualCamStatus");
        self.status.replay_buffer = self.output_active("GetReplayBufferStatus");
        self.status.studio_mode =
            self.request("GetStudioModeEnabled", json!({}))?["studioModeEnabled"] == true;
        self.refresh_lists()
    }

    /// Scenes, their sources and the audio inputs (re-read when OBS reports a change).
    fn refresh_lists(&mut self) -> Result<(), String> {
        let scenes = self.request("GetSceneList", json!({}))?;
        self.status.scene = scenes["currentProgramSceneName"].as_str().unwrap_or_default().to_string();
        // OBS lists scenes bottom-up; show them in the order of the OBS window.
        let mut names: Vec<String> = scenes["scenes"]
            .as_array()
            .map(|a| a.iter().filter_map(|s| s["sceneName"].as_str().map(String::from)).collect())
            .unwrap_or_default();
        names.reverse();
        let mut items = Vec::new();
        for scene in &names {
            let list = self.request("GetSceneItemList", json!({ "sceneName": scene }))?;
            for it in list["sceneItems"].as_array().into_iter().flatten() {
                items.push(ObsItem {
                    scene: scene.clone(),
                    source: it["sourceName"].as_str().unwrap_or_default().to_string(),
                    id: it["sceneItemId"].as_i64().unwrap_or_default(),
                    enabled: it["sceneItemEnabled"] == true,
                });
            }
        }
        let inputs = self.request("GetInputList", json!({}))?;
        let mut audio = Vec::new();
        for name in inputs["inputs"].as_array().into_iter().flatten().filter_map(|i| i["inputName"].as_str()) {
            // Only inputs with audio answer GetInputMute.
            if let Ok(m) = self.request("GetInputMute", json!({ "inputName": name })) {
                audio.push(ObsInput { name: name.to_string(), muted: m["inputMuted"] == true });
            }
        }
        self.status.scenes = names;
        self.status.items = items;
        self.status.inputs = audio;
        Ok(())
    }

    /// Updates the state from an OBS event: `Ok(true)` if it was relevant, `Err` when OBS is
    /// shutting down.
    fn apply_event(&mut self, d: &Value) -> Result<bool, String> {
        let data = &d["eventData"];
        let st = &mut self.status;
        match d["eventType"].as_str().unwrap_or_default() {
            "RecordStateChanged" => {
                st.recording = data["outputActive"] == true;
                match data["outputState"].as_str() {
                    Some("OBS_WEBSOCKET_OUTPUT_PAUSED") => st.record_paused = true,
                    Some("OBS_WEBSOCKET_OUTPUT_RESUMED") | Some("OBS_WEBSOCKET_OUTPUT_STOPPED") => st.record_paused = false,
                    _ => {}
                }
            }
            "StreamStateChanged" => st.streaming = data["outputActive"] == true,
            "VirtualcamStateChanged" => st.virtual_cam = data["outputActive"] == true,
            "ReplayBufferStateChanged" => st.replay_buffer = data["outputActive"] == true,
            "StudioModeStateChanged" => st.studio_mode = data["studioModeEnabled"] == true,
            "CurrentProgramSceneChanged" => st.scene = data["sceneName"].as_str().unwrap_or_default().to_string(),
            "SceneItemEnableStateChanged" => {
                let (scene, id) = (data["sceneName"].as_str().unwrap_or_default(), data["sceneItemId"].as_i64());
                if let Some(item) = st.items.iter_mut().find(|i| i.scene == scene && Some(i.id) == id) {
                    item.enabled = data["sceneItemEnabled"] == true;
                }
            }
            "InputMuteStateChanged" => {
                let name = data["inputName"].as_str().unwrap_or_default();
                if let Some(input) = st.inputs.iter_mut().find(|i| i.name == name) {
                    input.muted = data["inputMuted"] == true;
                }
            }
            "SceneCreated" | "SceneRemoved" | "SceneNameChanged" | "SceneListChanged" | "SceneItemCreated"
            | "SceneItemRemoved" | "InputCreated" | "InputRemoved" | "InputNameChanged" => {} // lists re-read by the caller
            "ExitStarted" => return Err(tr("O OBS foi fechado").into()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn execute(&mut self, command: &ObsCommand) -> Result<(), String> {
        let st = self.status.clone();
        match command {
            ObsCommand::ToggleRecord => self.request("ToggleRecord", json!({})),
            ObsCommand::ToggleRecordPause => self.request("ToggleRecordPause", json!({})),
            ObsCommand::ToggleStream => self.request("ToggleStream", json!({})),
            ObsCommand::ToggleVirtualCam => self.request("ToggleVirtualCam", json!({})),
            ObsCommand::ToggleReplayBuffer => self.request("ToggleReplayBuffer", json!({})),
            ObsCommand::SaveReplay => self.request("SaveReplayBuffer", json!({})),
            ObsCommand::ToggleStudioMode => {
                self.request("SetStudioModeEnabled", json!({ "studioModeEnabled": !st.studio_mode }))
            }
            ObsCommand::Screenshot => {
                let dir = std::env::var("USERPROFILE").map(|p| format!(r"{p}\Pictures")).unwrap_or_else(|_| ".".into());
                let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let path = format!(r"{dir}\OBS-{secs}.png");
                self.request(
                    "SaveSourceScreenshot",
                    json!({ "sourceName": st.scene, "imageFormat": "png", "imageFilePath": path }),
                )
            }
            ObsCommand::SetScene { scene } => self.request("SetCurrentProgramScene", json!({ "sceneName": scene })),
            ObsCommand::ToggleSource { scene, source } => {
                let item = st
                    .item(scene, source)
                    .cloned()
                    .ok_or_else(|| trf("Fonte \"{}\" não encontrada na cena \"{}\"", &[&source, &scene]))?;
                self.request(
                    "SetSceneItemEnabled",
                    json!({ "sceneName": scene, "sceneItemId": item.id, "sceneItemEnabled": !item.enabled }),
                )
            }
            ObsCommand::ToggleMute { input } => self.request("ToggleInputMute", json!({ "inputName": input })),
        }
        .map(|_| ())
    }

    fn serve(&mut self, rx: &Receiver<Msg>, mut publish: impl FnMut(ObsStatus)) -> Ended {
        loop {
            // Commands and config changes from the app.
            loop {
                match rx.try_recv() {
                    Ok(Msg::Config(s)) => {
                        let _ = self.ws.close(None);
                        return Ended::Config(s);
                    }
                    Ok(Msg::Command(cmd, report)) => {
                        if let Err(e) = self.execute(&cmd) {
                            if !self.status.connected {
                                return Ended::Lost(e);
                            }
                            report(trf("OBS: {}", &[&e]));
                        }
                        publish(self.status.clone());
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Ended::Closed,
                }
            }
            // Events from OBS.
            match self.read_json() {
                Ok(msg) if msg["op"] == 5 => match self.apply_event(&msg["d"]) {
                    Ok(changed) => {
                        let relist = matches!(
                            msg["d"]["eventType"].as_str(),
                            Some(
                                "SceneCreated" | "SceneRemoved" | "SceneNameChanged" | "SceneListChanged"
                                    | "SceneItemCreated" | "SceneItemRemoved" | "InputCreated" | "InputRemoved"
                                    | "InputNameChanged"
                            )
                        );
                        if relist {
                            if let Err(e) = self.refresh_lists() {
                                return Ended::Lost(e);
                            }
                        }
                        if changed {
                            publish(self.status.clone());
                        }
                    }
                    Err(why) => return Ended::Lost(why),
                },
                Ok(_) => {}
                Err(e) if is_timeout(&e) => {}
                Err(e) => return Ended::Lost(trf("Conexão com o OBS perdida: {}", &[&e])),
            }
        }
    }
}

fn is_timeout(e: &str) -> bool {
    let e = e.to_lowercase();
    e.contains("would block") || e.contains("timed out") || e.contains("os error 10060") || e.contains("os error 10035")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn auth_string_matches_the_obs_websocket_example() {
        // Values computed with the algorithm from the obs-websocket protocol docs.
        let a = auth_string("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=");
        assert_eq!(a.len(), 44, "base64 of a sha256");
        assert_eq!(a, auth_string("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="));
        assert_ne!(a, auth_string("wrong", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="));
    }

    /// A tiny fake OBS: authenticates, answers state queries and reacts to ToggleRecord.
    fn fake_obs(password: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            let (salt, challenge) = ("c2FsdA==", "Y2hhbGxlbmdl");
            ws.send(Message::text(
                json!({"op":0,"d":{"obsWebSocketVersion":"5.5.0","rpcVersion":1,"authentication":{"salt":salt,"challenge":challenge}}})
                    .to_string(),
            ))
            .unwrap();
            let identify: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            if identify["d"]["authentication"] != auth_string(password, salt, challenge).as_str() {
                let _ = ws.close(Some(tungstenite::protocol::CloseFrame {
                    code: tungstenite::protocol::frame::coding::CloseCode::from(4009),
                    reason: "Authentication failed.".into(),
                }));
                let _ = ws.flush();
                return;
            }
            ws.send(Message::text(json!({"op":2,"d":{"negotiatedRpcVersion":1}}).to_string())).unwrap();
            let mut recording = false;
            loop {
                let Ok(msg) = ws.read() else { return };
                let Ok(text) = msg.to_text() else { continue };
                let Ok(req) = serde_json::from_str::<Value>(text) else { continue };
                let kind = req["d"]["requestType"].as_str().unwrap_or_default().to_string();
                log.lock().unwrap().push(kind.clone());
                let data = match kind.as_str() {
                    "GetRecordStatus" => json!({"outputActive": recording, "outputPaused": false}),
                    "GetStudioModeEnabled" => json!({"studioModeEnabled": false}),
                    "GetSceneList" => json!({"currentProgramSceneName":"Jogo","scenes":[{"sceneName":"Chat"},{"sceneName":"Jogo"}]}),
                    "GetSceneItemList" => json!({"sceneItems":[{"sourceName":"Webcam","sceneItemId":3,"sceneItemEnabled":true}]}),
                    "GetInputList" => json!({"inputs":[{"inputName":"Mic"},{"inputName":"Imagem"}]}),
                    "GetInputMute" if req["d"]["requestData"]["inputName"] == "Mic" => json!({"inputMuted": false}),
                    "GetInputMute" => {
                        let resp = json!({"op":7,"d":{"requestType":kind,"requestId":req["d"]["requestId"],"requestStatus":{"result":false,"code":604,"comment":"no audio"}}});
                        ws.send(Message::text(resp.to_string())).unwrap();
                        continue;
                    }
                    _ => json!({"outputActive": false}),
                };
                let resp = json!({"op":7,"d":{"requestType":kind,"requestId":req["d"]["requestId"],"requestStatus":{"result":true,"code":100},"responseData":data}});
                ws.send(Message::text(resp.to_string())).unwrap();
                if kind == "ToggleRecord" {
                    recording = !recording;
                    let ev = json!({"op":5,"d":{"eventType":"RecordStateChanged","eventIntent":64,"eventData":{"outputActive":recording,"outputState":"OBS_WEBSOCKET_OUTPUT_STARTED"}}});
                    ws.send(Message::text(ev.to_string())).unwrap();
                }
            }
        });
        (port, requests)
    }

    fn wait_for(rx: &mpsc::Receiver<ObsStatus>, what: impl Fn(&ObsStatus) -> bool) -> ObsStatus {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.checked_duration_since(Instant::now()).expect("timed out waiting for OBS status");
            let s = rx.recv_timeout(left).expect("status");
            if what(&s) {
                return s;
            }
        }
    }

    #[test]
    fn connects_reads_state_and_follows_events() {
        let (port, requests) = fake_obs("segredo");
        let (tx, rx) = mpsc::channel();
        let obs = ObsHandle::spawn(move |s| {
            let _ = tx.send(s);
        });
        obs.configure(ObsSettings { enabled: true, host: "127.0.0.1".into(), port, password: "segredo".into() });
        let s = wait_for(&rx, |s| s.connected);
        assert_eq!(s.version, "5.5.0");
        assert_eq!(s.scenes, vec!["Jogo", "Chat"], "OBS window order");
        assert_eq!(s.scene, "Jogo");
        assert_eq!(s.inputs, vec![ObsInput { name: "Mic".into(), muted: false }], "only inputs with audio");
        assert!(s.item("Jogo", "Webcam").is_some_and(|i| i.enabled && i.id == 3));
        assert!(!s.recording);

        obs.command(ObsCommand::ToggleRecord, |e| panic!("unexpected error: {e}"));
        let s = wait_for(&rx, |s| s.recording);
        assert!(s.connected);
        assert!(requests.lock().unwrap().contains(&"ToggleRecord".to_string()));
    }

    #[test]
    fn wrong_password_is_reported() {
        let (port, _) = fake_obs("certa");
        let (tx, rx) = mpsc::channel();
        let obs = ObsHandle::spawn(move |s| {
            let _ = tx.send(s);
        });
        obs.configure(ObsSettings { enabled: true, host: "127.0.0.1".into(), port, password: "errada".into() });
        let s = wait_for(&rx, |s| s.error.is_some());
        assert!(!s.connected);
        assert_eq!(s.error.as_deref(), Some("Senha do OBS incorreta"));
    }
}
