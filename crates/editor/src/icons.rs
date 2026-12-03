//! Icon packs in the Elgato `.sdIconPack` format: finds installed packs (Portfifine, Fifine
//! StreamDock and Elgato folders) and imports `.streamDeckIconPack` files.
use deckcore::i18n::{tr, trf};

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct Icon {
    /// Clean display name ("channel down").
    pub name: String,
    pub path: PathBuf,
    /// Lower-case words of the name.
    words: Vec<String>,
    /// Lower-case words of the category prefix ("016-DISCORD_…" → "discord").
    category: Vec<String>,
    /// Lower-case tags.
    tags: Vec<String>,
}

fn split_words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

impl Icon {
    /// Builds an icon from a pack entry, cleaning names such as `016-DISCORD_channel-down.jpg`
    /// (number, category and file extension) into "channel down" in category "discord".
    pub fn new(raw_name: &str, path: PathBuf, tags: &[String]) -> Self {
        let mut base = raw_name.trim();
        if let Some((stem, ext)) = base.rsplit_once('.') {
            if matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp") {
                base = stem;
            }
        }
        // Leading "NNN-" ordering number.
        let digits = base.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && base[digits..].starts_with('-') {
            base = &base[digits + 1..];
        }
        // "CATEGORY_name": an all-caps prefix before the first underscore.
        let (category, name) = match base.split_once('_') {
            Some((cat, rest)) if !cat.is_empty() && !rest.is_empty() && cat.chars().all(|c| !c.is_lowercase()) => {
                (split_words(cat), rest)
            }
            _ => (Vec::new(), base),
        };
        let words = split_words(name);
        let display = if words.is_empty() { name.to_string() } else { words.join(" ") };
        Self { name: display, path, words, category, tags: tags.iter().flat_map(|t| split_words(t)).collect() }
    }

    /// Relevance for a search (higher is better); `None` when some query word does not match.
    /// Every query word must match the start of a word in the name, category or tags.
    pub fn score(&self, query: &[String]) -> Option<u32> {
        if query.is_empty() {
            return Some(0);
        }
        let mut total = 0;
        for q in query {
            let best = self
                .words
                .iter()
                .map(|w| if w == q { 40 } else if w.starts_with(q.as_str()) { 25 } else { 0 })
                .chain(self.tags.iter().map(|t| if t == q { 15 } else if t.starts_with(q.as_str()) { 8 } else { 0 }))
                .chain(self.category.iter().map(|c| if c == q { 10 } else if c.starts_with(q.as_str()) { 5 } else { 0 }))
                .max()
                .unwrap_or(0);
            if best == 0 {
                return None;
            }
            total += best;
        }
        // Whole name typed exactly: best possible match.
        if query.join(" ") == self.words.join(" ") {
            total += 100;
        }
        Some(total)
    }
}

/// Splits what the user typed into lower-case words.
pub fn query_words(text: &str) -> Vec<String> {
    split_words(text)
}

#[derive(Debug, Clone)]
pub struct Pack {
    pub name: String,
    pub icons: Vec<Icon>,
    /// The pack's folder.
    pub dir: PathBuf,
}

impl Pack {
    /// Packs in Portfifine's own folder (from the store or a file) can be removed here; packs
    /// that belong to the Fifine or Elgato apps are left to them.
    pub fn removable(&self) -> bool {
        own_dir().is_some_and(|own| self.dir.parent() == Some(own.as_path()))
    }
}

/// Deletes a pack installed by Portfifine.
pub fn remove(pack: &Pack) -> Result<(), String> {
    if !pack.removable() {
        return Err(tr("este pacote é de outro app").into());
    }
    fs::remove_dir_all(&pack.dir).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Manifest {
    name: String,
    /// Folder with the images (`icons` when missing).
    #[serde(default)]
    images: Option<String>,
}

#[derive(Deserialize)]
struct IconEntry {
    path: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    tags: Vec<String>,
}

/// Where Portfifine keeps imported packs.
pub fn own_dir() -> Option<PathBuf> {
    winsys::app_dir().map(|d| d.join("icons"))
}

fn roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = own_dir().into_iter().collect();
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        roots.push(appdata.join("HotSpot").join("StreamDock").join("icons"));
        roots.push(appdata.join("Elgato").join("StreamDeck").join("IconPacks"));
    }
    roots
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

fn load_pack(dir: &Path) -> Option<Pack> {
    let manifest: Manifest = read_json(&dir.join("manifest.json"))?;
    let folder = manifest.images.clone().filter(|f| !f.is_empty() && !f.contains("..")).unwrap_or_else(|| "icons".into());
    let mut entries: Vec<IconEntry> = read_json(&dir.join("icons.json")).unwrap_or_default();
    if entries.is_empty() {
        // Packs from the StreamDock store often have no icons.json: list the image files.
        let mut files: Vec<String> = fs::read_dir(dir.join(&folder))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_file())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| {
                let l = n.to_ascii_lowercase();
                [".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp"].iter().any(|x| l.ends_with(x))
            })
            .collect();
        files.sort();
        entries = files.into_iter().map(|path| IconEntry { path, name: String::new(), tags: Vec::new() }).collect();
    }
    let icons = entries
        .into_iter()
        .filter_map(|e| {
            let path = dir.join(&folder).join(&e.path);
            path.exists().then(|| {
                let raw = if e.name.is_empty() { e.path.as_str() } else { e.name.as_str() };
                Icon::new(raw, path.clone(), &e.tags)
            })
        })
        .collect();
    Some(Pack { name: manifest.name, icons, dir: dir.to_path_buf() })
}

/// All installed packs; a pack present in several places is listed once (Portfifine first).
pub fn scan() -> Vec<Pack> {
    let mut seen = HashSet::new();
    let mut packs = Vec::new();
    for root in roots() {
        let Ok(dirs) = fs::read_dir(&root) else { continue };
        let mut found: Vec<PathBuf> = dirs.flatten().map(|d| d.path()).filter(|p| p.is_dir()).collect();
        found.sort();
        for dir in found {
            let key = dir.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !key.ends_with(".sdiconpack") || !seen.insert(key) {
                continue;
            }
            if let Some(pack) = load_pack(&dir) {
                packs.push(pack);
            }
        }
    }
    packs
}

/// Extracts a `.streamDeckIconPack` (a zip with one `*.sdIconPack` folder) into Portfifine's
/// icon folder. Returns the pack name.
pub fn import(file: &Path) -> Result<String, String> {
    let dest = own_dir().ok_or(tr("APPDATA não definido"))?;
    import_into(file, &dest)
}

fn import_into(file: &Path, dest: &Path) -> Result<String, String> {
    let reader = fs::File::open(file).map_err(|e| trf("não foi possível abrir o arquivo: {}", &[&e]))?;
    let mut zip = zip::ZipArchive::new(reader).map_err(|_| deckcore::i18n::tr("o arquivo não é um pacote de ícones válido").to_string())?;

    // Find the single top-level *.sdIconPack folder.
    let mut top: Option<String> = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(path) = entry.enclosed_name() else { return Err(tr("o pacote contém caminhos inválidos").into()) };
        if let Some(Component::Normal(first)) = path.components().next() {
            let first = first.to_string_lossy().to_string();
            if first.to_lowercase().ends_with(".sdiconpack") {
                top.get_or_insert(first);
            }
        }
    }
    let top = top.ok_or(tr("o arquivo não contém uma pasta .sdIconPack"))?;
    let target = dest.join(&top);
    let staging = dest.join(format!("{top}.importing"));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;

    let result = (|| -> io::Result<()> {
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(io::Error::other)?;
            let Some(path) = entry.enclosed_name() else { continue };
            let Ok(rel) = path.strip_prefix(&top) else { continue }; // ignore anything outside the pack
            let out = staging.join(rel);
            if entry.is_dir() {
                fs::create_dir_all(&out)?;
            } else {
                if let Some(parent) = out.parent() {
                    fs::create_dir_all(parent)?;
                }
                io::copy(&mut entry, &mut fs::File::create(&out)?)?;
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(trf("falha ao extrair: {}", &[&e]));
    }
    let Some(pack) = load_pack(&staging) else {
        let _ = fs::remove_dir_all(&staging);
        return Err(tr("o pacote não tem manifest.json válido").into());
    };
    let _ = fs::remove_dir_all(&target);
    fs::rename(&staging, &target).map_err(|e| e.to_string())?;
    Ok(pack.name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("portfifine-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn make_pack(path: &Path, extra: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        let mut files: Vec<(&str, &[u8])> = vec![
            ("demo.sdIconPack/manifest.json", br#"{"Name":"Demo","Version":"1"}"#),
            ("demo.sdIconPack/icons.json", br#"[{"path":"a.png","name":"Alpha","tags":["mic"]}]"#),
            ("demo.sdIconPack/icons/a.png", b"png"),
        ];
        files.extend_from_slice(extra);
        for (name, data) in files {
            zip.start_file(name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn packs_without_icons_json_list_their_images() {
        let dir = temp_dir("noindex");
        let pack = dir.join("x.sdIconPack");
        fs::create_dir_all(pack.join("art")).unwrap();
        fs::write(pack.join("manifest.json"), r#"{"Name":"Loja","Images":"art"}"#).unwrap();
        fs::write(pack.join("art/02.png"), b"x").unwrap();
        fs::write(pack.join("art/01.png"), b"x").unwrap();
        fs::write(pack.join("art/readme.txt"), b"x").unwrap();
        let loaded = load_pack(&pack).unwrap();
        assert_eq!(loaded.icons.len(), 2);
        assert!(loaded.icons[0].path.ends_with("01.png"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn imports_and_lists_a_pack() {
        let dir = temp_dir("import");
        let file = dir.join("demo.streamDeckIconPack");
        make_pack(&file, &[]);
        let dest = dir.join("icons");
        assert_eq!(import_into(&file, &dest).unwrap(), "Demo");
        let pack = load_pack(&dest.join("demo.sdIconPack")).unwrap();
        assert_eq!(pack.icons.len(), 1);
        assert_eq!(pack.icons[0].name, "alpha");
        assert!(pack.icons[0].score(&query_words("mic")).is_some(), "tags are searchable");
        // Importing again replaces the pack cleanly.
        assert!(import_into(&file, &dest).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    fn icon(name: &str, tags: &[&str]) -> Icon {
        let tags: Vec<String> = tags.iter().map(|t| t.to_string()).collect();
        Icon::new(name, PathBuf::from(name), &tags)
    }

    #[test]
    fn cleans_hexaza_style_names() {
        let i = icon("016-DISCORD_channel-down.jpg", &[]);
        assert_eq!(i.name, "channel down");
        assert!(i.score(&query_words("discord")).is_some(), "category still searchable");
        assert_eq!(icon("Mic Adjust Balance -", &[]).name, "mic adjust balance");
        assert_eq!(icon("System.svg", &[]).name, "system");
    }

    #[test]
    fn matches_word_starts_only() {
        let q = query_words("mic");
        assert!(icon("012-SOFTWARE_mic-mute.jpg", &[]).score(&q).is_some());
        assert!(icon("microphone.png", &[]).score(&q).is_some());
        assert!(icon("012-SOFTWARE_microsoft-teams.jpg", &[]).score(&q).is_some(), "prefix of a word");
        assert!(icon("010-GAMES_comic-book.jpg", &[]).score(&q).is_none(), "not inside a word");
        assert!(icon("dynamic.png", &[]).score(&q).is_none());
    }

    #[test]
    fn ranks_name_matches_above_tags_and_category() {
        let q = query_words("mic");
        let exact = icon("mic.png", &[]).score(&q).unwrap();
        let in_name = icon("mic-mute.png", &[]).score(&q).unwrap();
        let prefix = icon("microsoft.png", &[]).score(&q).unwrap();
        let tag = icon("headset.png", &["mic"]).score(&q).unwrap();
        let category = icon("016-MIC_settings.jpg", &[]).score(&q).unwrap();
        assert!(exact > in_name && in_name > prefix && prefix > tag && tag > category);
        // Every word must match.
        assert!(icon("mic-mute.png", &[]).score(&query_words("mic deafen")).is_none());
    }

    #[test]
    fn rejects_paths_escaping_the_pack() {
        let dir = temp_dir("slip");
        let file = dir.join("evil.streamDeckIconPack");
        make_pack(&file, &[("../../evil.txt", b"x")]);
        assert!(import_into(&file, &dir.join("icons")).is_err());
        assert!(!dir.join("evil.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
pub fn import_into_for_test(file: &Path, dest: &Path) -> Result<String, String> {
    let name = import_into(file, dest)?;
    let packs: Vec<Pack> = fs::read_dir(dest).unwrap().flatten().filter_map(|d| load_pack(&d.path())).collect();
    Ok(format!("{name} ({} ícones)", packs.iter().map(|p| p.icons.len()).sum::<usize>()))
}

/// Whether a pack folder (e.g. `com.x.sdIconPack`) is already present in any icon folder.
pub fn is_installed(folder: &str) -> bool {
    !folder.is_empty() && !folder.contains(['/', '\\']) && roots().iter().any(|r| r.join(folder).is_dir())
}
