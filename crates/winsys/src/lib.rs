//! Windows helpers shared by both executables: single instance + "show" signal,
//! start with Windows, the app data folder, file logging and process lookup.

pub mod log;
pub mod process;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread;

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject, INFINITE};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Portfifine";
pub const BACKGROUND_FLAG: &str = "--background";

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub enum Instance {
    /// We are the first instance; the receiver fires when another launch asks to show the window.
    Primary(async_channel::Receiver<()>),
    /// Another instance is running and has been asked to show its window.
    Secondary,
}

/// `%APPDATA%\Portfifine` (settings, library, IPC endpoint).
pub fn app_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Portfifine"))
}

/// A file next to the running executable (e.g. the other Portfifine binary).
pub fn sibling_exe(name: &str) -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join(name))
}

/// Claims the single-instance lock called `name` (one per executable).
pub fn claim_instance(name: &str) -> Instance {
    let mutex_name = format!(r"Local\Portfifine.{name}.Instance");
    let event_name = format!(r"Local\Portfifine.{name}.Show");
    unsafe {
        let event: HANDLE = CreateEventW(std::ptr::null(), 0, 0, wide(&event_name).as_ptr());
        // The mutex handle is intentionally leaked: it must live as long as the process.
        let mutex = CreateMutexW(std::ptr::null(), 0, wide(&mutex_name).as_ptr());
        if mutex.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            if !event.is_null() {
                SetEvent(event);
            }
            return Instance::Secondary;
        }

        let (tx, rx) = async_channel::unbounded();
        let event = event as usize; // HANDLE is not Send; the raw value is fine to move.
        thread::Builder::new()
            .name("show-signal".into())
            .spawn(move || loop {
                WaitForSingleObject(event as HANDLE, INFINITE);
                if tx.send_blocking(()).is_err() {
                    return;
                }
            })
            .expect("spawning show-signal thread");
        Instance::Primary(rx)
    }
}

pub fn started_in_background() -> bool {
    std::env::args().any(|a| a == BACKGROUND_FLAG)
}

pub fn autostart_enabled() -> bool {
    unsafe {
        let mut size = 0u32;
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(RUN_VALUE).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        ) == 0
    }
}

/// Adds or removes the HKCU Run entry that starts `exe` hidden at sign-in.
pub fn set_autostart(enabled: bool, exe: &Path) -> Result<(), String> {
    unsafe {
        let status = if enabled {
            let command = format!("\"{}\" {BACKGROUND_FLAG}", exe.display());
            let data = wide(&command);
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(RUN_KEY).as_ptr(),
                wide(RUN_VALUE).as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        } else {
            let s = RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), wide(RUN_VALUE).as_ptr());
            if s == 2 { 0 } else { s } // ERROR_FILE_NOT_FOUND: already off
        };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("Não foi possível alterar a inicialização com o Windows (erro {status})"))
        }
    }
}
