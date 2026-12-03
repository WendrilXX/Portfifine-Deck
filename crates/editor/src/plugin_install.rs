//! Installs `.streamDeckPlugin` files (a zip with one `*.sdPlugin` folder) into Portfifine's
//! plugin folder. The core is then asked to reload its plugin list.
use deckcore::i18n::{tr, trf};

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

pub fn plugins_dir() -> Option<PathBuf> {
    winsys::app_dir().map(|d| d.join("plugins"))
}

/// Returns the installed folder name (e.g. `com.example.tool.sdPlugin`).
pub fn install(file: &Path) -> Result<String, String> {
    let dest = plugins_dir().ok_or(tr("APPDATA não definido"))?;
    install_into(file, &dest)
}

fn install_into(file: &Path, dest: &Path) -> Result<String, String> {
    let reader = fs::File::open(file).map_err(|e| trf("não foi possível abrir o arquivo: {}", &[&e]))?;
    let mut zip = zip::ZipArchive::new(reader).map_err(|_| deckcore::i18n::tr("o arquivo não é um plugin válido").to_string())?;
    let mut top: Option<String> = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(path) = entry.enclosed_name() else { return Err(tr("o plugin contém caminhos inválidos").into()) };
        if let Some(Component::Normal(first)) = path.components().next() {
            let first = first.to_string_lossy().to_string();
            if first.to_lowercase().ends_with(".sdplugin") {
                top.get_or_insert(first);
            }
        }
    }
    let top = top.ok_or(tr("o arquivo não contém uma pasta .sdPlugin"))?;
    let staging = dest.join(format!("{top}.installing"));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let result = (|| -> io::Result<()> {
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(io::Error::other)?;
            let Some(path) = entry.enclosed_name() else { continue };
            let Ok(rel) = path.strip_prefix(&top) else { continue };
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
    if !staging.join("manifest.json").is_file() {
        let _ = fs::remove_dir_all(&staging);
        return Err(tr("o plugin não tem manifest.json").into());
    }
    let target = dest.join(&top);
    let _ = fs::remove_dir_all(&target);
    fs::rename(&staging, &target).map_err(|e| trf("não foi possível instalar (o plugin está em uso?): {}", &[&e]))?;
    Ok(top)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, data) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    /// Installs real files downloaded from the store: `STORE_PROBE=<dir with sysmon.zip, glass.zip>`.
    #[test]
    #[ignore]
    fn store_files_install() {
        let Some(dir) = std::env::var_os("STORE_PROBE").map(std::path::PathBuf::from) else { return };
        let out = std::env::temp_dir().join(format!("pf-store-probe-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        let plugin = install_into(&dir.join("sysmon.zip"), &out.join("plugins")).unwrap();
        assert!(out.join("plugins").join(&plugin).join("manifest.json").is_file());
        let pack = crate::icons::import_into_for_test(&dir.join("glass.zip"), &out.join("icons")).unwrap();
        println!("plugin {plugin}, pack {pack}");
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn installs_and_rejects_bad_plugins() {
        let root = std::env::temp_dir().join(format!("pf-plugin-install-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let good = root.join("good.streamDeckPlugin");
        make(&good, &[("com.x.sdPlugin/manifest.json", b"{}"), ("com.x.sdPlugin/bin/x.exe", b"MZ")]);
        assert_eq!(install_into(&good, &root.join("plugins")).unwrap(), "com.x.sdPlugin");
        assert!(root.join("plugins/com.x.sdPlugin/bin/x.exe").is_file());

        let no_manifest = root.join("nomanifest.streamDeckPlugin");
        make(&no_manifest, &[("com.y.sdPlugin/bin/y.exe", b"MZ")]);
        assert!(install_into(&no_manifest, &root.join("plugins")).is_err());
        assert!(!root.join("plugins/com.y.sdPlugin").exists());

        let evil = root.join("evil.streamDeckPlugin");
        make(&evil, &[("com.z.sdPlugin/manifest.json", b"{}"), ("../../evil.txt", b"x")]);
        assert!(install_into(&evil, &root.join("plugins")).is_err());
        assert!(!root.join("evil.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
