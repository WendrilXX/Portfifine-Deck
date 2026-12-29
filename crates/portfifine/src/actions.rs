//! Running actions on Windows: hotkeys, media keys, opening things, typing text, Spotify,
//! audio, sounds, Windows commands and the mouse.
//! The action *types* live in `deckcore`; this module executes them.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub use deckcore::hotkey::{parse_hotkey, VKey};
pub use deckcore::{Action, MediaKey, Step, SystemCommand};

use crate::audio;
use crate::obs::ObsHandle;
use crate::sound::Soundboard;
use crate::spotify::{self, Spotify};

type Report = Arc<dyn Fn(String) + Send + Sync>;

/// What actions need besides the action itself.
#[derive(Clone)]
struct Ctx {
    spotify: Arc<Mutex<Option<Spotify>>>,
    sounds: Soundboard,
    obs: ObsHandle,
    discord: crate::discord::DiscordHandle,
    report: Report,
}

// ---------- executor ----------

pub struct Executor {
    tx: Sender<Vec<Step>>,
}

impl Executor {
    /// `report` receives a short message whenever an action fails.
    pub fn spawn(
        spotify: Arc<Mutex<Option<Spotify>>>,
        obs: ObsHandle,
        discord: crate::discord::DiscordHandle,
        report: impl Fn(String) + Send + Sync + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Vec<Step>>();
        let ctx = Ctx { spotify, sounds: Soundboard::spawn(), obs, discord, report: Arc::new(report) };
        thread::Builder::new()
            .name("actions".into())
            .spawn(move || {
                audio::init_thread();
                for steps in rx {
                    if steps.iter().any(|s| matches!(s, Step::Wait { .. })) {
                        // Macros with waits get their own thread so they never block other keys.
                        let ctx = ctx.clone();
                        let _ = thread::Builder::new().name("macro".into()).spawn(move || {
                            audio::init_thread();
                            run_steps(&steps, &ctx)
                        });
                    } else {
                        run_steps(&steps, &ctx);
                    }
                }
            })
            .expect("spawning action thread");
        Self { tx }
    }

    pub fn sender(&self) -> Sender<Vec<Step>> {
        self.tx.clone()
    }
}

fn run_steps(steps: &[Step], ctx: &Ctx) {
    for step in steps {
        match step {
            Step::Wait { ms } => thread::sleep(Duration::from_millis(*ms as u64)),
            Step::Run { action } => {
                if let Err(e) = run(action, ctx) {
                    (ctx.report)(e);
                    return; // stop the macro at the first failure
                }
            }
        }
    }
}

fn run(action: &Action, ctx: &Ctx) -> Result<(), String> {
    match action {
        Action::Hotkey { keys } => {
            let norm: Vec<String> = keys.split('+').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
            let is_win_l = norm.len() == 2
                && norm.iter().any(|p| matches!(p.as_str(), "win" | "windows" | "super" | "meta"))
                && norm.iter().any(|p| p == "l");
            if is_win_l {
                win::lock()
            } else {
                win::send_chord(&parse_hotkey(keys)?)
            }
        }
        Action::Media { key } => media_key(*key),
        Action::Open { target, args } => {
            if target.trim().is_empty() {
                return Err(deckcore::i18n::tr("Nenhum destino definido para abrir").into());
            }
            win::open(&clean_target(target), args.trim())
        }
        Action::Text { text, enter } => {
            win::type_text(text)?;
            if *enter {
                win::send_chord(&[VKey { vk: 0x0D, extended: false }])?;
            }
            Ok(())
        }
        Action::Spotify { command } => {
            let mut guard = ctx.spotify.lock().unwrap();
            spotify::ensure_loaded(&mut guard)?;
            guard.as_ref().unwrap().run(*command)
        }
        // Applied by the engine; never reaches the executor.
        Action::Brightness { .. } => Ok(()),
        Action::Audio { command, amount } => audio::run(*command, *amount),
        Action::Sound { path, volume } => {
            if path.trim().is_empty() {
                return Err(deckcore::i18n::tr("Nenhum arquivo de som escolhido").into());
            }
            let report = ctx.report.clone();
            ctx.sounds.play(path.trim(), *volume, move |e| report(e));
            Ok(())
        }
        Action::StopSounds => {
            ctx.sounds.stop_all();
            Ok(())
        }
        Action::System { command } => system(*command),
        Action::Mouse { action } => win::mouse(*action),
        // Plugin keys talk to their plugin directly (keyDown/keyUp from the engine).
        Action::Plugin { .. } => Ok(()),
        // Applied by the engine; never reach the executor.
        Action::Timer { .. } | Action::DeckSleep => Ok(()),
        Action::CloseApp { exe } => close_app(exe),
        Action::Obs { command } => {
            let report = ctx.report.clone();
            ctx.obs.command(command.clone(), move |e| report(e));
            Ok(())
        }
        Action::Discord { command } => {
            let report = ctx.report.clone();
            ctx.discord.command(command.clone(), move |e| report(e));
            Ok(())
        }
    }
}

fn system(command: SystemCommand) -> Result<(), String> {
    let k = |vk| VKey { vk, extended: false };
    let win = VKey { vk: 0x5B, extended: true };
    // Programs are opened directly: a simulated shortcut can be swallowed by a game in front.
    match command {
        SystemCommand::ShowDesktop => win::send_chord(&[win, k(0x44)]), // win+d
        SystemCommand::TaskManager => win::open("taskmgr.exe", ""),
        SystemCommand::Explorer => win::open("explorer.exe", ""),
        SystemCommand::Screenshot => win::open("ms-screenclip:", ""),
        SystemCommand::Calculator => win::open("calc", ""),
        SystemCommand::Settings => win::open("ms-settings:", ""),
        SystemCommand::Lock => win::lock(),
        SystemCommand::Sleep => win::sleep(),
    }
}

/// Media keys that work in any window, games included: playback goes to Windows' media session,
/// volume to the audio device. Simulated keys are only the fallback, because the focused window
/// gets them first and games keep them.
fn media_key(key: MediaKey) -> Result<(), String> {
    // Volume keys go through SendInput (VK_VOLUME_*) so Windows shows its native volume OSD
    // slider, matching the laptop's physical volume keys.
    if matches!(key, MediaKey::VolumeUp | MediaKey::VolumeDown | MediaKey::Mute) {
        return win::send_chord(&[media_vkey(key)]);
    }
    match crate::media::control(key) {
        Ok(true) => Ok(()),
        Ok(false) => win::send_chord(&[media_vkey(key)]),
        Err(e) => {
            winsys::log::warn(format!("media session unavailable ({e}); sending the media key"));
            win::send_chord(&[media_vkey(key)])
        }
    }
}

fn media_vkey(key: MediaKey) -> VKey {
    let ext = |vk| VKey { vk, extended: true };
    match key {
        MediaKey::PlayPause => ext(0xB3),
        MediaKey::Next => ext(0xB0),
        MediaKey::Previous => ext(0xB1),
        MediaKey::Stop => ext(0xB2),
        MediaKey::VolumeUp => ext(0xAF),
        MediaKey::VolumeDown => ext(0xAE),
        MediaKey::Mute => ext(0xAD),
    }
}

mod win {
    use std::ffi::OsStr;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::System::Power::SetSuspendState;
    use windows_sys::Win32::System::Shutdown::LockWorkStation;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, MAPVK_VK_TO_VSC_EX,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
        MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos;

    use deckcore::MouseAction;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use super::VKey;

    fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        }
    }

    fn send(inputs: &[INPUT]) -> Result<(), String> {
        let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            Err(deckcore::i18n::tr("O Windows bloqueou o envio de teclas (janela de administrador em foco?)").into())
        }
    }

    /// The key's hardware scan code. Games that read the keyboard directly (DirectInput, raw
    /// input) look at it, not at the virtual-key code.
    pub fn scan_code(vk: u16) -> u16 {
        (unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC_EX) } & 0xff) as u16
    }

    /// Presses every key in order, holds briefly so global hooks (PowerToys, ShareX, G-Helper,
    /// RegisterHotKey) see the modifier state, then releases them in reverse order.
    pub fn send_chord(keys: &[VKey]) -> Result<(), String> {
        let flag = |k: &VKey| if k.extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
        if keys.len() > 1 {
            let (mods, last) = keys.split_at(keys.len() - 1);
            let mod_downs: Vec<INPUT> = mods.iter().map(|k| key_input(k.vk, scan_code(k.vk), flag(k))).collect();
            let key_down = [key_input(last[0].vk, scan_code(last[0].vk), flag(&last[0]))];
            let key_up = [key_input(last[0].vk, scan_code(last[0].vk), flag(&last[0]) | KEYEVENTF_KEYUP)];
            let mod_ups: Vec<INPUT> = mods.iter().rev().map(|k| key_input(k.vk, scan_code(k.vk), flag(k) | KEYEVENTF_KEYUP)).collect();
            send(&mod_downs)?;
            std::thread::sleep(std::time::Duration::from_millis(10));
            send(&key_down)?;
            std::thread::sleep(std::time::Duration::from_millis(25));
            send(&key_up)?;
            std::thread::sleep(std::time::Duration::from_millis(10));
            send(&mod_ups)
        } else {
            let downs: Vec<INPUT> = keys.iter().map(|k| key_input(k.vk, scan_code(k.vk), flag(k))).collect();
            let ups: Vec<INPUT> = keys.iter().rev().map(|k| key_input(k.vk, scan_code(k.vk), flag(k) | KEYEVENTF_KEYUP)).collect();
            send(&downs)?;
            std::thread::sleep(std::time::Duration::from_millis(20));
            send(&ups)
        }
    }

    pub fn type_text(text: &str) -> Result<(), String> {
        let mut inputs = Vec::new();
        for piece in super::text_pieces(text) {
            match piece {
                super::TextPiece::Key(vk) => {
                    inputs.push(key_input(vk, scan_code(vk), 0));
                    inputs.push(key_input(vk, scan_code(vk), KEYEVENTF_KEYUP));
                }
                super::TextPiece::Unit(unit) => {
                    inputs.push(key_input(0, unit, KEYEVENTF_UNICODE));
                    inputs.push(key_input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
            }
        }
        if inputs.is_empty() {
            return Err(deckcore::i18n::tr("Nenhum texto definido").into());
        }
        send(&inputs)
    }

    fn mouse_input(flags: u32, data: i32) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        }
    }

    pub fn mouse(action: MouseAction) -> Result<(), String> {
        let click = |down, up| vec![mouse_input(down, 0), mouse_input(up, 0)];
        let inputs = match action {
            MouseAction::LeftClick => click(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
            MouseAction::RightClick => click(MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
            MouseAction::MiddleClick => click(MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            MouseAction::DoubleClick => {
                let mut v = click(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP);
                v.extend(click(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP));
                v
            }
            MouseAction::ScrollUp => vec![mouse_input(MOUSEEVENTF_WHEEL, 120 * 3)],
            MouseAction::ScrollDown => vec![mouse_input(MOUSEEVENTF_WHEEL, -120 * 3)],
            MouseAction::MoveTo { x, y } => {
                return if unsafe { SetCursorPos(x, y) } != 0 {
                    Ok(())
                } else {
                    Err(deckcore::i18n::tr("Não foi possível mover o cursor").into())
                };
            }
        };
        send(&inputs)
    }

    pub fn lock() -> Result<(), String> {
        if unsafe { LockWorkStation() } != 0 {
            Ok(())
        } else {
            Err(deckcore::i18n::tr("Não foi possível bloquear o PC").into())
        }
    }

    /// Switches on the "shut down the system" privilege for this process. Every user has it,
    /// but off until a program turns it on; sleeping the PC needs it.
    pub fn enable_shutdown_privilege() -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, LUID, ERROR_SUCCESS};
        use windows_sys::Win32::Security::{
            AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
            TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut luid = LUID { LowPart: 0, HighPart: 0 };
            let name = wide("SeShutdownPrivilege");
            let mut ok = LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) != 0;
            if ok {
                let privileges = TOKEN_PRIVILEGES {
                    PrivilegeCount: 1,
                    Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
                };
                ok = AdjustTokenPrivileges(token, 0, &privileges, 0, std::ptr::null_mut(), std::ptr::null_mut()) != 0
                    && GetLastError() == ERROR_SUCCESS;
            }
            CloseHandle(token);
            ok
        }
    }

    pub fn sleep() -> Result<(), String> {
        enable_shutdown_privilege();
        if unsafe { SetSuspendState(0, 0, 0) } != 0 {
            Ok(())
        } else {
            Err(deckcore::i18n::tr("O Windows não permitiu suspender o PC").into())
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    /// Opens a file, folder, URL or program; `args` go to the program's command line.
    pub fn open(target: &str, args: &str) -> Result<(), String> {
        let op = wide("open");
        let file = wide(target);
        let params = wide(args);
        let res = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                if args.is_empty() { std::ptr::null() } else { params.as_ptr() },
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if res as isize > 32 {
            Ok(())
        } else {
            Err(deckcore::i18n::trf("Não foi possível abrir \"{}\"", &[&target]))
        }
    }
}


/// Asks a program to close (like its X button), by file name such as `chrome.exe`.
fn close_app(exe: &str) -> Result<(), String> {
    let exe = exe.trim();
    if exe.is_empty() {
        return Err(deckcore::i18n::tr("Nenhum programa escolhido para fechar").into());
    }
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    let name = if name.to_lowercase().ends_with(".exe") { name.to_string() } else { format!("{name}.exe") };
    if !winsys::process::is_running(&name) {
        return Err(deckcore::i18n::trf("{} não está aberto", &[&name]));
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Without /F: the program is asked to close, like its X button, so it can save.
    let status = std::process::Command::new("taskkill")
        .args(["/IM", &name])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(deckcore::i18n::trf("{} não aceitou fechar (pode estar sem janela ou pedindo para salvar)", &[&name]))
    }
}

/// What to open: without the quotes people paste around paths, with `%VARIABLES%` expanded.
fn clean_target(target: &str) -> String {
    let t = target.trim().trim_matches('"').trim();
    if !t.contains('%') {
        return t.to_string();
    }
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    let src: Vec<u16> = t.encode_utf16().chain(Some(0)).collect();
    let mut buf = vec![0u16; 32_768];
    let n = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n > buf.len() {
        return t.to_string();
    }
    String::from_utf16_lossy(&buf[..n.saturating_sub(1)])
}

/// Text to type, split into real keys (Enter, Tab) and plain characters. Many programs ignore
/// a line break or tab sent as a character.
#[derive(Debug, PartialEq)]
enum TextPiece {
    Key(u16),
    Unit(u16),
}

fn text_pieces(text: &str) -> Vec<TextPiece> {
    let mut out = Vec::new();
    for ch in text.replace("\r\n", "\n").chars() {
        match ch {
            '\n' => out.push(TextPiece::Key(0x0D)),
            '\t' => out.push(TextPiece::Key(0x09)),
            '\r' => {}
            c => {
                let mut buf = [0u16; 2];
                out.extend(c.encode_utf16(&mut buf).iter().map(|u| TextPiece::Unit(*u)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcore::{MouseAction, SpotifyCommand};

    #[test]
    fn text_line_breaks_and_tabs_are_real_keys() {
        use TextPiece::*;
        assert_eq!(text_pieces("a\r\nb\tç"), vec![Unit(97), Key(0x0D), Unit(98), Key(0x09), Unit(0xE7)]);
        assert_eq!(text_pieces("😀").len(), 2, "characters outside the BMP go as two units");
    }

    #[test]
    fn open_targets_lose_quotes_and_expand_variables() {
        assert_eq!(clean_target(r#"  "C:\Program Files\x.exe"  "#), r"C:\Program Files\x.exe");
        assert_eq!(clean_target("https://github.com"), "https://github.com");
        let windir = std::env::var("WINDIR").unwrap();
        assert_eq!(clean_target(r"%WINDIR%\notepad.exe").to_lowercase(), format!(r"{windir}\notepad.exe").to_lowercase());
    }

    #[test]
    fn keys_carry_their_scan_code() {
        assert_eq!(win::scan_code(0x41), 0x1E, "A");
        assert_eq!(win::scan_code(0x0D), 0x1C, "Enter");
        assert_ne!(win::scan_code(0x5B), 0, "Windows key");
    }

    #[test]
    fn the_shutdown_privilege_can_be_switched_on() {
        // Only turns the privilege on for this test process; it does not sleep the PC.
        assert!(win::enable_shutdown_privilege());
    }

    #[test]
    fn actions_round_trip_as_json() {
        let a = Action::Spotify { command: SpotifyCommand::NowPlaying };
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(json, r#"{"type":"spotify","command":"now_playing"}"#);
        assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), a);
    }

    #[test]
    fn new_actions_round_trip_as_json() {
        for a in [
            Action::Audio { command: deckcore::AudioCommand::ToggleMic, amount: None },
            Action::Sound { path: r"C:\sons\aplausos.mp3".into(), volume: 70 },
            Action::StopSounds,
            Action::System { command: SystemCommand::Lock },
            Action::Mouse { action: MouseAction::MoveTo { x: 10, y: -5 } },
        ] {
            let json = serde_json::to_string(&a).unwrap();
            assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), a, "{json}");
        }
        // Sounds saved without a volume play at 100 %.
        let a: Action = serde_json::from_str(r#"{"type":"sound","path":"x.wav"}"#).unwrap();
        assert_eq!(a, Action::Sound { path: "x.wav".into(), volume: 100 });
    }
}
