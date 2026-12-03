//! `portfifine-inspector.exe` — shows a plugin's settings page (Property Inspector, HTML) in a
//! small WebView2 window and connects it to the Portfifine plugin host the same way the
//! Stream Deck app does: `connectElgatoStreamDeckSocket(port, uuid, "registerPropertyInspector",
//! info, actionInfo)`.
//!
//! Started by the editor:
//! `portfifine-inspector --html <file> --port <n> --context <ctx> --info <json> --action-info <json> --title <text>`

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

/// `file:///C:/a%20b/c.html` from a Windows path.
fn file_url(path: &str) -> String {
    let mut out = String::from("file:///");
    for ch in path.replace('\\', "/").chars() {
        match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '/' | ':' | '.' | '-' | '_' | '~' => out.push(ch),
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

fn args() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        if let Some(name) = k.strip_prefix("--") {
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

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title(format!("Portfifine — {title}"))
        .with_inner_size(LogicalSize::new(440.0, 620.0))
        .with_min_inner_size(LogicalSize::new(320.0, 320.0))
        .build(&event_loop)
        .expect("opening window");
    let _webview = WebViewBuilder::new()
        .with_url(file_url(&html))
        .with_initialization_script(connect_script(&get("port"), &get("context"), &get("info"), &get("action-info")))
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
    fn file_urls_escape_spaces_and_unicode() {
        assert_eq!(
            file_url(r"C:\Users\Ana Maria\property inspector\vol ume.html"),
            "file:///C:/Users/Ana%20Maria/property%20inspector/vol%20ume.html"
        );
        assert_eq!(file_url(r"C:\x\ç.html"), "file:///C:/x/%C3%A7.html");
    }

    #[test]
    fn connect_script_quotes_json_arguments() {
        let s = connect_script("1234", "ctx\"1", r#"{"a":1}"#, r#"{"b":"x"}"#);
        assert!(s.contains("connect(1234, \"ctx\\\"1\", 'registerPropertyInspector', \"{\\\"a\\\":1}\""), "{s}");
    }
}
