//! Finds installed Stream Deck / StreamDock plugins (`*.sdPlugin` folders) and reads their
//! manifests: names (translated when the plugin ships pt/en files), actions, images, the
//! settings page and how to run them.


use std::fs;
use std::path::{Path, PathBuf};

use deckcore::{PluginActionInfo, PluginInfo, PluginKind};
use serde_json::Value;

/// Portfifine's plugin folder. Only plugins installed by Portfifine (from the store or a
/// file) are used; the Fifine and Elgato apps' folders are left alone.
fn root() -> Option<PathBuf> {
    winsys::app_dir().map(|d| d.join("plugins"))
}

/// Whether `dir` is a plugin folder inside Portfifine's own plugin folder (safe to delete).
pub fn is_own(dir: &Path) -> bool {
    root().is_some_and(|r| dir.parent() == Some(r.as_path()) && is_plugin_dir(dir))
}

pub fn scan() -> Vec<PluginInfo> {
    let mut list: Vec<PluginInfo> = Vec::new();
    let Some(Ok(entries)) = root().map(fs::read_dir) else { return list };
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| is_plugin_dir(p)).collect();
    dirs.sort();
    for dir in dirs {
        if let Some(info) = load(&dir) {
            if !list.iter().any(|p| p.uuid.eq_ignore_ascii_case(&info.uuid)) {
                list.push(info);
            }
        }
    }
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    list
}

fn is_plugin_dir(p: &Path) -> bool {
    p.is_dir() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sdPlugin"))
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Resolves a manifest image reference ("static/icon", "images/a.png") to an existing file.
fn image_path(dir: &Path, reference: &str) -> Option<String> {
    if reference.trim().is_empty() {
        return None;
    }
    let base = dir.join(reference.trim());
    let candidates = [
        base.clone(),
        base.with_extension("png"),
        PathBuf::from(format!("{}.png", base.display())),
        PathBuf::from(format!("{}@2x.png", base.display())),
        base.with_extension("svg"),
        base.with_extension("gif"),
        base.with_extension("jpg"),
    ];
    candidates.into_iter().find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

/// The executable / script that runs the plugin on Windows.
fn code_path(dir: &Path, manifest: &Value) -> (PluginKind, Option<PathBuf>) {
    let rel = ["CodePathWin", "CodePath"].iter().find_map(|k| manifest[*k].as_str()).unwrap_or("").trim();
    if rel.is_empty() {
        return (PluginKind::Unsupported, None);
    }
    let path = dir.join(rel);
    let lower = rel.to_lowercase();
    if lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs") {
        return (if path.is_file() { PluginKind::Node } else { PluginKind::Unsupported }, Some(path));
    }
    if lower.ends_with(".html") || lower.ends_with(".htm") {
        let runnable = path.is_file() && winsys::sibling_exe(INSPECTOR_EXE).is_some();
        return (if runnable { PluginKind::Html } else { PluginKind::Unsupported }, Some(path));
    }
    if path.is_file() && lower.ends_with(".exe") {
        return (PluginKind::Native, Some(path));
    }
    // "CodePath": "my.plugin" next to "my.plugin.exe"
    let exe = PathBuf::from(format!("{}.exe", path.display()));
    if exe.is_file() {
        return (PluginKind::Native, Some(exe));
    }
    (PluginKind::Unsupported, Some(path))
}

pub fn load(dir: &Path) -> Option<PluginInfo> {
    let manifest = read_json(&dir.join("manifest.json"))?;
    let folder = dir.file_name()?.to_string_lossy().to_string();
    let uuid = manifest["UUID"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| folder.trim_end_matches(".sdPlugin").to_string());
    // Translations: pt (Portuguese) first, then en, then the manifest's own text.
    let langs: Vec<Value> = ["pt.json", "pt_BR.json", "en.json"].iter().filter_map(|f| read_json(&dir.join(f))).collect();
    let translated = |key: &str, field: &str, fallback: &str| -> String {
        langs
            .iter()
            .find_map(|l| l[key][field].as_str().filter(|s| !s.trim().is_empty()))
            .or_else(|| (key.is_empty()).then(|| langs.iter().find_map(|l| l[field].as_str())).flatten())
            .unwrap_or(fallback)
            .to_string()
    };
    let name = langs
        .iter()
        .find_map(|l| l["Name"].as_str())
        .or_else(|| manifest["Name"].as_str())
        .unwrap_or(&uuid)
        .to_string();
    let (kind, _) = code_path(dir, &manifest);
    let plugin_pi = manifest["PropertyInspectorPath"].as_str().map(|p| dir.join(p));
    let actions = manifest["Actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let auuid = a["UUID"].as_str()?.to_string();
            let raw_name = a["Name"].as_str().unwrap_or(&auuid).to_string();
            let image = a["States"][0]["Image"]
                .as_str()
                .and_then(|r| image_path(dir, r))
                .or_else(|| a["Icon"].as_str().and_then(|r| image_path(dir, r)));
            let inspector = a["PropertyInspectorPath"]
                .as_str()
                .map(|p| dir.join(p))
                .or_else(|| plugin_pi.clone())
                .filter(|p| p.is_file())
                .map(|p| p.to_string_lossy().into_owned());
            Some(PluginActionInfo {
                name: translated(&auuid, "Name", &raw_name),
                tooltip: translated(&auuid, "Tooltip", a["Tooltip"].as_str().unwrap_or("")),
                uuid: auuid,
                image,
                inspector,
            })
        })
        .collect();
    Some(PluginInfo {
        uuid,
        name,
        version: manifest["Version"].as_str().unwrap_or("").to_string(),
        author: manifest["Author"].as_str().unwrap_or("").to_string(),
        icon: manifest["Icon"].as_str().and_then(|r| image_path(dir, r)),
        dir: dir.to_string_lossy().into_owned(),
        kind,
        actions,
        status: String::new(),
        enabled: true,
    })
}

/// How to start the plugin: program and leading arguments (the host adds the SDK arguments).
/// Runs HTML plugins (and shows settings pages).
const INSPECTOR_EXE: &str = "portfifine-inspector.exe";

pub fn command(info: &PluginInfo) -> Option<(PathBuf, Vec<String>)> {
    let dir = Path::new(&info.dir);
    let manifest = read_json(&dir.join("manifest.json"))?;
    match code_path(dir, &manifest) {
        (PluginKind::Native, Some(exe)) => Some((exe, Vec::new())),
        (PluginKind::Node, Some(script)) => Some((node_exe()?, vec![script.to_string_lossy().into_owned()])),
        // The page runs in a hidden WebView2 window; the host adds the usual SDK arguments.
        (PluginKind::Html, Some(page)) => Some((winsys::sibling_exe(INSPECTOR_EXE)?, vec!["--plugin".into(), "--html".into(), page.to_string_lossy().into_owned()])),
        _ => None,
    }
}

/// node.exe for Node plugins: the system one, or the one bundled with the fifine app.
pub fn node_exe() -> Option<PathBuf> {
    let bundled = PathBuf::from(r"C:\Program Files (x86)\fifine Control Deck\node\node.exe");
    if bundled.is_file() {
        return Some(bundled);
    }
    std::env::var_os("PATH")?
        .to_string_lossy()
        .split(';')
        .map(|d| Path::new(d).join("node.exe"))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(dir: &Path, manifest: &str) {
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::create_dir_all(dir.join("static")).unwrap();
        fs::write(dir.join("manifest.json"), manifest).unwrap();
        fs::write(dir.join("static").join("icon.png"), b"png").unwrap();
    }

    #[test]
    fn reads_manifest_translations_and_executable() {
        let root = std::env::temp_dir().join(format!("pf-plugins-{}", std::process::id()));
        let dir = root.join("com.demo.vol.sdPlugin");
        let _ = fs::remove_dir_all(&root);
        plugin(
            &dir,
            r#"{"Name":"音量","Version":"1.2","Author":"X","CodePath":"bin/Vol.exe","Icon":"static/icon",
               "Actions":[{"UUID":"com.demo.vol.a1","Name":"应用音量","States":[{"Image":"static/icon"}],
                           "PropertyInspectorPath":"pi/a1.html"}]}"#,
        );
        fs::write(dir.join("bin").join("Vol.exe"), b"MZ").unwrap();
        fs::create_dir_all(dir.join("pi")).unwrap();
        fs::write(dir.join("pi").join("a1.html"), b"<html>").unwrap();
        fs::write(dir.join("en.json"), r#"{"Name":"Volume","com.demo.vol.a1":{"Name":"App volume","Tooltip":"Per app"}}"#).unwrap();

        let p = load(&dir).unwrap();
        assert_eq!(p.uuid, "com.demo.vol");
        assert_eq!(p.name, "Volume", "translated name");
        assert_eq!(p.kind, PluginKind::Native);
        assert_eq!(p.actions[0].name, "App volume");
        assert_eq!(p.actions[0].tooltip, "Per app");
        assert!(p.actions[0].image.as_deref().unwrap().ends_with("icon.png"));
        assert!(p.actions[0].inspector.as_deref().unwrap().ends_with("a1.html"));
        assert_eq!(command(&p).unwrap().0, dir.join("bin").join("Vol.exe"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn code_path_without_extension_finds_the_exe() {
        let root = std::env::temp_dir().join(format!("pf-plugins-noext-{}", std::process::id()));
        let dir = root.join("com.demo.vsc.sdPlugin");
        let _ = fs::remove_dir_all(&root);
        plugin(&dir, r#"{"Name":"VSC","CodePath":"com.demo.vsc","Actions":[]}"#);
        fs::write(dir.join("com.demo.vsc.exe"), b"MZ").unwrap();
        let p = load(&dir).unwrap();
        assert_eq!(p.kind, PluginKind::Native);
        assert!(command(&p).unwrap().0.ends_with("com.demo.vsc.exe"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn html_plugins_need_the_inspector_next_to_the_app() {
        let root = std::env::temp_dir().join(format!("pf-plugins-html-{}", std::process::id()));
        let dir = root.join("com.demo.web.sdPlugin");
        let _ = fs::remove_dir_all(&root);
        plugin(&dir, r#"{"Name":"Web","CodePath":"index.html","Actions":[]}"#);
        assert_eq!(load(&dir).unwrap().kind, PluginKind::Unsupported);
        let _ = fs::remove_dir_all(&root);
    }
}
