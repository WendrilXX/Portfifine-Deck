//! Windows helpers shared by both executables: single instance + "show" signal,
//! start with Windows, the app data folder, file logging and process lookup.

pub mod log;
pub mod process;

/// The Windows display language as a two-letter code ("pt", "es", "en"…).
pub fn ui_language() -> String {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    let id = unsafe { GetUserDefaultUILanguage() } & 0x3ff;
    match id {
        0x16 => "pt",
        0x0a => "es",
        0x09 => "en",
        0x0c => "fr",
        0x07 => "de",
        0x10 => "it",
        _ => "en",
    }
    .to_string()
}

/// A Yes/No question in a small Windows window on top of everything (no UI toolkit needed).
pub fn ask_yes_no(title: &str, text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO};
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), MB_YESNO | MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND) == IDYES }
}

/// Asking to close the fifine app when it opens can be turned off; the choice is a marker
/// file in the app folder (read by the core, written by the editor).
const NO_FIFINE_PROMPT: &str = "no-fifine-prompt";

pub fn fifine_prompt_enabled() -> bool {
    app_dir().is_none_or(|d| !d.join(NO_FIFINE_PROMPT).exists())
}

pub fn set_fifine_prompt(enabled: bool) -> Result<(), String> {
    let dir = app_dir().ok_or("pasta do app desconhecida")?;
    let marker = dir.join(NO_FIFINE_PROMPT);
    if enabled {
        match std::fs::remove_file(&marker) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    } else {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(&marker, b"").map_err(|e| e.to_string())
    }
}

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

/// Colours the 1 px frame Windows 11 draws around a window (by default the accent colour).
/// `rgb` is 0xRRGGBB. Does nothing on Windows 10, which has no such frame.
pub fn set_border_color(hwnd: isize, rgb: u32) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR};
    // COLORREF is 0x00BBGGRR.
    let colorref: u32 = ((rgb & 0xff) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 0xff);
    unsafe {
        DwmSetWindowAttribute(
            hwnd as _,
            DWMWA_BORDER_COLOR as u32,
            &colorref as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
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

/// The command saved in the Run entry, if there is one.
fn autostart_command() -> Option<String> {
    unsafe {
        let mut size = 0u32;
        let key = wide(RUN_KEY);
        let value = wide(RUN_VALUE);
        if RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) != 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize / 2) + 1];
        if RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

/// Starting with Windows also opens the editor (the Run entry has no `--background`).
pub fn autostart_shows_editor() -> bool {
    autostart_command().is_some_and(|c| !c.contains(BACKGROUND_FLAG))
}

/// Adds or removes the HKCU Run entry, keeping whether it also opens the editor.
pub fn set_autostart(enabled: bool, exe: &Path) -> Result<(), String> {
    set_autostart_mode(enabled, exe, autostart_shows_editor())
}

/// Adds or removes the HKCU Run entry; `show_editor` opens the editor too instead of starting
/// hidden in the tray.
pub fn set_autostart_mode(enabled: bool, exe: &Path, show_editor: bool) -> Result<(), String> {
    unsafe {
        let status = if enabled {
            let command = if show_editor { format!("\"{}\"", exe.display()) } else { format!("\"{}\" {BACKGROUND_FLAG}", exe.display()) };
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

/// Encrypts bytes for the current Windows user (DPAPI). Only this account on this PC can decrypt.
pub fn dpapi_protect(data: &[u8]) -> Option<Vec<u8>> {
    dpapi_crypt(data, true)
}

/// Decrypts bytes previously encrypted with [`dpapi_protect`].
pub fn dpapi_unprotect(data: &[u8]) -> Option<Vec<u8>> {
    dpapi_crypt(data, false)
}

fn dpapi_crypt(data: &[u8], seal: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe {
        if seal {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 || output.pbData.is_null() {
        return None;
    }
    let out = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe { LocalFree(output.pbData as _) };
    Some(out)
}
