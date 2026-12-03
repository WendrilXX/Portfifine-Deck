//! Loads and saves the library in %APPDATA%\Portfifine.

use deckcore::Library;
use winsys::app_dir as dir;

/// Reads `library.json`; falls back to migrating the old `profile.json`; else a new library.
pub fn load() -> Library {
    let Some(dir) = dir() else { return Library::default() };
    for name in ["library.json", "profile.json"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
            match Library::from_json(&text) {
                Ok(lib) => return lib,
                Err(e) => {
                    // Keep the unreadable file for the user instead of overwriting it.
                    let _ = std::fs::copy(dir.join(name), dir.join(format!("{name}.broken")));
                    eprintln!("ignoring {name}: {e}");
                }
            }
        }
    }
    Library::default()
}

/// Writes atomically (temp file + rename) so a crash never leaves a half-written library.
pub fn save(json: &str) -> std::io::Result<()> {
    let Some(dir) = dir() else { return Ok(()) };
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("library.json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(tmp, dir.join("library.json"))
}
