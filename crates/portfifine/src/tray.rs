//! Notification-area icon: left click / double click opens the editor, the menu can quit.
//! Must be created on the thread that runs the Win32 message loop (see `main`).
use deckcore::i18n::tr;

use std::sync::Arc;

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// Creates the icon. Keep the returned value alive for as long as the icon should show.
pub fn create(
    on_show: impl Fn() + Send + Sync + 'static,
    on_quit: impl Fn() + Send + Sync + 'static,
) -> Result<TrayIcon, String> {
    let show = MenuItem::new(tr("Abrir Portfifine"), true, None);
    let autostart = CheckMenuItem::new(tr("Iniciar com o Windows"), true, winsys::autostart_enabled(), None);
    let quit = MenuItem::new(tr("Sair (o deck para)"), true, None);
    let menu = Menu::new();
    menu.append_items(&[&show, &autostart, &PredefinedMenuItem::separator(), &quit]).map_err(|e| e.to_string())?;

    let (show_id, auto_id, quit_id) = (show.id().clone(), autostart.id().clone(), quit.id().clone());
    let on_show = Arc::new(on_show);
    let menu_show = on_show.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        if event.id == show_id {
            menu_show();
        } else if event.id == auto_id {
            // The menu ticks/unticks the item itself; mirror that in the Windows "Run" key.
            let on = !winsys::autostart_enabled();
            let result = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| winsys::set_autostart(on, &exe));
            match result {
                Ok(()) => winsys::log::info(format!("start with Windows: {on}")),
                Err(e) => winsys::log::warn(format!("could not change start with Windows: {e}")),
            }
        } else if event.id == quit_id {
            on_quit();
        }
    })));

    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        let open = matches!(
            event,
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
        );
        if open {
            on_show();
        }
    }));

    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(tr("Portfifine — deck ativo (clique para editar)"))
        .with_icon(icon())
        .build()
        .map_err(|e| e.to_string())
}

/// The app icon embedded in the executable (resource 1, see build.rs), at the tray's size.
fn icon() -> Icon {
    Icon::from_resource(1, None).unwrap_or_else(|_| {
        // Only without the resource (a build without the Windows SDK): a plain blue square.
        let rgba = [0x5b, 0x8c, 0xff, 0xff].repeat(16 * 16);
        Icon::from_rgba(rgba, 16, 16).expect("valid icon size")
    })
}
