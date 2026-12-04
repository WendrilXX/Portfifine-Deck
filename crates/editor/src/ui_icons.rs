//! The editor's own line icons (SVG, drawn in one colour by GPUI), embedded in the exe.

use std::borrow::Cow;

use gpui::{svg, SharedString, Styled, Svg};

macro_rules! embedded {
    ($($name:literal),* $(,)?) => {
        fn bytes(name: &str) -> Option<&'static [u8]> {
            match name {
                $($name => Some(include_bytes!(concat!("../assets/icons/", $name, ".svg"))),)*
                _ => None,
            }
        }
        const NAMES: &[&str] = &[$($name),*];
    };
}

embedded![
    "activity",
    "power",
    "headphones",
    "phone",
    "phone-off",
    "timer",
    "arrow-left",
    "arrow-right",
    "broadcast",
    "calculator",
    "carousel",
    "check",
    "chevron-down",
    "deck",
    "square",
    "pencil",
    "save",
    "trash",
    "win-close",
    "win-max",
    "win-min",
    "win-restore",
    "chevron-left",
    "chevron-right",
    "clapper",
    "cursor",
    "eye",
    "folder",
    "hash",
    "help",
    "image",
    "keyboard",
    "layers",
    "list",
    "lock",
    "mic",
    "monitor",
    "moon",
    "mouse",
    "music",
    "open",
    "pause",
    "play",
    "record",
    "repeat",
    "replay",
    "screenshot",
    "scroll",
    "settings",
    "shuffle",
    "skip-next",
    "skip-prev",
    "speaker",
    "stop",
    "sun",
    "sun-dim",
    "toggle",
    "type",
    "undo",
    "video",
    "volume",
    "volume-low",
    "volume-x",
    "x",
    "zap",
];

/// The app icon (tools/make_icon.py), shown in full colour in the title bar.
pub const LOGO: &str = "logo.png";

/// Serves `icons/<name>.svg` and the logo to GPUI.
pub struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path == LOGO {
            return Ok(Some(Cow::Borrowed(include_bytes!("../assets/logo.png"))));
        }
        let name = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg"));
        Ok(name.and_then(bytes).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(if path.trim_end_matches('/') == "icons" {
            NAMES.iter().map(|n| SharedString::from(format!("icons/{n}.svg"))).collect()
        } else {
            Vec::new()
        })
    }
}

/// The app icon. Built as an embedded resource on purpose: GPUI reads a bare "logo.png" string
/// as a URL (it parses as one) and would try to download it.
pub fn logo() -> gpui::Img {
    gpui::img(gpui::ImageSource::Resource(gpui::Resource::Embedded(LOGO.into())))
}

/// A line icon, 16 px by default; colour it with `text_color`.
pub fn icon(name: &'static str) -> Svg {
    debug_assert!(bytes(name).is_some(), "missing icon {name}");
    svg().path(format!("icons/{name}.svg")).size_4().flex_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_icons_are_embedded() {
        for name in deckcore::symbol::NAMES {
            assert!(bytes(name).is_some(), "{name}.svg is drawn on keys but not embedded in the editor");
        }
    }
    use gpui::AssetSource;

    #[test]
    fn every_icon_loads_and_is_svg() {
        for name in NAMES {
            let data = Assets.load(&format!("icons/{name}.svg")).unwrap().unwrap();
            assert!(std::str::from_utf8(&data).unwrap().starts_with("<svg"), "{name}");
        }
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }
}
