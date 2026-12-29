//! Connects the editor to the background core, starting the core if it is not running.
use deckcore::i18n::{tr, trf};

use std::io::{BufReader, BufWriter};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::process::Command;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use deckcore::ipc::{read_message, write_message, Endpoint, Event, Request};
use deckcore::Snapshot;

const CORE_EXE: &str = "portfifine.exe";
const START_TIMEOUT: Duration = Duration::from_secs(8);

/// What the editor receives from the core link.
pub enum CoreMsg {
    Event(Event),
    /// The connection dropped without a Shutdown: the core crashed or was killed.
    Lost,
}

pub struct CoreLink {
    pub requests: Sender<Request>,
    pub events: async_channel::Receiver<CoreMsg>,
    /// State at connection time (the core always sends it first).
    pub snapshot: Snapshot,
}

pub fn connect() -> Result<CoreLink, String> {
    if let Ok(link) = connect_once() {
        return Ok(link);
    }
    start_core()?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        thread::sleep(Duration::from_millis(200));
        match connect_once() {
            Ok(link) => return Ok(link),
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(_) => {}
        }
    }
}

fn start_core() -> Result<(), String> {
    let exe = winsys::sibling_exe(CORE_EXE).ok_or(tr("caminho do app desconhecido"))?;
    Command::new(&exe)
        .arg(winsys::BACKGROUND_FLAG)
        .spawn()
        .map(|_| ())
        .map_err(|e| trf("não foi possível iniciar {}: {}", &[&(exe.display()), &e]))
}

fn connect_once() -> Result<CoreLink, String> {
    let dir = winsys::app_dir().ok_or(tr("APPDATA não definido"))?;
    let text = std::fs::read_to_string(dir.join("ipc.json")).map_err(|e| e.to_string())?;
    let endpoint: Endpoint = serde_json_from(&text)?;

    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port));
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(1)).map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    let mut writer = BufWriter::new(stream.try_clone().map_err(|e| e.to_string())?);
    write_message(&mut writer, &Request::Hello { token: endpoint.token, headless: false }).map_err(|e| e.to_string())?;

    // The timeout must be set on the handle that reads: on Windows each cloned socket
    // handle keeps its own receive timeout.
    let mut reader = BufReader::new(stream);
    reader.get_ref().set_read_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
    let snapshot = match read_message::<Event>(&mut reader).map_err(|e| e.to_string())? {
        Some(Event::Snapshot { snapshot }) => *snapshot,
        _ => return Err(tr("o núcleo não enviou o estado inicial").into()),
    };
    reader.get_ref().set_read_timeout(None).map_err(|e| e.to_string())?;

    let (event_tx, event_rx) = async_channel::unbounded();
    thread::Builder::new()
        .name("core-events".into())
        .spawn(move || {
            while let Ok(Some(event)) = read_message::<Event>(&mut reader) {
                let shutdown = matches!(event, Event::Shutdown);
                if event_tx.send_blocking(CoreMsg::Event(event)).is_err() || shutdown {
                    return;
                }
            }
            // Closed without a Shutdown message.
            let _ = event_tx.send_blocking(CoreMsg::Lost);
        })
        .map_err(|e| e.to_string())?;

    let (req_tx, req_rx) = mpsc::channel::<Request>();
    thread::Builder::new()
        .name("core-requests".into())
        .spawn(move || {
            for request in req_rx {
                if write_message(&mut writer, &request).is_err() {
                    return;
                }
            }
        })
        .map_err(|e| e.to_string())?;

    Ok(CoreLink { requests: req_tx, events: event_rx, snapshot })
}

fn serde_json_from(text: &str) -> Result<Endpoint, String> {
    // deckcore already depends on serde_json; parse through its re-exported types.
    deckcore::ipc::parse_endpoint(text).map_err(|e| e.to_string())
}
