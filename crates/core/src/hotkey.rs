//! Parses hotkey text such as `ctrl+shift+m` into Windows virtual-key codes.
//! Pure data (no OS calls), so the editor can validate what the user types.
use crate::i18n::trf;


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VKey {
    pub vk: u16,
    pub extended: bool,
}

const fn k(vk: u16) -> VKey {
    VKey { vk, extended: false }
}
const fn ext(vk: u16) -> VKey {
    VKey { vk, extended: true }
}

fn key_by_name(name: &str) -> Option<VKey> {
    let n = name.trim().to_ascii_lowercase();
    if n.len() == 1 {
        let c = n.as_bytes()[0];
        if c.is_ascii_lowercase() {
            return Some(k(c.to_ascii_uppercase() as u16));
        }
        if c.is_ascii_digit() {
            return Some(k(c as u16));
        }
    }
    if let Some(num) = n.strip_prefix('f').and_then(|d| d.parse::<u16>().ok()) {
        if (1..=24).contains(&num) {
            return Some(k(0x70 + num - 1));
        }
    }
    Some(match n.as_str() {
        "ctrl" | "control" => k(0x11),
        "shift" => k(0x10),
        "alt" => k(0x12),
        "win" | "windows" | "super" | "meta" => ext(0x5B),
        "enter" | "return" => k(0x0D),
        "esc" | "escape" => k(0x1B),
        "tab" => k(0x09),
        "space" | "espaço" => k(0x20),
        "backspace" => k(0x08),
        "delete" | "del" => ext(0x2E),
        "insert" | "ins" => ext(0x2D),
        "home" => ext(0x24),
        "end" => ext(0x23),
        "pageup" | "pgup" => ext(0x21),
        "pagedown" | "pgdn" => ext(0x22),
        "up" | "cima" => ext(0x26),
        "down" | "baixo" => ext(0x28),
        "left" | "esquerda" => ext(0x25),
        "right" | "direita" => ext(0x27),
        "printscreen" | "prtsc" => ext(0x2C),
        "pause" => k(0x13),
        "capslock" => k(0x14),
        "numlock" => ext(0x90),
        "scrolllock" => k(0x91),
        "-" | "minus" => k(0xBD),
        "=" | "plus" => k(0xBB),
        "," | "comma" => k(0xBC),
        "." | "period" => k(0xBE),
        _ => return None,
    })
}

/// Parses `ctrl+shift+m` into the keys to press, in order.
pub fn parse_hotkey(text: &str) -> Result<Vec<VKey>, String> {
    let parts: Vec<&str> = text.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return Err(crate::i18n::tr("Digite um atalho, por exemplo ctrl+shift+m").into());
    }
    parts
        .iter()
        .map(|p| key_by_name(p).ok_or_else(|| trf("Tecla desconhecida: \"{}\"", &[&p])))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hotkeys() {
        assert_eq!(parse_hotkey("ctrl+shift+m").unwrap(), vec![k(0x11), k(0x10), k(0x4D)]);
        assert_eq!(parse_hotkey(" Alt + F4 ").unwrap(), vec![k(0x12), k(0x73)]);
        assert_eq!(parse_hotkey("win+left").unwrap(), vec![ext(0x5B), ext(0x25)]);
        assert_eq!(parse_hotkey("ctrl+1").unwrap(), vec![k(0x11), k(0x31)]);
        assert!(parse_hotkey("").is_err());
        assert!(parse_hotkey("ctrl+banana").is_err());
    }
}
