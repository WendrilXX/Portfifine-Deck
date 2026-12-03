//! The action library shown on the right: what can be dragged onto a key.

use deckcore::{Action, AudioCommand, Behavior, MediaKey, MouseAction, MultiMode, Nav, ObsCommand, Page, SpotifyCommand, Step, SystemCommand};


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    System,
    Audio,
    Media,
    Spotify,
    Obs,
    Navigation,
    Mouse,
    Advanced,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Category::System,
        Category::Audio,
        Category::Media,
        Category::Spotify,
        Category::Obs,
        Category::Navigation,
        Category::Mouse,
        Category::Advanced,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::System => "Sistema",
            Category::Audio => "Áudio",
            Category::Obs => "OBS Studio",
            Category::Mouse => "Mouse",
            Category::Media => "Mídia do Windows",
            Category::Spotify => "Spotify",
            Category::Navigation => "Navegação",
            Category::Advanced => "Avançado",
        }
    }

    /// Line icon (see `ui_icons`) used when an action has no icon of its own.
    pub fn icon(self) -> &'static str {
        match self {
            Category::System => "monitor",
            Category::Audio => "volume",
            Category::Obs => "record",
            Category::Mouse => "mouse",
            Category::Media => "play",
            Category::Spotify => "music",
            Category::Navigation => "arrow-right",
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

pub fn entries() -> Vec<Entry> {
    use Category::*;
    let mut v = vec![
        action(System, "Atalho de teclado", "Envia uma combinação como Ctrl+Shift+M", Action::Hotkey { keys: String::new() }),
        action(System, "Abrir", "Abre um site, arquivo, pasta ou programa", Action::Open { target: String::new() }),
        action(System, "Digitar texto", "Escreve um texto na janela em foco", Action::Text { text: String::new() }),
        action(System, "Brilho +", "Aumenta o brilho do deck", Action::Brightness { change: 10 }),
        action(System, "Brilho −", "Diminui o brilho do deck", Action::Brightness { change: -10 }),
    ];
    for command in SystemCommand::ALL {
        v.push(action(System, command.label(), "Comando do Windows", Action::System { command }));
    }
    for command in AudioCommand::ALL {
        let description = match command {
            AudioCommand::ToggleMic => "Muta/desmuta o microfone e mostra o estado na tecla",
            AudioCommand::ToggleMute => "Muta/desmuta o som do PC e mostra o estado",
            _ => "Volume do Windows; a tecla mostra o nível",
        };
        v.push(action(Audio, command.label(), description, Action::Audio { command }));
    }
    v.push(action(Audio, "Tocar som", "Toca um arquivo de áudio (soundboard)", Action::Sound { path: String::new(), volume: 100 }));
    v.push(action(Audio, "Parar sons", "Para todos os sons tocando", Action::StopSounds));
    for command in ObsCommand::SIMPLE {
        let description = match command {
            ObsCommand::ToggleRecord => "Inicia/para a gravação; a tecla fica vermelha gravando",
            ObsCommand::ToggleStream => "Inicia/para a transmissão; vermelha ao vivo",
            ObsCommand::Screenshot => "Salva um PNG da cena atual em Imagens",
            _ => "Comando do OBS Studio",
        };
        let name = match command {
            ObsCommand::ToggleRecord => "Gravar",
            ObsCommand::ToggleRecordPause => "Pausar gravação",
            ObsCommand::ToggleStream => "Transmitir",
            ObsCommand::ToggleVirtualCam => "Câmera virtual",
            ObsCommand::ToggleReplayBuffer => "Replay buffer",
            ObsCommand::SaveReplay => "Salvar replay",
            ObsCommand::ToggleStudioMode => "Modo estúdio",
            _ => "Captura do OBS",
        };
        v.push(action(Obs, name, description, Action::Obs { command }));
    }
    v.push(action(Obs, "Trocar de cena", "Vai para uma cena; a tecla acende na cena atual", Action::Obs { command: ObsCommand::SetScene { scene: String::new() } }));
    v.push(action(Obs, "Mostrar/ocultar fonte", "Liga e desliga uma fonte (webcam, overlay…)", Action::Obs { command: ObsCommand::ToggleSource { scene: String::new(), source: String::new() } }));
    v.push(action(Obs, "Mutar áudio", "Muta uma fonte de áudio do OBS (mic, desktop…)", Action::Obs { command: ObsCommand::ToggleMute { input: String::new() } }));
    for a in MouseAction::PRESETS {
        v.push(action(Mouse, a.label(), "Simula o mouse", Action::Mouse { action: a }));
    }
    for key in MediaKey::ALL {
        v.push(action(Media, key.label(), "Tecla de mídia do Windows", Action::Media { key }));
    }
    for command in SpotifyCommand::ALL {
        let description = match command {
            SpotifyCommand::NowPlaying => "Mostra a capa e a música atual",
            _ => "Controle local do app do Spotify",
        };
        v.push(action(Spotify, command.label(), description, Action::Spotify { command }));
    }
    v.extend([
        Entry {
            category: Navigation,
            name: "Pasta",
            description: "Abre mais 14 teclas; a tecla 1 vira Voltar",
            behavior: Behavior::Folder { page: Page::default() },
        },
        Entry {
            category: Navigation,
            name: "Próxima página",
            description: "Vai para a próxima página do perfil",
            behavior: Behavior::Navigate { nav: Nav::NextPage },
        },
        Entry {
            category: Navigation,
            name: "Página anterior",
            description: "Volta uma página do perfil",
            behavior: Behavior::Navigate { nav: Nav::PreviousPage },
        },
        Entry {
            category: Navigation,
            name: "Ir para a página",
            description: "Vai direto para uma página escolhida",
            behavior: Behavior::Navigate { nav: Nav::Page { index: 0 } },
        },
        Entry {
            category: Navigation,
            name: "Indicador de página",
            description: "Mostra \"2/3\"; ao tocar, vai para a próxima página",
            behavior: Behavior::Navigate { nav: Nav::Indicator },
        },
        Entry {
            category: Advanced,
            name: "Ação aleatória",
            description: "Cada toque executa uma ação sorteada da lista",
            behavior: Behavior::Multi { steps: Vec::new(), mode: MultiMode::Random },
        },
        Entry {
            category: Advanced,
            name: "Em ciclo",
            description: "Cada toque executa a próxima ação da lista",
            behavior: Behavior::Multi { steps: Vec::new(), mode: MultiMode::Cycle },
        },
        Entry {
            category: Advanced,
            name: "Carrossel",
            description: "A tecla troca de ação sozinha; o toque executa a que aparece",
            behavior: Behavior::Multi { steps: Vec::new(), mode: MultiMode::Carousel { seconds: 3 } },
        },
        Entry {
            category: Advanced,
            name: "Multi-ação",
            description: "Vários passos em sequência, com esperas",
            behavior: Behavior::Multi { steps: Vec::new(), mode: Default::default() },
        },
        Entry {
            category: Advanced,
            name: "Alternar",
            description: "Alterna entre duas ações a cada toque (ex.: mic on/off)",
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
        ("Atalho", Step::Run { action: Action::Hotkey { keys: String::new() } }),
        ("Texto", Step::Run { action: Action::Text { text: String::new() } }),
        ("Abrir", Step::Run { action: Action::Open { target: String::new() } }),
        ("Mídia", Step::Run { action: Action::Media { key: MediaKey::PlayPause } }),
        ("Spotify", Step::Run { action: Action::Spotify { command: SpotifyCommand::PlayPause } }),
        ("Som", Step::Run { action: Action::Sound { path: String::new(), volume: 100 } }),
        ("Áudio", Step::Run { action: Action::Audio { command: AudioCommand::ToggleMic } }),
        ("Windows", Step::Run { action: Action::System { command: SystemCommand::ShowDesktop } }),
        ("Mouse", Step::Run { action: Action::Mouse { action: MouseAction::LeftClick } }),
        ("Esperar", Step::Wait { ms: 500 }),
    ]
}

/// Line icon for one library entry.
pub fn icon(entry: &Entry) -> &'static str {
    match &entry.behavior {
        Behavior::Folder { .. } => "folder",
        Behavior::Navigate { nav: Nav::NextPage } => "arrow-right",
        Behavior::Navigate { nav: Nav::PreviousPage } => "arrow-left",
        Behavior::Navigate { .. } => "hash",
        Behavior::Multi { mode: MultiMode::Random, .. } => "shuffle",
        Behavior::Multi { mode: MultiMode::Cycle, .. } => "repeat",
        Behavior::Multi { mode: MultiMode::Carousel { .. }, .. } => "carousel",
        Behavior::Multi { .. } => "list",
        Behavior::Toggle { .. } => "toggle",
        Behavior::Action { action } => action_icon(action).unwrap_or(entry.category.icon()),
    }
}

fn action_icon(action: &Action) -> Option<&'static str> {
    Some(match action {
        Action::Hotkey { .. } => "keyboard",
        Action::Open { .. } => "open",
        Action::Text { .. } => "type",
        Action::Brightness { change } => if *change >= 0 { "sun" } else { "sun-dim" },
        Action::System { command } => match command {
            SystemCommand::ShowDesktop => "monitor",
            SystemCommand::TaskManager => "activity",
            SystemCommand::Explorer => "folder",
            SystemCommand::Calculator => "calculator",
            SystemCommand::Settings => "settings",
            SystemCommand::Screenshot => "screenshot",
            SystemCommand::Lock => "lock",
            SystemCommand::Sleep => "moon",
        },
        Action::Audio { command } => match command {
            AudioCommand::VolumeUp => "volume",
            AudioCommand::VolumeDown => "volume-low",
            AudioCommand::ToggleMute => "volume-x",
            AudioCommand::ToggleMic => "mic",
        },
        Action::Sound { .. } => "speaker",
        Action::StopSounds => "stop",
        Action::Media { key } => match key {
            MediaKey::PlayPause => "play",
            MediaKey::Next => "skip-next",
            MediaKey::Previous => "skip-prev",
            MediaKey::Stop => "stop",
            MediaKey::VolumeUp => "volume",
            MediaKey::VolumeDown => "volume-low",
            MediaKey::Mute => "volume-x",
        },
        Action::Spotify { command } => match command {
            SpotifyCommand::Open | SpotifyCommand::NowPlaying => "music",
            SpotifyCommand::PlayPause => "play",
            SpotifyCommand::Previous => "skip-prev",
            SpotifyCommand::Next => "skip-next",
            SpotifyCommand::VolumeDown => "volume-low",
            SpotifyCommand::VolumeUp => "volume",
            SpotifyCommand::Mute => "volume-x",
        },
        Action::Obs { command } => match command {
            ObsCommand::ToggleRecord => "record",
            ObsCommand::ToggleRecordPause => "pause",
            ObsCommand::ToggleStream => "broadcast",
            ObsCommand::ToggleVirtualCam => "video",
            ObsCommand::ToggleReplayBuffer | ObsCommand::SaveReplay => "replay",
            ObsCommand::ToggleStudioMode => "layers",
            ObsCommand::Screenshot => "screenshot",
            ObsCommand::SetScene { .. } => "clapper",
            ObsCommand::ToggleSource { .. } => "eye",
            ObsCommand::ToggleMute { .. } => "volume-x",
            #[allow(unreachable_patterns)]
            _ => "record",
        },
        Action::Mouse { action } => match action {
            MouseAction::ScrollUp | MouseAction::ScrollDown => "scroll",
            MouseAction::MoveTo { .. } => "cursor",
            _ => "mouse",
        },
        _ => return None,
    })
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
