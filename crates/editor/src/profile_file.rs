//! `.portfifine` files: one profile plus every image, GIF and sound it uses, in a zip, so it
//! can be backed up or moved to another PC.
use deckcore::i18n::{tr, trf};

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use deckcore::Profile;

const PROFILE_ENTRY: &str = "portfifine-profile.json";
const FILES_DIR: &str = "files/";
pub const EXTENSION: &str = "portfifine";

/// Writes `profile` and its files to `dest`. Returns how many files were packed.
pub fn export(profile: &Profile, dest: &Path) -> Result<usize, String> {
    let mut profile = profile.clone();
    let mut packed: HashMap<String, String> = HashMap::new();
    let mut sources: Vec<(String, PathBuf)> = Vec::new();
    profile.visit_paths(&mut |path| {
        if let Some(entry) = packed.get(path.as_str()) {
            *path = entry.clone();
            return;
        }
        let src = PathBuf::from(path.as_str());
        if !src.is_file() {
            return; // keep the original text; import will report it missing
        }
        let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "arquivo".into());
        let entry = format!("{FILES_DIR}{}-{name}", sources.len() + 1);
        packed.insert(path.clone(), entry.clone());
        sources.push((entry.clone(), src));
        *path = entry;
    });

    let file = fs::File::create(dest).map_err(|e| trf("não foi possível criar o arquivo: {}", &[&e]))?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    let json = serde_json::to_vec_pretty(&profile).map_err(|e| e.to_string())?;
    zip.start_file(PROFILE_ENTRY, opts).map_err(|e| e.to_string())?;
    zip.write_all(&json).map_err(|e| e.to_string())?;
    for (entry, src) in &sources {
        let bytes = fs::read(src).map_err(|e| trf("não foi possível ler {}: {}", &[&(src.display()), &e]))?;
        zip.start_file(entry.as_str(), opts).map_err(|e| e.to_string())?;
        zip.write_all(&bytes).map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(sources.len())
}

/// Reads a `.portfifine` file, extracting its files under `files_root`, and returns the profile
/// with paths pointing at the extracted copies.
pub fn import(file: &Path, files_root: &Path) -> Result<Profile, String> {
    let reader = fs::File::open(file).map_err(|e| trf("não foi possível abrir o arquivo: {}", &[&e]))?;
    let mut zip = zip::ZipArchive::new(reader).map_err(|_| deckcore::i18n::tr("o arquivo não é um perfil do Portfifine").to_string())?;
    let mut json = String::new();
    zip.by_name(PROFILE_ENTRY)
        .map_err(|_| deckcore::i18n::tr("o arquivo não é um perfil do Portfifine").to_string())?
        .read_to_string(&mut json)
        .map_err(|e| e.to_string())?;
    let mut profile: Profile = serde_json::from_str(&json).map_err(|e| trf("perfil inválido: {}", &[&e]))?;

    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let dir = files_root.join(format!("perfil-{stamp}"));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(path) = entry.enclosed_name() else { return Err(tr("o arquivo contém caminhos inválidos").into()) };
        let Ok(rel) = path.strip_prefix(FILES_DIR.trim_end_matches('/')) else { continue };
        if entry.is_dir() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            continue;
        }
        let out = dir.join(rel);
        let mut f = fs::File::create(&out).map_err(|e| e.to_string())?;
        io::copy(&mut entry, &mut f).map_err(|e| e.to_string())?;
    }
    profile.visit_paths(&mut |path| {
        if let Some(rel) = path.strip_prefix(FILES_DIR) {
            *path = dir.join(rel).to_string_lossy().into_owned();
        }
    });
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcore::{Action, Appearance, Behavior, KeySlot, Page};

    #[test]
    fn profile_round_trips_with_its_files() {
        let root = std::env::temp_dir().join(format!("pf-profile-file-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let icon = root.join("icone.png");
        let sound = root.join("som.mp3");
        fs::write(&icon, b"png-bytes").unwrap();
        fs::write(&sound, b"mp3-bytes").unwrap();

        let mut p = Profile::new("x", "Live");
        p.pages[0].background = Some(icon.to_string_lossy().into()); // same file used twice
        p.pages[0].keys[0] = Some(KeySlot {
            appearance: Appearance { icon: Some(icon.to_string_lossy().into()), ..Default::default() },
            tap: Some(Behavior::Action { action: Action::Sound { path: sound.to_string_lossy().into(), volume: 80 } }),
            hold: None,
        });
        p.pages.push(Page::default());

        let file = root.join("live.portfifine");
        assert_eq!(export(&p, &file).unwrap(), 2, "each file packed once");

        let imported = import(&file, &root.join("importados")).unwrap();
        assert_eq!(imported.name, "Live");
        assert_eq!(imported.pages.len(), 2);
        let slot = imported.pages[0].keys[0].as_ref().unwrap();
        let new_icon = slot.appearance.icon.clone().unwrap();
        assert!(new_icon.contains("importados"), "{new_icon}");
        assert_eq!(fs::read(&new_icon).unwrap(), b"png-bytes");
        assert_eq!(imported.pages[0].background.as_deref(), Some(new_icon.as_str()));
        match &slot.tap {
            Some(Behavior::Action { action: Action::Sound { path, volume } }) => {
                assert_eq!(fs::read(path).unwrap(), b"mp3-bytes");
                assert_eq!(*volume, 80);
            }
            other => panic!("unexpected {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_files_that_are_not_profiles() {
        let root = std::env::temp_dir().join(format!("pf-profile-bad-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let bad = root.join("bad.portfifine");
        fs::write(&bad, b"not a zip").unwrap();
        assert!(import(&bad, &root).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
