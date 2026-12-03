//! Interface language. Texts are written in Portuguese in the code and translated through
//! `en.tsv` / `es.tsv` (one `portuguese<TAB>translation` per line; `\n` and `\t` escapes;
//! `#` comments). A Portuguese text with no translation is shown as is.
//!
//! `tr("Loja")` for fixed text, `trf("Tecla {}", &[&n])` for text with values (`{}` in order,
//! or `{0}`, `{1}` when a language needs another order), `tr_dyn` for text known at runtime.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

/// The user's choice (saved in the library).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    /// Follow the Windows display language.
    #[default]
    Auto,
    Pt,
    En,
    Es,
}

/// A language the interface is actually shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Pt,
    En,
    Es,
}

impl Lang {
    /// Code sent to plugins (`application.language`).
    pub fn code(self) -> &'static str {
        match self {
            Lang::Pt => "pt",
            Lang::En => "en",
            Lang::Es => "es",
        }
    }
}

impl Language {
    pub const ALL: [Language; 4] = [Language::Auto, Language::Pt, Language::En, Language::Es];

    /// `system` is the Windows language code ("pt", "es", "en"…).
    pub fn resolve(self, system: &str) -> Lang {
        match self {
            Language::Pt => Lang::Pt,
            Language::En => Lang::En,
            Language::Es => Lang::Es,
            Language::Auto => match system.get(..2).unwrap_or("").to_ascii_lowercase().as_str() {
                "pt" => Lang::Pt,
                "es" => Lang::Es,
                _ => Lang::En,
            },
        }
    }

    /// Each option in its own language, so anyone can find theirs.
    pub fn label(self) -> &'static str {
        match self {
            Language::Auto => tr("Automático"),
            Language::Pt => "Português",
            Language::En => "English",
            Language::Es => "Español",
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);
static SYSTEM: RwLock<String> = RwLock::new(String::new());

/// Remembers the Windows language, used by [`Language::Auto`].
pub fn set_system(code: &str) {
    if let Ok(mut s) = SYSTEM.write() {
        *s = code.to_string();
    }
}

/// Applies the user's choice; returns the language now shown.
pub fn apply(choice: Language) -> Lang {
    let system = SYSTEM.read().map(|s| s.clone()).unwrap_or_default();
    let lang = choice.resolve(&system);
    set(lang);
    lang
}

static LISTENER: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Called (on the thread that changed it) whenever the language changes, e.g. so the core
/// can rewrite its tray menu. Only one listener; later calls are ignored.
pub fn on_change(listener: fn()) {
    let _ = LISTENER.set(listener);
}

pub fn set(lang: Lang) {
    let code = match lang {
        Lang::Pt => 0,
        Lang::En => 1,
        Lang::Es => 2,
    };
    if CURRENT.swap(code, Ordering::Relaxed) != code {
        if let Some(listener) = LISTENER.get() {
            listener();
        }
    }
}

pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        2 => Lang::Es,
        _ => Lang::Pt,
    }
}

fn unescape(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\t", "\t")
}

fn parse(text: &'static str) -> HashMap<&'static str, &'static str> {
    let mut map = HashMap::new();
    for line in text.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((pt, other)) = line.split_once('\t') else { continue };
        let key: &'static str = if pt.contains('\\') { Box::leak(unescape(pt).into_boxed_str()) } else { pt };
        let value: &'static str = if other.contains('\\') { Box::leak(unescape(other).into_boxed_str()) } else { other };
        map.insert(key, value);
    }
    map
}

fn table(lang: Lang) -> Option<&'static HashMap<&'static str, &'static str>> {
    static EN: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static ES: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    match lang {
        Lang::Pt => None,
        Lang::En => Some(EN.get_or_init(|| parse(include_str!("en.tsv")))),
        Lang::Es => Some(ES.get_or_init(|| parse(include_str!("es.tsv")))),
    }
}

/// The text in the current language.
pub fn tr(pt: &'static str) -> &'static str {
    table(current()).and_then(|t| t.get(pt).copied()).unwrap_or(pt)
}

/// For text known only at runtime (e.g. a status sent by the core).
pub fn tr_dyn(pt: &str) -> String {
    table(current()).and_then(|t| t.get(pt).copied()).unwrap_or(pt).to_string()
}

/// `trf("Tecla {} de {}", &[&a, &b])`: translates the template, then fills `{}` in order
/// (or `{0}`, `{1}`… by position).
pub fn trf(pt: &'static str, args: &[&dyn Display]) -> String {
    fill(tr(pt), args)
}

fn fill(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut next = 0;
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inner = &after[..close];
        let index = if inner.is_empty() {
            next += 1;
            Some(next - 1)
        } else {
            inner.parse::<usize>().ok()
        };
        match index.and_then(|i| args.get(i)) {
            Some(a) => out.push_str(&a.to_string()),
            None => {
                out.push('{');
                out.push_str(inner);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_values_in_order_and_by_position() {
        assert_eq!(fill("Tecla {} de {}", &[&3, &"Padrão"]), "Tecla 3 de Padrão");
        assert_eq!(fill("{1}: {0}", &[&"a", &"b"]), "b: a");
        assert_eq!(fill("sem {} valor", &[]), "sem {} valor");
    }

    #[test]
    fn auto_follows_windows_and_unknown_falls_back_to_english() {
        assert_eq!(Language::Auto.resolve("pt-BR"), Lang::Pt);
        assert_eq!(Language::Auto.resolve("es-MX"), Lang::Es);
        assert_eq!(Language::Auto.resolve("fr-FR"), Lang::En);
        assert_eq!(Language::Pt.resolve("en-US"), Lang::Pt);
    }

    #[test]
    fn real_texts_are_translated() {
        let en = table(Lang::En).unwrap();
        let es = table(Lang::Es).unwrap();
        assert_eq!(en.get("Loja"), Some(&"Store"));
        assert_eq!(es.get("Loja"), Some(&"Tienda"));
        assert_eq!(en.get("O plugin \"{}\" não está rodando"), Some(&"The plugin \"{}\" is not running"), "quotes");
        assert!(en.get("O app da Fifine (fifine Control Deck) abriu.

Os dois controlando o D6 ao mesmo tempo fazem as teclas piscarem e trocarem de imagem.

Fechar o app da Fifine agora?").is_some(), "line breaks");
        assert_eq!(fill(es.get("Página {} de {}").unwrap(), &[&2, &5]), "Página 2 de 5");
    }

    #[test]
    fn tables_parse_and_translations_keep_their_placeholders() {
        for lang in [Lang::En, Lang::Es] {
            let t = table(lang).unwrap();
            for (pt, other) in t {
                assert_eq!(pt.matches("{}").count(), other.matches("{}").count() + (0..9).map(|i| other.matches(&format!("{{{i}}}")).count()).sum::<usize>(), "{lang:?}: {pt:?} → {other:?}");
            }
        }
    }
}
