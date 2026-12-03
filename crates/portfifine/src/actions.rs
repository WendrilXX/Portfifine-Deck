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
        report: impl Fn(String) + Send + Sync + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Vec<Step>>();
        let ctx = Ctx { spotify, sounds: Soundboard::spawn(), obs, report: Arc::new(report) };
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
        Action::Hotkey { keys } => win::send_chord(&parse_hotkey(keys)?),
        Action::Media { key } => win::send_chord(&[media_vkey(*key)]),
        Action::Open { target, args } => {
            if target.trim().is_empty() {
                return Err(deckcore::i18n::tr("Nenhum destino definido para abrir").into());
            }
            win::open(target.trim(), args.trim())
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
    }
}

fn system(command: SystemCommand) -> Result<(), String> {
    let k = |vk| VKey { vk, extended: false };
    let win = VKey { vk: 0x5B, extended: true };
    match command {
        SystemCommand::ShowDesktop => win::send_chord(&[win, k(0x44)]), // win+d
        SystemCommand::TaskManager => win::send_chord(&[k(0x11), k(0x10), k(0x1B)]), // ctrl+shift+esc
        SystemCommand::Explorer => win::send_chord(&[win, k(0x45)]), // win+e
        SystemCommand::Screenshot => win::send_chord(&[win, k(0x10), k(0x53)]), // win+shift+s
        SystemCommand::Calculator => win::open("calc", ""),
        SystemCommand::Settings => win::open("ms-settings:", ""),
        SystemCommand::Lock => win::lock(),
        SystemCommand::Sleep => win::sleep(),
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
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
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

    /// Presses every key in order, then releases them in reverse order.
    pub fn send_chord(keys: &[VKey]) -> Result<(), String> {
        let flag = |k: &VKey| if k.extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
        let mut inputs: Vec<INPUT> = keys.iter().map(|k| key_input(k.vk, 0, flag(k))).collect();
        inputs.extend(keys.iter().rev().map(|k| key_input(k.vk, 0, flag(k) | KEYEVENTF_KEYUP)));
        send(&inputs)
    }

    pub fn type_text(text: &str) -> Result<(), String> {
        let mut inputs = Vec::new();
        for unit in text.encode_utf16() {
            inputs.push(key_input(0, unit, KEYEVENTF_UNICODE));
            inputs.push(key_input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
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

    pub fn sleep() -> Result<(), String> {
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
        return Err(format!("{name} não está aberto"));
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("taskkill")
        .args(["/IM", &name])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcore::{MouseAction, SpotifyCommand};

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
