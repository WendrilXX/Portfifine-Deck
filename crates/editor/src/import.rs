//! Imports profiles from the fifine Control Deck (StreamDock) and Elgato Stream Deck.
//! Both use the same `.sdProfile` folders: a `manifest.json` whose `Actions` are keyed by
//! "column,row", with pages and folders stored as child `.sdProfile` folders.
use deckcore::i18n::{tr, trf};

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use deckcore::{Action, Appearance, Behavior, KeySlot, MediaKey, Nav, Page, Profile, SpotifyCommand, COLS, KEY_COUNT, ROWS};
use serde_json::Value;

pub struct Report {
    pub profiles: Vec<Profile>,
    /// Names of keys whose action has no Portfifine equivalent yet (kept with image/title).
    pub unsupported: Vec<String>,
}

fn roots() -> Vec<PathBuf> {
    let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) else { return Vec::new() };
    vec![
        appdata.join("HotSpot").join("StreamDock").join("profiles"),
        appdata.join("Elgato").join("StreamDeck").join("ProfilesV2"),
    ]
}

fn read_manifest(dir: &Path) -> Option<Value> {
    let text = fs::read_to_string(dir.join("manifest.json")).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Converts every Fifine/Elgato profile found on this PC.
/// `plugin_actions` maps action UUIDs (lower-case) of installed plugins to their plugin UUID,
/// so keys that use a plugin keep working after import.
pub fn import_all(plugin_actions: HashMap<String, String>) -> Report {
    let mut report = Report { profiles: Vec::new(), unsupported: Vec::new() };
    let images = winsys::app_dir().map(|d| d.join("images"));
    for root in roots() {
        let Ok(entries) = fs::read_dir(&root) else { continue };
        let is_elgato = root.to_string_lossy().contains("Elgato");
        let source = if is_elgato { "Elgato" } else { "Fifine" };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| is_profile_dir(p)).collect();
        dirs.sort();
        for dir in dirs {
            let mut conv = Converter {
                tag: dir.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                root: dir.clone(),
                images: images.clone(),
                unsupported: Vec::new(),
                plugin_actions: plugin_actions.clone(),
                bottom_up: !is_elgato,
            };
            if let Some(mut profile) = conv.profile() {
                if profile.pages.iter().all(|p| p.keys.iter().all(Option::is_none)) {
                    continue; // empty profile: nothing worth importing
                }
                profile.name = format!("{} ({source})", profile.name);
                report.profiles.push(profile);
                report.unsupported.extend(conv.unsupported);
            }
        }
    }
    report
}

/// Most entries and bytes a shared profile may unpack to.
const ARCHIVE_ENTRIES: usize = 2000;
const ARCHIVE_BYTES: u64 = 200 * 1024 * 1024;

/// Converts a shared profile file (`.streamDockProfile` / `.streamDeckProfile`, a zip of an
/// `.sdProfile` folder). `tag` names the copied images. Returns the profile and the names of
/// keys without an equivalent.
pub fn import_archive(file: &Path, tag: &str, plugin_actions: HashMap<String, String>) -> Result<(Profile, Vec<String>), String> {
    let images = winsys::app_dir().map(|d| d.join("images"));
    let scratch = std::env::temp_dir().join(format!("portfifine-profile-{}-{tag}", std::process::id()));
    let result = import_archive_with(file, tag, &scratch, images, plugin_actions);
    let _ = fs::remove_dir_all(&scratch);
    result
}

fn import_archive_with(
    file: &Path,
    tag: &str,
    scratch: &Path,
    images: Option<PathBuf>,
    plugin_actions: HashMap<String, String>,
) -> Result<(Profile, Vec<String>), String> {
    let invalid = || tr("o arquivo não é um perfil válido").to_string();
    let reader = fs::File::open(file).map_err(|e| trf("não foi possível abrir o arquivo: {}", &[&e]))?;
    let mut zip = zip::ZipArchive::new(reader).map_err(|_| invalid())?;
    if zip.len() > ARCHIVE_ENTRIES {
        return Err(tr("o perfil tem arquivos demais").into());
    }
    let _ = fs::remove_dir_all(scratch);
    fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|_| invalid())?;
        let Some(path) = entry.enclosed_name() else { return Err(tr("o perfil contém caminhos inválidos").into()) };
        let out = scratch.join(path);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut dest = fs::File::create(&out).map_err(|e| e.to_string())?;
        let room = ARCHIVE_BYTES.saturating_sub(total);
        let copied = std::io::copy(&mut std::io::Read::take(&mut entry, room + 1), &mut dest).map_err(|e| e.to_string())?;
        total += copied;
        if total > ARCHIVE_BYTES {
            return Err(tr("o perfil é grande demais").into());
        }
    }
    // The manifest sits at the top, or inside a single `.sdProfile` folder (Elgato exports).
    let root = if scratch.join("manifest.json").is_file() {
        scratch.to_path_buf()
    } else {
        fs::read_dir(scratch)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .find(|p| is_profile_dir(p) && p.join("manifest.json").is_file())
            .ok_or_else(invalid)?
    };
    let bottom_up = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("streamDockProfile"));
    let mut conv = Converter { root, tag: tag.to_string(), images, unsupported: Vec::new(), plugin_actions, bottom_up };
    let profile = conv.profile().ok_or_else(invalid)?;
    if profile.pages.iter().all(|p| p.keys.iter().all(Option::is_none)) {
        return Err(tr("o perfil não tem teclas").into());
    }
    Ok((profile, conv.unsupported))
}

fn is_profile_dir(p: &Path) -> bool {
    p.is_dir() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sdProfile"))
}

struct Converter {
    root: PathBuf,
    /// Prefix for copied image names (keeps images of different profiles apart).
    tag: String,
    images: Option<PathBuf>,
    unsupported: Vec<String>,
    plugin_actions: HashMap<String, String>,
    /// Fifine / HotSpot StreamDock numbers rows bottom-to-top (row 0 = bottom, row 2 = top).
    bottom_up: bool,
}

impl Converter {
    fn profile(&mut self) -> Option<Profile> {
        let manifest = read_manifest(&self.root)?;
        let name = manifest["Name"].as_str().filter(|n| !n.is_empty()).unwrap_or(tr("Perfil importado")).to_string();
        let own = self.root.file_name()?.to_string_lossy().to_string();
        // Shared profiles (`.streamDockProfile`) keep their current page in the root manifest.
        let current = manifest["Pages"]["Current"].as_str().unwrap_or_default().to_string();
        let page_ids: Vec<String> = manifest["Pages"]["Pages"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let page_ids = if page_ids.is_empty() { vec![own.clone()] } else { page_ids };
        let pages = page_ids
            .iter()
            .filter_map(|id| {
                let child = self.root.join("profiles").join(id);
                let dir = if *id == own || (*id == current && !child.is_dir()) { self.root.clone() } else { child };
                self.page(&dir, false)
            })
            .collect();
        let mut profile = Profile::new("imported", name);
        profile.pages = pages;
        // Shared profiles often carry blank pages at the end.
        while profile.pages.len() > 1 && profile.pages.last().is_some_and(|p| p.keys.iter().all(Option::is_none)) {
            profile.pages.pop();
        }
        if profile.pages.is_empty() {
            profile.pages.push(Page::default());
        }
        Some(profile)
    }

    fn page(&mut self, dir: &Path, in_folder: bool) -> Option<Page> {
        let manifest = read_manifest(dir)?;
        let mut page = Page::default();
        let mut back_at: Option<usize> = None;
        if let Some(actions) = manifest["Actions"].as_object() {
            for (pos, action) in actions {
                let Some(index) = position(pos, self.bottom_up) else { continue };
                if action["Controller"].as_str().is_some_and(|c| c.eq_ignore_ascii_case("knob")) {
                    // The D6 has no dials.
                    let name = action["Name"].as_str().unwrap_or("?");
                    self.unsupported.push(format!("{name} (botão giratório)"));
                    continue;
                }
                if uuid(action).ends_with(".profile.rotate") {
                    continue; // "Scene Shift": cycles the Fifine profiles; the header chips do that here
                }
                if uuid(action).ends_with(".profile.backtoparent") {
                    back_at = Some(index);
                    continue;
                }
                page.keys[index] = self.key(action, dir);
            }
        }
        // Portfifine always puts "Back" on key 1 inside folders: move whatever was there to
        // where the old Back key was (or the first free key).
        if in_folder {
            if let Some(slot) = page.keys[0].take() {
                let target = back_at
                    .filter(|&b| b != 0)
                    .or_else(|| (1..KEY_COUNT).find(|&k| page.keys[k].is_none()));
                if let Some(t) = target {
                    page.keys[t] = Some(slot);
                } else {
                    self.unsupported.push(format!("{} (sem espaço na pasta)", slot.appearance.title));
                }
            }
        }
        Some(page)
    }

    fn key(&mut self, action: &Value, dir: &Path) -> Option<KeySlot> {
        let id = uuid(action);
        let state = action["State"].as_u64().unwrap_or(0) as usize;
        let states = action["States"].as_array();
        let look = states.and_then(|s| s.get(state).or_else(|| s.first()));
        let show_title = look.and_then(|l| l["ShowTitle"].as_bool()).unwrap_or(true);
        let title = look
            .and_then(|l| l["Title"].as_str())
            .filter(|t| show_title && !t.trim().is_empty())
            .unwrap_or("")
            .to_string();
        let settings = &action["Settings"];

        let tap: Option<Behavior> = if let Some(cmd) = spotify(&id) {
            Some(Behavior::Action { action: Action::Spotify { command: cmd } })
        } else if id.ends_with(".page.next") {
            Some(Behavior::Navigate { nav: Nav::NextPage })
        } else if id.ends_with(".page.previous") {
            Some(Behavior::Navigate { nav: Nav::PreviousPage })
        } else if id.ends_with(".profile.openchild") {
            let child = settings["ProfileUUID"].as_str().unwrap_or("");
            let page = self.page(&self.root.join("profiles").join(child), true).unwrap_or_default();
            Some(Behavior::Folder { page })
        } else if id.ends_with(".system.hotkey") {
            hotkey(settings).map(|keys| Behavior::Action { action: Action::Hotkey { keys } })
        } else if id.ends_with(".system.open") || id.ends_with(".system.website") {
            text_setting(settings, &["path", "url", "Url"]).map(|target| Behavior::Action { action: Action::Open { target, args: String::new() } })
        } else if id.ends_with(".system.text") {
            text_setting(settings, &["pastedText", "text"]).map(|text| Behavior::Action { action: Action::Text { text, enter: false } })
        } else if id.ends_with(".system.multimedia") {
            multimedia(&id, settings).map(|key| Behavior::Action { action: Action::Media { key } })
        } else if let Some(plugin) = self.plugin_actions.get(&id) {
            Some(Behavior::Action {
                action: Action::Plugin {
                    plugin: plugin.clone(),
                    action: action["UUID"].as_str().unwrap_or(&id).to_string(),
                    context: deckcore::plugin::new_context(),
                    settings: if settings.is_object() { settings.to_string() } else { "{}".into() },
                },
            })
        } else {
            None
        };

        let name = action["Name"].as_str().unwrap_or(&id).to_string();
        if tap.is_none() {
            self.unsupported.push(if title.is_empty() { name.clone() } else { format!("{name} \"{title}\"") });
        }
        // Spotify keys use Portfifine's own icons; others keep their picture.
        let icon = match &tap {
            Some(Behavior::Action { action: Action::Spotify { .. } }) | Some(Behavior::Folder { .. }) => None,
            _ => look.and_then(|l| l["Image"].as_str()).and_then(|img| self.copy_image(img, dir, &id)),
        };
        let title = if title.is_empty() && tap.is_none() && icon.is_none() { name } else { title };
        let slot = KeySlot { appearance: Appearance { title, icon, ..Default::default() }, tap, hold: None };
        (slot != KeySlot::default()).then_some(slot)
    }

    /// Finds a key image (profile Images folder or the plugin folder) and copies it into
    /// Portfifine's data folder so it survives uninstalling the original app.
    fn copy_image(&self, image: &str, dir: &Path, action_uuid: &str) -> Option<String> {
        let mut candidates = vec![dir.join("Images").join(image), dir.join(image), self.root.join("Images").join(image)];
        if let Some((plugin, _)) = action_uuid.rsplit_once('.') {
            for base in roots().iter().filter_map(|r| r.parent()).map(|p| p.join("plugins").join(format!("{plugin}.sdPlugin"))) {
                candidates.push(base.join(image));
            }
        }
        let found = candidates.into_iter().find_map(|c| {
            if c.is_file() {
                return Some(c);
            }
            ["png", "jpg", "gif", "svg"].iter().map(|e| c.with_extension(e)).find(|p| p.is_file())
        })?;
        let dest_dir = self.images.as_ref()?;
        fs::create_dir_all(dest_dir).ok()?;
        let dest = dest_dir.join(format!("{}-{}", self.tag, found.file_name()?.to_string_lossy()));
        fs::copy(&found, &dest).ok()?;
        Some(dest.to_string_lossy().into_owned())
    }
}

fn uuid(action: &Value) -> String {
    action["UUID"].as_str().unwrap_or_default().to_lowercase()
}

/// "column,row" → key index, ignoring positions outside the 3×5 deck.
fn position(pos: &str, bottom_up: bool) -> Option<usize> {
    let (c, r) = pos.split_once(',')?;
    let (c, r): (usize, usize) = (c.trim().parse().ok()?, r.trim().parse().ok()?);
    if c < COLS && r < ROWS {
        let row = if bottom_up { ROWS - 1 - r } else { r };
        Some(row * COLS + c)
    } else {
        None
    }
}

fn spotify(id: &str) -> Option<SpotifyCommand> {
    let cmd = id.strip_prefix("com.wendril.spotify.")?;
    Some(match cmd {
        "open" => SpotifyCommand::Open,
        "playpause" | "play" | "pause" => SpotifyCommand::PlayPause,
        "next" => SpotifyCommand::Next,
        "previous" => SpotifyCommand::Previous,
        "volup" => SpotifyCommand::VolumeUp,
        "voldown" => SpotifyCommand::VolumeDown,
        "mute" => SpotifyCommand::Mute,
        "nowplaying" => SpotifyCommand::NowPlaying,
        _ => return None,
    })
}

fn text_setting(settings: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| settings[*k].as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Multimedia action index. Fifine/StreamDock and Elgato number the commands differently.
fn multimedia(id: &str, settings: &Value) -> Option<MediaKey> {
    let idx = settings["actionIdx"].as_u64()?;
    if id.starts_with("com.hotspot.") {
        return Some(match idx {
            0 => MediaKey::Previous,
            1 => MediaKey::PlayPause,
            2 => MediaKey::Next,
            3 => MediaKey::Stop,
            4 => MediaKey::Mute,
            5 => MediaKey::VolumeUp,
            6 => MediaKey::VolumeDown,
            _ => return None,
        });
    }
    Some(match idx {
        0 => MediaKey::PlayPause,
        1 => MediaKey::Next,
        2 => MediaKey::Previous,
        3 => MediaKey::Mute,
        4 => MediaKey::VolumeUp,
        5 => MediaKey::VolumeDown,
        _ => return None,
    })
}

/// Elgato hotkey settings: `Hotkeys: [{ KeyCtrl, KeyShift, KeyOption, KeyCmd, VKeyCode }]`.
fn hotkey(settings: &Value) -> Option<String> {
    let h = settings["Hotkeys"].as_array()?.iter().find(|h| h["VKeyCode"].as_i64().is_some_and(|v| v > 0))?;
    let vk = h["VKeyCode"].as_i64()? as u16;
    let mut parts = Vec::new();
    for (flag, name) in [("KeyCtrl", "ctrl"), ("KeyShift", "shift"), ("KeyOption", "alt"), ("KeyCmd", "win")] {
        if h[flag].as_bool().unwrap_or(false) {
            parts.push(name.to_string());
        }
    }
    parts.push(vk_name(vk)?);
    Some(parts.join("+"))
}

fn vk_name(vk: u16) -> Option<String> {
    Some(match vk {
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_ascii_lowercase().to_string(),
        0x70..=0x87 => format!("f{}", vk - 0x6F),
        0x0D => "enter".into(),
        0x1B => "esc".into(),
        0x09 => "tab".into(),
        0x20 => "space".into(),
        0x08 => "backspace".into(),
        0x2E => "delete".into(),
        0x2D => "insert".into(),
        0x24 => "home".into(),
        0x23 => "end".into(),
        0x21 => "pageup".into(),
        0x22 => "pagedown".into(),
        0x25 => "left".into(),
        0x26 => "up".into(),
        0x27 => "right".into(),
        0x28 => "down".into(),
        0x2C => "printscreen".into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, json: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("manifest.json"), json).unwrap();
    }

    #[test]
    fn converts_a_fifine_profile_with_folder_and_spotify() {
        let root = std::env::temp_dir().join(format!("pf-import-{}", std::process::id())).join("ROOT.sdProfile");
        let _ = fs::remove_dir_all(&root);
        write(
            &root,
            r#"{"Name":"Scenes 1","Pages":{"Pages":["ROOT.sdProfile"]},"Actions":{
                "4,0":{"UUID":"com.hotspot.streamdock.page.next","Name":"Next page","States":[{}]},
                "4,1":{"UUID":"com.hotspot.streamdock.profile.openchild","Name":"Create Folder","Settings":{"ProfileUUID":"CHILD.sdProfile"},"States":[{}]},
                "3,0":{"UUID":"com.hotspot.streamdock.device.devsleep","Name":"devsleep","States":[{}]},
                "2,2":{"UUID":"com.demo.tool.Act","Name":"Tool","Settings":{"level":7},"States":[{}]},
                "0,2":{"UUID":"com.elgato.streamdeck.system.hotkey","Name":"Hotkey","Settings":{"Hotkeys":[{"KeyCtrl":true,"KeyShift":true,"VKeyCode":77},{"VKeyCode":-1}]},"States":[{"Title":"Mic","ShowTitle":true}]}
            }}"#,
        );
        write(
            &root.join("profiles").join("CHILD.sdProfile"),
            r#"{"Actions":{
                "0,0":{"UUID":"com.wendril.spotify.open","Name":"Abrir Spotify","States":[{}]},
                "0,2":{"UUID":"com.hotspot.streamdock.profile.backtoparent","Name":"Open Folder","States":[{}]},
                "4,2":{"UUID":"com.wendril.spotify.nowplaying","Name":"Now Playing","States":[{}]}
            }}"#,
        );
        let mut plugin_actions = HashMap::new();
        plugin_actions.insert("com.demo.tool.act".to_string(), "com.demo.tool".to_string());
        let mut conv = Converter { root: root.clone(), tag: "t".into(), images: None, unsupported: Vec::new(), plugin_actions, bottom_up: false };
        let p = conv.profile().unwrap();
        let keys = &p.pages[0].keys;
        assert_eq!(p.name, "Scenes 1");
        assert_eq!(keys[4].as_ref().unwrap().tap, Some(Behavior::Navigate { nav: Nav::NextPage }));
        let hk = keys[10].as_ref().unwrap();
        assert_eq!(hk.tap, Some(Behavior::Action { action: Action::Hotkey { keys: "ctrl+shift+m".into() } }));
        assert_eq!(hk.appearance.title, "Mic");
        // Unsupported action keeps a visible key with its name, and is reported.
        assert_eq!(keys[3].as_ref().unwrap().appearance.title, "devsleep");
        assert_eq!(conv.unsupported, vec!["devsleep".to_string()], "installed plugin actions are not unsupported");
        match &keys[12].as_ref().unwrap().tap {
            Some(Behavior::Action { action: Action::Plugin { plugin, action, settings, .. } }) => {
                assert_eq!((plugin.as_str(), action.as_str()), ("com.demo.tool", "com.demo.tool.Act"));
                assert_eq!(settings, r#"{"level":7}"#, "settings carried over");
            }
            other => panic!("expected plugin action, got {other:?}"),
        }
        // Folder: Spotify "open" moved off key 1 to where Back was (row 2, col 0 → index 10).
        match &keys[9].as_ref().unwrap().tap {
            Some(Behavior::Folder { page }) => {
                assert!(page.keys[0].is_none());
                assert_eq!(page.keys[10].as_ref().unwrap().tap, Some(Behavior::Action { action: Action::Spotify { command: SpotifyCommand::Open } }));
                assert_eq!(page.keys[14].as_ref().unwrap().tap, Some(Behavior::Action { action: Action::Spotify { command: SpotifyCommand::NowPlaying } }));
            }
            other => panic!("expected folder, got {other:?}"),
        }
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn converts_a_shared_streamdock_profile() {
        let base = std::env::temp_dir().join(format!("pf-shared-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let file = base.join("Music.streamDockProfile");
        let mut zip = zip::ZipWriter::new(fs::File::create(&file).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        let files: [(&str, &[u8]); 4] = [
            (
                "manifest.json",
                br#"{"Name":"Music","Pages":{"Current":"MAIN.sdProfile","Pages":["MAIN.sdProfile","EMPTY.sdProfile"]},"Actions":{
                    "0,0":{"UUID":"com.hotspot.streamdock.system.multimedia","Name":"Multimedia","Settings":{"actionIdx":6},"States":[{"Image":"VOL.png"}]},
                    "1,0":{"UUID":"com.hotspot.streamdock.system.multimedia","Name":"Multimedia","Settings":{"actionIdx":0},"States":[{}]},
                    "2,0":{"UUID":"com.hotspot.streamdock.system.hotkey","Controller":"Knob","Name":"Zoom","Settings":{},"States":[{}]}
                }}"#,
            ),
            ("Images/VOL.png", b"png"),
            ("profiles/EMPTY.sdProfile/manifest.json", br#"{"Actions":{}}"#),
            ("profiles/OTHER.sdProfile/manifest.json", br#"{"Actions":{}}"#),
        ];
        for (name, data) in files {
            zip.start_file(name, opts).unwrap();
            std::io::Write::write_all(&mut zip, data).unwrap();
        }
        zip.finish().unwrap();

        let images = base.join("images");
        let (p, unsupported) = import_archive_with(&file, "store1", &base.join("x"), Some(images.clone()), HashMap::new()).unwrap();
        assert_eq!(p.name, "Music");
        assert_eq!(p.pages.len(), 1, "trailing blank page dropped");
        let keys = &p.pages[0].keys;
        // StreamDock row 0 is the bottom row (index 10..14 on a 3×5 deck).
        let vol = keys[10].as_ref().unwrap();
        assert_eq!(vol.tap, Some(Behavior::Action { action: Action::Media { key: MediaKey::VolumeDown } }));
        assert!(vol.appearance.icon.as_deref().is_some_and(|i| i.ends_with("store1-VOL.png")), "image copied from the root Images folder");
        assert_eq!(keys[11].as_ref().unwrap().tap, Some(Behavior::Action { action: Action::Media { key: MediaKey::Previous } }));
        assert!(keys[12].is_none(), "dial actions skipped");
        assert_eq!(unsupported, vec!["Zoom (botão giratório)".to_string()]);

        // Not a zip / zip without a profile.
        fs::write(base.join("bad.streamDockProfile"), b"nope").unwrap();
        assert!(import_archive_with(&base.join("bad.streamDockProfile"), "b", &base.join("y"), None, HashMap::new()).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    /// Converts real store profiles: `PROFILE_PROBE=<folder with .zip/.streamDockProfile files>`.
    #[test]
    #[ignore]
    fn store_profiles_convert() {
        let dir = PathBuf::from(std::env::var("PROFILE_PROBE").expect("PROFILE_PROBE"));
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if !path.extension().is_some_and(|e| e == "zip" || e == "streamDockProfile") {
                continue;
            }
            let out = dir.join("out");
            let (p, unsupported) = import_archive_with(&path, "probe", &dir.join("scratch"), Some(out), HashMap::new()).unwrap();
            let keys: usize = p.pages.iter().map(|pg| pg.keys.iter().flatten().count()).sum();
            let with_action: usize = p.pages.iter().map(|pg| pg.keys.iter().flatten().filter(|k| k.tap.is_some()).count()).sum();
            let icons: usize = p.pages.iter().map(|pg| pg.keys.iter().flatten().filter(|k| k.appearance.icon.is_some()).count()).sum();
            println!("{}: \"{}\" pages={} keys={keys} actions={with_action} icons={icons} unsupported={unsupported:?}", path.display(), p.name, p.pages.len());
        }
    }
}
