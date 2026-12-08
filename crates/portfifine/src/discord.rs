//! Discord voice control through Discord's local command channel (RPC, the named pipe
//! `discord-ipc-N`), the same channel the Stream Deck plugin uses. See the Discord section of
//! `docs/ARCHITECTURE.md`.
//!
//! One thread owns the connection:
//! 1. Connects to the pipe and does the handshake.
//! 2. Signs in with the saved refresh token, or asks Discord to show its "Authorize" window.
//! 3. Follows the voice settings (mute / deafen), so keys show the live state.
//! 4. Reconnects when Discord restarts.
//!
//! Credentials (the user's own Discord application) and the refresh token are stored encrypted
//! for the Windows user (DPAPI) in `%APPDATA%\Portfifine\discord.dat`, never in the library and
//! never in logs.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use deckcore::discord::{DiscordChannel, DiscordCommand, DiscordRequest, DiscordState, DiscordStatus};
use deckcore::i18n::{tr, trf};
use serde_json::{json, Value};

const SCOPES: [&str; 3] = ["rpc", "rpc.voice.read", "rpc.voice.write"];
const TOKEN_URL: &str = "https://discord.com/api/oauth2/token";
/// Must be listed under OAuth2 → Redirects in the user's Discord application.
pub const REDIRECT_URI: &str = "http://localhost";
const RETRY: Duration = Duration::from_secs(3);
/// After a failure that may pass by itself (no internet, server hiccup).
const RETRY_LATER: Duration = Duration::from_secs(15);
const REPLY_WAIT: Duration = Duration::from_secs(10);
/// How long Discord's "Authorize" window may stay open.
const APPROVAL_WAIT: Duration = Duration::from_secs(180);
const IDLE: Duration = Duration::from_millis(30);

type Report = Box<dyn Fn(String) + Send>;

enum Msg {
    Request(DiscordRequest),
    Command(DiscordCommand, Report),
}

#[derive(Clone)]
pub struct DiscordHandle {
    tx: Sender<Msg>,
}

impl DiscordHandle {
    /// Starts the client thread. `on_status` receives every change of the connection or voice state.
    pub fn spawn(on_status: impl Fn(DiscordStatus) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("discord".into())
            .spawn(move || Client::new(rx, Box::new(on_status)).run())
            .expect("spawning discord thread");
        Self { tx }
    }

    pub fn request(&self, request: DiscordRequest) {
        let _ = self.tx.send(Msg::Request(request));
    }

    pub fn command(&self, command: DiscordCommand, report: impl Fn(String) + Send + 'static) {
        let _ = self.tx.send(Msg::Command(command, Box::new(report)));
    }
}

// ---------- protocol (pure, tested) ----------

mod proto {
    use serde_json::{json, Value};

    pub const HANDSHAKE: u32 = 0;
    pub const FRAME: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const PING: u32 = 3;
    pub const PONG: u32 = 4;

    /// One frame: opcode and length (little-endian u32) followed by the JSON body.
    pub fn encode(op: u32, body: &Value) -> Vec<u8> {
        let json = serde_json::to_vec(body).unwrap_or_default();
        let mut out = Vec::with_capacity(8 + json.len());
        out.extend_from_slice(&op.to_le_bytes());
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(&json);
        out
    }

    /// Collects bytes from the pipe and hands out whole frames.
    #[derive(Default)]
    pub struct Frames {
        buf: Vec<u8>,
    }

    impl Frames {
        pub fn push(&mut self, bytes: &[u8]) {
            self.buf.extend_from_slice(bytes);
        }

        pub fn next(&mut self) -> Option<(u32, Value)> {
            if self.buf.len() < 8 {
                return None;
            }
            let op = u32::from_le_bytes(self.buf[0..4].try_into().unwrap());
            let len = u32::from_le_bytes(self.buf[4..8].try_into().unwrap()) as usize;
            if self.buf.len() < 8 + len {
                return None;
            }
            let body = serde_json::from_slice(&self.buf[8..8 + len]).unwrap_or(Value::Null);
            self.buf.drain(..8 + len);
            Some((op, body))
        }
    }

    pub fn handshake(client_id: &str) -> Value {
        json!({ "v": 1, "client_id": client_id })
    }

    pub fn command(cmd: &str, args: Value, nonce: &str) -> Value {
        json!({ "cmd": cmd, "args": args, "nonce": nonce })
    }

    pub fn subscribe(evt: &str, nonce: &str) -> Value {
        json!({ "cmd": "SUBSCRIBE", "evt": evt, "args": {}, "nonce": nonce })
    }

    /// (mute, deaf) from a voice settings payload.
    pub fn voice(data: &Value) -> Option<(bool, bool)> {
        Some((data.get("mute")?.as_bool()?, data.get("deaf")?.as_bool()?))
    }

    /// Discord's message when a reply is an error.
    pub fn error(frame: &Value) -> Option<String> {
        (frame["evt"] == "ERROR").then(|| frame["data"]["message"].as_str().unwrap_or("erro").to_string())
    }

    /// A channel object (`{id, name, guild_id}`); `None` for "no channel".
    pub fn channel(data: &Value) -> Option<(String, String, String)> {
        let id = data.get("id").or_else(|| data.get("channel_id"))?.as_str()?.to_string();
        let name = data["name"].as_str().unwrap_or_default().to_string();
        let guild = data["guild_id"].as_str().unwrap_or_default().to_string();
        Some((id, name, guild))
    }

    /// Voice and stage channels (types 2 and 13) from a GET_CHANNELS reply: (id, name).
    pub fn voice_channels(reply: &Value) -> Vec<(String, String)> {
        reply["data"]["channels"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter(|c| matches!(c["type"].as_u64(), Some(2) | Some(13)))
                    .filter_map(|c| Some((c["id"].as_str()?.to_string(), c["name"].as_str().unwrap_or_default().to_string())))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Name shown for the signed-in account.
    pub fn user_name(authenticate: &Value) -> Option<String> {
        let user = &authenticate["data"]["user"];
        user["global_name"].as_str().or(user["username"].as_str()).map(str::to_string)
    }
}

// ---------- the pipe ----------

struct Pipe {
    file: File,
    frames: proto::Frames,
}

impl Pipe {
    /// The first of `discord-ipc-0` … `-9` that opens (several Discord builds can run at once).
    /// `Err(true)`: a channel exists but access is denied (Discord running as administrator).
    fn open() -> Result<Pipe, bool> {
        let mut denied = false;
        for i in 0..10 {
            match OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{i}")) {
                Ok(file) => return Ok(Pipe { file, frames: proto::Frames::default() }),
                Err(e) => denied |= e.kind() == io::ErrorKind::PermissionDenied,
            }
        }
        Err(denied)
    }

    fn send(&mut self, op: u32, body: &Value) -> io::Result<()> {
        self.file.write_all(&proto::encode(op, body))?;
        self.file.flush()
    }

    /// Next whole frame if one has arrived; never blocks.
    fn poll(&mut self) -> io::Result<Option<(u32, Value)>> {
        use windows_sys::Win32::System::Pipes::PeekNamedPipe;
        loop {
            if let Some(frame) = self.frames.next() {
                return Ok(Some(frame));
            }
            let mut available = 0u32;
            let ok = unsafe {
                PeekNamedPipe(
                    self.file.as_raw_handle() as _,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if available == 0 {
                return Ok(None);
            }
            let mut buf = vec![0u8; available.min(1 << 20) as usize];
            let n = self.file.read(&mut buf)?;
            if n == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.frames.push(&buf[..n]);
        }
    }
}

// ---------- saved credentials (DPAPI) ----------

mod store {
    use std::path::PathBuf;

    use serde::{Deserialize, Serialize};

    #[derive(Clone, Default, Serialize, Deserialize)]
    pub struct Saved {
        pub client_id: String,
        pub client_secret: String,
        #[serde(default)]
        pub refresh_token: Option<String>,
    }

    fn path() -> Option<PathBuf> {
        winsys::app_dir().map(|d| d.join("discord.dat"))
    }

    pub fn load() -> Option<Saved> {
        let bytes = std::fs::read(path()?).ok()?;
        serde_json::from_slice(&unprotect(&bytes)?).ok()
    }

    pub fn save(saved: &Saved) -> std::io::Result<()> {
        let path = path().ok_or_else(|| std::io::Error::other("APPDATA"))?;
        let json = serde_json::to_vec(saved).map_err(std::io::Error::other)?;
        let sealed = protect(&json).ok_or_else(|| std::io::Error::other("DPAPI"))?;
        let tmp = path.with_extension("dat.tmp");
        std::fs::write(&tmp, sealed)?;
        std::fs::rename(tmp, path)
    }

    pub fn forget() {
        if let Some(p) = path() {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Encrypts for the current Windows user (only this account on this PC can read it back).
    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        crypt(data, true)
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        crypt(data, false)
    }

    fn crypt(data: &[u8], seal: bool) -> Option<Vec<u8>> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = unsafe {
            if seal {
                CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            }
        };
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let out = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
        unsafe { LocalFree(output.pbData as _) };
        Some(out)
    }
}

// ---------- OAuth token ----------

/// Exchanges a code or a refresh token for (access token, refresh token).
fn token(form: &[(&str, &str)]) -> Result<(String, Option<String>), TokenError> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).user_agent(concat!("Portfifine/", env!("CARGO_PKG_VERSION"))).build();
    // No network, a timeout, a server hiccup: nothing wrong with the authorization.
    let later = |message: String| TokenError { message, kind: Failure::Later };
    let text = match agent.post(TOKEN_URL).send_form(form) {
        Ok(r) => r.into_string().map_err(|e| later(e.to_string()))?,
        Err(ureq::Error::Status(status, r)) => {
            let body: Value = serde_json::from_str(&r.into_string().unwrap_or_default()).unwrap_or(Value::Null);
            return Err(token_error(status, &body));
        }
        Err(e) => return Err(later(trf("sem conexão com o Discord ({})", &[&e]))),
    };
    let body: Value = serde_json::from_str(&text).map_err(|e| later(e.to_string()))?;
    let access = body["access_token"].as_str().ok_or_else(|| later(tr("resposta sem token").to_string()))?;
    Ok((access.to_string(), body["refresh_token"].as_str().map(str::to_string)))
}

/// What a refused token request means.
#[derive(Debug, PartialEq)]
enum Failure {
    /// The authorization was revoked or expired: only a new "Authorize" fixes it.
    Revoked,
    /// Wrong Client ID or Secret: only new credentials fix it.
    Credentials,
    /// Anything else: keep the authorization and try again.
    Later,
}

struct TokenError {
    message: String,
    kind: Failure,
}

fn token_error(status: u16, body: &Value) -> TokenError {
    let (message, kind) = match body["error"].as_str() {
        Some("invalid_client") => (tr("Client ID ou Client Secret errado").to_string(), Failure::Credentials),
        Some("invalid_grant") => (tr("autorização expirada; autorize de novo").to_string(), Failure::Revoked),
        Some("invalid_request") if body.to_string().contains("redirect") => {
            (trf("adicione {} em OAuth2 → Redirects no app do Discord", &[&REDIRECT_URI]), Failure::Credentials)
        }
        Some(other) => (trf("o Discord recusou ({})", &[&other]), Failure::Later),
        None => (trf("o Discord recusou ({})", &[&status]), Failure::Later),
    };
    TokenError { message, kind }
}

/// The authorization to keep when credentials are saved again: only for the same app.
fn kept_authorization(old: Option<&store::Saved>, client_id: &str, client_secret: &str) -> Option<String> {
    old.filter(|s| s.client_id == client_id && s.client_secret == client_secret).and_then(|s| s.refresh_token.clone())
}

// ---------- the client ----------

/// Why a connection ended.
enum End {
    /// Discord closed (or the pipe broke): try again later.
    Lost,
    /// New credentials or "forget": start over.
    Restart,
    /// The app is shutting down.
    Quit,
}

struct Client {
    rx: Receiver<Msg>,
    publish: Box<dyn Fn(DiscordStatus) + Send>,
    status: DiscordStatus,
    saved: Option<store::Saved>,
    /// The user just pressed "Conectar": open Discord's "Authorize" window right away.
    authorize_now: bool,
    nonce: u64,
}

impl Client {
    fn new(rx: Receiver<Msg>, publish: Box<dyn Fn(DiscordStatus) + Send>) -> Self {
        let saved = store::load();
        let mut status = DiscordStatus::default();
        if let Some(s) = &saved {
            status.client_id = s.client_id.clone();
        }
        Self { rx, publish, status, saved, authorize_now: false, nonce: 0 }
    }

    fn set(&mut self, change: impl FnOnce(&mut DiscordStatus)) {
        let before = self.status.clone();
        change(&mut self.status);
        if self.status != before {
            (self.publish)(self.status.clone());
        }
    }

    fn state(&mut self, state: DiscordState) {
        self.set(|s| {
            s.state = state;
            if state != DiscordState::Ready {
                s.user = None;
                s.mute = false;
                s.deaf = false;
                s.voice = None;
            }
        });
    }

    fn fail(&mut self, message: String) {
        winsys::log::warn(format!("discord: {message}"));
        self.set(|s| s.error = Some(message));
    }

    fn next_nonce(&mut self) -> String {
        self.nonce += 1;
        self.nonce.to_string()
    }

    fn configured(&self) -> Option<store::Saved> {
        self.saved.clone().filter(|s| !s.client_id.trim().is_empty() && !s.client_secret.trim().is_empty())
    }

    fn run(mut self) {
        (self.publish)(self.status.clone());
        loop {
            let end = match self.configured() {
                None => {
                    self.state(DiscordState::NotConfigured);
                    self.idle(None)
                }
                Some(creds) => match Pipe::open() {
                    Err(denied) => {
                        if denied && self.status.state != DiscordState::Elevated {
                            winsys::log::warn("discord: it runs as administrator; access to its channel is denied");
                        }
                        self.state(if denied { DiscordState::Elevated } else { DiscordState::Closed });
                        self.idle(Some(RETRY))
                    }
                    Ok(pipe) => {
                        let end = self.session(pipe, &creds);
                        if matches!(end, End::Lost) {
                            winsys::log::info("discord: connection closed");
                        }
                        end
                    }
                },
            };
            if matches!(end, End::Quit) {
                return;
            }
        }
    }

    /// Waits for requests while not connected (up to `timeout`, or until one changes things).
    fn idle(&mut self, timeout: Option<Duration>) -> End {
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            let msg = match deadline {
                Some(d) => match self.rx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                    Ok(m) => m,
                    Err(RecvTimeoutError::Timeout) => return End::Lost,
                    Err(RecvTimeoutError::Disconnected) => return End::Quit,
                },
                None => match self.rx.recv() {
                    Ok(m) => m,
                    Err(_) => return End::Quit,
                },
            };
            match msg {
                Msg::Request(r) => {
                    if let Some(end) = self.request(r) {
                        return end;
                    }
                }
                Msg::Command(_, report) => report(self.not_ready_message()),
            }
        }
    }

    fn not_ready_message(&self) -> String {
        match self.status.state {
            DiscordState::NotConfigured => tr("Discord não configurado: veja Sistema → Discord").into(),
            DiscordState::Closed => tr("O Discord não está aberto").into(),
            DiscordState::Elevated => tr("O Discord está como administrador: feche e abra normalmente").into(),
            DiscordState::NeedsAuthorization | DiscordState::WaitingForApproval => {
                tr("Autorize o Portfifine no Discord (Sistema → Discord)").into()
            }
            _ => tr("Conectando ao Discord…").into(),
        }
    }

    /// Requests that work in any state. `Some(end)` when the connection must start over.
    fn request(&mut self, request: DiscordRequest) -> Option<End> {
        match request {
            DiscordRequest::SetCredentials { client_id, client_secret } => {
                let (client_id, client_secret) = (client_id.trim().to_string(), client_secret.trim().to_string());
                let refresh_token = kept_authorization(self.saved.as_ref(), &client_id, &client_secret);
                let saved = store::Saved { client_id, client_secret, refresh_token };
                if let Err(e) = store::save(&saved) {
                    self.fail(trf("não foi possível guardar as credenciais ({})", &[&e]));
                    return None;
                }
                winsys::log::info("discord: credentials saved");
                self.saved = Some(saved.clone());
                self.authorize_now = true;
                self.set(|s| {
                    s.client_id = saved.client_id.clone();
                    s.error = None;
                });
                Some(End::Restart)
            }
            DiscordRequest::Forget => {
                store::forget();
                self.saved = None;
                self.set(|s| {
                    s.client_id.clear();
                    s.error = None;
                });
                winsys::log::info("discord: credentials forgotten");
                Some(End::Restart)
            }
            DiscordRequest::Authorize => {
                self.authorize_now = true;
                // Not connected yet: it happens as soon as the connection is up.
                None
            }
            // Handled by the session when connected (the list needs Discord).
            DiscordRequest::RefreshChannels => None,
        }
    }

    /// Waits for the reply with `nonce` (or a close), answering pings on the way.
    fn reply(&mut self, pipe: &mut Pipe, nonce: &str, wait: Duration) -> Result<Value, String> {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            match pipe.poll().map_err(|e| e.to_string())? {
                Some((proto::PING, body)) => {
                    let _ = pipe.send(proto::PONG, &body);
                }
                Some((proto::CLOSE, body)) => return Err(body["message"].as_str().unwrap_or("closed").to_string()),
                Some((_, frame)) if frame["nonce"] == nonce => return Ok(frame),
                Some((_, frame)) => self.dispatch(&frame),
                None => thread::sleep(IDLE),
            }
        }
        Err(tr("o Discord não respondeu").into())
    }

    fn call(&mut self, pipe: &mut Pipe, cmd: &str, args: Value, wait: Duration) -> Result<Value, String> {
        let nonce = self.next_nonce();
        pipe.send(proto::FRAME, &proto::command(cmd, args, &nonce)).map_err(|e| e.to_string())?;
        let frame = self.reply(pipe, &nonce, wait)?;
        match proto::error(&frame) {
            Some(message) => Err(message),
            None => Ok(frame),
        }
    }

    /// Events Discord pushes by itself.
    fn dispatch(&mut self, frame: &Value) {
        if frame["evt"] == "VOICE_CHANNEL_SELECT" {
            // Joined, switched or left a channel (from the deck or from Discord itself).
            let voice = frame["data"]["channel_id"].as_str().map(|id| self.known_channel(id, ""));
            self.set(|s| s.voice = voice);
            return;
        }
        if frame["evt"] == "VOICE_SETTINGS_UPDATE" {
            if let Some((mute, deaf)) = proto::voice(&frame["data"]) {
                self.set(|s| {
                    s.mute = mute;
                    s.deaf = deaf;
                });
            }
        }
    }

    fn session(&mut self, mut pipe: Pipe, creds: &store::Saved) -> End {
        self.state(DiscordState::Connecting);
        // 1. Handshake: Discord answers READY, or closes on a wrong Client ID.
        if pipe.send(proto::HANDSHAKE, &proto::handshake(&creds.client_id)).is_err() {
            return End::Lost;
        }
        let deadline = Instant::now() + REPLY_WAIT;
        loop {
            match pipe.poll() {
                Ok(Some((proto::FRAME, f))) if f["evt"] == "READY" => break,
                Ok(Some((proto::CLOSE, f))) => {
                    let code = f["code"].as_u64().unwrap_or(0);
                    if code == 4000 {
                        // A wrong Client ID will not get better by itself: wait for new credentials.
                        self.fail(tr("Client ID inválido").into());
                        self.state(DiscordState::NeedsAuthorization);
                        return self.idle(None);
                    }
                    // E.g. 1000 while Discord is closing or restarting: try again shortly.
                    winsys::log::info(format!("discord: connection refused ({code}); trying again"));
                    return self.idle(Some(RETRY));
                }
                Ok(Some(_)) => {}
                Ok(None) if Instant::now() < deadline => thread::sleep(IDLE),
                _ => return End::Lost,
            }
        }

        // 2. Sign in: saved refresh token, or Discord's "Authorize" window.
        let access = loop {
            if let Some(refresh) = self.saved.as_ref().and_then(|s| s.refresh_token.clone()) {
                match token(&[
                    ("client_id", &creds.client_id),
                    ("client_secret", &creds.client_secret),
                    ("grant_type", "refresh_token"),
                    ("refresh_token", &refresh),
                ]) {
                    Ok((access, new_refresh)) => {
                        self.keep_refresh(new_refresh.or(Some(refresh)));
                        break access;
                    }
                    Err(e) => {
                        self.fail(e.message);
                        match e.kind {
                            Failure::Revoked => self.keep_refresh(None),
                            Failure::Credentials => {
                                self.state(DiscordState::NeedsAuthorization);
                                return self.idle(None);
                            }
                            // No internet right after the PC starts, for instance.
                            Failure::Later => return self.idle(Some(RETRY_LATER)),
                        }
                    }
                }
            }
            self.state(DiscordState::NeedsAuthorization);
            if !self.authorize_now {
                // Wait for "Autorizar" (or other requests), keeping the pipe alive.
                match self.wait_for_authorize(&mut pipe) {
                    Some(end) => return end,
                    None => continue,
                }
            }
            self.authorize_now = false;
            self.state(DiscordState::WaitingForApproval);
            let args = json!({ "client_id": creds.client_id, "scopes": SCOPES });
            let code = match self.call(&mut pipe, "AUTHORIZE", args, APPROVAL_WAIT) {
                Ok(f) => f["data"]["code"].as_str().map(str::to_string),
                Err(e) => {
                    self.fail(trf("autorização não concluída ({})", &[&e]));
                    None
                }
            };
            let Some(code) = code else { continue };
            match token(&[
                ("client_id", &creds.client_id),
                ("client_secret", &creds.client_secret),
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", REDIRECT_URI),
            ]) {
                Ok((access, refresh)) => {
                    self.keep_refresh(refresh);
                    break access;
                }
                Err(e) => self.fail(e.message),
            }
        };

        // 3. Authenticate, read the voice settings and follow them.
        let user = match self.call(&mut pipe, "AUTHENTICATE", json!({ "access_token": access }), REPLY_WAIT) {
            Ok(f) => proto::user_name(&f),
            Err(e) => {
                // The saved authorization stays: the next try signs in again with it.
                self.fail(trf("o Discord não aceitou o login ({})", &[&e]));
                return self.idle(Some(RETRY_LATER));
            }
        };
        let voice = self.call(&mut pipe, "GET_VOICE_SETTINGS", json!({}), REPLY_WAIT).ok();
        let nonce = self.next_nonce();
        let _ = pipe.send(proto::FRAME, &proto::subscribe("VOICE_SETTINGS_UPDATE", &nonce));
        let (mute, deaf) = voice.as_ref().and_then(|f| proto::voice(&f["data"])).unwrap_or((false, false));
        let voice = self
            .call(&mut pipe, "GET_SELECTED_VOICE_CHANNEL", json!({}), REPLY_WAIT)
            .ok()
            .and_then(|f| proto::channel(&f["data"]))
            .map(|(id, name, _)| self.known_channel(&id, &name));
        let nonce = self.next_nonce();
        let _ = pipe.send(proto::FRAME, &proto::subscribe("VOICE_CHANNEL_SELECT", &nonce));
        winsys::log::info("discord: ready");
        self.set(|s| {
            s.state = DiscordState::Ready;
            s.user = user;
            s.mute = mute;
            s.deaf = deaf;
            s.voice = voice;
            s.error = None;
        });
        self.load_channels(&mut pipe);
        // Id of a channel whose name is being asked (joined from Discord, not in the list).
        let mut lookup: Option<(String, String)> = None;

        // 4. Commands from the keys, events from Discord.
        let mut pending: HashMap<String, Report> = HashMap::new();
        loop {
            match self.rx.try_recv() {
                Ok(Msg::Request(DiscordRequest::RefreshChannels)) => self.load_channels(&mut pipe),
                Ok(Msg::Request(r)) => {
                    if let Some(end) = self.request(r) {
                        return end;
                    }
                }
                Ok(Msg::Command(command, report)) => match self.voice_args(&command) {
                    Ok((cmd, args)) => {
                        let nonce = self.next_nonce();
                        if pipe.send(proto::FRAME, &proto::command(cmd, args, &nonce)).is_err() {
                            report(tr("O Discord não está aberto").into());
                            return End::Lost;
                        }
                        pending.insert(nonce, report);
                    }
                    Err(message) => report(message),
                },
                Err(TryRecvError::Disconnected) => return End::Quit,
                Err(TryRecvError::Empty) => {}
            }
            match pipe.poll() {
                Ok(Some((proto::PING, body))) => {
                    let _ = pipe.send(proto::PONG, &body);
                }
                Ok(Some((proto::CLOSE, _))) | Err(_) => return End::Lost,
                Ok(Some((_, frame))) if lookup.as_ref().is_some_and(|(n, _)| frame["nonce"] == n.as_str()) => {
                    let (_, id) = lookup.take().unwrap();
                    let name = frame["data"]["name"].as_str().unwrap_or_default().to_string();
                    self.set(|s| {
                        if let Some(v) = s.voice.as_mut().filter(|v| v.id == id) {
                            v.name = name;
                        }
                    });
                }
                Ok(Some((_, frame))) => {
                    if let Some(report) = frame["nonce"].as_str().and_then(|n| pending.remove(n)) {
                        if let Some(message) = proto::error(&frame) {
                            report(trf("Discord: {}", &[&message]));
                        } else if frame["cmd"] == "SELECT_VOICE_CHANNEL" {
                            let voice = proto::channel(&frame["data"]).map(|(id, name, _)| self.known_channel(&id, &name));
                            self.set(|s| s.voice = voice);
                        } else if frame["cmd"] == "SET_VOICE_SETTINGS" {
                            // The reply carries the new settings.
                            if let Some((mute, deaf)) = proto::voice(&frame["data"]) {
                                self.set(|s| {
                                    s.mute = mute;
                                    s.deaf = deaf;
                                });
                            }
                        }
                    } else {
                        self.dispatch(&frame);
                    }
                }
                Ok(None) => {
                    // A channel joined from Discord that the list doesn't know: ask its name.
                    if lookup.is_none() {
                        if let Some(id) = self.status.voice.as_ref().filter(|v| v.name.is_empty()).map(|v| v.id.clone()) {
                            let nonce = self.next_nonce();
                            if pipe.send(proto::FRAME, &proto::command("GET_CHANNEL", json!({ "channel_id": id }), &nonce)).is_ok() {
                                lookup = Some((nonce, id));
                            }
                        }
                    }
                    thread::sleep(IDLE)
                }
            }
        }
    }

    /// A channel from the list (with its name), or a bare id to look the name up later.
    fn known_channel(&self, id: &str, name: &str) -> DiscordChannel {
        self.status.channel(id).cloned().unwrap_or_else(|| DiscordChannel { id: id.to_string(), name: name.to_string(), server: String::new() })
    }

    /// Every server's voice channels, for the editor's picker and the keys' titles.
    fn load_channels(&mut self, pipe: &mut Pipe) {
        let guilds = match self.call(pipe, "GET_GUILDS", json!({}), REPLY_WAIT) {
            Ok(f) => f["data"]["guilds"].as_array().cloned().unwrap_or_default(),
            Err(e) => {
                winsys::log::warn(format!("discord: could not list servers ({e})"));
                return;
            }
        };
        let mut channels = Vec::new();
        for g in guilds {
            let (Some(id), Some(server)) = (g["id"].as_str(), g["name"].as_str()) else { continue };
            if let Ok(reply) = self.call(pipe, "GET_CHANNELS", json!({ "guild_id": id }), REPLY_WAIT) {
                for (cid, name) in proto::voice_channels(&reply) {
                    channels.push(DiscordChannel { id: cid, name, server: server.to_string() });
                }
            }
        }
        winsys::log::info(format!("discord: {} voice channels", channels.len()));
        self.set(|s| {
            // The current channel gets its name once the list is known.
            if let Some(v) = s.voice.as_mut() {
                if let Some(c) = channels.iter().find(|c| c.id == v.id) {
                    *v = c.clone();
                }
            }
            s.channels = channels;
        });
    }

    /// Keeps the pipe alive until "Autorizar" is pressed. `Some(end)` if the session must end.
    fn wait_for_authorize(&mut self, pipe: &mut Pipe) -> Option<End> {
        loop {
            match self.rx.recv_timeout(Duration::from_millis(250)) {
                Ok(Msg::Request(r)) => {
                    if let Some(end) = self.request(r) {
                        return Some(end);
                    }
                    if self.authorize_now {
                        return None;
                    }
                }
                Ok(Msg::Command(_, report)) => report(self.not_ready_message()),
                Err(RecvTimeoutError::Disconnected) => return Some(End::Quit),
                Err(RecvTimeoutError::Timeout) => {}
            }
            match pipe.poll() {
                Ok(Some((proto::PING, body))) => {
                    let _ = pipe.send(proto::PONG, &body);
                }
                Ok(Some((proto::CLOSE, _))) | Err(_) => return Some(End::Lost),
                _ => {}
            }
        }
    }

    fn keep_refresh(&mut self, refresh: Option<String>) {
        if let Some(saved) = self.saved.as_mut() {
            saved.refresh_token = refresh;
            if let Err(e) = store::save(saved) {
                winsys::log::warn(format!("discord: could not save the authorization ({e})"));
            }
        }
    }

    /// RPC command for a key.
    fn voice_args(&self, command: &DiscordCommand) -> Result<(&'static str, Value), String> {
        Ok(match command {
            // Like Discord's own mic button: while deafened, it undeafens and unmutes.
            DiscordCommand::ToggleMute if self.status.deaf => ("SET_VOICE_SETTINGS", json!({ "mute": false, "deaf": false })),
            DiscordCommand::ToggleMute => ("SET_VOICE_SETTINGS", json!({ "mute": !self.status.mute })),
            DiscordCommand::ToggleDeafen => ("SET_VOICE_SETTINGS", json!({ "deaf": !self.status.deaf })),
            DiscordCommand::LeaveVoice => ("SELECT_VOICE_CHANNEL", json!({ "channel_id": null })),
            DiscordCommand::JoinVoice { channel } => {
                let id = channel.trim();
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(tr("Cole o ID do canal de voz (no Discord: botão direito no canal → Copiar ID do canal)").into());
                }
                ("SELECT_VOICE_CHANNEL", json!({ "channel_id": id, "force": true }))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_encode_and_split() {
        let a = proto::encode(proto::FRAME, &json!({ "cmd": "A", "nonce": "1" }));
        let b = proto::encode(proto::PING, &json!({ "x": 2 }));
        assert_eq!(&a[0..4], &1u32.to_le_bytes());
        let mut frames = proto::Frames::default();
        let mut all = a.clone();
        all.extend(&b);
        // Bytes arrive in pieces.
        frames.push(&all[..5]);
        assert!(frames.next().is_none());
        frames.push(&all[5..]);
        assert_eq!(frames.next().unwrap(), (proto::FRAME, json!({ "cmd": "A", "nonce": "1" })));
        assert_eq!(frames.next().unwrap(), (proto::PING, json!({ "x": 2 })));
        assert!(frames.next().is_none());
    }

    #[test]
    fn replies_are_read() {
        assert_eq!(proto::voice(&json!({ "mute": true, "deaf": false, "input": {} })), Some((true, false)));
        let err = json!({ "cmd": "AUTHORIZE", "evt": "ERROR", "data": { "code": 5000, "message": "OAuth2 Error" } });
        assert_eq!(proto::error(&err).as_deref(), Some("OAuth2 Error"));
        assert_eq!(proto::error(&json!({ "cmd": "AUTHORIZE", "evt": null })), None);
        let auth = json!({ "data": { "user": { "username": "ana", "global_name": "Ana" } } });
        assert_eq!(proto::user_name(&auth).as_deref(), Some("Ana"));
        assert_eq!(proto::handshake("42"), json!({ "v": 1, "client_id": "42" }));
        let channels = json!({ "data": { "channels": [
            { "id": "1", "name": "geral", "type": 0 },
            { "id": "2", "name": "Voz", "type": 2 },
            { "id": "3", "name": "Palco", "type": 13 }
        ] } });
        assert_eq!(proto::voice_channels(&channels), vec![("2".into(), "Voz".into()), ("3".into(), "Palco".into())], "text channels left out");
        assert_eq!(proto::channel(&json!({ "id": "9", "name": "Jogos", "guild_id": "5" })), Some(("9".into(), "Jogos".into(), "5".into())));
        assert_eq!(proto::channel(&Value::Null), None, "not in a channel");
        assert_eq!(proto::channel(&json!({ "channel_id": "9" })).unwrap().0, "9", "VOICE_CHANNEL_SELECT event shape");
    }

    #[test]
    fn key_commands_become_rpc_calls() {
        let (tx, rx) = mpsc::channel();
        drop(tx);
        let mut c = Client::new(rx, Box::new(|_| {}));
        c.status.mute = false;
        assert_eq!(c.voice_args(&DiscordCommand::ToggleMute).unwrap().1, json!({ "mute": true }));
        c.status.deaf = true;
        assert_eq!(c.voice_args(&DiscordCommand::ToggleMute).unwrap().1, json!({ "mute": false, "deaf": false }), "unmute also undeafens");
        assert_eq!(c.voice_args(&DiscordCommand::ToggleDeafen).unwrap().1, json!({ "deaf": false }));
        assert_eq!(c.voice_args(&DiscordCommand::LeaveVoice).unwrap(), ("SELECT_VOICE_CHANNEL", json!({ "channel_id": null })));
        assert!(c.voice_args(&DiscordCommand::JoinVoice { channel: "abc".into() }).is_err());
        assert_eq!(
            c.voice_args(&DiscordCommand::JoinVoice { channel: " 123 ".into() }).unwrap().1,
            json!({ "channel_id": "123", "force": true })
        );
    }

    /// Against the Discord running on this PC: opens the channel and sends only the handshake
    /// with a made-up client id (no login, no command). Expects the "Invalid Client ID" close.
    /// `cargo test -p portfifine discord_pipe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn discord_pipe_answers_the_handshake() {
        let mut pipe = match Pipe::open() {
            Ok(p) => p,
            Err(denied) => {
                eprintln!("{}", if denied { "Discord runs as administrator" } else { "Discord is not running" });
                return;
            }
        };
        pipe.send(proto::HANDSHAKE, &proto::handshake("1")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match pipe.poll() {
                Ok(Some((op, body))) => {
                    eprintln!("op {op}, code {}, message {}", body["code"], body["message"]);
                    assert_eq!(op, proto::CLOSE);
                    assert_eq!(body["code"], 4000);
                    return;
                }
                Ok(None) => thread::sleep(IDLE),
                Err(e) => panic!("{e}"),
            }
        }
        panic!("no reply");
    }

    #[test]
    fn only_a_revoked_authorization_is_dropped() {
        let kind = |status: u16, error: &str| token_error(status, &json!({ "error": error })).kind;
        assert_eq!(kind(400, "invalid_grant"), Failure::Revoked);
        assert_eq!(kind(401, "invalid_client"), Failure::Credentials);
        assert_eq!(kind(500, "server_error"), Failure::Later);
        assert_eq!(token_error(429, &Value::Null).kind, Failure::Later, "rate limited");

        let old = store::Saved { client_id: "1".into(), client_secret: "s".into(), refresh_token: Some("r".into()) };
        assert_eq!(kept_authorization(Some(&old), "1", "s").as_deref(), Some("r"), "same app: no new Authorize");
        assert_eq!(kept_authorization(Some(&old), "2", "s"), None);
        assert_eq!(kept_authorization(Some(&old), "1", "other"), None);
        assert_eq!(kept_authorization(None, "1", "s"), None);
    }

    #[test]
    fn credentials_are_encrypted_for_this_user() {
        let secret = b"client-secret-123";
        let sealed = store::protect(secret).unwrap();
        assert!(!sealed.windows(secret.len()).any(|w| w == secret), "not stored in clear text");
        assert_eq!(store::unprotect(&sealed).unwrap(), secret);
    }
}
