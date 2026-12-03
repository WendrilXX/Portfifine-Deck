//! `portfifine-inspector.exe` — shows a plugin's settings page (Property Inspector, HTML) in a
//! small WebView2 window and connects it to the Portfifine plugin host the same way the
//! Stream Deck app does: `connectElgatoStreamDeckSocket(port, uuid, "registerPropertyInspector",
//! info, actionInfo)`.
//!
//! Started by the editor:
//! `portfifine-inspector --html <file> --port <n> --context <ctx> --info <json> --action-info <json> --title <text>`
//!
//! Also runs HTML plugins (the StreamDock way) in a hidden window, started by the core with
//! the usual SDK arguments:
//! `portfifine-inspector --plugin --html <file> -port <n> -pluginUUID <uuid> -registerEvent registerPlugin -info <json>`

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::windows::IconExtWindows;
use tao::window::{Icon, WindowBuilder};
use wry::WebViewBuilder;

/// Plugin pages are served from their `.sdPlugin` folder as `http://pf.localhost/…` instead of
/// `file://`: pages that start Web Workers or load modules (most StreamDock plugins) only work
/// from a real origin.
const SCHEME: &str = "pf";

/// The plugin folder that holds `page` (its `.sdPlugin` ancestor, or the page's own folder).
fn site_root(page: &Path) -> PathBuf {
    page.ancestors()
        .find(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("sdPlugin")))
        .or_else(|| page.parent())
        .unwrap_or(page)
        .to_path_buf()
}

/// `http://pf.localhost/pi/a%20b.html` for a page inside `root`.
fn site_url(root: &Path, page: &Path) -> String {
    let rel = page.strip_prefix(root).unwrap_or(page);
    let rel = rel.to_string_lossy().replace('\\', "/");
    format!("http://{SCHEME}.localhost/{}", escape(&rel))
}

fn escape(path: &str) -> String {
    let mut out = String::new();
    for ch in path.chars() {
        match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '/' | '.' | '-' | '_' | '~' => out.push(ch),
            other => {
                let mut buf = [0u8; 4];
                for b in other.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    out
}

fn unescape(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&path[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn mime(path: &Path) -> &'static str {
    match path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs" | "cjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("wasm") => "application/wasm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// Answers a request for a file of the plugin folder (never outside it).
fn serve(root: &Path, uri_path: &str) -> wry::http::Response<Cow<'static, [u8]>> {
    let rel = unescape(uri_path.trim_start_matches('/'));
    let rel = Path::new(&rel);
    let inside = rel.components().all(|c| matches!(c, Component::Normal(_)));
    let file = root.join(rel);
    let found = if inside { std::fs::read(&file).ok() } else { None };
    let builder = wry::http::Response::builder().header("Access-Control-Allow-Origin", "*");
    match found {
        Some(bytes) => builder.status(200).header("Content-Type", mime(&file)).body(Cow::Owned(bytes)),
        None => builder.status(404).body(Cow::Borrowed(&b"not found"[..])),
    }
    .unwrap_or_else(|_| wry::http::Response::new(Cow::Borrowed(&b""[..])))
}

/// Script injected in a plugin page: once it has loaded, register it as the plugin.
fn plugin_script(port: &str, uuid: &str, event: &str, info: &str) -> String {
    let q = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"window.addEventListener('load', function () {{
  var connect = window.connectElgatoStreamDeckSocket || window.connectSocket;
  if (typeof connect === 'function') {{
    connect({port}, {uuid}, {event}, {info});
  }}
}});"#,
        port = port.parse::<u16>().unwrap_or(0),
        uuid = q(uuid),
        event = q(if event.is_empty() { "registerPlugin" } else { event }),
        info = q(info),
    )
}

/// Script injected in the page: once it has loaded, call the SDK entry point.
fn connect_script(port: &str, context: &str, info: &str, action_info: &str) -> String {
    let q = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"window.addEventListener('load', function () {{
  var connect = window.connectElgatoStreamDeckSocket || window.connectSocket;
  if (typeof connect === 'function') {{
    connect({port}, {ctx}, 'registerPropertyInspector', {info}, {action});
  }} else {{
    document.body.insertAdjacentHTML('afterbegin', '<p style="color:#f66;font:13px sans-serif">Esta página não usa o SDK do Stream Deck.</p>');
  }}
}});"#,
        port = port.parse::<u16>().unwrap_or(0),
        ctx = q(context),
        info = q(info),
        action = q(action_info),
    )
}

/// `--name value` and the SDK's `-name value`; `--plugin` is a flag.
fn args() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        if k == "--plugin" || k == "--hidden" {
            map.insert(k.trim_start_matches('-').into(), "1".into());
        } else if let Some(name) = k.strip_prefix("--").or_else(|| k.strip_prefix('-')) {
            map.insert(name.to_string(), it.next().unwrap_or_default());
        }
    }
    map
}

fn main() -> wry::Result<()> {
    let a = args();
    let get = |k: &str| a.get(k).cloned().unwrap_or_default();
    let html = get("html");
    if html.is_empty() {
        eprintln!("uso: portfifine-inspector --html <arquivo> --port <n> --context <ctx> --info <json> --action-info <json>");
        std::process::exit(2);
    }
    let title = if get("title").is_empty() { "Configurar plugin".to_string() } else { get("title") };
    let plugin = a.contains_key("plugin");
    // A settings page run only so it saves its defaults (see the core's plugin host).
    let hidden = plugin || a.contains_key("hidden");

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title(format!("Portfifine — {title}"))
        .with_inner_size(LogicalSize::new(440.0, 620.0))
        .with_min_inner_size(LogicalSize::new(320.0, 320.0))
        // A plugin page has nothing to show: it only talks to the core.
        .with_visible(!hidden)
        .with_window_icon(Icon::from_resource(1, None).ok())
        .build(&event_loop)
        .expect("opening window");
    let script = if plugin {
        plugin_script(&get("port"), &get("pluginUUID"), &get("registerEvent"), &get("info"))
    } else {
        connect_script(&get("port"), &get("context"), &get("info"), &get("action-info"))
    };
    let page = PathBuf::from(&html);
    let root = site_root(&page);
    let url = site_url(&root, &page);
    // WebView2 keeps its cache next to the executable unless told otherwise; that is the
    // install folder, so keep it with the user's local data instead.
    let mut context = wry::WebContext::new(
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Portfifine").join("WebView2")),
    );
    let _webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_custom_protocol(SCHEME.into(), move |_, request| serve(&root, request.uri().path()))
        .with_url(url)
        .with_initialization_script(script)
        .build(&window)?;

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            *flow = ControlFlow::Exit;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_served_from_their_plugin_folder() {
        let page = Path::new(r"C:\Users\Ana Maria\p\com.x.sdPlugin\property inspector\vol ume.html");
        let root = site_root(page);
        assert_eq!(root, Path::new(r"C:\Users\Ana Maria\p\com.x.sdPlugin"));
        assert_eq!(site_url(&root, page), "http://pf.localhost/property%20inspector/vol%20ume.html");
        assert_eq!(unescape("property%20inspector/%C3%A7.html"), "property inspector/ç.html");
        assert_eq!(serve(&root, "/../../secret.txt").status(), 404, "never outside the plugin folder");
    }

    #[test]
    fn plugin_script_registers_as_a_plugin() {
        let s = plugin_script("4321", "com.demo.cal", "", "{}");
        assert!(s.contains("connect(4321, \"com.demo.cal\", \"registerPlugin\", \"{}\")"), "{s}");
    }

    #[test]
    fn connect_script_quotes_json_arguments() {
        let s = connect_script("1234", "ctx\"1", r#"{"a":1}"#, r#"{"b":"x"}"#);
        assert!(s.contains("connect(1234, \"ctx\\\"1\", 'registerPropertyInspector', \"{\\\"a\\\":1}\""), "{s}");
    }
}
