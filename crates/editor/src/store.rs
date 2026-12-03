//! The store: the Mirabox/StreamDock catalog that the fifine Control Deck app shows (plugins and
//! icon packs). Only the list comes from the catalog server (plain HTTP, out of our control); the
//! files are accepted **only** from the Mirabox CDN and always over HTTPS, so a tampered list
//! cannot make us download from anywhere else.
use deckcore::i18n::{tr, trf};

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::Value;

const CATALOG: &str = "http://47.106.243.57:8088/getPlugByCount";
/// Hosts files may come from (checked after the scheme is forced to HTTPS).
const ALLOWED_HOSTS: [&str; 2] = ["cdn.key123.vip", "cdn2.key123.vip"];
const USER_AGENT: &str = "Portfifine";
const CATALOG_MAX_AGE: Duration = Duration::from_secs(6 * 3600);
const CATALOG_LIMIT: u64 = 8 * 1024 * 1024;
const THUMB_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Plugins,
    Icons,
    /// Ready-made profiles (`.streamDockProfile`).
    Profiles,
}

impl Kind {
    fn state(self) -> u8 {
        match self {
            Kind::Plugins => 1,
            Kind::Icons => 2,
            Kind::Profiles => 3,
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Kind::Plugins => "plugins",
            Kind::Icons => "icons",
            Kind::Profiles => "profiles",
        }
    }

    /// Largest file we accept.
    pub fn limit(self) -> u64 {
        match self {
            Kind::Plugins => 200 * 1024 * 1024,
            Kind::Icons | Kind::Profiles => 50 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub author: String,
    pub version: String,
    pub date: String,
    pub description: String,
    pub category: String,
    pub downloads: u64,
    /// Thumbnail URL, already made safe (HTTPS, allowed host).
    pub icon: Option<String>,
    /// File URL, already made safe.
    pub download: String,
    /// Folder name inside the zip, e.g. `com.hotspot.streamdock.system.monitor.sdPlugin`.
    pub folder: String,
    pub help: Option<String>,
    pub compatibility: String,
}

/// `https://` URL on an allowed host, or `None`. `http://` is upgraded; anything else
/// (other hosts, ports, credentials, other schemes) is refused.
pub fn safe_url(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    if !ALLOWED_HOSTS.contains(&host.as_str()) || path.contains('\\') || url.chars().any(char::is_whitespace) {
        return None;
    }
    Some(format!("https://{host}/{path}"))
}

/// Web links (help pages) may be any https site; they only open in the browser.
pub fn web_link(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    (!rest.is_empty() && !url.chars().any(char::is_whitespace)).then(|| format!("https://{rest}"))
}

fn text(v: &Value, key: &str) -> String {
    match &v[key] {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// "Version2.0.0 - 2024/09/24" → ("2.0.0", "2024/09/24").
fn split_version(raw: &str) -> (String, String) {
    let raw = raw.trim();
    let raw = raw.strip_prefix("Version").or_else(|| raw.strip_prefix("version")).unwrap_or(raw).trim();
    match raw.split_once(" - ") {
        Some((v, d)) => (v.trim().to_string(), d.trim().to_string()),
        None => (raw.to_string(), String::new()),
    }
}

/// The `*.sdPlugin` / `*.sdIconPack` folder named in the download URL.
fn folder_of(url: &str) -> String {
    url.split('/')
        .map(|s| s.replace("%20", " "))
        .find(|s| {
            let l = s.to_ascii_lowercase();
            l.ends_with(".sdplugin") || l.ends_with(".sdiconpack")
        })
        .unwrap_or_default()
}

/// Items usable here: Windows, made for the D6, with a safe file URL.
pub fn parse_catalog(json: &str) -> Result<Vec<Item>, String> {
    let root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|_| deckcore::i18n::tr("resposta inválida da loja").to_string())?;
    let list = root["data"].as_array().ok_or(tr("resposta inválida da loja"))?;
    let mut items = Vec::new();
    for v in list {
        let windows = matches!(&v["win"], Value::Number(n) if n.as_u64() == Some(1)) || text(v, "win") == "1";
        // The D6 is listed as "D6", "D6D" or "D6-Pro" depending on the item.
        let d6 = text(v, "device").split(';').any(|d| d.trim().trim_matches('"').to_ascii_uppercase().starts_with("D6"));
        let Some(download) = safe_url(&text(v, "download")) else { continue };
        if !windows || !d6 {
            continue;
        }
        let (version, date) = split_version(&text(v, "versions"));
        let title = text(v, "title");
        if title.is_empty() {
            continue;
        }
        items.push(Item {
            id: text(v, "id"),
            title,
            author: text(v, "auther"),
            version,
            date,
            description: text(v, "overview"),
            category: text(v, "classify"),
            downloads: text(v, "downloads").parse().unwrap_or(0),
            icon: safe_url(&text(v, "headurl")),
            folder: folder_of(&download),
            download,
            help: web_link(&text(v, "helplink")),
            compatibility: text(v, "information"),
        });
    }
    Ok(items)
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .redirects(0)
        .build()
}

fn store_dir() -> Option<PathBuf> {
    winsys::app_dir().map(|d| d.join("store"))
}

/// Reads at most `limit` bytes; more than that is an error.
fn read_limited(reader: impl Read, limit: u64, mut progress: impl FnMut(u64), mut out: impl Write) -> io::Result<u64> {
    let mut reader = reader.take(limit + 1);
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limit {
            return Err(io::Error::other(tr("arquivo maior que o permitido")));
        }
        out.write_all(&buf[..n])?;
        progress(total);
    }
    Ok(total)
}

pub struct Catalog {
    pub items: Vec<Item>,
    /// The list could not be refreshed; this is the last saved one.
    pub stale: bool,
}

/// The catalog, from the 6-hour cache or the server; falls back to an old cache when offline.
pub fn catalog(kind: Kind, force: bool) -> Result<Catalog, String> {
    let cache = store_dir().map(|d| d.join(format!("catalog-{}.json", kind.slug())));
    let cached = cache.as_ref().and_then(|p| Some((fs::read_to_string(p).ok()?, fs::metadata(p).ok()?.modified().ok()?)));
    if let Some((json, at)) = &cached {
        let fresh = SystemTime::now().duration_since(*at).map(|age| age < CATALOG_MAX_AGE).unwrap_or(false);
        if fresh && !force {
            if let Ok(items) = parse_catalog(json) {
                return Ok(Catalog { items, stale: false });
            }
        }
    }
    let fetched = agent()
        .get(CATALOG)
        .query("state", &kind.state().to_string())
        .query("classify", "")
        .call()
        .map_err(|e| trf("a loja não respondeu ({})", &[&e]))
        .and_then(|r| {
            let mut body = Vec::new();
            read_limited(r.into_reader(), CATALOG_LIMIT, |_| {}, &mut body).map_err(|e| e.to_string())?;
            String::from_utf8(body).map_err(|_| deckcore::i18n::tr("resposta inválida da loja").to_string())
        })
        .and_then(|json| parse_catalog(&json).map(|items| (json, items)));
    match fetched {
        Ok((json, items)) => {
            if let Some(p) = &cache {
                let _ = fs::create_dir_all(p.parent().unwrap_or(Path::new(".")));
                let _ = fs::write(p, json);
            }
            Ok(Catalog { items, stale: false })
        }
        Err(e) => match cached.and_then(|(json, _)| parse_catalog(&json).ok()) {
            Some(items) => Ok(Catalog { items, stale: true }),
            None => Err(e),
        },
    }
}

fn file_key(url: &str) -> String {
    // FNV-1a: stable short names for cached thumbnails.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in url.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Local copy of a thumbnail (downloaded once).
pub fn thumbnail(url: &str) -> Option<PathBuf> {
    let url = safe_url(url)?;
    let dir = store_dir()?.join("thumbs");
    let ext = Path::new(url.rsplit('/').next().unwrap_or("")).extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp") {
        return None;
    }
    let path = dir.join(format!("{}.{ext}", file_key(&url)));
    if path.is_file() {
        return Some(path);
    }
    fs::create_dir_all(&dir).ok()?;
    let response = agent().get(&url).call().ok()?;
    let mut body = Vec::new();
    read_limited(response.into_reader(), THUMB_LIMIT, |_| {}, &mut body).ok()?;
    let tmp = path.with_extension("part");
    fs::write(&tmp, body).ok()?;
    fs::rename(&tmp, &path).ok()?;
    Some(path)
}

/// Size announced by the CDN (for the confirmation), if any.
pub fn size(url: &str) -> Option<u64> {
    let url = safe_url(url)?;
    agent().head(&url).call().ok()?.header("Content-Length")?.parse().ok()
}

/// Downloads `item` to a temporary `.zip`; `progress(done, total)`.
pub fn download(item: &Item, kind: Kind, mut progress: impl FnMut(u64, Option<u64>)) -> Result<PathBuf, String> {
    let url = safe_url(&item.download).ok_or(tr("endereço do arquivo não permitido"))?;
    let dir = store_dir().ok_or(tr("APPDATA não definido"))?.join("downloads");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(format!("{}.zip", file_key(&url)));
    let response = agent().get(&url).call().map_err(|e| trf("falha ao baixar ({})", &[&e]))?;
    let total: Option<u64> = response.header("Content-Length").and_then(|v| v.parse().ok());
    if total.is_some_and(|t| t > kind.limit()) {
        return Err(tr("arquivo maior que o permitido").into());
    }
    let mut file = fs::File::create(&target).map_err(|e| e.to_string())?;
    let result = read_limited(response.into_reader(), kind.limit(), |done| progress(done, total), &mut file);
    drop(file);
    match result {
        Ok(n) if total.is_none_or(|t| t == n) => Ok(target),
        Ok(_) => {
            let _ = fs::remove_file(&target);
            Err(tr("download incompleto").into())
        }
        Err(e) => {
            let _ = fs::remove_file(&target);
            Err(trf("falha ao baixar ({})", &[&e]))
        }
    }
}

/// "35,7 MB" / "220 KB".
pub fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)).replace('.', ",")
    } else {
        format!("{} KB", (bytes / 1024).max(1))
    }
}

/// "4,6 mi" / "473 mil" / "812".
pub fn human_count(n: u64) -> String {
    human_count_in(n, deckcore::i18n::current())
}

fn human_count_in(n: u64, lang: deckcore::i18n::Lang) -> String {
    use deckcore::i18n::Lang;
    let millions = format!("{:.1}", n as f64 / 1_000_000.0);
    match lang {
        Lang::En if n >= 1_000_000 => format!("{millions}M"),
        Lang::En if n >= 1_000 => format!("{}K", n / 1_000),
        Lang::Pt if n >= 1_000_000 => format!("{} mi", millions.replace('.', ",")),
        Lang::Es if n >= 1_000_000 => format!("{} M", millions.replace('.', ",")),
        Lang::Pt | Lang::Es if n >= 1_000 => format!("{} mil", n / 1_000),
        _ => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_mirabox_cdn_over_https_is_allowed() {
        assert_eq!(safe_url("http://cdn.key123.vip/plugin/a%20b/x.zip").as_deref(), Some("https://cdn.key123.vip/plugin/a%20b/x.zip"));
        assert_eq!(safe_url("https://CDN2.key123.vip/x.zip").as_deref(), Some("https://cdn2.key123.vip/x.zip"));
        for bad in [
            "https://evil.example/x.zip",
            "https://cdn.key123.vip.evil.example/x.zip",
            "https://cdn.key123.vip:8443/x.zip",
            "https://user@cdn.key123.vip/x.zip",
            "ftp://cdn.key123.vip/x.zip",
            "file:///C:/x.zip",
            "https://cdn.key123.vip/a b.zip",
            "//cdn.key123.vip/x.zip",
            "",
        ] {
            assert_eq!(safe_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn help_links_become_https() {
        assert_eq!(web_link("http://bbs.key123.vip/").as_deref(), Some("https://bbs.key123.vip/"));
        assert_eq!(web_link("javascript:alert(1)"), None);
        assert_eq!(web_link(""), None);
    }

    #[test]
    fn catalog_keeps_windows_d6_items_with_safe_files() {
        let json = r#"{"code":200,"msg":"ok","data":[
            {"id":"1","title":"System Monitor","auther":"HotSpot","versions":"Version2.0.0 - 2024/09/24","overview":"CPU",
             "classify":"Utilities","downloads":"4459500","win":1,"device":";StreamDock[293];D6",
             "headurl":"http://cdn.key123.vip/plugin/U/com.x.sdPlugin/pluginIcon.png",
             "download":"http://cdn.key123.vip/plugin/U/com.x.sdPlugin/com.x.sdPlugin.zip","helplink":"http://bbs.key123.vip/"},
            {"id":"2","title":"Mac only","win":0,"device":"D6","download":"https://cdn.key123.vip/a.zip"},
            {"id":"3","title":"Other deck","win":1,"device":"StreamDock[293];XD6","download":"https://cdn.key123.vip/a.zip"},
            {"id":"6","title":"Pro","win":1,"device":"\";StreamDock[293];D6-Pro","download":"https://cdn.key123.vip/c.zip"},
            {"id":"7","title":"D6D","win":"1","device":"D6D;H3","download":"https://cdn.key123.vip/d.zip"},
            {"id":"4","title":"Elsewhere","win":"1","device":"D6","download":"https://evil.example/a.zip"},
            {"id":"5","win":1,"device":"D6","download":"https://cdn.key123.vip/b.zip"}
        ]}"#;
        let items = parse_catalog(json).unwrap();
        assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["1", "6", "7"]);
        let it = &items[0];
        assert_eq!((it.version.as_str(), it.date.as_str()), ("2.0.0", "2024/09/24"));
        assert_eq!(it.downloads, 4_459_500);
        assert_eq!(it.download, "https://cdn.key123.vip/plugin/U/com.x.sdPlugin/com.x.sdPlugin.zip");
        assert_eq!(it.icon.as_deref(), Some("https://cdn.key123.vip/plugin/U/com.x.sdPlugin/pluginIcon.png"));
        assert_eq!(it.folder, "com.x.sdPlugin");
        assert_eq!(it.help.as_deref(), Some("https://bbs.key123.vip/"));
        assert!(parse_catalog("not json").is_err());
        assert!(parse_catalog(r#"{"data":null}"#).is_err());
    }

    #[test]
    fn downloads_stop_at_the_size_limit() {
        let mut out = Vec::new();
        assert_eq!(read_limited(&[7u8; 100][..], 100, |_| {}, &mut out).unwrap(), 100);
        let mut out = Vec::new();
        assert!(read_limited(&[7u8; 101][..], 100, |_| {}, &mut out).is_err());
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(human_size(35_688_835), "34,0 MB");
        assert_eq!(human_size(221_558), "216 KB");
        use deckcore::i18n::Lang;
        assert_eq!(human_count_in(4_633_300, Lang::Pt), "4,6 mi");
        assert_eq!(human_count_in(473_040, Lang::Pt), "473 mil");
        assert_eq!(human_count_in(4_633_300, Lang::En), "4.6M");
        assert_eq!(human_count_in(473_040, Lang::En), "473K");
        assert_eq!(human_count_in(4_633_300, Lang::Es), "4,6 M");
        assert_eq!(human_count_in(950, Lang::En), "950");
    }
}
