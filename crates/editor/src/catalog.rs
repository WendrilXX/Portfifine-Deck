//! The action library shown on the right: what can be dragged onto a key.

use deckcore::{Action, AudioCommand, Behavior, DiscordCommand, MediaKey, MouseAction, MultiMode, Nav, ObsCommand, Page, PowerToysCommand, SpotifyCommand, Step, SystemCommand};
use deckcore::i18n::tr;


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    System,
    Audio,
    Media,
    Spotify,
    Obs,
    Discord,
    PowerToys,
    Deck,
    Mouse,
    Advanced,
}

impl Category {
    pub const ALL: [Category; 10] = [
        Category::Deck,
        Category::System,
        Category::Audio,
        Category::Media,
        Category::Spotify,
        Category::Obs,
        Category::Discord,
        Category::PowerToys,
        Category::Mouse,
        Category::Advanced,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::System => tr("Sistema"),
            Category::Audio => tr("Áudio"),
            Category::Obs => tr("OBS Studio"),
            Category::Discord => "Discord",
            Category::PowerToys => "PowerToys",
            Category::Mouse => tr("Mouse"),
            Category::Media => tr("Mídia do Windows"),
            Category::Spotify => tr("Spotify"),
            Category::Deck => tr("Deck"),
            Category::Advanced => tr("Avançado"),
        }
    }

    /// Line icon (see `ui_icons`) used when an action has no icon of its own.
    pub fn icon(self) -> &'static str {
        match self {
            Category::System => "monitor",
            Category::Audio => "volume",
            Category::Obs => "record",
            Category::Discord => "headphones",
            Category::PowerToys => "settings",
            Category::Mouse => "mouse",
            Category::Media => "play",
            Category::Spotify => "music",
            Category::Deck => "deck",
            Category::Advanced => "layers",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub category: Category,
    pub name: &'static str,
    pub description: &'static str,
    pub behavior: Behavior,
}

fn action(category: Category, name: &'static str, description: &'static str, action: Action) -> Entry {
    Entry { category, name, description, behavior: Behavior::Action { action } }
}

/// The library's one-line description of what a key does (for the settings panel).
pub fn describe(behavior: &Behavior) -> Option<&'static str> {
    let same = |e: &Entry| match (&e.behavior, behavior) {
        (Behavior::Navigate { nav: a }, Behavior::Navigate { nav: b }) => std::mem::discriminant(a) == std::mem::discriminant(b),
        (a, b) => a == b,
    };
    let all = entries();
    all.iter().find(|e| same(e)).or_else(|| {
        let Behavior::Action { action } = behavior else { return None };
        all.iter().find(|e| matches!(&e.behavior, Behavior::Action { action: a } if std::mem::discriminant(a) == std::mem::discriminant(action)))
    })
    .map(|e| e.description)
}

pub fn entries() -> Vec<Entry> {
    use Category::*;
    let mut v = vec![
        action(System, tr("Atalho de teclado"), tr("Envia uma combinação como Ctrl+Shift+M"), Action::Hotkey { keys: String::new() }),
        action(System, tr("Abrir"), tr("Abre um site, arquivo, pasta ou programa"), Action::Open { target: String::new(), args: String::new() }),
        action(System, tr("Digitar texto"), tr("Escreve um texto na janela em foco"), Action::Text { text: String::new(), enter: false }),
        action(System, tr("Fechar programa"), tr("Fecha um programa aberto, como o X da janela"), Action::CloseApp { exe: String::new() }),
    ];
    for command in SystemCommand::ALL {
        v.push(action(System, command.label(), tr("Comando do Windows"), Action::System { command }));
    }
    for command in AudioCommand::ALL {
        let description = match command {
            AudioCommand::ToggleMic => tr("Muta/desmuta o microfone e mostra o estado na tecla"),
            AudioCommand::ToggleMute => tr("Muta/desmuta o som do PC e mostra o estado"),
            AudioCommand::SetVolume => tr("Deixa o volume do Windows num nível escolhido"),
            _ => tr("Volume do Windows; a tecla mostra o nível"),
        };
        v.push(action(Audio, command.label(), description, Action::Audio { command, amount: None }));
    }
    v.push(action(Audio, tr("Tocar som"), tr("Toca um arquivo de áudio (soundboard)"), Action::Sound { path: String::new(), volume: 100 }));
    v.push(action(Audio, tr("Parar sons"), tr("Para todos os sons tocando"), Action::StopSounds));
    for command in ObsCommand::SIMPLE {
        let description = match command {
            ObsCommand::ToggleRecord => tr("Inicia/para a gravação; a tecla fica vermelha gravando"),
            ObsCommand::ToggleStream => tr("Inicia/para a transmissão; vermelha ao vivo"),
            ObsCommand::Screenshot => tr("Salva um PNG da cena atual em Imagens"),
            _ => tr("Comando do OBS Studio"),
        };
        let name = match command {
            ObsCommand::ToggleRecord => tr("Gravar"),
            ObsCommand::ToggleRecordPause => tr("Pausar gravação"),
            ObsCommand::ToggleStream => tr("Transmitir"),
            ObsCommand::ToggleVirtualCam => tr("Câmera virtual"),
            ObsCommand::ToggleReplayBuffer => tr("Replay buffer"),
            ObsCommand::SaveReplay => tr("Salvar replay"),
            ObsCommand::ToggleStudioMode => tr("Modo estúdio"),
            _ => tr("Captura do OBS"),
        };
        v.push(action(Obs, name, description, Action::Obs { command }));
    }
    v.push(action(Obs, tr("Trocar de cena"), tr("Vai para uma cena; a tecla acende na cena atual"), Action::Obs { command: ObsCommand::SetScene { scene: String::new() } }));
    v.push(action(Obs, tr("Mostrar/ocultar fonte"), tr("Liga e desliga uma fonte (webcam, overlay…)"), Action::Obs { command: ObsCommand::ToggleSource { scene: String::new(), source: String::new() } }));
    v.push(action(Obs, tr("Mutar áudio"), tr("Muta uma fonte de áudio do OBS (mic, desktop…)"), Action::Obs { command: ObsCommand::ToggleMute { input: String::new() } }));
    for command in DiscordCommand::SIMPLE {
        let description = match command {
            DiscordCommand::ToggleMute => tr("Liga/desliga seu microfone no Discord; a tecla fica vermelha mutado"),
            DiscordCommand::ToggleDeafen => tr("Liga/desliga o som do Discord para você; vermelha ensurdecido"),
            _ => tr("Sai do canal de voz em que você está"),
        };
        v.push(action(Discord, command.label(), description, Action::Discord { command }));
    }
    v.push(action(
        Discord,
        DiscordCommand::JoinVoice { channel: String::new() }.label(),
        tr("Entra num canal de voz escolhido"),
        Action::Discord { command: DiscordCommand::JoinVoice { channel: String::new() } },
    ));
    for command in PowerToysCommand::ALL {
        let description = match command {
            PowerToysCommand::Awake => "Native Keep Screen On toggle with live ON/OFF state",
            PowerToysCommand::AlwaysOnTop => "Pin the focused window always on top (Win+Ctrl+T)",
            PowerToysCommand::ColorPicker => "PowerToys Color Picker (Win+Shift+C)",
            PowerToysCommand::TextExtractor => "PowerToys OCR Text Extractor (Win+Shift+T)",
            PowerToysCommand::FancyZones => "FancyZones layout editor (Win+Shift+`)",
            PowerToysCommand::ScreenRuler => "PowerToys Screen Ruler (Win+Shift+M)",
            PowerToysCommand::PastePlain => "Paste as plain text (Win+Ctrl+Alt+V)",
        };
        v.push(action(PowerToys, command.label(), description, Action::PowerToys { command, off_icon: None }));
    }
    for a in MouseAction::PRESETS {
        v.push(action(Mouse, a.label(), tr("Simula o mouse"), Action::Mouse { action: a }));
    }
    for key in MediaKey::ALL {
        v.push(action(Media, key.label(), tr("Tecla de mídia do Windows"), Action::Media { key }));
    }
    for command in SpotifyCommand::ALL {
        let description = match command {
            SpotifyCommand::NowPlaying => tr("Mostra a capa e a música atual"),
            _ => tr("Controle local do app do Spotify"),
        };
        v.push(action(Spotify, command.label(), description, Action::Spotify { command }));
    }
    v.extend([
        Entry {
            category: Deck,
            name: tr("Pasta"),
            description: tr("Abre mais 14 teclas; a tecla 1 vira Voltar"),
            behavior: Behavior::Folder { page: Page::default() },
        },
        Entry {
            category: Deck,
            name: tr("Trocar perfil"),
            description: tr("Mostra outro perfil no deck"),
            behavior: Behavior::Navigate { nav: Nav::Profile { id: String::new() } },
        },
        Entry {
            category: Deck,
            name: tr("Página anterior"),
            description: tr("Volta uma página do perfil"),
            behavior: Behavior::Navigate { nav: Nav::PreviousPage },
        },
        Entry {
            category: Deck,
            name: tr("Próxima página"),
            description: tr("Vai para a próxima página do perfil"),
            behavior: Behavior::Navigate { nav: Nav::NextPage },
        },
        Entry {
            category: Deck,
            name: tr("Ir para a página"),
            description: tr("Vai direto para uma página escolhida"),
            behavior: Behavior::Navigate { nav: Nav::Page { index: 0 } },
        },
        Entry {
            category: Deck,
            name: tr("Indicador de página"),
            description: tr("Mostra \"2/3\"; ao tocar, vai para a próxima página"),
            behavior: Behavior::Navigate { nav: Nav::Indicator },
        },
        action(Deck, tr("Brilho"), tr("Aumenta, diminui ou fixa o brilho do deck"), Action::Brightness { change: 10, level: None }),
        action(Deck, tr("Desligar a tela"), tr("Apaga as teclas até o próximo toque"), Action::DeckSleep),
        action(Deck, tr("Timer"), tr("Contagem regressiva na tecla; tocar inicia e pausa"), Action::Timer { seconds: 300, sound: None }),
        Entry {
            category: Advanced,
            name: tr("Ação aleatória"),
            description: tr("Cada toque executa uma ação sorteada da lista"),
            behavior: Behavior::Multi { steps: Vec::new(), mode: MultiMode::Random },
        },
        Entry {
            category: Advanced,
            name: tr("Em ciclo"),
            description: tr("Cada toque executa a próxima ação da lista"),
            behavior: Behavior::Multi { steps: Vec::new(), mode: MultiMode::Cycle },
        },
        Entry {
            category: Advanced,
            name: tr("Carrossel"),
            description: tr("A tecla troca de ação sozinha; o toque executa a que aparece"),
            behavior: Behavior::Multi { steps: Vec::new(), mode: MultiMode::Carousel { seconds: 3 } },
        },
        Entry {
            category: Advanced,
            name: tr("Multi-ação"),
            description: tr("Vários passos em sequência, com esperas"),
            behavior: Behavior::Multi { steps: Vec::new(), mode: Default::default() },
        },
        Entry {
            category: Advanced,
            name: tr("Alternar"),
            description: tr("Alterna entre duas ações a cada toque (ex.: mic on/off)"),
            behavior: Behavior::Toggle { first: Vec::new(), second: Vec::new(), alt: Default::default() },
        },
    ]);
    v
}

pub fn matches(entry: &Entry, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty()
        || entry.name.to_lowercase().contains(&q)
        || entry.description.to_lowercase().contains(&q)
        || entry.category.label().to_lowercase().contains(&q)
}

/// Steps that can be added to a multi-action or toggle list.
pub fn step_templates() -> Vec<(&'static str, Step)> {
    vec![
        (tr("Atalho"), Step::Run { action: Action::Hotkey { keys: String::new() } }),
        (tr("Texto"), Step::Run { action: Action::Text { text: String::new(), enter: false } }),
        (tr("Abrir"), Step::Run { action: Action::Open { target: String::new(), args: String::new() } }),
        (tr("Mídia"), Step::Run { action: Action::Media { key: MediaKey::PlayPause } }),
        (tr("Spotify"), Step::Run { action: Action::Spotify { command: SpotifyCommand::PlayPause } }),
        (tr("Som"), Step::Run { action: Action::Sound { path: String::new(), volume: 100 } }),
        (tr("Áudio"), Step::Run { action: Action::Audio { command: AudioCommand::ToggleMic, amount: None } }),
        (tr("Windows"), Step::Run { action: Action::System { command: SystemCommand::ShowDesktop } }),
        (tr("Mouse"), Step::Run { action: Action::Mouse { action: MouseAction::LeftClick } }),
        ("OBS", Step::Run { action: Action::Obs { command: ObsCommand::ToggleRecord } }),
        (tr("Cena do OBS"), Step::Run { action: Action::Obs { command: ObsCommand::SetScene { scene: String::new() } } }),
        (tr("Fechar programa"), Step::Run { action: Action::CloseApp { exe: String::new() } }),
        (tr("Parar sons"), Step::Run { action: Action::StopSounds }),
        (tr("Brilho"), Step::Run { action: Action::Brightness { change: 10, level: None } }),
        (tr("Esperar"), Step::Wait { ms: 500 }),
    ]
}

/// Line icon for one library entry.
pub fn icon(entry: &Entry) -> &'static str {
    match &entry.behavior {
        Behavior::Action { action } => action_icon(action).unwrap_or(entry.category.icon()),
        other => behavior_icon(other),
    }
}

/// Icon for what a key does (used in the inspector header).
pub fn behavior_icon(behavior: &Behavior) -> &'static str {
    match behavior {
        Behavior::Folder { .. } => "folder",
        Behavior::Navigate { nav: Nav::NextPage } => "arrow-right",
        Behavior::Navigate { nav: Nav::PreviousPage } => "arrow-left",
        Behavior::Navigate { nav: Nav::Profile { .. } } => "layers",
        Behavior::Navigate { nav: Nav::Indicator } => "square",
        Behavior::Navigate { .. } => "hash",
        Behavior::Multi { mode: MultiMode::Random, .. } => "shuffle",
        Behavior::Multi { mode: MultiMode::Cycle, .. } => "repeat",
        Behavior::Multi { mode: MultiMode::Carousel { .. }, .. } => "carousel",
        Behavior::Multi { .. } => "list",
        Behavior::Toggle { .. } => "toggle",
        Behavior::Action { action } => action_icon(action).unwrap_or("keyboard"),
    }
}

/// The same icon the key shows on the deck (`deckcore::symbol`).
fn action_icon(action: &Action) -> Option<&'static str> {
    deckcore::symbol::action_symbol(action).map(|(name, _)| name)
}

#[cfg(test)]
mod icon_tests {
    #[test]
    fn every_entry_has_a_known_icon() {
        for e in super::entries() {
            let name = super::icon(&e);
            assert!(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("assets/icons/{name}.svg")).is_file(), "{} → {name}", e.name);
        }
    }
}
