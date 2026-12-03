//! Tiny file logger: `%APPDATA%\Portfifine\logs\<name>.log`, rotated at 1 MB, plus a panic
//! hook so crashes of the console-less release builds leave a trace.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 1024 * 1024;

static LOG: Mutex<Option<(PathBuf, File)>> = Mutex::new(None);

/// Starts logging for this process (`name` = "core" or "editor") and installs the panic hook.
pub fn init(name: &str) {
    if let Some(dir) = crate::app_dir().map(|d| d.join("logs")) {
        if fs::create_dir_all(&dir).is_ok() {
            let path = dir.join(format!("{name}.log"));
            rotate(&path);
            if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
                *LOG.lock().unwrap() = Some((path, file));
            }
        }
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        let backtrace = std::backtrace::Backtrace::force_capture();
        write("PANIC", &format!("thread '{thread}': {info}\n{backtrace}"));
        default_hook(info);
    }));
    write("INFO", &format!("--- {name} {} started (pid {}) ---", env!("CARGO_PKG_VERSION"), std::process::id()));
}

fn rotate(path: &PathBuf) {
    if fs::metadata(path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
        let _ = fs::rename(path, path.with_extension("log.1"));
    }
}

/// UTC time of day plus days since the epoch; enough to order events without a date crate.
fn timestamp() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (secs / 86_400, secs % 86_400);
    format!("d{days} {:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

pub fn write(level: &str, message: &str) {
    let line = format!("{} {level:<5} {message}\n", timestamp());
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    let mut guard = LOG.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((path, file)) = guard.as_mut() {
        let _ = file.write_all(line.as_bytes());
        if file.metadata().map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
            let path = path.clone();
            rotate(&path);
            if let Ok(f) = OpenOptions::new().create(true).append(true).open(&path) {
                *file = f;
            }
        }
    }
}

pub fn info(message: impl AsRef<str>) {
    write("INFO", message.as_ref());
}

pub fn warn(message: impl AsRef<str>) {
    write("WARN", message.as_ref());
}
