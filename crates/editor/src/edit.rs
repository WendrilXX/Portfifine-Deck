//! Pure helpers for editing a key: which behaviour/step/field a control refers to, how to read
//! and write its text, and short summaries for the UI.
use deckcore::i18n::{tr, trf};

use deckcore::{Action, Behavior, KeySlot, MouseAction, MultiMode, Nav, ObsCommand, Step};
use gpui::Keystroke;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gesture {
    Tap,
    Hold,
}

/// A list of steps inside a behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum List {
    /// Multi-action steps.
    Multi,
    /// Toggle: first press.
    First,
    /// Toggle: second press.
    Second,
}

/// Every editable text field of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Title,
    AltTitle,
    /// Text of a single-action behaviour (hotkey, target, text).
    Value(Gesture),
    /// Carousel interval of a multi-action.
    Seconds(Gesture),
    /// Command-line arguments of an "Abrir" action.
    Args(Gesture),
    Step(Gesture, List, usize),
}

pub fn behavior(slot: &KeySlot, g: Gesture) -> Option<&Behavior> {
    match g {
        Gesture::Tap => slot.tap.as_ref(),
        Gesture::Hold => slot.hold.as_ref(),
    }
}

pub fn behavior_mut(slot: &mut KeySlot, g: Gesture) -> &mut Option<Behavior> {
    match g {
        Gesture::Tap => &mut slot.tap,
        Gesture::Hold => &mut slot.hold,
    }
}

pub fn steps(b: &Behavior, list: List) -> Option<&Vec<Step>> {
    match (b, list) {
        (Behavior::Multi { steps, .. }, List::Multi) => Some(steps),
        (Behavior::Toggle { first, .. }, List::First) => Some(first),
        (Behavior::Toggle { second, .. }, List::Second) => Some(second),
        _ => None,
    }
}

pub fn steps_mut(b: &mut Behavior, list: List) -> Option<&mut Vec<Step>> {
    match (b, list) {
        (Behavior::Multi { steps, .. }, List::Multi) => Some(steps),
        (Behavior::Toggle { first, .. }, List::First) => Some(first),
        (Behavior::Toggle { second, .. }, List::Second) => Some(second),
        _ => None,
    }
}

/// Text value and placeholder of an action that has one, e.g. a hotkey.
pub fn action_text(a: &Action) -> Option<(String, &'static str)> {
    Some(match a {
        Action::Hotkey { keys } => (keys.clone(), "ctrl+shift+m"),
        Action::Open { target, .. } => (target.clone(), r"https://… ou C:\caminho\programa.exe"),
        Action::Text { text, .. } => (text.clone(), tr("Texto a digitar")),
        Action::Sound { path, .. } => (path.clone(), r"C:\caminho\som.mp3"),
        Action::Timer { seconds, .. } => (deckcore::action::clock(*seconds as u64), tr("mm:ss, ex.: 5:00")),
        Action::CloseApp { exe } => (exe.clone(), tr("programa.exe, ex.: chrome.exe")),
        Action::Mouse { action: MouseAction::MoveTo { x, y } } => (format!("{x}, {y}"), tr("x, y (pixels da tela)")),
        Action::Obs { command: ObsCommand::SetScene { scene } } => (scene.clone(), tr("Nome da cena no OBS")),
        Action::Obs { command: ObsCommand::ToggleMute { input } } => (input.clone(), tr("Nome do áudio no OBS")),
        Action::Discord { command: deckcore::DiscordCommand::JoinVoice { channel } } => (channel.clone(), tr("ID do canal de voz")),
        Action::GHelper { command, hotkey, .. } => (hotkey.clone(), command.default_hotkey()),
        _ => return None,
    })
}

/// "5:00", "1:30:00" or plain seconds ("90").
pub fn parse_clock(text: &str) -> Option<u32> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() > 3 || parts.iter().any(|p| p.trim().is_empty()) {
        return None;
    }
    parts.iter().try_fold(0u32, |acc, p| Some(acc.checked_mul(60)? + p.trim().parse::<u32>().ok()?))
}

/// Parses "x, y" (spaces optional).
pub fn parse_point(text: &str) -> Option<(i32, i32)> {
    let (x, y) = text.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

fn set_action_text(a: &mut Action, text: String) {
    match a {
        Action::Hotkey { keys } => *keys = text,
        Action::Open { target, .. } => *target = text,
        Action::Text { text: t, .. } => *t = text,
        Action::Sound { path, .. } => *path = text,
        Action::Timer { seconds, .. } => {
            if let Some(s) = parse_clock(&text) {
                *seconds = s.clamp(1, 24 * 3600);
            }
        }
        // A picked file becomes its name: closing goes by program name.
        Action::CloseApp { exe } => *exe = text.trim().rsplit(['\\', '/']).next().unwrap_or("").to_string(),
        Action::Obs { command: ObsCommand::SetScene { scene } } => *scene = text,
        Action::Obs { command: ObsCommand::ToggleMute { input } } => *input = text,
        Action::Discord { command: deckcore::DiscordCommand::JoinVoice { channel } } => *channel = text.trim().to_string(),
        Action::GHelper { hotkey, .. } => *hotkey = text.trim().to_string(),
        Action::Mouse { action: MouseAction::MoveTo { x, y } } => {
            if let Some((nx, ny)) = parse_point(&text) {
                (*x, *y) = (nx, ny);
            }
        }
        _ => {}
    }
}

fn step_mut(slot: &mut KeySlot, g: Gesture, list: List, i: usize) -> Option<&mut Step> {
    steps_mut(behavior_mut(slot, g).as_mut()?, list)?.get_mut(i)
}

/// Current text and placeholder for a field.
pub fn field_text(slot: &KeySlot, field: Field) -> (String, &'static str) {
    let none = (String::new(), "");
    match field {
        Field::Title => (slot.appearance.title.clone(), tr("Título na tecla")),
        Field::AltTitle => match &slot.tap {
            Some(Behavior::Toggle { alt, .. }) => (alt.title.clone(), tr("Título no 2º estado")),
            _ => none,
        },
        Field::Value(g) => match behavior(slot, g) {
            Some(Behavior::Action { action }) => action_text(action).unwrap_or(none),
            _ => none,
        },
        Field::Seconds(g) => match behavior(slot, g) {
            Some(Behavior::Multi { mode: MultiMode::Carousel { seconds }, .. }) => (seconds.to_string(), "segundos"),
            _ => none,
        },
        Field::Args(g) => match behavior(slot, g) {
            Some(Behavior::Action { action: Action::Open { args, .. } }) => (args.clone(), tr("Argumentos (opcional), ex.: --incognito")),
            _ => none,
        },
        Field::Step(g, list, i) => {
            let step = behavior(slot, g).and_then(|b| steps(b, list)).and_then(|s| s.get(i));
            match step {
                Some(Step::Run { action }) => action_text(action).unwrap_or(none),
                Some(Step::Wait { ms }) => (ms.to_string(), "ms"),
                None => none,
            }
        }
    }
}

/// Writes a field's text back into the key.
pub fn apply_field(slot: &mut KeySlot, field: Field, text: String) {
    match field {
        Field::Title => slot.appearance.title = text,
        Field::AltTitle => {
            if let Some(Behavior::Toggle { alt, .. }) = &mut slot.tap {
                alt.title = text;
            }
        }
        Field::Value(g) => {
            if let Some(Behavior::Action { action }) = behavior_mut(slot, g) {
                set_action_text(action, text);
            }
        }
        Field::Seconds(g) => {
            if let Some(Behavior::Multi { mode: MultiMode::Carousel { seconds }, .. }) = behavior_mut(slot, g) {
                if let Ok(v) = text.trim().parse::<u32>() {
                    *seconds = v.clamp(1, 3600);
                }
            }
        }
        Field::Args(g) => {
            if let Some(Behavior::Action { action: Action::Open { args, .. } }) = behavior_mut(slot, g) {
                *args = text;
            }
        }
        Field::Step(g, list, i) => match step_mut(slot, g, list, i) {
            Some(Step::Run { action }) => set_action_text(action, text),
            Some(Step::Wait { ms }) => {
                if let Ok(v) = text.trim().parse::<u32>() {
                    *ms = v.min(deckcore::action::MAX_WAIT_MS);
                }
            }
            None => {}
        },
    }
}

/// Converts a recorded keystroke to our hotkey text (`ctrl+shift+m`). Modifier-only presses
/// return `None` so recording waits for the real key.
pub fn hotkey_from_keystroke(k: &Keystroke) -> Option<String> {
    let key = k.key.to_lowercase();
    if matches!(key.as_str(), "control" | "ctrl" | "shift" | "alt" | "platform" | "super" | "win" | "meta" | "") {
        return None;
    }
    let mut parts = Vec::new();
    if k.modifiers.control {
        parts.push("ctrl".to_string());
    }
    if k.modifiers.shift {
        parts.push("shift".into());
    }
    if k.modifiers.alt {
        parts.push("alt".into());
    }
    if k.modifiers.platform {
        parts.push("win".into());
    }
    parts.push(match key.as_str() {
        "escape" => "esc".into(),
        " " => "space".into(),
        other => other.to_string(),
    });
    Some(parts.join("+"))
}

pub fn action_summary(a: &Action) -> String {
    match a {
        Action::Hotkey { keys } if keys.is_empty() => tr("Atalho").into(),
        Action::Hotkey { keys } => keys.to_uppercase(),
        Action::Media { key } => key.label().into(),
        Action::Open { target, .. } if target.is_empty() => tr("Abrir").into(),
        Action::Open { target, .. } => trf("Abrir {}", &[&(short_path(target))]),
        Action::Text { .. } => tr("Texto").into(),
        Action::Spotify { command } => command.label().into(),
        other => other.label(),
    }
}

fn short_path(target: &str) -> String {
    let t = target.trim_end_matches(['\\', '/']);
    let name = t.rsplit(['\\', '/']).next().unwrap_or(t);
    let name = name.trim_start_matches("https://").trim_start_matches("http://");
    if name.chars().count() > 14 { format!("{}…", name.chars().take(13).collect::<String>()) } else { name.into() }
}

pub fn summary(b: &Behavior) -> String {
    match b {
        Behavior::Action { action } => action_summary(action),
        Behavior::Multi { steps, mode } => format!("{} · {} passo(s)", mode.label(), steps.len()),
        Behavior::Toggle { .. } => tr("Alternar").into(),
        Behavior::Folder { .. } => tr("Pasta").into(),
        Behavior::Navigate { nav } => match nav {
            Nav::NextPage => tr("Próxima página").into(),
            Nav::PreviousPage => tr("Página anterior").into(),
            Nav::Page { index } => trf("Página {}", &[&(index + 1)]),
            Nav::Profile { .. } => tr("Trocar perfil").into(),
            Nav::Back => tr("Voltar").into(),
            Nav::Indicator => tr("Indicador de página").into(),
        },
    }
}

pub fn step_summary(step: &Step) -> String {
    match step {
        Step::Run { action } => action_summary(action),
        Step::Wait { ms } => trf("Esperar {} ms", &[&ms]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcore::MediaKey;

    #[test]
    fn clock_text_parses() {
        assert_eq!(parse_clock("5:00"), Some(300));
        assert_eq!(parse_clock("90"), Some(90));
        assert_eq!(parse_clock("1:30:00"), Some(5400));
        assert_eq!(parse_clock("5:"), None);
        assert_eq!(parse_clock("abc"), None);
    }

    #[test]
    fn fields_read_and_write_nested_steps() {
        let mut slot = KeySlot {
            hold: Some(Behavior::Multi {
                mode: Default::default(),
                steps: vec![
                    Step::Run { action: Action::Hotkey { keys: "ctrl+a".into() } },
                    Step::Wait { ms: 100 },
                    Step::Run { action: Action::Media { key: MediaKey::Mute } },
                ],
            }),
            ..Default::default()
        };
        let f0 = Field::Step(Gesture::Hold, List::Multi, 0);
        let f1 = Field::Step(Gesture::Hold, List::Multi, 1);
        assert_eq!(field_text(&slot, f0).0, "ctrl+a");
        apply_field(&mut slot, f0, "ctrl+b".into());
        apply_field(&mut slot, f1, "250".into());
        apply_field(&mut slot, f1, "abc".into()); // ignored
        assert_eq!(field_text(&slot, f0).0, "ctrl+b");
        assert_eq!(field_text(&slot, f1).0, "250");
        assert_eq!(field_text(&slot, Field::Step(Gesture::Hold, List::Multi, 2)).0, "");
    }

    #[test]
    fn mouse_position_and_carousel_seconds_fields() {
        let mut slot = KeySlot {
            tap: Some(Behavior::Action { action: Action::Mouse { action: MouseAction::MoveTo { x: 0, y: 0 } } }),
            hold: Some(Behavior::Multi { steps: vec![], mode: MultiMode::Carousel { seconds: 3 } }),
            ..Default::default()
        };
        apply_field(&mut slot, Field::Value(Gesture::Tap), " 1920 , -40 ".into());
        assert_eq!(field_text(&slot, Field::Value(Gesture::Tap)).0, "1920, -40");
        apply_field(&mut slot, Field::Value(Gesture::Tap), "oops".into()); // ignored
        assert_eq!(field_text(&slot, Field::Value(Gesture::Tap)).0, "1920, -40");
        apply_field(&mut slot, Field::Seconds(Gesture::Hold), "0".into());
        assert_eq!(field_text(&slot, Field::Seconds(Gesture::Hold)).0, "1", "at least 1 s");
    }

    #[test]
    fn recorded_keystrokes_become_hotkeys() {
        let k = Keystroke::parse("ctrl-shift-m").unwrap();
        assert_eq!(hotkey_from_keystroke(&k).as_deref(), Some("ctrl+shift+m"));
        let k = Keystroke::parse("alt-f4").unwrap();
        assert_eq!(hotkey_from_keystroke(&k).as_deref(), Some("alt+f4"));
        let k = Keystroke::parse("shift").unwrap();
        assert_eq!(hotkey_from_keystroke(&k), None);
        // Whatever we record must be accepted by the parser used at run time.
        for s in ["ctrl-shift-m", "alt-f4", "ctrl-escape", "ctrl-pageup", "shift-left"] {
            let text = hotkey_from_keystroke(&Keystroke::parse(s).unwrap()).unwrap();
            assert!(deckcore::hotkey::parse_hotkey(&text).is_ok(), "{s} → {text}");
        }
    }
}
