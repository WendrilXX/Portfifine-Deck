//! `portfifine.exe` — the always-on core. Owns the deck, the engine, the actions and the tray
//! icon, with no UI toolkit loaded. The editor (`portfifine-editor.exe`) is a separate process
//! started on demand; see `docs/ARCHITECTURE.md`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod audio;
mod device;
mod discord;
mod hub;
mod keyart;
mod media;
mod host;
mod obs;
mod plugins;
mod powertoys;
mod services;
mod sound;
mod spotify;
mod storage;
mod tray;

use std::thread;

use deckcore::ipc::Event;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostThreadMessageW, TranslateMessage, MSG, WM_QUIT,
};

use hub::Hub;

fn main() {
    winsys::log::init("core");
    deckcore::i18n::set_system(&winsys::ui_language());
    deckcore::i18n::apply(storage::load().language);
    let show_requests = match winsys::claim_instance("Core") {
        winsys::Instance::Primary(rx) => rx,
        winsys::Instance::Secondary => {
            winsys::log::info("core already running; asked it to open the editor");
            return;
        }
    };

    let hub = Hub::new();
    let (inputs, plugin_host) = services::start(hub.clone());
    if let Err(e) = hub.serve(inputs) {
        winsys::log::warn(format!("editor link unavailable: {e}"));
    }

    // A second launch of portfifine.exe means "open the editor".
    {
        let hub = hub.clone();
        thread::Builder::new()
            .name("show-requests".into())
            .spawn(move || {
                while show_requests.recv_blocking().is_ok() {
                    hub.open_editor();
                }
            })
            .expect("spawning show-request thread");
    }

    let main_thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let tray = {
        let (show_hub, quit_hub) = (hub.clone(), hub.clone());
        let quit_host = plugin_host.clone();
        tray::create(
            move || show_hub.open_editor(),
            move || {
                winsys::log::info("quit from the tray");
                quit_hub.send(Event::Shutdown);
                if let Some(h) = &quit_host {
                    h.shutdown();
                }
                unsafe { PostThreadMessageW(main_thread, WM_QUIT, 0, 0) };
            },
        )
    };
    if let Err(e) = &tray {
        winsys::log::warn(format!("tray icon unavailable: {e}"));
    }
    deckcore::i18n::on_change(tray::language_changed);

    if !winsys::started_in_background() {
        hub.open_editor();
    }

    // Win32 message loop: drives the tray icon and its menu until "Sair".
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.hwnd.is_null() && msg.message == tray::WM_RETRANSLATE {
                if let Ok(icon) = &tray {
                    tray::retranslate(icon);
                }
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(tray);
    if let Some(h) = &plugin_host {
        h.shutdown();
    }
}
