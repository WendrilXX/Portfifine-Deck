//! Stream Deck / StreamDock plugin types shared by the core (host) and the editor.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// How a plugin runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    /// A Windows executable.
    Native,
    /// A Node.js script (needs node.exe).
    Node,
    /// Not runnable here (HTML-only plugin, macOS binary, missing file…).
    Unsupported,
}

/// Where a plugin is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSource {
    Portfifine,
    Fifine,
    Elgato,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PluginActionInfo {
    pub uuid: String,
    pub name: String,
    #[serde(default)]
    pub tooltip: String,
    /// Default key image (absolute path), if the manifest has one.
    #[serde(default)]
    pub image: Option<String>,
    /// Property Inspector page (absolute path), if any.
    #[serde(default)]
    pub inspector: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PluginInfo {
    /// e.g. `com.hotspot.VolumeController`.
    pub uuid: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub dir: String,
    pub kind: PluginKind,
    pub source: PluginSource,
    pub actions: Vec<PluginActionInfo>,
    /// Filled by the host: running, stopped or why it does not run.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub enabled: bool,
}

/// A plugin key on screen (sent to the host so it can tell plugins what is visible).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PluginKey {
    pub plugin: String,
    pub action: String,
    pub context: String,
    /// JSON object text.
    pub settings: String,
    pub column: usize,
    pub row: usize,
    pub state: u8,
}

/// What a plugin changed on one of its keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginUpdate {
    Title { context: String, title: Option<String> },
    /// Image bytes (PNG/JPEG/GIF or SVG text); `None` restores the default image.
    Image { context: String, image: Option<Arc<[u8]>> },
    State { context: String, state: u8 },
    /// Brief ✓ (`ok`) or ⚠ feedback.
    Feedback { context: String, ok: bool },
}

/// Creates a unique key context id.
pub fn new_context() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}{:04x}{:04x}", t, std::process::id() & 0xffff, n & 0xffff)
}
