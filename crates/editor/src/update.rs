//! Updates from the GitHub releases of WendrilXX/Portfifine-Deck.
//!
//! 1. `latest()` reads the latest release through the GitHub API and returns it only when it is
//!    newer than this build.
//! 2. `download()` fetches its installer into `%LOCALAPPDATA%\Portfifine\updates`. The file must
//!    match the SHA-256 that GitHub lists for the asset, or it is discarded.
//! 3. `install()` runs the installer in update mode. Inno Setup closes Portfifine, replaces the
//!    program files and starts it again. Settings and profiles live in `%APPDATA%\Portfifine`,
//!    which the installer never touches.

use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use deckcore::i18n::{tr, trf};
use serde_json::Value;
use sha2::{Digest, Sha256};

const API: &str = "https://api.github.com/repos/WendrilXX/Portfifine-Deck/releases/latest";
/// Installers are only downloaded from this repository's releases.
const DOWNLOADS: &str = "https://github.com/WendrilXX/Portfifine-Deck/releases/download/";
const MAX_SIZE: u64 = 100 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    /// Release page on GitHub (notes).
    pub page: String,
    pub url: String,
    pub size: u64,
    /// Lowercase hex SHA-256 of the installer, as GitHub lists it.
    pub sha256: String,
}

/// This build's version. `PORTFIFINE_UPDATE_FROM=0.0.1` pretends to be an older build, to test
/// the update flow against a real release.
pub fn current() -> String {
    std::env::var("PORTFIFINE_UPDATE_FROM").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string())
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .user_agent(concat!("Portfifine/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// The latest release when it is newer than this build; `None` when this build is up to date.
pub fn latest() -> Result<Option<Release>, String> {
    let response = agent()
        .get(API)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| trf("não foi possível consultar o GitHub ({})", &[&e]))?;
    let text = response.into_string().map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let release = parse(&json).ok_or(tr("a versão publicada não tem instalador"))?;
    Ok(newer(&release.version, &current()).then_some(release))
}

fn parse(json: &Value) -> Option<Release> {
    if json["draft"].as_bool() == Some(true) || json["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let version = json["tag_name"].as_str()?.trim_start_matches('v').to_string();
    let asset = json["assets"].as_array()?.iter().find(|a| {
        a["name"].as_str().is_some_and(|n| n.starts_with("Portfifine-Setup-") && n.ends_with(".exe"))
    })?;
    let url = asset["browser_download_url"].as_str()?.to_string();
    let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?.to_ascii_lowercase();
    if !url.starts_with(DOWNLOADS) || sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(Release {
        version,
        page: json["html_url"].as_str().unwrap_or_default().to_string(),
        url,
        size: asset["size"].as_u64().unwrap_or(0),
        sha256,
    })
}

/// Whether version `a` ("1.2.10") is newer than `b` ("1.2.9"). Missing parts count as 0.
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v').split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
    };
    let (mut a, mut b) = (parts(a), parts(b));
    a.resize(3, 0);
    b.resize(3, 0);
    a > b
}

fn updates_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Portfifine").join("updates"))
}

/// Downloads the installer and checks its SHA-256. `progress(done, total)` is called as it goes.
pub fn download(release: &Release, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    if release.size > MAX_SIZE {
        return Err(tr("arquivo maior que o permitido").into());
    }
    let dir = updates_dir().ok_or(tr("LOCALAPPDATA não definido"))?;
    // Older installers are not needed any more.
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(format!("Portfifine-Setup-{}.exe", release.version));

    let response = agent().get(&release.url).call().map_err(|e| trf("falha ao baixar ({})", &[&e]))?;
    let total = response.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(release.size);
    let mut reader = response.into_reader().take(MAX_SIZE + 1);
    let mut file = fs::File::create(&target).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let result: Result<(), String> = loop {
        match reader.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                done += n as u64;
                if done > MAX_SIZE {
                    break Err(tr("arquivo maior que o permitido").into());
                }
                hasher.update(&buf[..n]);
                if let Err(e) = file.write_all(&buf[..n]) {
                    break Err(e.to_string());
                }
                progress(done, total);
            }
            Err(e) => break Err(trf("falha ao baixar ({})", &[&e])),
        }
    };
    drop(file);
    let hash: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    match result {
        Ok(()) if hash == release.sha256 => Ok(target),
        Ok(()) => {
            let _ = fs::remove_file(&target);
            winsys::log::warn(format!("update {}: checksum mismatch ({hash})", release.version));
            Err(tr("o arquivo baixado não confere com o publicado; nada foi instalado").into())
        }
        Err(e) => {
            let _ = fs::remove_file(&target);
            Err(e)
        }
    }
}

/// Runs the downloaded installer in update mode. It shows only a progress window, closes
/// Portfifine, keeps the user's choices and opens Portfifine again when done.
pub fn install(installer: &std::path::Path) -> Result<(), String> {
    std::process::Command::new(installer)
        .args(["/SILENT", "/SP-", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOCANCEL", "/UPDATE=1"])
        .spawn()
        .map(|_| ())
        .map_err(|e| trf("não foi possível abrir o instalador ({})", &[&e]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("v0.1.10", "0.1.9"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.2.0"));
        assert!(!newer("garbage", "0.1.0"));
    }

    fn release_json(url: &str, digest: &str) -> Value {
        serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/WendrilXX/Portfifine-Deck/releases/tag/v0.2.0",
            "draft": false,
            "prerelease": false,
            "assets": [
                {"name": "notes.txt", "browser_download_url": format!("{DOWNLOADS}v0.2.0/notes.txt"), "size": 1, "digest": digest},
                {"name": "Portfifine-Setup-0.2.0.exe", "browser_download_url": url, "size": 7_662_788, "digest": digest}
            ]
        })
    }

    #[test]
    fn reads_the_installer_asset() {
        let digest = format!("sha256:{}", "AB".repeat(32));
        let r = parse(&release_json(&format!("{DOWNLOADS}v0.2.0/Portfifine-Setup-0.2.0.exe"), &digest)).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.size, 7_662_788);
        assert_eq!(r.sha256, "ab".repeat(32));
        assert!(r.url.ends_with("Portfifine-Setup-0.2.0.exe"));
    }

    #[test]
    fn refuses_other_hosts_and_missing_checksums() {
        let digest = format!("sha256:{}", "ab".repeat(32));
        assert!(parse(&release_json("https://evil.example/Portfifine-Setup-0.2.0.exe", &digest)).is_none());
        let url = format!("{DOWNLOADS}v0.2.0/Portfifine-Setup-0.2.0.exe");
        assert!(parse(&release_json(&url, "md5:abc")).is_none());
        assert!(parse(&release_json(&url, "sha256:xyz")).is_none());
        let mut pre = release_json(&url, &digest);
        pre["prerelease"] = Value::Bool(true);
        assert!(parse(&pre).is_none());
    }
}
