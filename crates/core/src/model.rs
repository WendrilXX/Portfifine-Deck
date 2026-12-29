//! Persistent data: library → profiles → pages → keys. Serialised as `library.json`.
use crate::i18n::tr;

use serde::{Deserialize, Serialize};

use crate::action::{Action, MultiMode, Nav, Step};
use crate::KEY_COUNT;

pub const DEFAULT_COLOR: u32 = 0x2b2f38;
pub const LIBRARY_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Appearance {
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_color")]
    pub color: u32,
    /// Path to a PNG/JPEG/GIF/SVG used as the key image (drawn under the title). GIFs animate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Where the title goes; `None` = automatic (middle on plain keys, bottom over images).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_pos: Option<TitlePos>,
    /// Title font size in pixels on the 128 px key; `None` = automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_size: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_color: Option<u32>,
    /// Draws the title without the dark edge / dark band used for readability over pictures.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub title_plain: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TitlePos {
    Top,
    Middle,
    Bottom,
}

fn default_color() -> u32 {
    DEFAULT_COLOR
}

impl Default for Appearance {
    fn default() -> Self {
        Self { title: String::new(), color: DEFAULT_COLOR, icon: None, title_pos: None, title_size: None, title_color: None, title_plain: false }
    }
}

/// What happens on a gesture.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Behavior {
    Action { action: Action },
    /// Runs the steps in order (Elgato "Multi Action").
    Multi {
        steps: Vec<Step>,
        #[serde(default)]
        mode: MultiMode,
    },
    /// Alternates between two step lists on each trigger (Elgato "Multi Action Switch" /
    /// two-state actions). `alt` is the appearance while in the second state.
    Toggle {
        first: Vec<Step>,
        second: Vec<Step>,
        #[serde(default)]
        alt: Appearance,
    },
    /// Opens a nested 15-key layout. Key 1 becomes "Back" automatically.
    Folder { page: Page },
    Navigate { nav: Nav },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct KeySlot {
    #[serde(default)]
    pub appearance: Appearance,
    /// Runs on a short press.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tap: Option<Behavior>,
    /// Runs when the key is held for [`crate::HOLD_MS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<Behavior>,
}

impl KeySlot {
    /// New plugin contexts for every plugin action on this key (see `Page::renew_plugin_contexts`).
    pub fn renew_plugin_contexts(&mut self) {
        fn steps(list: &mut [Step]) {
            for step in list {
                if let Step::Run { action } = step {
                    renew(action);
                }
            }
        }
        fn renew(action: &mut Action) {
            if let Action::Plugin { context, .. } = action {
                *context = crate::plugin::new_context();
            }
        }
        for b in [&mut self.tap, &mut self.hold].into_iter().flatten() {
            match b {
                Behavior::Action { action } => renew(action),
                Behavior::Multi { steps: list, .. } => steps(list),
                Behavior::Toggle { first, second, .. } => {
                    steps(first);
                    steps(second);
                }
                Behavior::Folder { page } => page.renew_plugin_contexts(),
                Behavior::Navigate { .. } => {}
            }
        }
    }
}

impl KeySlot {
    pub fn with_action(title: &str, action: Action) -> Self {
        Self {
            appearance: Appearance { title: title.into(), ..Default::default() },
            tap: Some(Behavior::Action { action }),
            hold: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Page {
    #[serde(default)]
    pub keys: Vec<Option<KeySlot>>,
    /// Image or GIF spread across the whole deck behind keys that have no image of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

impl Default for Page {
    fn default() -> Self {
        Self { keys: vec![None; KEY_COUNT], background: None }
    }
}

impl Page {
    /// Gives every plugin key on the page (and in its folders) a new context, so a copy does
    /// not share settings with the original.
    pub fn renew_plugin_contexts(&mut self) {
        for slot in self.keys.iter_mut().flatten() {
            slot.renew_plugin_contexts();
        }
    }

    /// Makes sure there are exactly 15 slots, recursing into folders.
    pub fn normalize(&mut self) {
        self.keys.resize(KEY_COUNT, None);
        for slot in self.keys.iter_mut().flatten() {
            for b in [&mut slot.tap, &mut slot.hold].into_iter().flatten() {
                if let Behavior::Folder { page } = b {
                    page.normalize();
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// Executable names (e.g. `obs64.exe`) that switch to this profile when focused.
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub pages: Vec<Page>,
}

impl Profile {
    /// Calls `f` on every file path the profile uses (key images, page backgrounds, sounds),
    /// including inside folders, multi-actions and toggles. Used to export/import profiles.
    pub fn visit_paths(&mut self, f: &mut dyn FnMut(&mut String)) {
        fn action(a: &mut Action, f: &mut dyn FnMut(&mut String)) {
            if let Action::Sound { path, .. } = a {
                f(path);
            }
        }
        fn steps(list: &mut [Step], f: &mut dyn FnMut(&mut String)) {
            for s in list {
                if let Step::Run { action: a } = s {
                    action(a, f);
                }
            }
        }
        fn behavior(b: &mut Behavior, f: &mut dyn FnMut(&mut String)) {
            match b {
                Behavior::Action { action: a } => action(a, f),
                Behavior::Multi { steps: s, .. } => steps(s, f),
                Behavior::Toggle { first, second, alt } => {
                    steps(first, f);
                    steps(second, f);
                    if let Some(icon) = &mut alt.icon {
                        f(icon);
                    }
                }
                Behavior::Folder { page: p } => page(p, f),
                Behavior::Navigate { .. } => {}
            }
        }
        fn page(p: &mut Page, f: &mut dyn FnMut(&mut String)) {
            if let Some(bg) = &mut p.background {
                f(bg);
            }
            for slot in p.keys.iter_mut().flatten() {
                if let Some(icon) = &mut slot.appearance.icon {
                    f(icon);
                }
                for b in [&mut slot.tap, &mut slot.hold].into_iter().flatten() {
                    behavior(b, f);
                }
            }
        }
        for p in &mut self.pages {
            page(p, f);
        }
    }

    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self { id: id.into(), name: name.into(), apps: Vec::new(), pages: vec![Page::default()] }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    pub version: u32,
    #[serde(default = "default_brightness")]
    pub brightness: u8,
    /// Follow the Windows accent on supported side RGB strips. Opt-in for existing libraries.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sync_rgb_with_windows: bool,
    /// Turn the screens off after this many minutes without use (0 = never).
    #[serde(default)]
    pub sleep_minutes: u32,
    /// Turn the deck off automatically when the Windows display turns off or sleeps.
    #[serde(default = "default_true")]
    pub sleep_with_display: bool,
    /// Plugins the user turned off (UUIDs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_plugins: Vec<String>,
    /// Serial number of the deck to use when several are connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// How far the deck is turned clockwise: 0, 90, 180 or 270.
    #[serde(default)]
    pub rotation: u16,
    /// Interface language (Automático = the Windows language).
    #[serde(default)]
    pub language: crate::i18n::Language,
    /// OBS Studio connection.
    #[serde(default)]
    pub obs: crate::obs::ObsSettings,
    /// Profile shown at start-up and when leaving an auto-switched app.
    pub default_profile: String,
    pub profiles: Vec<Profile>,
}

fn default_brightness() -> u8 {
    80
}

fn default_true() -> bool {
    true
}

impl Default for Library {
    fn default() -> Self {
        Self {
            version: LIBRARY_VERSION,
            brightness: default_brightness(),
            sync_rgb_with_windows: false,
            sleep_minutes: 0,
            sleep_with_display: true,
            obs: Default::default(),
            rotation: 0,
            language: Default::default(),
            device: None,
            disabled_plugins: Vec::new(),
            default_profile: "default".into(),
            profiles: vec![Profile::new("default", tr("Padrão"))],
        }
    }
}

impl Library {
    /// Repairs anything a hand-edited or older file could get wrong.
    pub fn normalize(&mut self) {
        self.version = LIBRARY_VERSION;
        self.brightness = self.brightness.min(100);
        self.rotation = crate::layout::normalize(self.rotation);
        if self.profiles.is_empty() {
            self.profiles.push(Profile::new("default", tr("Padrão")));
        }
        for p in &mut self.profiles {
            if p.pages.is_empty() {
                p.pages.push(Page::default());
            }
            p.pages.iter_mut().for_each(Page::normalize);
            for app in &mut p.apps {
                *app = app.trim().to_lowercase();
            }
        }
        if !self.profiles.iter().any(|p| p.id == self.default_profile) {
            self.default_profile = self.profiles[0].id.clone();
        }
    }

    /// Settings text of the plugin action with this context, anywhere in the library.
    pub fn plugin_settings_mut(&mut self, context: &str) -> Option<&mut String> {
        fn in_steps<'a>(steps: &'a mut [Step], context: &str) -> Option<&'a mut String> {
            steps.iter_mut().find_map(|s| match s {
                Step::Run { action } => in_action(action, context),
                Step::Wait { .. } => None,
            })
        }
        fn in_action<'a>(a: &'a mut Action, context: &str) -> Option<&'a mut String> {
            match a {
                Action::Plugin { context: c, settings, .. } if c == context => Some(settings),
                _ => None,
            }
        }
        fn in_behavior<'a>(b: &'a mut Behavior, context: &str) -> Option<&'a mut String> {
            match b {
                Behavior::Action { action } => in_action(action, context),
                Behavior::Multi { steps, .. } => in_steps(steps, context),
                Behavior::Toggle { first, second, .. } => {
                    in_steps(first, context).or_else(|| in_steps(second, context))
                }
                Behavior::Folder { page } => in_page(page, context),
                Behavior::Navigate { .. } => None,
            }
        }
        fn in_page<'a>(page: &'a mut Page, context: &str) -> Option<&'a mut String> {
            page.keys.iter_mut().flatten().find_map(|slot| {
                let KeySlot { tap, hold, .. } = slot;
                tap.as_mut()
                    .and_then(|b| in_behavior(b, context))
                    .or_else(|| hold.as_mut().and_then(|b| in_behavior(b, context)))
            })
        }
        self.profiles.iter_mut().flat_map(|p| p.pages.iter_mut()).find_map(|p| in_page(p, context))
    }

    pub fn profile_index(&self, id: &str) -> Option<usize> {
        self.profiles.iter().position(|p| p.id == id)
    }

    /// Generates an id not used by any profile.
    pub fn new_profile_id(&self) -> String {
        (1..).map(|n| format!("p{n}")).find(|id| self.profile_index(id).is_none()).unwrap()
    }

    /// Parses `library.json`, or migrates the single-page `profile.json` (v1).
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(text)?;
        let mut lib = if value.get("profiles").is_some() {
            serde_json::from_value(value)?
        } else {
            migrate_v1(serde_json::from_value(value)?)
        };
        lib.normalize();
        Ok(lib)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("library is always serialisable")
    }
}

#[derive(Deserialize)]
struct V1Profile {
    #[serde(default = "default_brightness")]
    brightness: u8,
    #[serde(default)]
    keys: Vec<V1Key>,
}

#[derive(Deserialize)]
struct V1Key {
    #[serde(default)]
    label: String,
    #[serde(default = "default_color")]
    color: u32,
    #[serde(default)]
    action: Option<Action>,
}

fn migrate_v1(old: V1Profile) -> Library {
    let keys = old
        .keys
        .into_iter()
        .map(|k| {
            let empty = k.label.is_empty() && k.action.is_none() && k.color == DEFAULT_COLOR;
            (!empty).then(|| KeySlot {
                appearance: Appearance { title: k.label, color: k.color, ..Default::default() },
                tap: k.action.map(|action| Behavior::Action { action }),
                hold: None,
            })
        })
        .collect();
    let mut lib = Library::default();
    lib.brightness = old.brightness;
    lib.profiles[0].pages = vec![Page { keys, background: None }];
    lib
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{MediaKey, SpotifyCommand};

    #[test]
    fn rgb_sync_is_opt_in_for_existing_libraries_and_round_trips() {
        let mut library = Library::default();
        let old_json = library.to_json();
        assert!(!old_json.contains("sync_rgb_with_windows"));
        assert!(!Library::from_json(&old_json).unwrap().sync_rgb_with_windows);
        library.sync_rgb_with_windows = true;
        assert!(Library::from_json(&library.to_json()).unwrap().sync_rgb_with_windows);
    }

    #[test]
    fn migrates_v1_profile() {
        let v1 = r#"{"brightness":60,"keys":[
            {"label":"Mic","color":2830136,"action":{"type":"hotkey","keys":"ctrl+m"}},
            {"label":"","color":2830136,"action":null},
            {"label":"","color":2830136,"action":{"type":"spotify","command":"now_playing"}}
        ]}"#;
        let lib = Library::from_json(v1).unwrap();
        assert_eq!(lib.brightness, 60);
        let keys = &lib.profiles[0].pages[0].keys;
        assert_eq!(keys.len(), KEY_COUNT);
        assert_eq!(keys[0].as_ref().unwrap().appearance.title, "Mic");
        assert_eq!(
            keys[0].as_ref().unwrap().tap,
            Some(Behavior::Action { action: Action::Hotkey { keys: "ctrl+m".into() } })
        );
        assert!(keys[1].is_none(), "empty v1 keys become empty slots");
        assert_eq!(
            keys[2].as_ref().unwrap().tap,
            Some(Behavior::Action { action: Action::Spotify { command: SpotifyCommand::NowPlaying } })
        );
    }

    #[test]
    fn library_round_trips_and_normalizes() {
        let mut lib = Library::default();
        lib.profiles[0].apps.push("  OBS64.EXE ".into());
        lib.profiles[0].pages[0].keys[4] = Some(KeySlot {
            tap: Some(Behavior::Folder { page: Page { keys: vec![], background: None } }),
            hold: Some(Behavior::Action { action: Action::Media { key: MediaKey::Mute } }),
            ..Default::default()
        });
        let back = Library::from_json(&lib.to_json()).unwrap();
        assert_eq!(back.profiles[0].apps, vec!["obs64.exe"]);
        match &back.profiles[0].pages[0].keys[4].as_ref().unwrap().tap {
            Some(Behavior::Folder { page }) => assert_eq!(page.keys.len(), KEY_COUNT),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn repairs_dangling_default_profile() {
        let lib = Library::from_json(r#"{"version":2,"default_profile":"gone","profiles":[]}"#).unwrap();
        assert_eq!(lib.profiles.len(), 1);
        assert_eq!(lib.default_profile, lib.profiles[0].id);
    }
}
