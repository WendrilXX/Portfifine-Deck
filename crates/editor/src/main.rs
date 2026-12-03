//! `portfifine-editor.exe` — the editor window. Started on demand by the core (tray icon) or
//! by the user; edits go to the core over IPC and the process exits when the window closes.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod catalog;
mod edit;
mod icons;
mod import;
mod ipc_client;
mod keycap;
mod plugin_install;
mod profile_file;
mod store;
mod studio;
mod text_input;
mod theme;
mod ui_icons;
mod update;

use std::time::Duration;

use deckcore::ipc::Event;
use ipc_client::CoreMsg;
use gpui::{prelude::*, px, size, App, Application, Bounds, Focusable, TitlebarOptions, WindowBounds, WindowOptions};

use studio::DeckStudio;

fn debug() -> bool {
    std::env::var_os("PORTFIFINE_DEBUG").is_some()
}

fn main() {
    winsys::log::init("editor");
    deckcore::i18n::set_system(&winsys::ui_language());
    let focus_requests = match winsys::claim_instance("Editor") {
        winsys::Instance::Primary(rx) => rx,
        winsys::Instance::Secondary => {
            // Logged so an editor that "closes by itself" can be told apart from a crash.
            winsys::log::info("another editor is already open; asked it to show its window");
            return;
        }
    };
    let core = match ipc_client::connect() {
        Ok(link) => link,
        Err(e) => {
            winsys::log::warn(format!("could not reach the core: {e}"));
            std::process::exit(1);
        }
    };

    Application::new().with_assets(ui_icons::Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        studio::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1320.), px(860.)), cx);
        let (snapshot, requests, events) = (core.snapshot, core.requests, core.events);
        let handle = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions { title: Some("Portfifine".into()), appears_transparent: true, ..Default::default() }),
                    // Below this the deck, the inspector and the side panel no longer fit side by side.
                    window_min_size: Some(size(px(1120.), px(760.))),
                    ..Default::default()
                },
                |window, cx| {
                    // Our title bar replaced Windows' one; its 1 px frame follows suit.
                    if let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) {
                        if let raw_window_handle::RawWindowHandle::Win32(h) = handle.as_raw() {
                            winsys::set_border_color(h.hwnd.get(), theme::BORDER);
                        }
                    }
                    let view = cx.new(|cx| DeckStudio::new(snapshot, requests, cx));
                    let focus = view.read(cx).focus_handle(cx);
                    window.focus(&focus);
                    view
                },
            )
            .expect("opening window");

        // Events from the core. If the link drops without a Shutdown the core crashed:
        // restart it and reconnect (retrying every 3 s).
        cx.spawn(async move |cx| {
            let mut events = events;
            loop {
                while let Ok(msg) = events.recv().await {
                    let event = match msg {
                        CoreMsg::Event(e) => e,
                        CoreMsg::Lost => break,
                    };
                    if debug() {
                        let name = match &event {
                            Event::Snapshot { .. } => "snapshot".to_string(),
                            other => format!("{other:?}"),
                        };
                        eprintln!("evento do núcleo: {name}");
                    }
                    let quit = matches!(event, Event::Shutdown);
                    let _ = handle.update(cx, |view, window, cx| view.on_event(event, window, cx));
                    if quit {
                        winsys::log::info("core shut down; closing the editor");
                        let _ = cx.update(|cx| cx.quit());
                        return;
                    }
                }
                winsys::log::warn("lost the connection to the core; restarting it");
                if handle.update(cx, |view, _, cx| view.core_lost(cx)).is_err() {
                    return;
                }
                loop {
                    let attempt = cx.background_executor().spawn(async { ipc_client::connect() }).await;
                    match attempt {
                        Ok(link) => {
                            winsys::log::info("reconnected to the core");
                            let (snapshot, requests) = (link.snapshot, link.requests);
                            let _ = handle.update(cx, |view, _, cx| view.core_restored(snapshot, requests, cx));
                            events = link.events;
                            break;
                        }
                        Err(e) => {
                            winsys::log::warn(format!("core restart failed: {e}"));
                            cx.background_executor().timer(Duration::from_secs(3)).await;
                        }
                    }
                }
            }
        })
        .detach();

        // Another launch of the editor: bring this window forward.
        cx.spawn(async move |cx| {
            while focus_requests.recv().await.is_ok() {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            }
        })
        .detach();

        // Closing the window ends the editor process (the core keeps the deck running).
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                winsys::log::info("editor window closed");
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
