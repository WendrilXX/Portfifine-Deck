//! MCP (Model Context Protocol) stdio server for Portfifine Deck.
//! Connects to the running `portfifine.exe` core over localhost IPC (`ipc.json`)
//! as a headless client so edits apply live on the deck and in the editor.

use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use deckcore::ipc::{parse_endpoint, read_message, write_message, Event, Request};
use deckcore::{Appearance, Behavior, Edit, KeySlot, Nav, Snapshot, TitlePos, COLS, KEY_COUNT, ROWS};
use serde_json::{json, Value};

const PROTOCOL_VERSION: &str = "2024-11-05";

struct IpcConn {
    reader: BufReader<TcpStream>,
    writer: BufWriter<TcpStream>,
}

impl IpcConn {
    fn connect() -> Result<(Self, Snapshot), String> {
        let dir = winsys::app_dir().ok_or("APPDATA not set")?;
        let text = std::fs::read_to_string(dir.join("ipc.json"))
            .map_err(|_| "Portfifine core is not running (ipc.json not found)".to_string())?;
        let ep = parse_endpoint(&text).map_err(|e| format!("Invalid ipc.json: {e}"))?;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, ep.port));
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
            .map_err(|e| format!("Cannot connect to Portfifine core on port {}: {e}", ep.port))?;
        let _ = stream.set_nodelay(true);
        let read_half = stream.try_clone().map_err(|e| e.to_string())?;
        let _ = read_half.set_read_timeout(Some(Duration::from_secs(3)));
        let mut conn = Self { reader: BufReader::new(read_half), writer: BufWriter::new(stream) };
        write_message(&mut conn.writer, &Request::Hello { token: ep.token, headless: true })
            .map_err(|e| format!("IPC hello failed: {e}"))?;
        let snap = conn.wait_snapshot()?;
        Ok((conn, snap))
    }

    fn wait_snapshot(&mut self) -> Result<Snapshot, String> {
        for _ in 0..32 {
            match read_message::<Event>(&mut self.reader) {
                Ok(Some(Event::Snapshot { snapshot })) => return Ok(*snapshot),
                Ok(Some(_)) => continue,
                Ok(None) => return Err("Portfifine core closed the IPC connection".into()),
                Err(e) => return Err(format!("IPC read error: {e}")),
            }
        }
        Err("Timed out waiting for deck snapshot".into())
    }

    fn edit(&mut self, edit: Edit) -> Result<Snapshot, String> {
        write_message(&mut self.writer, &Request::Edit { edit }).map_err(|e| format!("IPC write error: {e}"))?;
        self.wait_snapshot()
    }
}

fn resolve_key_index(args: &Value) -> Result<usize, String> {
    if let Some(i) = args["index"].as_u64() {
        let idx = i as usize;
        return (idx < KEY_COUNT).then_some(idx).ok_or_else(|| format!("index must be 0..{}", KEY_COUNT - 1));
    }
    if let (Some(r), Some(c)) = (args["row"].as_u64(), args["col"].as_u64()) {
        let (r, c) = (r as usize, c as usize);
        if (1..=ROWS).contains(&r) && (1..=COLS).contains(&c) {
            return Ok((r - 1) * COLS + (c - 1));
        }
        return Err(format!("row must be 1..{ROWS} and col must be 1..{COLS}"));
    }
    Err("Provide either 'index' (0..14) or 'row' (1..3) + 'col' (1..5)".into())
}

fn format_snapshot(snap: &Snapshot) -> Value {
    let profile = snap.library.profiles.get(snap.location.profile);
    let profiles: Vec<Value> = snap
        .library
        .profiles
        .iter()
        .enumerate()
        .map(|(i, p)| json!({ "index": i, "id": p.id, "name": p.name, "pages": p.pages.len(), "active": i == snap.location.profile }))
        .collect();
    let keys: Vec<Value> = snap
        .view
        .iter()
        .enumerate()
        .map(|(idx, slot)| {
            let row = idx / COLS + 1;
            let col = idx % COLS + 1;
            match slot {
                Some(k) => json!({
                    "index": idx, "row": row, "col": col,
                    "title": k.appearance.title,
                    "icon": k.appearance.icon,
                    "title_pos": k.appearance.title_pos,
                    "title_size": k.appearance.title_size,
                    "color": format!("#{:06x}", k.appearance.color),
                    "tap": k.tap,
                    "hold": k.hold,
                }),
                None => json!({ "index": idx, "row": row, "col": col, "empty": true }),
            }
        })
        .collect();
    json!({
        "profile": profile.map(|p| json!({ "id": p.id, "name": p.name, "pages": p.pages.len() })),
        "page_index": snap.location.page,
        "page_number": snap.location.page + 1,
        "in_folder": snap.in_folder,
        "brightness": snap.library.brightness,
        "profiles": profiles,
        "keys": keys,
    })
}

fn parse_color(v: &Value) -> Option<u32> {
    if let Some(n) = v.as_u64() {
        return Some((n as u32) & 0x00ff_ffff);
    }
    v.as_str().and_then(|s| u32::from_str_radix(s.trim().trim_start_matches('#'), 16).ok())
}

fn parse_title_pos(v: &Value) -> Option<Option<TitlePos>> {
    if v.is_null() {
        return Some(None);
    }
    match v.as_str()? {
        "top" => Some(Some(TitlePos::Top)),
        "middle" => Some(Some(TitlePos::Middle)),
        "bottom" => Some(Some(TitlePos::Bottom)),
        "auto" | "" => Some(None),
        _ => None,
    }
}

fn handle_tool(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "get_deck_state" => {
            let (_, snap) = IpcConn::connect()?;
            Ok(format_snapshot(&snap))
        }
        "set_key" => {
            let idx = resolve_key_index(args)?;
            let (mut conn, snap) = IpcConn::connect()?;
            let patch = args["patch"].as_bool().unwrap_or(true);
            let mut slot = if patch {
                snap.view.get(idx).and_then(|s| s.clone()).unwrap_or_default()
            } else {
                KeySlot { appearance: Appearance::default(), tap: None, hold: None }
            };
            if let Some(t) = args["title"].as_str() {
                slot.appearance.title = t.to_string();
            }
            if args.get("icon").is_some() {
                slot.appearance.icon = args["icon"].as_str().filter(|s| !s.is_empty()).map(String::from);
            }
            if let Some(c) = args.get("color").and_then(parse_color) {
                slot.appearance.color = c;
            }
            if let Some(tp) = args.get("title_pos").and_then(parse_title_pos) {
                slot.appearance.title_pos = tp;
            }
            if let Some(sz) = args["title_size"].as_u64() {
                slot.appearance.title_size = Some(sz as u8);
            }
            if let Some(plain) = args["title_plain"].as_bool() {
                slot.appearance.title_plain = plain;
            }
            if let Some(tap_v) = args.get("tap") {
                slot.tap = if tap_v.is_null() {
                    None
                } else {
                    Some(serde_json::from_value::<Behavior>(tap_v.clone()).map_err(|e| format!("Invalid tap behavior: {e}"))?)
                };
            }
            if let Some(hold_v) = args.get("hold") {
                slot.hold = if hold_v.is_null() {
                    None
                } else {
                    Some(serde_json::from_value::<Behavior>(hold_v.clone()).map_err(|e| format!("Invalid hold behavior: {e}"))?)
                };
            }
            let next = conn.edit(Edit::SetKey { key: idx, slot: Some(slot) })?;
            Ok(format_snapshot(&next))
        }
        "clear_key" => {
            let idx = resolve_key_index(args)?;
            let (mut conn, _) = IpcConn::connect()?;
            let next = conn.edit(Edit::SetKey { key: idx, slot: None })?;
            Ok(format_snapshot(&next))
        }
        "swap_keys" => {
            let a = args["a"].as_u64().ok_or("Missing 'a' (0..14)")? as usize;
            let b = args["b"].as_u64().ok_or("Missing 'b' (0..14)")? as usize;
            if a >= KEY_COUNT || b >= KEY_COUNT {
                return Err(format!("a and b must be 0..{}", KEY_COUNT - 1));
            }
            let (mut conn, snap) = IpcConn::connect()?;
            let slot_a = snap.view.get(a).and_then(|s| s.clone());
            let slot_b = snap.view.get(b).and_then(|s| s.clone());
            conn.edit(Edit::SetKey { key: a, slot: slot_b })?;
            let next = conn.edit(Edit::SetKey { key: b, slot: slot_a })?;
            Ok(format_snapshot(&next))
        }
        "move_key" => {
            let from = args["from"].as_u64().ok_or("Missing 'from' (0..14)")? as usize;
            let to = args["to"].as_u64().ok_or("Missing 'to' (0..14)")? as usize;
            if from >= KEY_COUNT || to >= KEY_COUNT {
                return Err(format!("from and to must be 0..{}", KEY_COUNT - 1));
            }
            let (mut conn, snap) = IpcConn::connect()?;
            let slot = snap.view.get(from).and_then(|s| s.clone());
            conn.edit(Edit::SetKey { key: from, slot: None })?;
            let next = conn.edit(Edit::SetKey { key: to, slot })?;
            Ok(format_snapshot(&next))
        }
        "navigate" => {
            let action = args["action"].as_str().ok_or("Missing 'action'")?;
            let (mut conn, _) = IpcConn::connect()?;
            let edit = match action {
                "next_page" => Edit::Navigate(Nav::NextPage),
                "previous_page" => Edit::Navigate(Nav::PreviousPage),
                "back" => Edit::Navigate(Nav::Back),
                "add_page" => Edit::AddPage,
                "remove_page" => Edit::RemovePage,
                "open_folder" => Edit::OpenFolder(resolve_key_index(args)?),
                "select_profile" => Edit::SelectProfile { id: args["profile_id"].as_str().ok_or("Missing 'profile_id'")?.into() },
                "set_brightness" => Edit::SetBrightness(args["brightness"].as_u64().ok_or("Missing 'brightness' (0..100)")? as u8),
                other => return Err(format!("Unknown navigate action: {other}")),
            };
            let next = conn.edit(edit)?;
            Ok(format_snapshot(&next))
        }
        "trigger_key" => {
            let idx = resolve_key_index(args)?;
            let (mut conn, _) = IpcConn::connect()?;
            write_message(&mut conn.writer, &Request::Edit { edit: Edit::Trigger(idx) })
                .map_err(|e| format!("IPC write error: {e}"))?;
            Ok(json!({ "triggered": idx }))
        }
        "list_icons" => {
            let dir = match args["dir"].as_str().filter(|s| !s.is_empty()) {
                Some(d) => PathBuf::from(d),
                None => winsys::app_dir().map(|d| d.join("images")).unwrap_or_else(|| PathBuf::from(".")),
            };
            let mut files: Vec<String> = std::fs::read_dir(&dir)
                .map_err(|e| format!("Cannot read {}: {e}", dir.display()))?
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "svg"))
                })
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            files.sort();
            Ok(json!({ "dir": dir.to_string_lossy(), "icons": files }))
        }
        other => Err(format!("Unknown tool: {other}")),
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "get_deck_state",
            "description": "Read the current Portfifine Deck state: active profile, current page, all 15 keys (index 0..14, row 1..3, col 1..5), titles, icons, and actions.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "set_key",
            "description": "Create or update a key on the current deck page. By default patch=true preserves existing fields not provided. Behavior JSON uses Portfifine's schema (e.g. {\"type\":\"action\",\"action\":{\"type\":\"hotkey\",\"keys\":\"ctrl+c\"}} or {\"type\":\"action\",\"action\":{\"type\":\"open\",\"target\":\"...\"}}).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "index": { "type": "integer", "minimum": 0, "maximum": 14 },
                    "row": { "type": "integer", "minimum": 1, "maximum": 3 },
                    "col": { "type": "integer", "minimum": 1, "maximum": 5 },
                    "patch": { "type": "boolean", "default": true },
                    "title": { "type": "string" },
                    "icon": { "type": ["string", "null"] },
                    "color": { "type": "string", "description": "Hex color like #120826" },
                    "title_pos": { "type": ["string", "null"], "enum": ["top", "middle", "bottom", "auto", null] },
                    "title_size": { "type": "integer" },
                    "title_plain": { "type": "boolean" },
                    "tap": { "type": ["object", "null"] },
                    "hold": { "type": ["object", "null"] }
                }
            }
        },
        {
            "name": "clear_key",
            "description": "Clear (remove) a key on the current page by index (0..14) or row (1..3) + col (1..5).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "index": { "type": "integer", "minimum": 0, "maximum": 14 },
                    "row": { "type": "integer", "minimum": 1, "maximum": 3 },
                    "col": { "type": "integer", "minimum": 1, "maximum": 5 }
                }
            }
        },
        {
            "name": "swap_keys",
            "description": "Swap two keys on the current page by index (0..14).",
            "inputSchema": {
                "type": "object",
                "required": ["a", "b"],
                "properties": {
                    "a": { "type": "integer", "minimum": 0, "maximum": 14 },
                    "b": { "type": "integer", "minimum": 0, "maximum": 14 }
                }
            }
        },
        {
            "name": "move_key",
            "description": "Move a key from one slot index (0..14) to another on the current page.",
            "inputSchema": {
                "type": "object",
                "required": ["from", "to"],
                "properties": {
                    "from": { "type": "integer", "minimum": 0, "maximum": 14 },
                    "to": { "type": "integer", "minimum": 0, "maximum": 14 }
                }
            }
        },
        {
            "name": "navigate",
            "description": "Navigate pages/folders/profiles or adjust deck brightness.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["next_page", "previous_page", "back", "add_page", "remove_page", "open_folder", "select_profile", "set_brightness"] },
                    "index": { "type": "integer", "minimum": 0, "maximum": 14 },
                    "profile_id": { "type": "string" },
                    "brightness": { "type": "integer", "minimum": 0, "maximum": 100 }
                }
            }
        },
        {
            "name": "trigger_key",
            "description": "Trigger a key's tap behavior on the current page (same as pressing it).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "index": { "type": "integer", "minimum": 0, "maximum": 14 },
                    "row": { "type": "integer", "minimum": 1, "maximum": 3 },
                    "col": { "type": "integer", "minimum": 1, "maximum": 5 }
                }
            }
        },
        {
            "name": "list_icons",
            "description": "List available PNG/JPG/GIF/SVG icon files in a directory (defaults to Portfifine's images folder).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dir": { "type": "string" }
                }
            }
        }
    ])
}

fn respond(out: &mut impl Write, id: Value, result: Value) {
    let msg = json!({ "jsonrpc": "2.0", "id": id, "result": result });
    let _ = writeln!(out, "{msg}");
    let _ = out.flush();
}

fn respond_error(out: &mut impl Write, id: Value, code: i32, message: &str) {
    let msg = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } });
    let _ = writeln!(out, "{msg}");
    let _ = out.flush();
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else { continue };
        let Some(method) = req["method"].as_str() else { continue };
        let id = req.get("id").cloned();

        match method {
            "initialize" => {
                if let Some(id) = id {
                    respond(
                        &mut stdout,
                        id,
                        json!({
                            "protocolVersion": PROTOCOL_VERSION,
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "portfifine-mcp", "version": env!("CARGO_PKG_VERSION") }
                        }),
                    );
                }
            }
            "notifications/initialized" => {}
            "ping" => {
                if let Some(id) = id {
                    respond(&mut stdout, id, json!({}));
                }
            }
            "tools/list" => {
                if let Some(id) = id {
                    respond(&mut stdout, id, json!({ "tools": tool_definitions() }));
                }
            }
            "tools/call" => {
                if let Some(id) = id {
                    let name = req["params"]["name"].as_str().unwrap_or("");
                    let args = &req["params"]["arguments"];
                    match handle_tool(name, args) {
                        Ok(val) => respond(
                            &mut stdout,
                            id,
                            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&val).unwrap_or_default() }] }),
                        ),
                        Err(err) => respond(
                            &mut stdout,
                            id,
                            json!({ "isError": true, "content": [{ "type": "text", "text": err }] }),
                        ),
                    }
                }
            }
            _ => {
                if let Some(id) = id {
                    respond_error(&mut stdout, id, -32601, &format!("Method not found: {method}"));
                }
            }
        }
    }
}
