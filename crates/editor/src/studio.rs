//! The editor window: deck canvas, action library and key inspector.
use deckcore::i18n::{tr, trf};

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::Sender;

use deckcore::hotkey::parse_hotkey;
use deckcore::ipc::{Event, Request};
use deckcore::{
    Action, AudioCommand, Behavior, Edit, KeySlot, Location, MediaKey, MouseAction, MultiMode, Nav, Snapshot, SpotifyCommand,
    Step, SystemCommand, TitlePos, KEY_COUNT,
};
use gpui::{
    actions, div, prelude::*, px, rgb, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable,
    KeyBinding, KeyDownEvent, PathPromptOptions, SharedString, Subscription, Window,
};

use crate::catalog::{self, Category};
use crate::edit::{self, Field, Gesture, List};
use crate::icons::{self, Pack};
use crate::keycap::{self, DragPreview, KeyState};
use crate::text_input::{Submitted, TextChanged, TextInput};
use crate::theme::*;

#[path = "store_view.rs"]
mod store_view;

actions!(studio, [CopyKey, PasteKey, DeleteKey, UndoEdit, TabActions, TabIcons, TabPlugins, TabProfile, TabSystem, FindAction]);

const CONTEXT: &str = "DeckStudio";
const CORE_EXE: &str = "portfifine.exe";
const MAX_LOG: usize = 200;
const MAX_UNDO: usize = 50;
const MAX_ICONS_SHOWN: usize = 120;
const SLEEP_OPTIONS: [(u32, &str); 5] = [(0, "Nunca"), (1, "1 min"), (5, "5 min"), (10, "10 min"), (30, "30 min")];

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-c", CopyKey, Some(CONTEXT)),
        KeyBinding::new("ctrl-v", PasteKey, Some(CONTEXT)),
        KeyBinding::new("delete", DeleteKey, Some(CONTEXT)),
        KeyBinding::new("ctrl-z", UndoEdit, Some(CONTEXT)),
        KeyBinding::new("ctrl-1", TabActions, Some(CONTEXT)),
        KeyBinding::new("ctrl-2", TabIcons, Some(CONTEXT)),
        KeyBinding::new("ctrl-3", TabPlugins, Some(CONTEXT)),
        KeyBinding::new("ctrl-4", TabProfile, Some(CONTEXT)),
        KeyBinding::new("ctrl-5", TabSystem, Some(CONTEXT)),
        KeyBinding::new("ctrl-f", FindAction, Some(CONTEXT)),
    ]);
}

#[derive(Clone)]
enum Link {
    Searching,
    Online(Option<String>),
    /// The fifine Control Deck app is holding the deck.
    Fifine,
    /// The core stopped; the editor is restarting it.
    CoreLost,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SideTab {
    Actions,
    Icons,
    Plugins,
    Profile,
    System,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InspectorTab {
    Appearance,
    Tap,
}

/// Dragged from the action library.
#[derive(Clone)]
struct LibraryDrag {
    name: String,
    behavior: Behavior,
}

/// Dragged from the icon gallery.
#[derive(Clone)]
struct IconDrag {
    path: String,
    name: String,
}

/// Dragged from another key.
#[derive(Clone)]
struct KeyDrag {
    from: usize,
    text: String,
}

/// One undo step.
enum Undo {
    /// The previous contents of the keys an edit changed.
    Keys { location: Location, keys: Vec<(usize, Option<KeySlot>)> },
    /// A removed page and where it was.
    Page { profile: String, index: usize, page: deckcore::Page },
    /// A removed profile and where it was.
    Profile { index: usize, profile: deckcore::Profile },
}

/// A small menu opened by right-clicking a key or by the page "⋯" button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    Key(usize),
    Page,
    Profiles,
    Help,
    Packs,
    RunningApps,
    /// Discord voice channels, for the "join" action of this field.
    DiscordChannels(Field),
}

#[derive(Clone, Copy)]
enum MenuCmd {
    Test(usize),
    Copy,
    Paste,
    Clear,
    DuplicatePage,
    MovePage(i32),
    RemovePage,
    Background,
    NoBackground,
    ManageProfile,
    Pack(Option<usize>),
    AddApp(usize),
    /// Index into the Discord channel list.
    DiscordChannel(Field, usize),
}

/// Short message under the deck, optionally with "Desfazer". Errors stay until closed.
struct Notice {
    text: SharedString,
    undo: bool,
    error: bool,
    /// Shows "Ver" that opens System → Sobre (a new version is out).
    update: bool,
}

/// Updates from GitHub (System → Sobre).
enum Updater {
    Idle,
    Checking,
    UpToDate,
    Available(crate::update::Release),
    /// Download progress, 0–100.
    Downloading(u8),
    Failed(SharedString),
}

const NOTICE_SECS: u64 = 8;

pub struct DeckStudio {
    snap: Snapshot,
    requests: Sender<Request>,
    held: [bool; KEY_COUNT],
    selected: usize,
    link: Link,
    /// The fifine Control Deck app is running alongside us.
    fifine_running: bool,
    obs: deckcore::ObsStatus,
    /// Serial numbers of the connected decks.
    devices: Vec<String>,
    /// Firmware version of the deck in use.
    firmware: Option<String>,
    /// Installed plugins (from the core) and the port their settings pages connect to.
    plugins: Vec<deckcore::PluginInfo>,
    plugin_port: u16,
    /// The open settings window, if any.
    inspector: Option<std::process::Child>,
    obs_host: Entity<TextInput>,
    obs_port: Entity<TextInput>,
    obs_password: Entity<TextInput>,
    obs_password_visible: bool,
    /// Discord connection (from the core) and the fields of System → Discord.
    discord: deckcore::DiscordStatus,
    discord_client_id: Entity<TextInput>,
    discord_secret: Entity<TextInput>,
    autostart: bool,
    /// Starting with Windows also opens the editor.
    autostart_editor: bool,
    /// Ask to close the fifine app when it opens.
    fifine_prompt: bool,
    /// Backups made by "Restaurar padrão…" (path, Unix time), newest first.
    backups: Vec<(std::path::PathBuf, u64)>,
    log: VecDeque<SharedString>,
    focus: FocusHandle,
    side_tab: SideTab,
    inspector_tab: InspectorTab,
    search: Entity<TextInput>,
    icon_search: Entity<TextInput>,
    plugin_search: Entity<TextInput>,
    /// Programs with a window, for the "Programas abertos" menu (refreshed when it opens).
    running_apps: Vec<String>,
    /// Installed icon packs, loaded when the Icons tab is first opened.
    packs: Option<Vec<Pack>>,
    pack_filter: Option<usize>,
    importing: bool,
    profile_name_input: Entity<TextInput>,
    apps_input: Entity<TextInput>,
    /// Text fields of the selected key, created on demand.
    fields: HashMap<Field, Entity<TextInput>>,
    field_subscriptions: Vec<Subscription>,
    recording: Option<Field>,
    clipboard: Option<KeySlot>,
    /// Profile being renamed inside the profile menu, and its name field.
    renaming: Option<String>,
    /// Index of a profile just created from the menu, to rename once it exists.
    pending_rename: Option<usize>,
    rename_input: Entity<TextInput>,
    /// The "Ao segurar" part of the Ação tab was opened on a key without a hold action.
    hold_open: bool,
    /// Library: showing plugin actions instead of built-in ones.
    library_plugins: bool,
    /// Library groups the user opened ("cat:Sistema", "plug:<uuid>"); all start closed.
    expanded: std::collections::HashSet<String>,
    /// Open context menu and where it was opened.
    menu: Option<(MenuKind, gpui::Point<gpui::Pixels>)>,
    undo: Vec<Undo>,
    notice: Option<Notice>,
    notice_gen: u64,
    /// The store screen (created the first time it is opened).
    store: Option<store_view::StoreState>,
    store_open: bool,
    updater: Updater,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for DeckStudio {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DeckStudio {
    pub fn new(snap: Snapshot, requests: Sender<Request>, cx: &mut Context<Self>) -> Self {
        // The language comes with the first snapshot; texts built below already use it.
        deckcore::i18n::apply(snap.library.language);
        let search = cx.new(|cx| TextInput::new(tr("Buscar ação…"), cx));
        let icon_search = cx.new(|cx| TextInput::new(tr("Buscar ícone…"), cx));
        let plugin_search = cx.new(|cx| TextInput::new(tr("Buscar plugin…"), cx));
        let profile_name_input = cx.new(|cx| TextInput::new(tr("Nome do perfil"), cx));
        let rename_input = cx.new(|cx| TextInput::new(tr("Nome do perfil"), cx));
        let apps_input = cx.new(|cx| TextInput::new(tr("programa.exe (ex.: obs64.exe)"), cx));
        let obs_cfg = snap.library.obs.clone();
        let obs_host = cx.new(|cx| {
            let mut i = TextInput::new("localhost", cx);
            i.set_text(obs_cfg.host.clone(), cx);
            i
        });
        let obs_port = cx.new(|cx| {
            let mut i = TextInput::new("4455", cx);
            i.set_text(obs_cfg.port.to_string(), cx);
            i
        });
        let obs_password = cx.new(|cx| {
            let mut i = TextInput::new(tr("Senha do servidor WebSocket"), cx);
            i.set_masked(true);
            i.set_text(obs_cfg.password.clone(), cx);
            i
        });
        let discord_client_id = cx.new(|cx| TextInput::new(tr("Client ID (só números)"), cx));
        let discord_secret = cx.new(|cx| {
            let mut i = TextInput::new(tr("Client Secret"), cx);
            i.set_masked(true);
            i
        });
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, _: &TextChanged, cx| cx.notify()),
            cx.subscribe(&icon_search, |_, _, _: &TextChanged, cx| cx.notify()),
            cx.subscribe(&plugin_search, |_, _, _: &TextChanged, cx| cx.notify()),
            cx.subscribe(&rename_input, |this, _, _: &Submitted, cx| this.finish_rename(cx)),
            cx.subscribe(&profile_name_input, |this, input, _: &TextChanged, cx| {
                let name = input.read(cx).text().to_string();
                this.send(Edit::RenameProfile { id: this.profile_id(), name });
            }),
            cx.subscribe(&apps_input, |this, input, _: &Submitted, cx| {
                let text = input.read(cx).text().to_string();
                this.add_profile_app(&text, cx);
            }),
        ];
        let mut view = Self {
            snap,
            requests,
            held: [false; KEY_COUNT],
            selected: 0,
            link: Link::Searching,
            fifine_running: false,
            obs: Default::default(),
            devices: Vec::new(),
            firmware: None,
            plugins: Vec::new(),
            plugin_port: 0,
            inspector: None,
            obs_host,
            obs_port,
            obs_password,
            obs_password_visible: false,
            discord: Default::default(),
            discord_client_id,
            discord_secret,
            autostart: winsys::autostart_enabled(),
            autostart_editor: winsys::autostart_shows_editor(),
            fifine_prompt: winsys::fifine_prompt_enabled(),
            backups: Self::scan_backups(),
            log: VecDeque::new(),
            focus: cx.focus_handle(),
            side_tab: SideTab::Actions,
            inspector_tab: InspectorTab::Tap,
            search,
            icon_search,
            plugin_search,
            running_apps: Vec::new(),
            packs: None,
            pack_filter: None,
            importing: false,
            profile_name_input,
            apps_input,
            fields: HashMap::new(),
            field_subscriptions: Vec::new(),
            recording: None,
            clipboard: None,
            menu: None,
            renaming: None,
            pending_rename: None,
            rename_input,
            hold_open: false,
            library_plugins: false,
            expanded: std::collections::HashSet::new(),
            undo: Vec::new(),
            notice: None,
            notice_gen: 0,
            store: None,
            store_open: false,
            updater: Updater::Idle,
            _subscriptions: subscriptions,
        };
        view.sync_profile_inputs(cx);
        // Quietly, once per opening: only a newer version is mentioned.
        view.check_update(false, cx);
        let first = if view.snap.in_folder { 1 } else { 0 };
        view.select(first, cx);
        view
    }

    // ---------- updates ----------

    /// Asks GitHub for the latest release. `manual`: the user pressed the button, so "up to date"
    /// and errors are shown; the automatic check at start only speaks up for a new version.
    fn check_update(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(self.updater, Updater::Checking | Updater::Downloading(_)) {
            return;
        }
        self.updater = Updater::Checking;
        cx.notify();
        let task = cx.background_executor().spawn(async { crate::update::latest() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.updater = match result {
                    Ok(Some(release)) => {
                        winsys::log::info(format!("update available: {}", release.version));
                        this.push_log(trf("Nova versão disponível: Portfifine {}", &[&release.version]));
                        this.notice_gen += 1;
                        this.notice = Some(Notice {
                            text: trf("Portfifine {} disponível", &[&release.version]).into(),
                            undo: false,
                            error: false,
                            update: true,
                        });
                        Updater::Available(release)
                    }
                    Ok(None) => Updater::UpToDate,
                    Err(e) => {
                        winsys::log::warn(format!("update check failed: {e}"));
                        if manual { Updater::Failed(e.into()) } else { Updater::Idle }
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Confirms, downloads and verifies the installer, then hands over to it and closes.
    fn install_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Updater::Available(release) = &self.updater else { return };
        let release = release.clone();
        let answer = window.prompt(
            gpui::PromptLevel::Info,
            &trf("Atualizar para o Portfifine {}?", &[&release.version]),
            Some(&tr("O Portfifine fecha durante a atualização e abre sozinho em seguida. Seus perfis, ícones, plugins e configurações são mantidos.")),
            &[tr("Atualizar"), tr("Cancelar")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let progress = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
            let _ = this.update(cx, |this, cx| {
                this.updater = Updater::Downloading(0);
                cx.notify();
            });
            let shared = progress.clone();
            let download = cx.background_executor().spawn(async move {
                crate::update::download(&release, |done, total| {
                    let pct = if total > 0 { (done * 100 / total).min(100) as u8 } else { 0 };
                    shared.store(pct, std::sync::atomic::Ordering::Relaxed);
                })
                .map(|path| (path, release))
            });
            // Repaint the progress while the download runs.
            let ticker = progress.clone();
            let tick = cx.spawn({
                let this = this.clone();
                async move |cx| loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                    let alive = this
                        .update(cx, |this, cx| {
                            let downloading = matches!(this.updater, Updater::Downloading(_));
                            if downloading {
                                this.updater = Updater::Downloading(ticker.load(std::sync::atomic::Ordering::Relaxed));
                                cx.notify();
                            }
                            downloading
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
            });
            let result = download.await;
            let _ = this.update(cx, |this, cx| {
                match result.and_then(|(path, release)| crate::update::install(&path).map(|_| release)) {
                    Ok(release) => {
                        winsys::log::info(format!("installing update {}", release.version));
                        cx.quit();
                    }
                    Err(e) => {
                        winsys::log::warn(format!("update failed: {e}"));
                        this.updater = Updater::Failed(e.clone().into());
                        this.show_error(trf("Atualização: {}", &[&e]), cx);
                    }
                }
            });
            drop(tick);
        })
        .detach();
    }

    fn update_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let check = |label: SharedString| {
            button("update-check", label)
                .flex_none()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_update(true, cx)))
        };
        let (status, action): (SharedString, Option<gpui::AnyElement>) = match &self.updater {
            Updater::Idle => (tr("Veja se há uma versão nova no GitHub.").into(), Some(check(tr("Procurar atualizações").into()).into_any_element())),
            Updater::Checking => (tr("Procurando…").into(), None),
            Updater::UpToDate => (tr("Você está na versão mais recente.").into(), Some(check(tr("Procurar de novo").into()).into_any_element())),
            Updater::Failed(e) => (e.clone(), Some(check(tr("Tentar de novo").into()).into_any_element())),
            Updater::Downloading(pct) => (trf("Baixando a atualização… {}%", &[pct]).into(), None),
            Updater::Available(release) => (
                trf("Portfifine {} disponível. Seus perfis e configurações são mantidos.", &[&release.version]).into(),
                Some(
                    div()
                        .flex()
                        .gap_2()
                        .flex_none()
                        .child({
                            let page = release.page.clone();
                            button("update-notes", tr("Novidades")).on_click(move |_, _, cx| cx.open_url(&page))
                        })
                        .child(
                            button("update-install", tr("Atualizar"))
                                .bg(rgb(ACCENT))
                                .border_color(rgb(ACCENT))
                                .text_color(rgb(0xffffff))
                                .hover(|s| s.bg(rgb(ACCENT)).opacity(0.9))
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.install_update(window, cx))),
                        )
                        .into_any_element(),
                ),
            ),
        };
        let downloading = match self.updater {
            Updater::Downloading(pct) => Some(pct),
            _ => None,
        };
        section(
            tr("Atualizações"),
            div()
                .flex()
                .flex_col()
                .gap_2()
                // Text above, buttons below: side by side the narrow panel squeezed the text.
                .child(div().text_sm().text_color(rgb(MUTED)).child(status))
                .when_some(action, |d, action| d.child(div().flex().justify_end().child(action)))
                .when_some(downloading, |d, pct| {
                    d.child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded_full()
                            .bg(rgb(SURFACE_HI))
                            .child(div().h_full().rounded_full().bg(rgb(ACCENT)).w(gpui::relative(pct as f32 / 100.0))),
                    )
                }),
        )
    }

    // ---------- core link ----------

    fn send(&self, edit: Edit) {
        let _ = self.requests.send(Request::Edit { edit });
    }

    fn profile_id(&self) -> String {
        self.snap.library.profiles[self.snap.location.profile].id.clone()
    }

    pub fn on_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Snapshot { snapshot } => {
                if snapshot.library.language != self.snap.library.language {
                    deckcore::i18n::apply(snapshot.library.language);
                    self.retranslate_fields(cx);
                }
                let moved = snapshot.location != self.snap.location;
                let profile_changed = snapshot.location.profile != self.snap.location.profile
                    || snapshot.library.profiles.len() != self.snap.library.profiles.len();
                self.snap = *snapshot;
                if profile_changed {
                    self.sync_profile_inputs(cx);
                }
                if let Some(i) = self.pending_rename.filter(|&i| i < self.snap.library.profiles.len()) {
                    self.pending_rename = None;
                    if self.menu.is_some_and(|(k, _)| k == MenuKind::Profiles) {
                        self.start_rename(i, window, cx);
                    }
                }
                if moved {
                    let sel = if self.snap.in_folder && self.selected == 0 { 1 } else { self.selected };
                    self.select(sel, cx);
                }
            }
            Event::Connected { serial, devices, firmware } => {
                self.firmware = firmware;
                self.push_log(tr("Deck conectado"));
                self.link = Link::Online(serial);
                self.devices = devices;
            }
            Event::Disconnected { fifine: true } => {
                if !matches!(self.link, Link::Fifine) {
                    self.push_log(tr("O fifine Control Deck está usando o deck"));
                }
                self.link = Link::Fifine;
            }
            Event::Disconnected { fifine: false } => {
                self.push_log(tr("Deck desconectado"));
                self.link = Link::Searching;
            }
            Event::Key { index, down } => {
                if let Some(h) = self.held.get_mut(index) {
                    *h = down;
                }
            }
            Event::Plugins { plugins, port } => {
                self.plugins = plugins;
                self.plugin_port = port;
            }
            Event::Discord { status } => {
                if status.ready() && !self.discord.ready() {
                    self.push_log(tr("Discord conectado"));
                }
                // The saved Client ID fills an empty field (the secret never comes back).
                if !status.client_id.is_empty() && self.discord_client_id.read(cx).text().is_empty() {
                    let id = status.client_id.clone();
                    self.discord_client_id.update(cx, |i, cx| i.set_text(id, cx));
                }
                self.discord = status;
            }
            Event::Obs { status } => {
                if status.connected && !self.obs.connected {
                    self.push_log(trf("OBS conectado (websocket {})", &[&status.version]));
                }
                self.obs = status;
            }
            Event::Fifine { running } => {
                if running && !self.fifine_running {
                    self.push_log(tr("⚠ O fifine Control Deck está aberto e também controla o deck"));
                }
                self.fifine_running = running;
            }
            Event::Log { message } => self.show_error(message, cx),
            Event::Focus => window.activate_window(),
            Event::Shutdown => cx.quit(),
        }
        cx.notify();
    }

    /// The core died: show it while the editor restarts it.
    pub fn core_lost(&mut self, cx: &mut Context<Self>) {
        self.link = Link::CoreLost;
        self.push_log(tr("⚠ O núcleo parou; reiniciando…"));
        cx.notify();
    }

    /// Reconnected to a (restarted) core.
    pub fn core_restored(&mut self, snapshot: Snapshot, requests: Sender<Request>, cx: &mut Context<Self>) {
        self.requests = requests;
        self.link = Link::Searching;
        self.snap = snapshot;
        self.sync_profile_inputs(cx);
        let sel = if self.snap.in_folder && self.selected == 0 { 1 } else { self.selected };
        self.select(sel, cx);
        self.push_log(tr("Núcleo reiniciado"));
        cx.notify();
    }

    fn close_fifine(&mut self, cx: &mut Context<Self>) {
        let closed = winsys::process::terminate(winsys::process::FIFINE_EXE);
        winsys::log::info(format!("closed {closed} fifine Control Deck process(es) at the user's request"));
        self.push_log(if closed > 0 { tr("fifine Control Deck fechado; conectando ao deck…") } else { tr("O fifine Control Deck já estava fechado") });
        cx.notify();
    }

    fn push_log(&mut self, line: impl Into<SharedString>) {
        self.log.push_front(line.into());
        self.log.truncate(MAX_LOG);
    }

    // ---------- selection & fields ----------

    fn slot(&self, k: usize) -> Option<&KeySlot> {
        self.snap.view.get(k).and_then(|s| s.as_ref())
    }

    fn is_back_key(&self, k: usize) -> bool {
        self.snap.in_folder && k == 0
    }

    /// Text fields keep their grey hint from when they were made: redo them after a
    /// language change (the key fields are simply rebuilt).
    fn retranslate_fields(&mut self, cx: &mut Context<Self>) {
        let hints = [
            (self.search.clone(), tr("Buscar ação…")),
            (self.icon_search.clone(), tr("Buscar ícone…")),
            (self.plugin_search.clone(), tr("Buscar plugin…")),
            (self.profile_name_input.clone(), tr("Nome do perfil")),
            (self.rename_input.clone(), tr("Nome do perfil")),
            (self.apps_input.clone(), tr("programa.exe (ex.: obs64.exe)")),
            (self.obs_password.clone(), tr("Senha do servidor WebSocket")),
            (self.discord_client_id.clone(), tr("Client ID (só números)")),
            (self.discord_secret.clone(), tr("Client Secret")),
        ];
        for (input, hint) in hints {
            input.update(cx, |i, cx| i.set_placeholder(hint, cx));
        }
        if let Some(store) = &self.store {
            store.search.update(cx, |i, cx| i.set_placeholder(tr("Buscar na loja…"), cx));
        }
        self.reset_fields();
    }

    fn sync_profile_inputs(&mut self, cx: &mut Context<Self>) {
        let p = &self.snap.library.profiles[self.snap.location.profile];
        let (name, apps) = (p.name.clone(), p.apps.join(", "));
        self.profile_name_input.update(cx, |i, cx| i.set_text(name, cx));
        let _ = apps;
        self.apps_input.update(cx, |i, cx| i.set_text("", cx));
    }

    fn select(&mut self, k: usize, cx: &mut Context<Self>) {
        if k != self.selected {
            self.hold_open = false;
        }
        self.selected = k;
        self.recording = None;
        self.reset_fields();
        cx.notify();
    }

    /// Drops the text fields so they are recreated from the current key (after a structural
    /// change such as adding a step or switching keys).
    fn reset_fields(&mut self) {
        self.fields.clear();
        self.field_subscriptions.clear();
    }

    fn field(&mut self, field: Field, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(input) = self.fields.get(&field) {
            return input.clone();
        }
        let slot = self.slot(self.selected).cloned().unwrap_or_default();
        let (text, placeholder) = edit::field_text(&slot, field);
        let input = cx.new(|cx| {
            let mut i = TextInput::new(placeholder, cx);
            i.set_text(text, cx);
            i
        });
        self.field_subscriptions.push(cx.subscribe(&input, move |this, input, _: &TextChanged, cx| {
            let text = input.read(cx).text().to_string();
            this.change_key(|s| edit::apply_field(s, field, text), false, cx);
        }));
        self.fields.insert(field, input.clone());
        input
    }

    // ---------- editing ----------

    fn set_keys(&mut self, changes: Vec<(usize, Option<KeySlot>)>, undoable: bool, cx: &mut Context<Self>) {
        let changes: Vec<_> = changes
            .into_iter()
            .filter(|(k, _)| *k < KEY_COUNT && !self.is_back_key(*k))
            .map(|(k, slot)| (k, slot.filter(|s| *s != KeySlot::default())))
            .filter(|(k, slot)| self.snap.view[*k] != *slot)
            .collect();
        if changes.is_empty() {
            return;
        }
        if undoable {
            let keys = changes.iter().map(|(k, _)| (*k, self.snap.view[*k].clone())).collect();
            self.push_undo(Undo::Keys { location: self.snap.location.clone(), keys });
        }
        for (k, slot) in changes {
            self.snap.view[k] = slot.clone();
            self.send(Edit::SetKey { key: k, slot });
        }
        cx.notify();
    }

    /// Edits the selected key in place.
    fn change_key(&mut self, f: impl FnOnce(&mut KeySlot), undoable: bool, cx: &mut Context<Self>) {
        let k = self.selected;
        let mut slot = self.slot(k).cloned().unwrap_or_default();
        f(&mut slot);
        self.set_keys(vec![(k, Some(slot))], undoable, cx);
    }

    /// Structural edit (fields must be rebuilt afterwards).
    fn restructure(&mut self, f: impl FnOnce(&mut KeySlot), cx: &mut Context<Self>) {
        self.change_key(f, true, cx);
        self.reset_fields();
    }

    fn set_behavior(&mut self, g: Gesture, b: Option<Behavior>, cx: &mut Context<Self>) {
        self.restructure(|s| *edit::behavior_mut(s, g) = b, cx);
    }

    fn edit_steps(&mut self, g: Gesture, list: List, f: impl FnOnce(&mut Vec<Step>), cx: &mut Context<Self>) {
        self.restructure(
            |s| {
                if let Some(steps) = edit::behavior_mut(s, g).as_mut().and_then(|b| edit::steps_mut(b, list)) {
                    f(steps);
                }
            },
            cx,
        );
    }

    /// "+ Ação ao segurar" was clicked: the next action picked in the list goes to "Ao segurar".
    fn picking_hold(&self) -> bool {
        self.hold_open && self.slot(self.selected).is_none_or(|s| s.hold.is_none())
    }

    fn drop_behavior(&mut self, k: usize, behavior: Behavior, cx: &mut Context<Self>) {
        if self.is_back_key(k) {
            return;
        }
        let to_hold = k == self.selected && self.picking_hold();
        let mut slot = self.slot(k).cloned().unwrap_or_default();
        let mut behavior = behavior;
        if to_hold {
            // Fresh plugin context only; the key's picture stays as it is.
            let mut scratch = slot.clone();
            self.plugin_defaults(&mut behavior, &mut scratch);
        } else {
            self.plugin_defaults(&mut behavior, &mut slot);
        }
        // "Trocar perfil" starts pointing at the next profile, when there is one.
        if let Behavior::Navigate { nav: Nav::Profile { id } } = &mut behavior {
            if id.is_empty() {
                let profiles = &self.snap.library.profiles;
                let next = (self.snap.location.profile + 1) % profiles.len();
                if next != self.snap.location.profile {
                    *id = profiles[next].id.clone();
                }
            }
        }
        // Like the StreamDock app: a plugin action opens its settings page right away, so the
        // page can fill in its defaults (many plugins do nothing until it has run once).
        let open_settings = match &behavior {
            Behavior::Action { action: Action::Plugin { plugin, action, context, settings } } => {
                let has_page = self
                    .plugins
                    .iter()
                    .find(|p| p.uuid == *plugin)
                    .and_then(|p| p.actions.iter().find(|a| a.uuid == *action))
                    .is_some_and(|a| a.inspector.is_some());
                has_page.then(|| (plugin.clone(), action.clone(), context.clone(), settings.clone()))
            }
            _ => None,
        };
        if to_hold {
            slot.hold = Some(behavior);
        } else {
            slot.tap = Some(behavior);
        }
        self.set_keys(vec![(k, Some(slot))], true, cx);
        self.select(k, cx);
        self.inspector_tab = InspectorTab::Tap;
        if let Some((plugin, action, context, settings)) = open_settings {
            self.open_inspector(plugin, action, context, settings, cx);
        }
    }

    fn swap_keys(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || self.is_back_key(from) || self.is_back_key(to) {
            return;
        }
        let (a, b) = (self.snap.view[from].clone(), self.snap.view[to].clone());
        self.set_keys(vec![(to, a), (from, b)], true, cx);
        self.select(to, cx);
    }

    fn copy_key(&mut self, _: &CopyKey, _: &mut Window, cx: &mut Context<Self>) {
        if self.record_instead("ctrl+c", cx) {
            return;
        }
        self.clipboard = self.slot(self.selected).cloned();
        if self.clipboard.is_some() {
            self.push_log(trf("Tecla {} copiada", &[&(self.selected + 1)]));
            cx.notify();
        }
    }

    fn paste_key(&mut self, _: &PasteKey, _: &mut Window, cx: &mut Context<Self>) {
        if self.record_instead("ctrl+v", cx) {
            return;
        }
        if let Some(mut slot) = self.clipboard.clone() {
            slot.renew_plugin_contexts();
            self.set_keys(vec![(self.selected, Some(slot))], true, cx);
            self.reset_fields();
        }
    }

    fn delete_key(&mut self, _: &DeleteKey, _: &mut Window, cx: &mut Context<Self>) {
        if self.record_instead("delete", cx) {
            return;
        }
        self.set_keys(vec![(self.selected, None)], true, cx);
        self.reset_fields();
    }

    /// Ctrl+1…5 switch the side panel tabs.
    fn switch_tab(&mut self, tab: SideTab, keys: &str, cx: &mut Context<Self>) {
        if self.record_instead(keys, cx) {
            return;
        }
        if tab == SideTab::Icons {
            self.open_icons(cx);
        } else {
            self.side_tab = tab;
            cx.notify();
        }
    }

    /// Ctrl+F: search the action library.
    fn find_action(&mut self, _: &FindAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.record_instead("ctrl+f", cx) {
            return;
        }
        self.store_open = false;
        self.side_tab = SideTab::Actions;
        let focus = self.search.read(cx).focus_handle(cx);
        window.focus(&focus);
        cx.notify();
    }

    fn undo_edit(&mut self, _: &UndoEdit, _: &mut Window, cx: &mut Context<Self>) {
        if self.record_instead("ctrl+z", cx) {
            return;
        }
        self.undo_last(cx);
    }

    fn push_undo(&mut self, entry: Undo) {
        self.undo.push(entry);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
    }

    /// Undoes the latest removal, or the latest key change on the layout that is on screen.
    fn undo_last(&mut self, cx: &mut Context<Self>) {
        let here = self.snap.location.clone();
        let Some(pos) = self.undo.iter().rposition(|u| match u {
            Undo::Keys { location, .. } => *location == here,
            Undo::Page { .. } | Undo::Profile { .. } => true,
        }) else {
            return;
        };
        match self.undo.remove(pos) {
            Undo::Keys { keys, .. } => {
                self.set_keys(keys, false, cx);
                self.reset_fields();
                self.show_notice(tr("Alteração desfeita"), false, cx);
            }
            Undo::Page { profile, index, page } => {
                self.send(Edit::RestorePage { profile, index, page });
                self.show_notice(trf("Página {} restaurada", &[&(index + 1)]), false, cx);
            }
            Undo::Profile { index, profile } => {
                let name = profile.name.clone();
                self.send(Edit::RestoreProfile { index, profile });
                self.show_notice(trf("Perfil \"{}\" restaurado", &[&name]), false, cx);
            }
        }
    }

    /// Shows a message under the deck for a few seconds.
    /// Shows a problem under the deck (also kept in the event list). It stays until closed.
    fn show_error(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text: SharedString = text.into();
        self.push_log(trf("⚠ {}", &[&text]));
        self.notice_gen += 1;
        self.notice = Some(Notice { text, undo: false, error: true, update: false });
        cx.notify();
    }

    /// Reports a batch of results: one notice for the successes, an error for the failures.
    fn report(&mut self, ok: Vec<String>, failed: Vec<String>, cx: &mut Context<Self>) {
        for line in &ok {
            self.push_log(line.clone());
        }
        if !failed.is_empty() {
            self.show_error(failed.join(" · "), cx);
        } else if !ok.is_empty() {
            self.show_notice(ok.join(" · "), false, cx);
        }
    }

    fn show_notice(&mut self, text: impl Into<SharedString>, undo: bool, cx: &mut Context<Self>) {
        self.notice_gen += 1;
        let generation = self.notice_gen;
        self.notice = Some(Notice { text: text.into(), undo, error: false, update: false });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(NOTICE_SECS)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_gen == generation {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Removes the page on screen; asks first when it has configured keys.
    fn remove_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let loc = self.snap.location.clone();
        let profile = &self.snap.library.profiles[loc.profile];
        let Some(page) = profile.pages.get(loc.page).cloned() else { return };
        let used = page.keys.iter().filter(|k| k.is_some()).count();
        let (profile_id, index) = (profile.id.clone(), loc.page);
        if used == 0 {
            self.do_remove_page(profile_id, index, page, cx);
            return;
        }
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &trf("Remover a página {}?", &[&(index + 1)]),
            Some(&format!("{} nesta página {}. Você pode desfazer com Ctrl+Z.", teclas(used), if used == 1 { tr("será apagada") } else { tr("serão apagadas") })),
            &[tr("Remover página"), tr("Cancelar")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.do_remove_page(profile_id, index, page, cx));
            }
        })
        .detach();
    }

    fn do_remove_page(&mut self, profile: String, index: usize, page: deckcore::Page, cx: &mut Context<Self>) {
        self.push_undo(Undo::Page { profile, index, page });
        self.send(Edit::RemovePage);
        self.show_notice(trf("Página {} removida", &[&(index + 1)]), true, cx);
    }

    /// Removes a profile after confirming (always: a profile is a lot of work).
    fn remove_profile(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.snap.library.profiles.iter().position(|p| p.id == id) else { return };
        let profile = self.snap.library.profiles[index].clone();
        let used: usize = profile.pages.iter().map(|p| p.keys.iter().filter(|k| k.is_some()).count()).sum();
        let pages = profile.pages.len();
        let detail = format!(
            "{} {} e {} serão apagadas. Você pode desfazer com Ctrl+Z.",
            pages,
            if pages == 1 { tr("página") } else { tr("páginas") },
            teclas(used)
        );
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &trf("Remover o perfil \"{}\"?", &[&profile.name]),
            Some(&detail),
            &[tr("Remover perfil"), tr("Cancelar")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| {
                    let name = profile.name.clone();
                    this.push_undo(Undo::Profile { index, profile });
                    this.send(Edit::RemoveProfile { id });
                    this.show_notice(trf("Perfil \"{}\" removido", &[&name]), true, cx);
                });
            }
        })
        .detach();
    }

    // ---------- hotkey recording ----------

    fn start_recording(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(field);
        window.focus(&self.focus);
        cx.notify();
    }

    fn finish_recording(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(field) = self.recording.take() else { return };
        self.change_key(|s| edit::apply_field(s, field, text.clone()), true, cx);
        if let Some(input) = self.fields.get(&field) {
            input.update(cx, |i, cx| i.set_text(text, cx));
        }
        cx.notify();
    }

    /// Shortcuts bound to editor actions still record while recording a hotkey.
    fn record_instead(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.recording.is_some() {
            self.finish_recording(text.to_string(), cx);
            true
        } else {
            false
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() && ev.keystroke.key == "escape" {
            self.menu = None;
            self.renaming = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.recording.is_none() {
            // Grid navigation only when the deck itself has focus (not while typing in a field).
            if self.focus.is_focused(window) {
                self.navigate_with_keys(ev, cx);
            }
            return;
        }
        let k = &ev.keystroke;
        let plain = !k.modifiers.control && !k.modifiers.alt && !k.modifiers.shift && !k.modifiers.platform;
        if k.key == "escape" && plain {
            self.recording = None;
            cx.notify();
        } else if let Some(text) = edit::hotkey_from_keystroke(k) {
            self.finish_recording(text, cx);
        }
        cx.stop_propagation();
    }

    /// Arrows move the selection on the grid, Enter opens a folder, PgUp/PgDn change page.
    fn navigate_with_keys(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return;
        }
        let (cols, rows) = deckcore::layout::grid(self.snap.library.rotation);
        let (r, c) = (self.selected / cols, self.selected % cols);
        let next = match k.key.as_str() {
            "left" if c > 0 => Some(self.selected - 1),
            "right" if c + 1 < cols => Some(self.selected + 1),
            "up" if r > 0 => Some(self.selected - cols),
            "down" if r + 1 < rows => Some(self.selected + cols),
            "home" => Some(0),
            "end" => Some(cols * rows - 1),
            "pageup" => {
                self.send(Edit::Navigate(Nav::PreviousPage));
                None
            }
            "pagedown" => {
                self.send(Edit::Navigate(Nav::NextPage));
                None
            }
            "enter" => {
                let i = self.selected;
                if self.is_back_key(i) {
                    self.send(Edit::Navigate(Nav::Back));
                } else if matches!(self.slot(i).and_then(|s| s.tap.as_ref()), Some(Behavior::Folder { .. })) {
                    self.send(Edit::OpenFolder(i));
                }
                None
            }
            "escape" if self.snap.in_folder => {
                self.send(Edit::Navigate(Nav::Back));
                None
            }
            _ => return,
        };
        if let Some(i) = next.filter(|i| *i < KEY_COUNT) {
            self.select(i, cx);
        }
        cx.stop_propagation();
    }

    fn pick_image(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Usar imagem").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| {
                        if !is_image(&path) {
                            this.show_error(format!("{} não é uma imagem. Use PNG, JPG, GIF ou SVG.", file_name(&path)), cx);
                            return;
                        }
                        let path = path.to_string_lossy().into_owned();
                        this.change_key(|s| s.appearance.icon = Some(path), true, cx)
                    });
                }
            }
        })
        .detach();
    }

    /// Picture shown while an "Alternar" key is in its second state (e.g. mic off).
    fn pick_alt_image(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("Usar imagem").into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| {
                        if !is_image(&path) {
                            this.show_error(format!("{} não é uma imagem. Use PNG, JPG, GIF ou SVG.", file_name(&path)), cx);
                            return;
                        }
                        let path = path.to_string_lossy().into_owned();
                        this.change_key(
                            |s| {
                                if let Some(Behavior::Toggle { alt, .. }) = &mut s.tap {
                                    alt.icon = Some(path);
                                }
                            },
                            true,
                            cx,
                        )
                    });
                }
            }
        })
        .detach();
    }

    fn pick_open_target(&mut self, field: Field, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some(tr("Escolher").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                if let Some(path) = paths.into_iter().next() {
                    let text = path.to_string_lossy().into_owned();
                    let _ = this.update(cx, |this, cx| {
                        this.change_key(|s| edit::apply_field(s, field, text.clone()), true, cx);
                        if let Some(input) = this.fields.get(&field) {
                            input.update(cx, |i, cx| i.set_text(text, cx));
                        }
                    });
                }
            }
        })
        .detach();
    }

    // ---------- layout ----------

    /// Our own title bar: the empty parts drag the window (double-click maximizes, Windows
    /// snap works), the buttons on the right are the window's minimize / maximize / close.
    fn header(&self, maximized: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (dot, status): (u32, SharedString) = match &self.link {
            Link::Online(serial) => (
                OK,
                trf("AmpliGame D6{}", &[&(serial.as_ref().map(|s| format!(" · {s}")).unwrap_or_default())]).into(),
            ),
            Link::Searching => (WARN, tr("Procurando o deck…").into()),
            Link::Fifine => (ERROR, tr("O fifine Control Deck está usando o deck").into()),
            Link::CoreLost => (ERROR, tr("Reiniciando o núcleo…").into()),
        };
        let fifine = matches!(self.link, Link::Fifine) || self.fifine_running;
        let (dot, status) = if self.fifine_running && matches!(self.link, Link::Online(_)) {
            (WARN, SharedString::from(tr("O fifine Control Deck também está controlando o deck")))
        } else {
            (dot, status)
        };
        let current = &self.snap.library.profiles[self.snap.location.profile];
        let open = self.menu.is_some_and(|(k, _)| k == MenuKind::Profiles);
        let auto_note = if self.snap.auto_switched {
            Some(tr("⚡ trocado pelo app em foco"))
        } else if !current.apps.is_empty() {
            Some(tr("⚡ automático"))
        } else {
            None
        };
        let profiles = div()
            .flex()
            .items_center()
            .gap_3()
            .min_w_0()
            .child(
                div()
                    .id("profile-menu")
                    .occlude()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .max_w(px(320.))
                    .px_3()
                    .py_1()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(if open { ACCENT } else { BORDER }))
                    .bg(rgb(SURFACE))
                    .cursor_pointer()
                    .hover(|s| s.border_color(rgb(ACCENT)))
                    .tooltip(tip(trf("Perfil no deck · {} no total", &[&(self.snap.library.profiles.len())])))
                    .child(div().text_xs().text_color(rgb(MUTED)).flex_none().child(tr("Perfil")))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(current.name.clone()),
                    )
                    .child(crate::ui_icons::icon("chevron-down").size_3p5().flex_none().text_color(rgb(MUTED)))
                    .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                        this.menu = Some((MenuKind::Profiles, ev.position()));
                        cx.notify()
                    })),
            )
            .when_some(auto_note, |d, note| d.child(div().flex_none().text_xs().text_color(rgb(ACCENT)).child(note)));

        // Windows caption buttons: same size and hover colours as the system ones.
        let caption = |id: &'static str, icon: &'static str, area: gpui::WindowControlArea, close: bool| {
            div()
                .id(id)
                .h_full()
                .w(px(46.))
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .window_control_area(area)
                .hover(move |s| if close { s.bg(rgb(0xc42b1c)) } else { s.bg(rgb(SURFACE_HI)) })
                .child(crate::ui_icons::icon(icon).size_4().text_color(rgb(TEXT)))
        };
        let caption_buttons = div()
            .flex_none()
            .h_full()
            .flex()
            .child(caption("win-min", "win-min", gpui::WindowControlArea::Min, false).tooltip(tip(tr("Minimizar"))))
            .child(
                caption("win-max", if maximized { "win-restore" } else { "win-max" }, gpui::WindowControlArea::Max, false)
                    .tooltip(tip(if maximized { tr("Restaurar") } else { tr("Maximizar") })),
            )
            .child(caption("win-close", "win-close", gpui::WindowControlArea::Close, true).tooltip(tip(tr("Fechar (o deck continua funcionando)"))));

        div()
            .id("titlebar")
            .window_control_area(gpui::WindowControlArea::Drag)
            .h(px(48.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .pl_4()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_5()
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(crate::ui_icons::logo().size_5().flex_none())
                            .child(div().text_base().font_weight(gpui::FontWeight::BOLD).child("Portfifine")),
                    )
                    .child(profiles),
            )
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id("saved")
                            .occlude()
                            .p_1p5()
                            .rounded_md()
                            .hover(|s| s.bg(rgb(SURFACE)))
                            .tooltip(tip(tr("Salvo automaticamente: cada mudança é gravada na hora e fechar a janela não perde nada")))
                            .child(crate::ui_icons::icon("save").size_4().text_color(rgb(OK))),
                    )
                    .child(
                div()
                    .id("deck-status")
                    .occlude()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(rgb(SURFACE))
                    .text_xs()
                    .child(div().size_2().rounded_full().bg(rgb(dot)))
                    .child(status)
                    .when(fifine, |d| {
                        d.child(
                            chip("close-fifine", tr("Fechar a Fifine"), true)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_fifine(cx))),
                        )
                    }),
                    )
                    .child(div().w(px(4.)))
                    .child(caption_buttons),
            )
    }

    fn breadcrumb(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut left = div().flex().items_center().gap_2().text_sm().text_color(rgb(MUTED));
        if self.snap.in_folder {
            left = left
                .child(
                    chip("leave-folder", tr("← Sair da pasta"), false)
                        .tooltip(tip(tr("Voltar (Esc)")))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::Navigate(Nav::Back)))),
                )
                .child(div().text_color(rgb(FOLDER)).child(tr("Dentro de uma pasta")));
        }
        let actions = div().flex().gap_2().child(
            chip("page-menu", tr("Editar página"), self.menu.is_some_and(|(k, _)| k == MenuKind::Page))
                .tooltip(tip(tr("Duplicar, mover, fundo da página e remover")))
                .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                    this.menu = Some((MenuKind::Page, ev.position()));
                    cx.notify()
                })),
        );
        let cols = deckcore::layout::grid(self.snap.library.rotation).0 as f32;
        let width = (keycap::SIZE * cols + (cols - 1.0) * 14.0 + 48.0).max(700.0);
        div().flex().flex_wrap().gap_2().items_center().justify_between().w(px(width)).child(left).child(actions)
    }

    /// "‹ 1 … 4 5 6 … 20 › +" under the deck: numbers jump to a page, + adds one. With many
    /// pages only the first, the last and the ones around the current page are shown.
    fn page_dots(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.snap.library.profiles[self.snap.location.profile].pages.len();
        let current = self.snap.location.page;
        let cols = deckcore::layout::grid(self.snap.library.rotation).0 as f32;
        let width = keycap::SIZE * cols + (cols - 1.0) * 14.0 + 48.0;
        let mut row = div().w(px(width)).flex().justify_center().items_center().gap_1();
        if self.snap.in_folder {
            return row.child(div().text_xs().text_color(rgb(MUTED)).child(tr("As páginas voltam ao sair da pasta")));
        }
        let pill = |id: SharedString, text: String, active: bool| {
            div()
                .id(id)
                .min_w(px(26.))
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .text_xs()
                .bg(rgb(if active { ACCENT } else { SURFACE }))
                .text_color(rgb(if active { 0xffffff } else { MUTED }))
                .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(TEXT)))
                .child(text)
        };
        let arrow = |id: &'static str, icon: &'static str, enabled: bool| {
            div()
                .id(id)
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(SURFACE))))
                .child(crate::ui_icons::icon(icon).size_3p5().text_color(rgb(if enabled { MUTED } else { BORDER })))
        };
        // Which page numbers to show: all of them up to 9, otherwise a window around the current one.
        let shown: Vec<Option<usize>> = if pages <= 9 {
            (0..pages).map(Some).collect()
        } else {
            let mut v = Vec::new();
            let lo = current.saturating_sub(2).max(1);
            let hi = (current + 2).min(pages - 2);
            v.push(Some(0));
            if lo > 1 {
                v.push(None);
            }
            v.extend((lo..=hi).map(Some));
            if hi < pages - 2 {
                v.push(None);
            }
            v.push(Some(pages - 1));
            v
        };
        if pages > 1 {
            row = row.child(arrow("page-prev", "chevron-left", current > 0).tooltip(tip(tr("Página anterior (PgUp)"))).on_click(cx.listener(
                move |this, _: &ClickEvent, _, _| {
                    if current > 0 {
                        this.send(Edit::Navigate(Nav::Page { index: current - 1 }))
                    }
                },
            )));
        }
        for (n, item) in shown.into_iter().enumerate() {
            row = match item {
                Some(i) => row.child(
                    pill(SharedString::from(format!("page-dot-{i}")), format!("{}", i + 1), i == current)
                        .tooltip(tip(trf("Página {} de {}", &[&(i + 1), &pages])))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::Navigate(Nav::Page { index: i })))),
                ),
                None => row.child(div().id(("page-gap", n)).px_1().text_xs().text_color(rgb(MUTED)).child("…")),
            };
        }
        if pages > 1 {
            row = row.child(arrow("page-next", "chevron-right", current + 1 < pages).tooltip(tip(tr("Próxima página (PgDn)"))).on_click(cx.listener(
                move |this, _: &ClickEvent, _, _| {
                    if current + 1 < pages {
                        this.send(Edit::Navigate(Nav::Page { index: current + 1 }))
                    }
                },
            )));
        }
        row.child(
            div()
                .id("page-add")
                .ml_1()
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .gap_1()
                .rounded_full()
                .text_xs()
                .text_color(rgb(MUTED))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(SURFACE)).text_color(rgb(TEXT)))
                .tooltip(tip(tr("Nova página depois desta")))
                .child(tr("+ Página"))
                .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::AddPage))),
        )
    }

    fn deck(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (cols, rows_n) = deckcore::layout::grid(self.snap.library.rotation);
        let mut rows = div().flex().flex_col().gap(px(14.));
        for r in 0..rows_n {
            let mut row = div().flex().gap(px(14.));
            for c in 0..cols {
                let i = r * cols + c;
                let face = &self.snap.faces[i];
                let slot = self.slot(i);
                let is_back = self.is_back_key(i);
                let is_folder = matches!(slot.and_then(|s| s.tap.as_ref()), Some(Behavior::Folder { .. }));
                let drag_text = slot
                    .map(|s| if s.appearance.title.is_empty() { s.tap.as_ref().map(edit::summary).unwrap_or_default() } else { s.appearance.title.clone() })
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| trf("Tecla {}", &[&(i + 1)]));

                let mut cell = div()
                    .id(("key", i))
                    .rounded_xl()
                    .cursor_pointer()
                    .child(keycap::keycap(face, slot, i, KeyState { selected: i == self.selected, held: self.held[i] }))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            window.focus(&this.focus);
                            if !is_back {
                                this.select(i, cx);
                                this.menu = Some((MenuKind::Key(i), ev.position));
                                cx.notify();
                            }
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        window.focus(&this.focus);
                        if ev.click_count() >= 2 {
                            if is_back {
                                this.send(Edit::Navigate(Nav::Back));
                            } else if is_folder {
                                this.send(Edit::OpenFolder(i));
                            }
                            return;
                        }
                        this.select(i, cx);
                    }));
                if !is_back {
                    cell = cell
                        .on_drag(KeyDrag { from: i, text: drag_text }, |d: &KeyDrag, _, _, cx| {
                            cx.new(|_| DragPreview { text: d.text.clone() })
                        })
                        .drag_over::<KeyDrag>(|s, _, _, _| s.opacity(0.6))
                        .drag_over::<LibraryDrag>(|s, _, _, _| s.opacity(0.6))
                        .drag_over::<IconDrag>(|s, _, _, _| s.opacity(0.6))
                        .on_drop(cx.listener(move |this, d: &IconDrag, _, cx| this.set_icon(i, d.path.clone(), cx)))
                        .on_drop(cx.listener(move |this, d: &KeyDrag, _, cx| this.swap_keys(d.from, i, cx)))
                        .on_drop(cx.listener(move |this, d: &LibraryDrag, _, cx| this.drop_behavior(i, d.behavior.clone(), cx)));
                }
                row = row.child(cell);
            }
            rows = rows.child(row);
        }
        // The page background is drawn once behind all keys, like it looks on the deck.
        let mut grid = div().relative();
        if let Some(bg) = &self.snap.background {
            grid = grid.child(
                div().absolute().inset_0().rounded_xl().overflow_hidden().child(
                    gpui::img(std::path::PathBuf::from(bg)).size_full().object_fit(gpui::ObjectFit::Cover),
                ),
            );
        }
        div()
            .p_6()
            .rounded(px(28.))
            .bg(rgb(DECK))
            .border_1()
            .border_color(rgb(DECK_EDGE))
            .shadow_lg()
            .child(grid.child(rows))
    }

    fn pick_background(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Usar como fundo").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| {
                        if !is_image(&path) {
                            this.show_error(format!("{} não é uma imagem. Use PNG, JPG, GIF ou SVG.", file_name(&path)), cx);
                            return;
                        }
                        this.send(Edit::SetBackground(Some(path.to_string_lossy().into_owned())))
                    });
                }
            }
        })
        .detach();
    }

    fn run_menu(&mut self, cmd: MenuCmd, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match cmd {
            MenuCmd::Test(k) => self.send(Edit::Trigger(k)),
            MenuCmd::Copy => self.copy_key(&CopyKey, window, cx),
            MenuCmd::Paste => self.paste_key(&PasteKey, window, cx),
            MenuCmd::Clear => self.delete_key(&DeleteKey, window, cx),
            MenuCmd::DuplicatePage => {
                self.send(Edit::DuplicatePage);
                self.show_notice(tr("Página duplicada"), false, cx);
            }
            MenuCmd::MovePage(delta) => self.send(Edit::MovePage { delta }),
            MenuCmd::RemovePage => self.remove_page(window, cx),
            MenuCmd::Background => self.pick_background(cx),
            MenuCmd::NoBackground => self.send(Edit::SetBackground(None)),
            MenuCmd::Pack(n) => self.pack_filter = n,
            MenuCmd::DiscordChannel(field, i) => {
                if let Some(id) = self.discord.channels.get(i).map(|c| c.id.clone()) {
                    self.change_key(|s| edit::apply_field(s, field, id.clone()), true, cx);
                    if let Some(input) = self.fields.get(&field).cloned() {
                        input.update(cx, |input, cx| input.set_text(id, cx));
                    }
                }
            }
            MenuCmd::AddApp(i) => {
                if let Some(name) = self.running_apps.get(i).cloned() {
                    self.add_profile_app(&name, cx);
                }
            }
            MenuCmd::ManageProfile => {
                self.store_open = false;
                self.side_tab = SideTab::Profile;
                let focus = self.profile_name_input.read(cx).focus_handle(cx);
                window.focus(&focus);
            }
        }
        cx.notify();
    }

    fn start_rename(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.snap.library.profiles.get(i) else { return };
        self.renaming = Some(p.id.clone());
        let name = p.name.clone();
        self.rename_input.update(cx, |input, cx| input.set_text(name, cx));
        let focus = self.rename_input.read(cx).focus_handle(cx);
        window.focus(&focus);
        cx.notify();
    }

    fn finish_rename(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.renaming.take() else { return };
        let name = self.rename_input.read(cx).text().trim().to_string();
        if !name.is_empty() {
            self.send(Edit::RenameProfile { id, name });
        }
        cx.notify();
    }

    /// The profile menu: pick a profile, rename it in place (✎) or remove it (🗑).
    fn profiles_menu(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let current = self.snap.location.profile;
        let many = self.snap.library.profiles.len() > 1;
        let mut list = div().id("profile-list").flex().flex_col().max_h(px(360.)).overflow_y_scroll();
        for (i, p) in self.snap.library.profiles.iter().enumerate() {
            if self.renaming.as_deref() == Some(p.id.as_str()) {
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_1()
                        .py_1()
                        .child(div().flex_1().min_w(px(140.)).child(self.rename_input.clone()))
                        .child(
                            div()
                                .id("rename-ok")
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .bg(rgb(ACCENT))
                                .text_color(rgb(0xffffff))
                                .cursor_pointer()
                                .child(tr("Salvar"))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.finish_rename(cx))),
                        ),
                );
                continue;
            }
            let id = p.id.clone();
            let active = i == current;
            let icon_btn = |name: &'static str, eid: SharedString, help: &'static str, danger: bool| {
                div()
                    .id(eid)
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(if danger { 0x3a1f22 } else { SURFACE })))
                    .tooltip(tip(help))
                    .child(crate::ui_icons::icon(name).size_3p5().text_color(rgb(MUTED)))
            };
            let mut row = div()
                .id(("prof-row", i))
                .flex()
                .items_center()
                .gap_2()
                .pl_2()
                .pr_1()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(ACCENT_BG)))
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(ACCENT))
                        .child(if active { "✓" } else if !p.apps.is_empty() { "⚡" } else { "" }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_sm()
                        .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                        .child(p.name.clone()),
                )
                .child(icon_btn("pencil", SharedString::from(format!("prof-ren-{i}")), tr("Renomear"), false).on_click(cx.listener(
                    move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.start_rename(i, window, cx)
                    },
                )));
            if many {
                let del = id.clone();
                row = row.child(icon_btn("trash", SharedString::from(format!("prof-del-{i}")), tr("Remover perfil"), true).on_click(cx.listener(
                    move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.menu = None;
                        this.remove_profile(del.clone(), window, cx)
                    },
                )));
            }
            row = row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.menu = None;
                this.renaming = None;
                this.send(Edit::SelectProfile { id: id.clone() });
                cx.notify()
            }));
            list = list.child(row);
        }
        let action = |eid: &'static str, icon: &'static str, label: &'static str| {
            div()
                .id(eid)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(ACCENT_BG)))
                .child(crate::ui_icons::icon(icon).size_3p5().text_color(rgb(MUTED)))
                .child(label)
        };
        div()
            .id("profiles-menu")
            .flex()
            .flex_col()
            .child(list)
            .child(div().my_1().h(px(1.)).bg(rgb(BORDER)))
            .child(action("prof-new", "layers", tr("Novo perfil")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.send(Edit::AddProfile { name: String::new() });
                // The new profile is added last; rename it right away.
                let i = this.snap.library.profiles.len();
                this.menu = Some((MenuKind::Profiles, this.menu.map(|m| m.1).unwrap_or_default()));
                this.pending_rename = Some(i);
                cx.notify()
            })))
            .child(action("prof-config", "settings", tr("Configurar perfil…")).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.run_menu(MenuCmd::ManageProfile, window, cx)
            })))
    }

    /// The open context menu, drawn above everything at the click position.
    fn menu_overlay(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (kind, at) = self.menu?;
        // (label, right-hand text, enabled, command); a "—" label draws a separator.
        let items: Vec<(SharedString, SharedString, bool, MenuCmd)> = match kind {
            MenuKind::Key(k) => {
                let slot = self.slot(k);
                vec![
                    (tr("Testar").into(), "".into(), slot.is_some_and(|s| s.tap.is_some()), MenuCmd::Test(k)),
                    (tr("Copiar").into(), "Ctrl+C".into(), slot.is_some(), MenuCmd::Copy),
                    (tr("Colar").into(), "Ctrl+V".into(), self.clipboard.is_some(), MenuCmd::Paste),
                    (tr("Limpar tecla").into(), "Del".into(), slot.is_some(), MenuCmd::Clear),
                ]
            }
            MenuKind::Profiles | MenuKind::Help => Vec::new(),
            MenuKind::RunningApps => {
                let current = &self.snap.library.profiles[self.snap.location.profile].apps;
                if self.running_apps.is_empty() {
                    vec![(tr("Nenhum programa com janela aberto").into(), "".into(), false, MenuCmd::AddApp(usize::MAX))]
                } else {
                    self.running_apps
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let added = current.contains(a);
                            (a.clone().into(), if added { "✓".into() } else { "".into() }, !added, MenuCmd::AddApp(i))
                        })
                        .collect()
                }
            }
            MenuKind::DiscordChannels(field) => {
                let current = self
                    .slot(self.selected)
                    .map(|s| edit::field_text(s, field).0)
                    .unwrap_or_default();
                let mut v: Vec<(SharedString, SharedString, bool, MenuCmd)> = Vec::new();
                let mut server = None;
                for (i, c) in self.discord.channels.iter().enumerate() {
                    // A header per server.
                    if server != Some(c.server.as_str()) {
                        if server.is_some() {
                            v.push(("—".into(), "".into(), false, MenuCmd::DiscordChannel(field, usize::MAX)));
                        }
                        v.push((c.server.clone().into(), "".into(), false, MenuCmd::DiscordChannel(field, usize::MAX)));
                        server = Some(c.server.as_str());
                    }
                    let mark: SharedString = if c.id == current { "✓".into() } else { "".into() };
                    v.push((format!("   {}", c.name).into(), mark, true, MenuCmd::DiscordChannel(field, i)));
                }
                if v.is_empty() {
                    v.push((tr("Nenhum canal de voz encontrado").into(), "".into(), false, MenuCmd::DiscordChannel(field, usize::MAX)));
                }
                v
            }
            MenuKind::Packs => {
                let packs = self.packs.as_deref().unwrap_or(&[]);
                let total: usize = packs.iter().map(|p| p.icons.len()).sum();
                let mark = |on: bool| -> SharedString { if on { "✓".into() } else { "".into() } };
                let mut v: Vec<(SharedString, SharedString, bool, MenuCmd)> =
                    vec![(trf("Todos os pacotes ({})", &[&total]).into(), mark(self.pack_filter.is_none()), true, MenuCmd::Pack(None))];
                v.push(("—".into(), "".into(), false, MenuCmd::Pack(None)));
                for (n, p) in packs.iter().enumerate() {
                    v.push((format!("{} ({})", p.name, p.icons.len()).into(), mark(self.pack_filter == Some(n)), true, MenuCmd::Pack(Some(n))));
                }
                v
            }
            MenuKind::Page => {
                let pages = self.snap.library.profiles[self.snap.location.profile].pages.len();
                let page = self.snap.location.page;
                let top = !self.snap.in_folder;
                let has_bg = self.snap.background.is_some();
                vec![
                    (tr("Duplicar página").into(), "".into(), top, MenuCmd::DuplicatePage),
                    (tr("Mover para a esquerda").into(), "".into(), top && page > 0, MenuCmd::MovePage(-1)),
                    (tr("Mover para a direita").into(), "".into(), top && page + 1 < pages, MenuCmd::MovePage(1)),
                    ((if has_bg { tr("Trocar fundo…") } else { tr("Fundo da página…") }).into(), "".into(), true, MenuCmd::Background),
                    (tr("Tirar o fundo").into(), "".into(), has_bg, MenuCmd::NoBackground),
                    (tr("Remover página…").into(), "".into(), top && pages > 1, MenuCmd::RemovePage),
                ]
            }
        };
        let mut list = div()
            .id("menu")
            .occlude()
            .min_w(px(210.))
            .max_w(px(320.))
            .max_h(px(460.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p_1()
            .rounded_lg()
            .bg(rgb(SURFACE_HI))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow_lg()
            .text_sm()
            .on_mouse_down_out(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                this.menu = None;
                this.renaming = None;
                cx.notify()
            }));
        if kind == MenuKind::Profiles {
            list = list.min_w(px(260.)).child(self.profiles_menu(cx));
        }
        if kind == MenuKind::Help {
            list = list.max_w(px(420.)).child(shortcuts_help());
        }
        for (n, (label, keys, enabled, cmd)) in items.into_iter().enumerate() {
            if label.as_ref() == "—" {
                list = list.child(div().my_1().h(px(1.)).bg(rgb(BORDER)));
                continue;
            }
            let row = div()
                .id(("menu-item", n))
                .flex()
                .items_center()
                .justify_between()
                .gap_6()
                .px_3()
                .py_1p5()
                .rounded_md()
                .text_color(rgb(if enabled { TEXT } else { MUTED }))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                .child(div().flex_none().text_xs().text_color(rgb(if keys.as_ref() == "✓" { ACCENT } else { MUTED })).child(keys));
            list = list.child(if enabled {
                row.cursor_pointer()
                    .hover(|s| s.bg(rgb(ACCENT_BG)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.run_menu(cmd, window, cx)))
            } else {
                row.opacity(0.6)
            });
        }
        Some(gpui::deferred(gpui::anchored().position(at).snap_to_window_with_margin(px(8.)).child(list)).with_priority(1))
    }

    /// The message under the deck ("Página 2 removida · Desfazer").
    fn notice_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let n = self.notice.as_ref()?;
        Some(
            div().absolute().bottom_3().left_0().right_0().flex().justify_center().child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .pl_4()
                    .pr_1()
                    .py_1()
                    .max_w(px(760.))
                    .rounded_full()
                    .bg(rgb(SURFACE_HI))
                    .border_1()
                    .border_color(rgb(if n.error { ERROR } else { BORDER }))
                    .shadow_lg()
                    .text_sm()
                    .when(n.error, |d| d.child(crate::ui_icons::icon("x").size_3p5().flex_none().text_color(rgb(ERROR))))
                    .child(div().min_w_0().child(n.text.clone()))
                    .when(n.update, |d| {
                        d.child(
                            div()
                                .id("notice-update")
                                .px_2()
                                .py_1()
                                .rounded_full()
                                .text_color(rgb(ACCENT))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(ACCENT_BG)))
                                .child(tr("Ver"))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.notice = None;
                                    this.store_open = false;
                                    this.side_tab = SideTab::System;
                                    cx.notify()
                                })),
                        )
                    })
                    .when(n.undo, |d| {
                        d.child(
                            div()
                                .id("notice-undo")
                                .flex()
                                .items_center()
                                .gap_1()
                                .px_2()
                                .py_1()
                                .rounded_full()
                                .text_color(rgb(ACCENT))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(ACCENT_BG)))
                                .child(crate::ui_icons::icon("undo").size_3p5().text_color(rgb(ACCENT)))
                                .child(tr("Desfazer"))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.undo_last(cx))),
                        )
                    })
                    .child(
                        div()
                            .id("notice-close")
                            .p_1p5()
                            .rounded_full()
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(SURFACE)).text_color(rgb(TEXT)))
                            .child(crate::ui_icons::icon("x").size_3p5().text_color(rgb(MUTED)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.notice = None;
                                cx.notify()
                            })),
                    ),
            ),
        )
    }

    // ---------- right panel ----------

    fn side_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = div()
            .flex()
            .px_3()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(tab("tab-actions", tr("Ações"), self.side_tab == SideTab::Actions).px_2().tooltip(tip(tr("Ações (Ctrl+1)"))).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.side_tab = SideTab::Actions;
                    cx.notify()
                }),
            ))
            .child(tab("tab-icons", tr("Ícones"), self.side_tab == SideTab::Icons).px_2().tooltip(tip(tr("Ícones (Ctrl+2)"))).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| this.open_icons(cx)),
            ))
            .child(tab("tab-plugins", tr("Plugins"), self.side_tab == SideTab::Plugins).px_2().tooltip(tip(tr("Plugins (Ctrl+3)"))).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.side_tab = SideTab::Plugins;
                    cx.notify()
                }),
            ))
            .child(tab("tab-profile", tr("Perfil"), self.side_tab == SideTab::Profile).px_2().tooltip(tip(tr("Perfil (Ctrl+4)"))).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.side_tab = SideTab::Profile;
                    cx.notify()
                }),
            ))
            .child(tab("tab-system", tr("Sistema"), self.side_tab == SideTab::System).px_2().tooltip(tip(tr("Sistema (Ctrl+5)"))).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.autostart = winsys::autostart_enabled();
                    this.autostart_editor = winsys::autostart_shows_editor();
                    this.fifine_prompt = winsys::fifine_prompt_enabled();
                    this.side_tab = SideTab::System;
                    cx.notify()
                }),
            ));
        let body: AnyElement = match self.side_tab {
            SideTab::Actions => self.library(cx).into_any_element(),
            SideTab::Icons => self.icons_tab(cx).into_any_element(),
            SideTab::Plugins => self.plugins_tab(cx).into_any_element(),
            SideTab::Profile => self.profile_tab(cx).into_any_element(),
            SideTab::System => self.system_tab(cx).into_any_element(),
        };
        let picking = self.side_tab == SideTab::Actions && self.picking_hold();
        panel()
            .w(px(360.))
            .flex_none()
            .when(picking, |d| d.border_color(rgb(ACCENT)))
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(tabs)
            .child(div().id("side-scroll").flex_1().min_h_0().overflow_y_scroll().p_4().child(div().w_full().child(body)))
    }

    fn library(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).text().to_string();
        let q = query.trim().to_lowercase();
        let searching = !q.is_empty();
        let entries: Vec<_> = catalog::entries().into_iter().filter(|e| catalog::matches(e, &query)).collect();
        let plugins: Vec<(&deckcore::PluginInfo, Vec<&deckcore::PluginActionInfo>)> = self
            .plugins
            .iter()
            .filter(|p| p.enabled && p.kind != deckcore::PluginKind::Unsupported)
            .map(|p| {
                let hit = p.name.to_lowercase().contains(&q);
                let actions = p.actions.iter().filter(|a| !searching || hit || a.name.to_lowercase().contains(&q)).collect::<Vec<_>>();
                (p, actions)
            })
            .filter(|(_, a)| !a.is_empty())
            .collect();
        let native_count = entries.len();
        let plugin_count: usize = plugins.iter().map(|(_, a)| a.len()).sum();
        let show_plugins = self.library_plugins;

        // "Nativas | Plugins", like the Elgato app's "Keys | Plugins".
        let segment = |id: &'static str, label: String, active: bool, to_plugins: bool| {
            div()
                .id(id)
                .flex_1()
                .flex()
                .justify_center()
                .py_1()
                .rounded_md()
                .text_sm()
                .bg(rgb(if active { SURFACE_HI } else { PANEL }))
                .text_color(rgb(if active { TEXT } else { MUTED }))
                .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(TEXT)))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.library_plugins = to_plugins;
                    cx.notify()
                }))
        };
        let count = |n: usize| if searching { trf(" ({})", &[&n]) } else { String::new() };
        let segments = div()
            .flex()
            .gap_1()
            .p_1()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .child(segment("lib-native", format!("{}{}", tr("Nativas"), count(native_count)), !show_plugins, false))
            .child(segment("lib-plugins", format!("Plugins{}", count(plugin_count)), show_plugins, true));

        let picking_hold = self.picking_hold();
        // Straight into the column, which stretches it (inside a flex row it collapsed).
        let mut col = div().flex().flex_col().gap_3().child(self.search.clone()).child(segments);
        col = if picking_hold {
            col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(rgb(ACCENT_BG))
                    .border_1()
                    .border_color(rgb(ACCENT))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .child(trf("Clique na ação que a tecla {} faz ao segurar", &[&(self.selected + 1)])),
                    )
                    .child(
                        div()
                            .id("hold-pick-cancel")
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(TEXT)))
                            .child(tr("Cancelar"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.hold_open = false;
                                cx.notify()
                            })),
                    ),
            )
        } else {
            col
        };

        // A collapsible group header.
        // Group header like the fifine Control Deck list: chevron, icon, bold name.
        let group_header = |key: String, icon: &'static str, title: String, n: usize, open: bool, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("grp-{key}")))
                .flex()
                .items_center()
                .gap_2()
                .px_1()
                .py_1p5()
                .rounded_md()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(SURFACE)))
                .child(crate::ui_icons::icon(if open { "chevron-down" } else { "chevron-right" }).size_3p5().flex_none().text_color(rgb(MUTED)))
                .child(crate::ui_icons::icon(icon).size_5().flex_none().text_color(rgb(TEXT)))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                .child(div().flex_none().text_xs().font_weight(gpui::FontWeight::NORMAL).text_color(rgb(MUTED)).child(format!("{n}")))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if !this.expanded.remove(&key) {
                        this.expanded.insert(key.clone());
                    }
                    cx.notify()
                }))
        };
        // One compact row: icon + name; the description is the tooltip.
        let row = |id: SharedString, icon: AnyElement, name: String, about: String, drag: LibraryDrag, behavior: Behavior, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_3()
                .pl_7()
                .pr_2()
                .py_1p5()
                .rounded_lg()
                .cursor_grab()
                .hover(|s| s.bg(rgb(SURFACE)))
                .when(!about.is_empty(), |d| d.tooltip(tip(about)))
                .child(div().size_6().flex_none().flex().items_center().justify_center().rounded_md().overflow_hidden().child(icon))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_sm().child(name))
                .on_drag(drag, |d: &LibraryDrag, _, _, cx| cx.new(|_| DragPreview { text: d.name.clone() }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let k = this.selected;
                    this.drop_behavior(k, behavior.clone(), cx)
                }))
        };

        if !show_plugins {
            if entries.is_empty() {
                col = col.child(hint(if plugin_count > 0 {
                    trf("Nenhuma ação nativa encontrada. Há {} em Plugins.", &[&plugin_count])
                } else {
                    tr("Nenhuma ação encontrada.").to_string()
                }));
            }
            for category in Category::ALL {
                let items: Vec<_> = entries.iter().filter(|e| e.category == category).collect();
                if items.is_empty() {
                    continue;
                }
                let key = format!("cat:{}", category.label());
                let open = searching || self.expanded.contains(&key);
                let mut group = div().flex().flex_col().child(group_header(key, category.icon(), category.label().to_string(), items.len(), open, cx));
                if open {
                    for (n, entry) in items.into_iter().enumerate() {
                        let icon = crate::ui_icons::icon(catalog::icon(entry)).size_4().text_color(rgb(KEY_TEXT)).into_any_element();
                        let drag = LibraryDrag { name: entry.name.into(), behavior: entry.behavior.clone() };
                        group = group.child(row(
                            SharedString::from(format!("lib-{}-{n}", category.label())),
                            icon,
                            entry.name.to_string(),
                            entry.description.to_string(),
                            drag,
                            entry.behavior.clone(),
                            cx,
                        ));
                    }
                }
                col = col.child(group);
            }
            return col;
        }

        // Plugin actions.
        if self.plugins.iter().all(|p| !p.enabled || p.kind == deckcore::PluginKind::Unsupported) {
            return col.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_3()
                    .child(hint(tr("Nenhum plugin ativo. Plugins trazem ações de outros programas (Discord, OBS, VS Code…).")))
                    .child(store_button("lib-store").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_store(crate::store::Kind::Plugins, cx)))),
            );
        }
        if plugins.is_empty() {
            col = col.child(hint(if native_count > 0 {
                trf("Nenhuma ação de plugin encontrada. Há {} em Nativas.", &[&native_count])
            } else {
                tr("Nenhuma ação encontrada.").to_string()
            }));
        }
        for (plugin, actions) in plugins {
            let key = format!("plug:{}", plugin.uuid);
            let open = searching || self.expanded.contains(&key);
            let mut group = div().flex().flex_col().child(group_header(key, "layers", plugin.name.clone(), actions.len(), open, cx));
            if open {
                for (n, a) in actions.into_iter().enumerate() {
                    let behavior = Behavior::Action {
                        action: Action::Plugin {
                            plugin: plugin.uuid.clone(),
                            action: a.uuid.clone(),
                            context: deckcore::plugin::new_context(),
                            settings: "{}".into(),
                        },
                    };
                    let drag = LibraryDrag { name: a.name.clone(), behavior: behavior.clone() };
                    let icon = match a.image.clone().or_else(|| plugin.icon.clone()) {
                        Some(path) => gpui::img(std::path::PathBuf::from(path)).size_full().object_fit(gpui::ObjectFit::Contain).into_any_element(),
                        None => crate::ui_icons::icon("layers").size_3p5().text_color(rgb(MUTED)).into_any_element(),
                    };
                    group = group.child(row(
                        SharedString::from(format!("plug-{}-{n}", plugin.uuid)),
                        icon,
                        a.name.clone(),
                        a.tooltip.clone(),
                        drag,
                        behavior,
                        cx,
                    ));
                }
            }
            col = col.child(group);
        }
        col
    }

    /// Default image and fresh context for a plugin action dropped on a key.
    fn plugin_defaults(&self, behavior: &mut Behavior, slot: &mut KeySlot) {
        if let Behavior::Action { action: Action::Plugin { plugin, action, context, .. } } = behavior {
            *context = deckcore::plugin::new_context();
            if slot.appearance.icon.is_none() {
                slot.appearance.icon = self
                    .plugins
                    .iter()
                    .find(|p| p.uuid == *plugin)
                    .and_then(|p| p.actions.iter().find(|a| a.uuid == *action))
                    .and_then(|a| a.image.clone());
            }
        }
    }

    fn plugins_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut col = div()
            .flex()
            .flex_col()
            .gap_3()
            // Search on its own line (beside the buttons it got squeezed); the buttons below.
            .child(self.plugin_search.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap_2()
                            .child(store_button("store-plugins").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_store(crate::store::Kind::Plugins, cx))))
                            .child(button("install-plugin", tr("Arquivo…")).tooltip(tip(tr("Instalar um arquivo .streamDeckPlugin"))).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.install_plugin(cx)))),
                    ),
            );
        if self.plugins.is_empty() {
            return col.child(hint(tr("Nenhum plugin instalado. Pegue um na Loja ou instale um arquivo .streamDeckPlugin.")));
        }
        let active = self.plugins.iter().filter(|p| p.enabled).count();
        col = col.child(label(format!("{} instalados · {active} ativos", self.plugins.len()).to_uppercase()));
        let q = self.plugin_search.read(cx).text().trim().to_lowercase();
        let found: Vec<(usize, &deckcore::PluginInfo)> = self
            .plugins
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.author.to_lowercase().contains(&q)
                    || p.actions.iter().any(|a| a.name.to_lowercase().contains(&q))
            })
            .collect();
        if found.is_empty() {
            col = col.child(hint(tr("Nenhum plugin encontrado.")));
        }
        for (n, p) in found {
            let color = match p.status.as_str() {
                "Rodando" => OK,
                "Iniciando…" | "Desativado" | "Parado" => MUTED,
                _ => ERROR,
            };
            let (uuid, enabled) = (p.uuid.clone(), p.enabled);
            let mut buttons = div().flex().items_center().justify_between().gap_2().pt_1().child(
                switch(("plug-toggle", n), tr("Ativado"), enabled).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, _| this.send(Edit::SetPluginEnabled { plugin: uuid.clone(), enabled: !enabled }),
                )),
            );
            let (uuid, name) = (p.uuid.clone(), p.name.clone());
            buttons = buttons.child(
                div()
                    .id(("plug-remove", n))
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(ERROR)))
                    .child(tr("Desinstalar…"))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.confirm_uninstall(uuid.clone(), name.clone(), window, cx))),
            );
            let author = p.author.replace(';', ", ");
            let count = match p.actions.len() {
                1 => tr("1 ação").to_string(),
                n => trf("{} ações", &[&n]),
            };
            let meta = if author.trim().is_empty() {
                trf("v{} · {}", &[&p.version, &count])
            } else {
                trf("por {} · v{} · {}", &[&author, &p.version, &count])
            };
            col = col.child(
                div()
                    .flex()
                    .gap_3()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(SURFACE))
                    .child(
                        div()
                            .size_10()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .overflow_hidden()
                            .bg(rgb(SURFACE_HI))
                            .map(|d| match p.icon.clone() {
                                Some(path) => d.child(gpui::img(std::path::PathBuf::from(path)).size_full().object_fit(gpui::ObjectFit::Contain)),
                                None => d.child(crate::ui_icons::icon("layers").size_5().text_color(rgb(MUTED))),
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().min_w_0().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(p.name.clone()))
                                    .child(div().flex_none().child(status(color, deckcore::i18n::tr_dyn(&p.status)))),
                            )
                            .child(hint(meta))
                            .child(buttons),
                    ),
            );
        }
        col
    }

    fn install_plugin(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some(tr("Instalar").into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| this.show_notice(tr("Instalando…"), false, cx));
            let results = cx
                .background_executor()
                .spawn(async move { paths.iter().map(|p| (file_name(p), crate::plugin_install::install(p))).collect::<Vec<_>>() })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (mut ok, mut failed) = (Vec::new(), Vec::new());
                for (name, r) in results {
                    match r {
                        Ok(folder) => ok.push(trf("Plugin {} instalado: as ações já estão na biblioteca", &[&(folder.trim_end_matches(".sdPlugin"))])),
                        Err(e) => failed.push(format!("{name}: {e}")),
                    }
                }
                this.send(Edit::ReloadPlugins);
                this.report(ok, failed, cx);
            });
        })
        .detach();
    }

    fn confirm_uninstall(&mut self, uuid: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &trf("Desinstalar o plugin \"{}\"?", &[&name]),
            Some(tr("As teclas que usam este plugin ficam sem ação até ele ser instalado de novo.")),
            &[tr("Desinstalar"), tr("Cancelar")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, _| this.send(Edit::UninstallPlugin { uuid }));
            }
        })
        .detach();
    }

    /// Opens the plugin's settings page for the selected key.
    fn open_inspector(&mut self, plugin: String, action: String, context: String, settings: String, cx: &mut Context<Self>) {
        let Some(info) = self.plugins.iter().find(|p| p.uuid == plugin).cloned() else { return };
        let Some(page) = info.actions.iter().find(|a| a.uuid == action).and_then(|a| a.inspector.clone()) else { return };
        let title = info.actions.iter().find(|a| a.uuid == action).map(|a| a.name.clone()).unwrap_or_default();
        if let Some(mut old) = self.inspector.take() {
            let _ = old.kill();
        }
        let cols = deckcore::layout::grid(self.snap.library.rotation).0;
        let k = self.selected;
        let settings: serde_json::Value = serde_json::from_str(&settings).unwrap_or_else(|_| serde_json::json!({}));
        let app_info = serde_json::json!({
            "application": {"font": "Segoe UI", "language": deckcore::i18n::current().code(), "platform": "windows", "platformVersion": "10.0", "version": "6.5.0"},
            "plugin": {"uuid": info.uuid, "version": info.version},
            "devicePixelRatio": 1,
            "colors": {"highlightColor": "#007AFFFF", "mouseDownColor": "#2EA8FFFF", "buttonPressedBackgroundColor": "#303030FF"},
            "devices": [{"id": "portfifine-d6", "name": "AmpliGame D6", "size": {"columns": 5, "rows": 3}, "type": 0}],
        });
        let action_info = serde_json::json!({
            "action": action, "context": context, "device": "portfifine-d6",
            "payload": {"settings": settings, "coordinates": {"column": k % cols, "row": k / cols}}
        });
        let Some(exe) = winsys::sibling_exe("portfifine-inspector.exe") else { return };
        match std::process::Command::new(exe)
            .args(["--html", &page, "--port", &self.plugin_port.to_string(), "--context", &context])
            .args(["--info", &app_info.to_string(), "--action-info", &action_info.to_string(), "--title", &title])
            .spawn()
        {
            Ok(child) => self.inspector = Some(child),
            Err(e) => self.show_error(trf("Não foi possível abrir a configuração do plugin: {}", &[&e]), cx),
        }
        cx.notify();
    }

    fn open_icons(&mut self, cx: &mut Context<Self>) {
        self.side_tab = SideTab::Icons;
        if self.packs.is_none() {
            self.packs = Some(icons::scan());
        }
        cx.notify();
    }

    fn set_icon(&mut self, k: usize, path: String, cx: &mut Context<Self>) {
        if self.is_back_key(k) {
            return;
        }
        let mut slot = self.slot(k).cloned().unwrap_or_default();
        slot.appearance.icon = Some(path);
        self.set_keys(vec![(k, Some(slot))], true, cx);
        self.select(k, cx);
    }

    fn import_pack(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("Importar").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.importing = true;
                cx.notify();
            });
            let results = cx
                .background_executor()
                .spawn(async move { paths.iter().map(|p| icons::import(p)).collect::<Vec<_>>() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.importing = false;
                let (mut ok, mut failed) = (Vec::new(), Vec::new());
                for r in results {
                    match r {
                        Ok(name) => ok.push(trf("Pacote \"{}\" importado", &[&name])),
                        Err(e) => failed.push(trf("Pacote não importado: {}", &[&e])),
                    }
                }
                this.packs = Some(icons::scan());
                this.pack_filter = None;
                this.report(ok, failed, cx);
            });
        })
        .detach();
    }

    fn confirm_remove_pack(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pack) = self.packs.as_ref().and_then(|p| p.get(n)) else { return };
        let (name, dir) = (pack.name.clone(), pack.dir.clone());
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &trf("Remover o pacote \"{}\"?", &[&name]),
            Some(tr("As teclas que usam ícones dele ficam sem imagem. Dá para instalar de novo pela Loja.")),
            &[tr("Remover"), tr("Cancelar")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let pack = this.packs.as_ref().and_then(|p| p.iter().find(|p| p.dir == dir));
                match pack.map(icons::remove) {
                    Some(Ok(())) => {
                        this.packs = Some(icons::scan());
                        this.pack_filter = None;
                        this.show_notice(trf("Pacote \"{}\" removido", &[&name]), false, cx);
                    }
                    Some(Err(e)) => this.show_error(trf("Não foi possível remover \"{}\": {}", &[&name, &e]), cx),
                    None => {}
                }
            });
        })
        .detach();
    }

    fn icons_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.icon_search.read(cx).text().trim().to_lowercase();
        let packs = self.packs.as_deref().unwrap_or(&[]);

        // Which pack: a dropdown instead of a row of chips that never fits.
        let total_icons: usize = packs.iter().map(|p| p.icons.len()).sum();
        let current = match self.pack_filter.and_then(|n| packs.get(n)) {
            Some(p) => format!("{} ({})", p.name, p.icons.len()),
            None => trf("Todos os pacotes ({})", &[&total_icons]),
        };
        let open = self.menu.is_some_and(|(k, _)| k == MenuKind::Packs);
        let filters = div()
            .id("pack-menu")
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1p5()
            .rounded_lg()
            .border_1()
            .border_color(rgb(if open { ACCENT } else { BORDER }))
            .bg(rgb(SURFACE))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(ACCENT)))
            .child(div().flex_none().text_xs().text_color(rgb(MUTED)).child(tr("Pacote")))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_sm().child(current))
            .child(crate::ui_icons::icon("chevron-down").size_3p5().flex_none().text_color(rgb(MUTED)))
            .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                this.menu = Some((MenuKind::Packs, ev.position()));
                cx.notify()
            }));

        // Best matches first; with no search, keep the pack order.
        let words = icons::query_words(&query);
        let mut matching: Vec<(u32, &icons::Icon)> = packs
            .iter()
            .enumerate()
            .filter(|(n, _)| self.pack_filter.is_none_or(|f| f == *n))
            .flat_map(|(_, p)| p.icons.iter())
            .filter_map(|i| i.score(&words).map(|s| (s, i)))
            .collect();
        if !words.is_empty() {
            matching.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        }
        let total = matching.len();
        // The key's current picture is outlined in the grid.
        let current_icon = self.slot(self.selected).and_then(|s| s.appearance.icon.clone());
        let mut tile_id = 0usize;
        let mut tile = |icon: &icons::Icon, cx: &mut Context<Self>| {
            let path = icon.path.to_string_lossy().into_owned();
            let in_use = current_icon.as_deref() == Some(path.as_str());
            let drag = IconDrag { path: path.clone(), name: icon.name.clone() };
            tile_id += 1;
            div()
                .id(("icon", tile_id))
                .size(px(56.))
                .flex_none()
                .p_1p5()
                .rounded_lg()
                .bg(rgb(SURFACE))
                .border_2()
                .border_color(rgb(if in_use { ACCENT } else { SURFACE }))
                .cursor_grab()
                .hover(|s| s.border_color(rgb(ACCENT)).bg(rgb(SURFACE_HI)))
                .tooltip(tip(if in_use { format!("{} · na tecla agora", icon.name) } else { icon.name.clone() }))
                .child(gpui::img(icon.path.clone()).size_full().object_fit(gpui::ObjectFit::Contain))
                .on_drag(drag, |d: &IconDrag, _, _, cx| cx.new(|_| DragPreview { text: d.name.clone() }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let k = this.selected;
                    this.set_icon(k, path.clone(), cx)
                }))
        };
        let grid = || div().flex().flex_wrap().gap(px(6.));

        // Search on its own line (it needs the width); below it the pack and the add buttons.
        let import_label = if self.importing { tr("Importando…") } else { tr("Arquivo…") };
        let mut col = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.icon_search.clone())
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(filters))
                    .child(store_button("store-icons").flex_none().tooltip(tip(tr("Baixar pacotes de ícones"))).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_store(crate::store::Kind::Icons, cx)),
                    ))
                    .child(button("import-pack", import_label).flex_none().tooltip(tip(tr("Importar um arquivo .streamDeckIconPack"))).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            if !this.importing {
                                this.import_pack(cx)
                            }
                        }),
                    )),
            );
        if let Some(pack) = self.pack_filter.and_then(|n| packs.get(n)).filter(|p| p.removable()) {
            let name = pack.name.clone();
            let n = self.pack_filter.unwrap_or(0);
            col = col.child(
                div().flex().justify_end().child(
                    div()
                        .id("pack-remove")
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(ERROR)))
                        .child(trf("Remover \"{}\"…", &[&name]))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.confirm_remove_pack(n, window, cx))),
                ),
            );
        }
        if packs.is_empty() {
            return col.child(hint(
                tr("Nenhum pacote ainda. Pegue um na Loja ou importe um arquivo .streamDeckIconPack (os do Marketplace da Elgato funcionam)."),
            ));
        }

        // Browsing everything: one short section per pack, each with "Ver todos".
        if words.is_empty() && self.pack_filter.is_none() {
            const PREVIEW: usize = 10;
            for (n, pack) in packs.iter().enumerate() {
                if pack.icons.is_empty() {
                    continue;
                }
                let mut g = grid();
                for icon in pack.icons.iter().take(PREVIEW) {
                    g = g.child(tile(icon, cx));
                }
                let more = pack.icons.len() > PREVIEW;
                col = col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .pt_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(pack.name.clone()))
                                .child(div().flex_none().text_xs().text_color(rgb(MUTED)).child(format!("{}", pack.icons.len())))
                                .when(more, |d| {
                                    d.child(
                                        div()
                                            .id(("pack-all", n))
                                            .flex_none()
                                            .text_xs()
                                            .text_color(rgb(ACCENT))
                                            .cursor_pointer()
                                            .hover(|s| s.text_color(rgb(TEXT)))
                                            .child(tr("Ver todos"))
                                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                                this.pack_filter = Some(n);
                                                cx.notify()
                                            })),
                                    )
                                }),
                        )
                        .child(g),
                );
            }
            return col;
        }

        // A pack or a search: one grid.
        let mut g = grid();
        for (_, icon) in matching.into_iter().take(MAX_ICONS_SHOWN) {
            g = g.child(tile(icon, cx));
        }
        col = col.child(g);
        if total > MAX_ICONS_SHOWN {
            col = col.child(hint(trf("Mostrando {} de {}. Busque para achar outros.", &[&MAX_ICONS_SHOWN, &total])));
        } else if total == 0 {
            col = col.child(hint(tr("Nenhum ícone encontrado.")));
        }
        col
    }

    fn import_profiles(&mut self, cx: &mut Context<Self>) {
        self.show_notice(tr("Importando perfis…"), false, cx);
        cx.spawn(async move |this, cx| {
            let Ok(plugin_actions) = this.update(cx, |this, _| {
                this.plugins
                    .iter()
                    .flat_map(|p| p.actions.iter().map(move |a| (a.uuid.to_lowercase(), p.uuid.clone())))
                    .collect::<std::collections::HashMap<_, _>>()
            }) else {
                return;
            };
            let report = cx.background_executor().spawn(async move { crate::import::import_all(plugin_actions) }).await;
            let _ = this.update(cx, |this, cx| {
                if report.profiles.is_empty() {
                    this.show_error(tr("Nenhum perfil da Fifine ou do Elgato encontrado neste PC"), cx);
                    return;
                }
                let count = report.profiles.len();
                for profile in report.profiles {
                    let keys: usize = profile.pages.iter().map(|p| p.keys.iter().flatten().count()).sum();
                    this.push_log(trf("Perfil \"{}\" importado ({})", &[&profile.name, &(teclas(keys))]));
                    this.send(Edit::ImportProfile { profile });
                }
                if !report.unsupported.is_empty() {
                    this.push_log(trf("⚠ Sem ação no Portfifine (mantidas só com imagem/título): {}", &[&(report.unsupported.join(", "))]));
                }
                let extra = if report.unsupported.is_empty() {
                    String::new()
                } else {
                    trf(" · {} sem equivalente (veja Sistema → Eventos)", &[&(teclas(report.unsupported.len()))])
                };
                let what = if count == 1 { tr("1 perfil importado").to_string() } else { trf("{} perfis importados", &[&count]) };
                this.show_notice(format!("{what}{extra}"), false, cx);
            });
        })
        .detach();
    }

    /// Adds a program (file name or full path) to the current profile's auto-switch list.
    fn add_profile_app(&mut self, text: &str, cx: &mut Context<Self>) {
        let name = text.trim().rsplit(['\\', '/']).next().unwrap_or("").trim().to_lowercase();
        if name.is_empty() {
            return;
        }
        let name = if name.ends_with(".exe") { name } else { format!("{name}.exe") };
        let mut apps = self.snap.library.profiles[self.snap.location.profile].apps.clone();
        if !apps.contains(&name) {
            apps.push(name);
            self.send(Edit::SetProfileApps { id: self.profile_id(), apps });
        }
        self.apps_input.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    fn pick_profile_app(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("Escolher programa").into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                if let Some(path) = paths.into_iter().next() {
                    let text = path.to_string_lossy().into_owned();
                    let _ = this.update(cx, |this, cx| this.add_profile_app(&text, cx));
                }
            }
        })
        .detach();
    }

    fn profile_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.profile_id();
        let profile = &self.snap.library.profiles[self.snap.location.profile];
        let is_default = self.snap.library.default_profile == id;
        let count = self.snap.library.profiles.len();
        let index = self.snap.location.profile;

        let pages = profile.pages.len();
        let keys: usize = profile.pages.iter().map(|p| p.keys.iter().flatten().count()).sum();
        let summary = format!(
            "{} · {}{}",
            if pages == 1 { tr("1 página").to_string() } else { trf("{} páginas", &[&pages]) },
            teclas(keys),
            if self.snap.auto_switched { tr(" · trocado agora pelo app em foco") } else { "" }
        );

        // Start-up profile.
        let start = {
            let id = id.clone();
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(div().flex_1().min_w_0().child(hint(if is_default {
                    tr("O deck mostra este perfil ao ligar. Para trocar, abra outro perfil e marque nele.")
                } else {
                    tr("Mostrar este perfil quando o deck liga.")
                })))
                .child(switch("profile-default", tr("Perfil inicial"), is_default).flex_none().on_click(cx.listener(
                    move |this, _: &ClickEvent, _, _| {
                        if !is_default {
                            this.send(Edit::SetDefaultProfile { id: id.clone() })
                        }
                    },
                )))
        };

        // Auto-switch programs as removable chips.
        let mut apps = div().flex().flex_wrap().gap_2();
        for (n, app) in profile.apps.iter().enumerate() {
            let (id, name) = (id.clone(), app.clone());
            let rest: Vec<String> = profile.apps.iter().filter(|a| **a != name).cloned().collect();
            apps = apps.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_3()
                    .pr_1()
                    .py_0p5()
                    .rounded_full()
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .text_sm()
                    .child(app.clone())
                    .child(
                        div()
                            .id(("app-del", n))
                            .p_1()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(SURFACE_HI)))
                            .tooltip(tip(tr("Tirar")))
                            .child(crate::ui_icons::icon("x").size_3().text_color(rgb(MUTED)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                                this.send(Edit::SetProfileApps { id: id.clone(), apps: rest.clone() })
                            })),
                    ),
            );
        }
        let open_apps = self.menu.is_some_and(|(k, _)| k == MenuKind::RunningApps);
        let auto = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(hint(tr("Quando um destes programas estiver em foco, o deck troca para este perfil e volta ao sair dele.")))
            .child(if profile.apps.is_empty() {
                div().text_xs().text_color(rgb(MUTED)).child(tr("Nenhum programa: este perfil só muda quando você escolhe.")).into_any_element()
            } else {
                apps.into_any_element()
            })
            // The field gets its own line (beside buttons it gets squeezed).
            .child(self.apps_input.clone())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .id("app-running")
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .px_3()
                            .py_1p5()
                            .rounded_lg()
                            .text_sm()
                            .bg(rgb(ACCENT_BG))
                            .border_1()
                            .border_color(rgb(ACCENT))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(SURFACE_HI)))
                            .when(open_apps, |d| d.bg(rgb(SURFACE_HI)))
                            .tooltip(tip(tr("Escolher entre os programas abertos agora")))
                            .child(tr("Programas abertos"))
                            .child(crate::ui_icons::icon("chevron-down").size_3p5().text_color(rgb(TEXT)))
                            .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                                this.running_apps = winsys::process::windowed_apps();
                                this.menu = Some((MenuKind::RunningApps, ev.position()));
                                cx.notify()
                            })),
                    )
                    .child(button("app-add", tr("Adicionar")).tooltip(tip(tr("Adiciona o nome digitado (Enter também)"))).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            let text = this.apps_input.read(cx).text().to_string();
                            this.add_profile_app(&text, cx)
                        },
                    )))
                    .child(button("app-pick", tr("Procurar .exe…")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_profile_app(cx)))),
            );

        // Organize.
        let mut organize = div().flex().flex_wrap().gap_2();
        {
            let id = id.clone();
            organize = organize.child(button("dup-profile", tr("Duplicar")).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.send(Edit::DuplicateProfile { id: id.clone() });
                this.show_notice(tr("Perfil duplicado"), false, cx);
            })));
        }
        if count > 1 {
            for (icon, help, delta, ok) in [("chevron-left", tr("Mover para a esquerda"), -1, index > 0), ("chevron-right", tr("Mover para a direita"), 1, index + 1 < count)] {
                let id = id.clone();
                let b = div()
                    .id(SharedString::from(format!("move-profile{delta}")))
                    .px_2()
                    .py_1p5()
                    .rounded_lg()
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .when(ok, |d| d.cursor_pointer().hover(|s| s.border_color(rgb(ACCENT))))
                    .tooltip(tip(help))
                    .child(crate::ui_icons::icon(icon).size_4().text_color(rgb(TEXT)));
                organize = organize.child(if ok {
                    b.on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::MoveProfile { id: id.clone(), delta })))
                } else {
                    b.opacity(0.4)
                });
            }
            let id = id.clone();
            organize = organize.child(
                div()
                    .id("remove-profile")
                    .ml_auto()
                    .px_2()
                    .py_1p5()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(ERROR)))
                    .child(tr("Remover…"))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.remove_profile(id.clone(), window, cx))),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(section(
                tr("Nome"),
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.profile_name_input.clone())
                    .child(div().text_xs().text_color(rgb(MUTED)).child(summary))
                    .child(start),
            ))
            .child(section(tr("Troca automática"), auto))
            .child(section(trf("Organizar · {} de {}", &[&(index + 1), &count]), organize))
            .child(section(
                tr("Adicionar perfis"),
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(store_button("store-profiles").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_store(crate::store::Kind::Profiles, cx))))
                            .child(button("import-profiles", tr("Da Fifine / Elgato")).tooltip(tip(tr("Traz os perfis do fifine Control Deck e do Elgato Stream Deck deste PC"))).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.import_profiles(cx)),
                            ))
                            .child(button("import-file", tr("Arquivo…")).tooltip(tip(tr("Um arquivo .portfifine exportado de outro PC"))).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.import_profile_file(cx)),
                            )),
                    )
                    .child(hint(tr("Tudo entra como perfil novo; nada do que você já tem é alterado."))),
            ))
            .child(section(
                tr("Compartilhar"),
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().flex().child(button("export-profile", tr("Exportar este perfil…")).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.export_profile(cx)),
                    )))
                    .child(hint(tr("Gera um arquivo .portfifine com teclas, imagens, GIFs e sons: serve de backup ou para levar a outro PC."))),
            ))
    }

    fn export_profile(&mut self, cx: &mut Context<Self>) {
        let profile = self.snap.library.profiles[self.snap.location.profile].clone();
        let docs = std::env::var("USERPROFILE").map(|p| std::path::PathBuf::from(p).join("Documents")).unwrap_or_default();
        let safe: String = profile.name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect();
        let suggested = format!("{}.{}", safe.trim(), crate::profile_file::EXTENSION);
        let target = cx.prompt_for_new_path(&docs, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut path))) = target.await else { return };
            if path.extension().is_none() {
                path.set_extension(crate::profile_file::EXTENSION);
            }
            let name = profile.name.clone();
            let shown = path.clone();
            let result = cx.background_executor().spawn(async move { crate::profile_file::export(&profile, &path) }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(_) => this.report(vec![trf("Perfil \"{}\" exportado para {}", &[&name, &(shown.display())])], Vec::new(), cx),
                Err(e) => this.show_error(trf("Não foi possível exportar: {}", &[&e]), cx),
            });
        })
        .detach();
    }

    fn import_profile_file(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("Importar").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(root) = winsys::app_dir().map(|d| d.join("images")) else { return };
            let results = cx
                .background_executor()
                .spawn(async move { paths.iter().map(|p| (file_name(p), crate::profile_file::import(p, &root))).collect::<Vec<_>>() })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (mut ok, mut failed) = (Vec::new(), Vec::new());
                for (name, r) in results {
                    match r {
                        Ok(profile) => {
                            ok.push(trf("Perfil \"{}\" importado e ativado", &[&profile.name]));
                            this.send(Edit::ImportProfile { profile });
                        }
                        Err(e) => failed.push(format!("{name}: {e}")),
                    }
                }
                this.report(ok, failed, cx);
            });
        })
        .detach();
    }

    fn save_obs(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut settings = self.snap.library.obs.clone();
        settings.enabled = enabled;
        settings.host = self.obs_host.read(cx).text().trim().to_string();
        if settings.host.is_empty() {
            settings.host = "localhost".into();
        }
        let port = self.obs_port.read(cx).text().trim().to_string();
        settings.port = if port.is_empty() {
            4455
        } else {
            match port.parse::<u16>() {
                Ok(p) if p > 0 => p,
                _ => {
                    self.show_error(trf("A porta do OBS precisa ser um número entre 1 e 65535 (\"{}\" não é). O padrão é 4455.", &[&port]), cx);
                    return;
                }
            }
        };
        settings.password = self.obs_password.read(cx).text().to_string();
        self.snap.library.obs = settings.clone();
        self.send(Edit::SetObs(settings));
        cx.notify();
    }

    fn obs_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.snap.library.obs.enabled;
        let (color, status): (u32, String) = if !enabled {
            (MUTED, tr("Desligado").into())
        } else if self.obs.connected {
            (OK, trf("Conectado (obs-websocket {})", &[&self.obs.version]))
        } else {
            (ERROR, self.obs.error.clone().unwrap_or_else(|| tr("Conectando…").into()))
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(div().mt(px(7.)).size_2().flex_none().rounded_full().bg(rgb(color)))
                    .child(div().flex_1().min_w_0().text_sm().child(status)),
            )
            .child(field_row(tr("Endereço"), self.obs_host.clone()))
            .child(field_row(tr("Porta"), self.obs_port.clone()))
            .child(field_row(tr("Senha"), self.obs_password.clone()))
            .child(
                div().flex().justify_end().child(
                    div()
                        .id("obs-reveal")
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(TEXT)))
                        .child(crate::ui_icons::icon("eye").size_3p5().text_color(rgb(if self.obs_password_visible { ACCENT } else { MUTED })))
                        .child(if self.obs_password_visible { tr("Ocultar a senha") } else { tr("Mostrar a senha") })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.obs_password_visible = !this.obs_password_visible;
                            let masked = !this.obs_password_visible;
                            this.obs_password.update(cx, |i, cx| {
                                i.set_masked(masked);
                                cx.notify()
                            });
                            cx.notify()
                        })),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button("obs-connect", if enabled { tr("Salvar e reconectar") } else { tr("Conectar") }).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.save_obs(true, cx)),
                    ))
                    .when(enabled, |d| {
                        d.child(button("obs-off", tr("Desligar")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_obs(false, cx))))
                    }),
            )
            .child(hint(tr("No OBS: Ferramentas → Configurações do servidor WebSocket → ative e copie a senha. Ela fica salva só neste PC.")))
    }

    fn send_discord(&self, request: deckcore::DiscordRequest) {
        let _ = self.requests.send(Request::Discord { request });
    }

    fn save_discord(&mut self, cx: &mut Context<Self>) {
        let id = self.discord_client_id.read(cx).text().trim().to_string();
        let secret = self.discord_secret.read(cx).text().trim().to_string();
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            self.show_error(tr("Cole o Client ID do seu app do Discord (só números)"), cx);
            return;
        }
        if secret.is_empty() {
            self.show_error(tr("Cole o Client Secret do seu app do Discord"), cx);
            return;
        }
        self.send_discord(deckcore::DiscordRequest::SetCredentials { client_id: id, client_secret: secret });
        // The secret is kept by the core, encrypted; the field doesn't hold on to it.
        self.discord_secret.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    /// System → Discord: connection state, the app's credentials and how to get them.
    fn discord_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use deckcore::DiscordState as S;
        let d = &self.discord;
        let (color, status): (u32, String) = match d.state {
            S::NotConfigured => (MUTED, tr("Não configurado").into()),
            S::Closed => (WARN, tr("O Discord não está aberto").into()),
            S::Connecting => (WARN, tr("Conectando…").into()),
            S::NeedsAuthorization => (WARN, tr("Falta autorizar o Portfifine no Discord").into()),
            S::WaitingForApproval => (ACCENT, tr("Confirme no Discord: clique em Autorizar na janela que abriu").into()),
            S::Ready => {
                let who = d.user.clone().unwrap_or_default();
                let voice = if d.deaf {
                    tr("ensurdecido")
                } else if d.mute {
                    tr("microfone mutado")
                } else {
                    tr("microfone ligado")
                };
                (OK, if who.is_empty() { trf("Conectado · {}", &[&voice]) } else { trf("Conectado como {} · {}", &[&who, &voice]) })
            }
        };
        let configured = d.state != S::NotConfigured;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(div().mt(px(7.)).size_2().flex_none().rounded_full().bg(rgb(color)))
                    .child(div().flex_1().min_w_0().text_sm().child(status)),
            )
            .when_some(d.error.clone(), |c, e| c.child(div().text_xs().text_color(rgb(ERROR)).child(e)))
            .child(field_row(tr("Client ID"), self.discord_client_id.clone()))
            .child(field_row(
                if configured { tr("Client Secret (já salvo; cole outro só para trocar)") } else { tr("Client Secret") },
                self.discord_secret.clone(),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(button("discord-save", tr("Salvar e conectar")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_discord(cx))))
                    .when(d.state == S::NeedsAuthorization, |c| {
                        c.child(button("discord-authorize", tr("Autorizar no Discord")).on_click(cx.listener(|this, _: &ClickEvent, _, _| {
                            this.send_discord(deckcore::DiscordRequest::Authorize)
                        })))
                    })
                    .when(configured, |c| {
                        c.child(button("discord-forget", tr("Desconectar")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.send_discord(deckcore::DiscordRequest::Forget);
                            this.discord_client_id.update(cx, |i, cx| i.set_text("", cx));
                            cx.notify()
                        })))
                    }),
            )
            .child(hint(tr(
                "Como configurar (uma vez):\n1. Abra o portal de desenvolvedores do Discord e crie um aplicativo (o nome pode ser Portfifine).\n2. Em OAuth2, copie o Client ID e o Client Secret e adicione http://localhost em Redirects.\n3. Cole os dois aqui e clique em Salvar e conectar. O Discord abre uma janela pedindo para autorizar.\nFicam guardados criptografados neste PC.",
            )))
            .child(
                div().flex().child(
                    button("discord-portal", tr("Abrir o portal do Discord"))
                        .on_click(|_, _, cx| cx.open_url("https://discord.com/developers/applications")),
                ),
            )
    }

    fn device_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let serial = match &self.link {
            Link::Online(Some(s)) => s.clone(),
            _ => "—".into(),
        };
        let (dot, state) = match &self.link {
            Link::Online(_) if self.fifine_running => (WARN, tr("Conectado, mas o app da Fifine também está aberto")),
            Link::Online(_) => (OK, tr("Conectado")),
            Link::Searching => (WARN, tr("Procurando… confira o cabo USB")),
            Link::Fifine => (ERROR, tr("O app da Fifine está usando o deck")),
            Link::CoreLost => (ERROR, tr("Reiniciando o núcleo…")),
        };
        let fifine = matches!(self.link, Link::Fifine) || self.fifine_running;
        let mut col = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_sm().child(tr("fifine AmpliGame D6")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size_2().flex_none().rounded_full().bg(rgb(dot)))
                    .child(div().flex_1().min_w_0().text_sm().child(state))
                    .when(fifine, |d| {
                        d.child(button("sys-close-fifine", tr("Fechar a Fifine")).flex_none().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_fifine(cx))))
                    }),
            )
            .child(hint(trf("Número de série: {}", &[&serial])))
            .child(hint(trf("Firmware: {}", &[&(self.firmware.as_deref().unwrap_or("—"))])))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .pt_1()
                    .child(div().flex_1().min_w_0().child(hint(tr("Quando o app da Fifine abrir, perguntar se pode fechá-lo (os dois juntos fazem o deck piscar)."))))
                    .child(switch("fifine-prompt", tr("Avisar"), self.fifine_prompt).flex_none().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        let want = !this.fifine_prompt;
                        match winsys::set_fifine_prompt(want) {
                            Ok(()) => this.fifine_prompt = winsys::fifine_prompt_enabled(),
                            Err(e) => this.show_error(trf("Não foi possível salvar o aviso da Fifine: {}", &[&e]), cx),
                        }
                        cx.notify()
                    }))),
            );
        if self.devices.len() > 1 {
            let preferred = self.snap.library.device.clone();
            let mut list = div().flex().flex_wrap().gap_2();
            for (n, s) in self.devices.clone().into_iter().enumerate() {
                let active = preferred.as_deref() == Some(s.as_str()) || (preferred.is_none() && s == serial);
                list = list.child(chip(("dev", n), s.clone(), active).on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                    this.send(Edit::SetDevice(Some(s.clone())))
                })));
            }
            col = col.child(hint(tr("Vários decks conectados — escolha qual usar:"))).child(list);
        }
        col
    }

    /// Data folder, reset and backups.
    fn data_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(button("open-folder", tr("Abrir pasta de dados")).tooltip(tip(tr("%APPDATA%\\Portfifine: perfis, imagens, ícones, plugins e registros"))).on_click(
                        cx.listener(|_, _: &ClickEvent, _, _| {
                            if let Some(dir) = winsys::app_dir() {
                                let _ = std::process::Command::new("explorer").arg(dir).spawn();
                            }
                        }),
                    ))
                    .child(button("reset-all", tr("Restaurar padrão…")).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.confirm_reset(window, cx)))),
            )
            .when(!self.backups.is_empty(), |d| {
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, (path, stamp)) in self.backups.iter().take(5).enumerate() {
                    let path = path.clone();
                    let label = trf("Cópia de {}", &[&(ago(*stamp))]);
                    list = list.child(chip(("backup", n), label, false).tooltip(tip(tr("Voltar para esta cópia"))).on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| this.confirm_restore(path.clone(), window, cx),
                    )));
                }
                d.child(hint(tr("Cópias de segurança, criadas ao restaurar o padrão:"))).child(list)
            })
    }

    /// Backups made by "Restaurar padrão…", newest first.
    fn scan_backups() -> Vec<(std::path::PathBuf, u64)> {
        let Some(dir) = winsys::app_dir() else { return Vec::new() };
        let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
        let mut list: Vec<_> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let stamp = name.strip_prefix("library-backup-")?.strip_suffix(".json")?.parse::<u64>().ok()?;
                Some((e.path(), stamp))
            })
            .collect();
        list.sort_by(|a, b| b.1.cmp(&a.1));
        list
    }

    fn confirm_restore(&mut self, path: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            tr("Voltar para esta cópia de segurança?"),
            Some(tr("Os perfis, páginas e teclas de agora são trocados pelos da cópia. Antes disso, o estado atual também é salvo como cópia.")),
            &[tr("Restaurar cópia"), tr("Cancelar")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let text = match std::fs::read_to_string(&path) {
                    Ok(t) => t,
                    Err(e) => return this.show_error(trf("Não foi possível ler a cópia: {}", &[&e]), cx),
                };
                let library = match deckcore::Library::from_json(&text) {
                    Ok(l) => l,
                    Err(e) => return this.show_error(trf("A cópia está danificada: {}", &[&e]), cx),
                };
                if let Some(dir) = winsys::app_dir() {
                    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    let _ = std::fs::copy(dir.join("library.json"), dir.join(format!("library-backup-{stamp}.json")));
                }
                this.send(Edit::LoadLibrary { library: Box::new(library) });
                this.backups = Self::scan_backups();
                this.show_notice(tr("Cópia de segurança restaurada"), false, cx);
            });
        })
        .detach();
    }

    /// Asks first, then keeps a copy of the current library before resetting.
    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            tr("Restaurar o Portfifine para o padrão?"),
            Some(tr("Todos os perfis, páginas e teclas serão apagados. A conexão do OBS, a rotação e o deck escolhido são mantidos. Uma cópia de segurança é salva na pasta do app.")),
            &[tr("Restaurar"), tr("Cancelar")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let backup = winsys::app_dir().and_then(|dir| {
                    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
                    let to = dir.join(format!("library-backup-{stamp}.json"));
                    std::fs::copy(dir.join("library.json"), &to).ok().map(|_| to)
                });
                if let Some(to) = &backup {
                    this.push_log(trf("Cópia de segurança: {}", &[&(to.display())]));
                }
                this.send(Edit::ResetSettings);
                this.backups = Self::scan_backups();
                this.show_notice(
                    if backup.is_some() {
                        tr("Configurações restauradas. Para voltar, use a cópia de segurança em Sistema → Aparelho")
                    } else {
                        tr("Configurações restauradas")
                    },
                    false,
                    cx,
                );
            });
        })
        .detach();
    }

    fn rotation_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.snap.library.rotation;
        let mut list = seg_group();
        for (n, (deg, text)) in [(0u16, tr("Normal")), (90, "90° ↻"), (180, "180°"), (270, "90° ↺")].into_iter().enumerate() {
            list = list.child(
                seg(("rot", n), text, current == deg)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetRotation(deg)))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().child(list))
            .child(hint(tr("Para usar o deck de lado ou de cabeça para baixo; imagens e toques giram junto.")))
    }

    fn system_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.autostart;
        let brightness = self.snap.library.brightness;
        let mut sleep = seg_group();
        for (n, (minutes, text)) in SLEEP_OPTIONS.into_iter().enumerate() {
            sleep = sleep.child(
                seg(("sleep", n), tr(text), self.snap.library.sleep_minutes == minutes)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetSleep(minutes)))),
            );
        }
        let sleep = div().flex().child(sleep);
        let mut log = div().flex().flex_col().gap_1().text_xs().text_color(rgb(MUTED));
        if self.log.is_empty() {
            log = log.child(tr("Nenhum evento ainda"));
        }
        for line in &self.log {
            log = log.child(line.clone());
        }
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(section(
                tr("Brilho"),
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon_button("dim", "−").on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                        this.send(Edit::SetBrightness(brightness.saturating_sub(10)))
                    })))
                    .child({
                        // Ten clickable steps: click anywhere on the bar to set the level.
                        let mut bar = div().flex_1().flex().gap(px(3.)).h_5().items_center();
                        for step in 1..=10u8 {
                            let level = step * 10;
                            bar = bar.child(
                                div()
                                    .id(("bright-step", step as usize))
                                    .flex_1()
                                    .h_2()
                                    .rounded_sm()
                                    .bg(rgb(if brightness >= level { ACCENT } else { SURFACE_HI }))
                                    .cursor_pointer()
                                    .hover(|s| s.h_3())
                                    .tooltip(tip(format!("{level}%")))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetBrightness(level)))),
                            );
                        }
                        bar
                    })
                    .child(icon_button("bright", "+").on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                        this.send(Edit::SetBrightness((brightness + 10).min(100)))
                    })))
                    .child(div().w(px(40.)).text_sm().text_right().child(format!("{brightness}%"))),
            ))
            .child(section(tr("Idioma"), {
                let current = self.snap.library.language;
                let mut langs = seg_group();
                for (n, l) in deckcore::i18n::Language::ALL.into_iter().enumerate() {
                    langs = langs.child(seg(("lang", n), l.label(), current == l).on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetLanguage(l)))));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().flex().flex_wrap().child(langs))
                    .child(hint(tr("Automático segue o idioma do Windows. O menu do ícone da bandeja muda ao reabrir o Portfifine.")))
            }))
            .child(section(tr("Desligar a tela após"), sleep))
            .child(section(tr("Rotação do deck"), self.rotation_picker(cx)))
            .child(section(tr("Aparelho"), self.device_section(cx)))
            .child(section(tr("OBS Studio"), self.obs_settings(cx)))
            .child(section("Discord", self.discord_settings(cx)))
            .child(section(
                tr("Iniciar com o Windows"),
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(hint(tr("O deck funciona assim que o Windows liga. Também dá para mudar pelo menu do ícone da bandeja."))))
                    .child(switch("autostart", if on { tr("Ligado") } else { tr("Desligado") }, on).flex_none().on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            let result = winsys::sibling_exe(CORE_EXE)
                                .ok_or_else(|| tr("caminho do app desconhecido").to_string())
                                .and_then(|core| winsys::set_autostart(!on, &core));
                            match result {
                                Ok(()) => this.autostart = winsys::autostart_enabled(),
                                Err(e) => this.show_error(trf("Não foi possível mudar o início com o Windows: {}", &[&e]), cx),
                            }
                            cx.notify();
                        },
                    ))),
                    )
                    .when(on, |d| {
                        let show = self.autostart_editor;
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(div().flex_1().min_w_0().child(hint(if show {
                                    tr("Abre esta janela junto com o Windows.")
                                } else {
                                    tr("Começa minimizado, só com o ícone na bandeja.")
                                })))
                                .child(switch("autostart-editor", tr("Abrir o editor"), show).flex_none().on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        let result = winsys::sibling_exe(CORE_EXE)
                                            .ok_or_else(|| tr("caminho do app desconhecido").to_string())
                                            .and_then(|core| winsys::set_autostart_mode(true, &core, !show));
                                        match result {
                                            Ok(()) => this.autostart_editor = winsys::autostart_shows_editor(),
                                            Err(e) => this.show_error(trf("Não foi possível mudar o início com o Windows: {}", &[&e]), cx),
                                        }
                                        cx.notify();
                                    },
                                ))),
                        )
                    }),
            ))
            .child(hint(tr("Fechar esta janela não para o deck: ele continua funcionando pelo ícone da bandeja, usando pouca memória.")))
            .child(section(tr("Dados"), self.data_section(cx)))
            .child(section(
                tr("Sobre"),
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().text_sm().child(trf("Portfifine {}", &[&(env!("CARGO_PKG_VERSION"))])))
                    .child(button("open-logs", tr("Abrir registros")).flex_none().tooltip(tip(tr("Arquivos de registro para diagnosticar problemas"))).on_click(
                        cx.listener(|_, _: &ClickEvent, _, _| {
                            if let Some(dir) = winsys::app_dir() {
                                let _ = std::process::Command::new("explorer").arg(dir.join("logs")).spawn();
                            }
                        }),
                    )),
            ))
            .child(self.update_section(cx))
            .child(section(
                tr("Eventos"),
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(!self.log.is_empty(), |d| {
                        d.child(
                            div().flex().justify_end().child(
                                div()
                                    .id("log-clear")
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(rgb(TEXT)))
                                    .child(tr("Limpar"))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.log.clear();
                                        cx.notify()
                                    })),
                            ),
                        )
                    })
                    .child(log),
            ))
    }

    // ---------- inspector ----------

    fn inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = self.selected;
        let back = self.is_back_key(k);
        let slot = self.slot(k).cloned();
        let tap = slot.as_ref().and_then(|s| s.tap.clone());
        let hold = slot.as_ref().and_then(|s| s.hold.clone());
        let (icon, name) = if back {
            ("arrow-left", tr("Voltar").to_string())
        } else {
            match &tap {
                Some(b) => (catalog::behavior_icon(b), edit::summary(b)),
                None => ("keyboard", tr("Sem ação").to_string()),
            }
        };
        let mut subtitle = trf("Tecla {}", &[&(k + 1)]);
        if let Some(h) = &hold {
            subtitle.push_str(&trf(" · segurar: {}", &[&(edit::summary(h))]));
        }

        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .pt_3()
            .pb_2()
            .child(
                div()
                    .size_9()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .bg(rgb(SURFACE_HI))
                    .child(crate::ui_icons::icon(icon).size(px(18.)).text_color(rgb(if tap.is_some() || back { ACCENT } else { MUTED }))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(if tap.is_some() || back { TEXT } else { MUTED }))
                            .child(name),
                    )
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_xs().text_color(rgb(MUTED)).child(subtitle)),
            )
            .when(tap.is_some() && !back, |d| {
                d.child(button("test", tr("▶ Testar")).flex_none().tooltip(tip(tr("Executa a ação agora, como se a tecla fosse apertada"))).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::Trigger(k))),
                ))
            })
            .when(slot.is_some() && !back, |d| {
                d.child(button("clear-key", tr("Limpar tecla")).flex_none().tooltip(tip(tr("Tira ação, imagem e texto (Del). Ctrl+Z desfaz."))).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| this.delete_key(&DeleteKey, window, cx)),
                ))
            })
            .child(
                div()
                    .id("shortcuts")
                    .flex_none()
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(self.menu.is_some_and(|(m, _)| m == MenuKind::Help), |d| d.bg(rgb(SURFACE_HI)))
                    .hover(|s| s.bg(rgb(SURFACE_HI)))
                    .tooltip(tip(tr("Atalhos do teclado")))
                    .child(crate::ui_icons::icon("help").text_color(rgb(MUTED)))
                    .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                        this.menu = Some((MenuKind::Help, ev.position()));
                        cx.notify()
                    })),
            );

        let mut tabs = div().flex().items_center().gap_1().px_3().border_b_1().border_color(rgb(BORDER));
        for (n, (t, label, help)) in [
            (InspectorTab::Tap, tr("Configurar"), tr("As configurações da ação escolhida, ao apertar e ao segurar")),
            (InspectorTab::Appearance, tr("Visual"), tr("Texto, imagem e cor da tecla")),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                tab(("itab", n), label, self.inspector_tab == t)
                    .tooltip(tip(help))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.inspector_tab = t;
                        this.recording = None;
                        cx.notify()
                    })),
            );
        }

        let body: AnyElement = if back {
            hint(tr("Dentro de uma pasta, a tecla 1 é sempre \"Voltar\". Use as outras 14 teclas.")).into_any_element()
        } else {
            match self.inspector_tab {
                InspectorTab::Appearance => self.appearance_editor(cx).into_any_element(),
                InspectorTab::Tap => {
                    let tap_editor = self.behavior_editor(Gesture::Tap, window, cx).into_any_element();
                    let hold_part = self.hold_section(tap.is_some(), hold.is_some(), window, cx);
                    div().flex().flex_col().gap_4().child(tap_editor).children(hold_part).into_any_element()
                }
            }
        };

        panel()
            .w_full()
            .flex_1()
            .min_h(px(200.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .when(!back, |d| d.child(tabs))
            .child(div().id("inspector-scroll").flex_1().min_h_0().overflow_y_scroll().p_4().child(body))
    }

    /// The optional "Ao segurar" action, under the main one in the Ação tab: a single line
    /// until it is used, the full editor once it is.
    fn hold_section(&mut self, has_tap: bool, has_hold: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !has_tap && !has_hold {
            return None;
        }
        let divider = div().h(px(1.)).bg(rgb(BORDER));
        if !has_hold && !self.hold_open {
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(divider)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(label(tr("AO SEGURAR")))
                                    .child(hint(tr("Opcional: manter a tecla pressionada por meio segundo faz uma segunda ação."))),
                            )
                            .child(button("hold-add", tr("+ Ação ao segurar")).flex_none().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.hold_open = true;
                                this.store_open = false;
                                this.side_tab = SideTab::Actions;
                                cx.notify()
                            }))),
                    )
                    .into_any_element(),
            );
        }
        let editor = self.behavior_editor(Gesture::Hold, window, cx).into_any_element();
        let mut col = div().flex().flex_col().gap_3().child(divider).child(editor);
        if !has_hold {
            col = col.child(
                div().flex().justify_end().child(
                    div()
                        .id("hold-cancel")
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(TEXT)))
                        .child(tr("Cancelar"))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.hold_open = false;
                            cx.notify()
                        })),
                ),
            );
        }
        Some(col.into_any_element())
    }

    fn appearance_editor(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let slot = self.slot(self.selected).cloned().unwrap_or_default();
        let look = slot.appearance.clone();
        let title = self.field(Field::Title, cx);
        let row = |label: &'static str, content: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().w(px(70.)).flex_none().text_xs().text_color(rgb(MUTED)).child(label))
                .child(content)
        };

        let mut position = seg_group();
        for (n, (pos, text)) in [(None, tr("Auto")), (Some(TitlePos::Top), tr("Topo")), (Some(TitlePos::Middle), tr("Meio")), (Some(TitlePos::Bottom), tr("Base"))]
            .into_iter()
            .enumerate()
        {
            position = position.child(seg(("tpos", n), text, look.title_pos == pos).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.title_pos = pos, true, cx)),
            ));
        }
        let mut size = seg_group();
        for (n, (v, text)) in [(None, tr("Auto")), (Some(16u8), "P"), (Some(20), "M"), (Some(26), "G"), (Some(34), "GG"), (Some(44), "XG")]
            .into_iter()
            .enumerate()
        {
            let help = match v {
                None => tr("Tamanho da letra: o maior que cabe na tecla").to_string(),
                Some(px_) => trf("Tamanho da letra: {} px numa tecla de 128 px", &[&px_]),
            };
            size = size.child(seg(("tsize", n), text, look.title_size == v).tooltip(tip(help)).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.title_size = v, true, cx)),
            ));
        }
        let mut colors = div().flex().items_center().gap_1p5();
        for (n, (c, name)) in [
            (None, tr("Automática (contrasta com o fundo)")),
            (Some(0xffffffu32), tr("Branco")),
            (Some(0x111111), tr("Preto")),
            (Some(0xf2c14e), tr("Amarelo")),
            (Some(0xff5a5a), tr("Vermelho")),
            (Some(0x4ade80), tr("Verde")),
            (Some(0x5b8cff), tr("Azul")),
        ]
        .into_iter()
        .enumerate()
        {
            let active = look.title_color == c;
            colors = colors.child(
                div()
                    .id(("tcolor", n))
                    .tooltip(tip(name))
                    .size_6()
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(if active { ACCENT } else { BORDER }))
                    .bg(rgb(c.unwrap_or(0x2a2e36)))
                    .when(c.is_none(), |d| d.flex().items_center().justify_center().text_xs().text_color(rgb(MUTED)).child("A"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.title_color = c, true, cx))),
            );
        }
        let plain = look.title_plain;
        let outline = seg_group()
            .child(seg("toutline-on", tr("Com"), !plain).tooltip(tip(tr("Contorno escuro atrás do texto: fica legível sobre qualquer imagem"))).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.title_plain = false, true, cx)),
            ))
            .child(seg("toutline-off", tr("Sem"), plain).tooltip(tip(tr("Só a letra, sem contorno nem faixa escura"))).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.title_plain = true, true, cx)),
            ));
        let text_block = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(title)
            .child(row(tr("Posição"), position.into_any_element()))
            .child(row(tr("Tamanho"), size.into_any_element()))
            .child(row(tr("Cor"), colors.into_any_element()))
            .child(row(tr("Contorno"), outline.into_any_element()));

        // Image: a preview with its actions beside it.
        let preview = div()
            .size_16()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .overflow_hidden()
            .bg(rgb(look.color))
            .border_1()
            .border_color(rgb(BORDER))
            .map(|d| match &look.icon {
                Some(path) => d.child(gpui::img(std::path::PathBuf::from(path)).size_full().object_fit(gpui::ObjectFit::Contain)),
                None => d.child(crate::ui_icons::icon("image").size_5().text_color(rgb(MUTED))),
            });
        let caption = match &look.icon {
            Some(path) => file_name(std::path::Path::new(path)),
            None => tr("Sem imagem · PNG, JPG, GIF ou SVG").to_string(),
        };
        let has_icon = look.icon.is_some();
        let image_block = div()
            .flex()
            .items_center()
            .gap_3()
            .child(preview)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(button("image-gallery", tr("Galeria")).tooltip(tip(tr("Escolher entre os pacotes de ícones"))).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.open_icons(cx)),
                            ))
                            .child(button("image-pick", tr("Arquivo…")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_image(cx))))
                            .when(has_icon, |d| {
                                d.child(button("image-remove", tr("Tirar")).on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.icon = None, true, cx)),
                                ))
                            }),
                    )
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_xs().text_color(rgb(MUTED)).child(caption)),
            );

        let mut swatches = div().flex().flex_wrap().gap_1p5();
        for (n, &color) in KEY_COLORS.iter().enumerate() {
            swatches = swatches.child(
                div()
                    .id(("swatch", n))
                    .tooltip(tip(tr(KEY_COLOR_NAMES.get(n).copied().unwrap_or("Cor"))))
                    .size_6()
                    .rounded_md()
                    .bg(rgb(color))
                    .border_2()
                    .border_color(rgb(if color == look.color { 0xffffff } else { BORDER }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.color = color, true, cx))),
            );
        }

        div()
            .flex()
            .flex_wrap()
            .gap_8()
            .child(div().w(px(330.)).flex_none().child(section(tr("Texto"), text_block)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(240.))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(section(tr("Imagem"), image_block))
                    .child(section(tr("Cor de fundo"), swatches))
                    .child(hint(tr("GIFs animam no deck. Para uma imagem atrás de todas as teclas, use Editar página → Fundo da página."))),
            )
    }

    fn behavior_editor(&mut self, g: Gesture, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let slot = self.slot(self.selected).cloned().unwrap_or_default();
        let Some(behavior) = edit::behavior(&slot, g).cloned() else {
            let (heading, detail) = match g {
                Gesture::Tap => (
                    tr("Escolha uma ação na lista à direita"),
                    tr("Arraste a ação até a tecla, ou clique nela com esta tecla selecionada. As configurações dela aparecem aqui."),
                ),
                Gesture::Hold => (
                    tr("Escolha na lista à direita a ação ao segurar"),
                    tr("Clique numa ação da lista: ela roda quando você mantém esta tecla pressionada por meio segundo (ex.: tocar = Play/Pause, segurar = Próxima música)."),
                ),
            };
            let mut col = div().flex().flex_col().gap_3().child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(if g == Gesture::Hold { ACCENT } else { BORDER }))
                    .bg(rgb(SURFACE))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(heading))
                            .child(hint(detail)),
                    )
                    .child(crate::ui_icons::icon("arrow-right").size_5().flex_none().text_color(rgb(ACCENT))),
            );
            if g == Gesture::Tap && self.snap.library.profiles.len() == 1 && self.snap.view.iter().all(|k| k.is_none()) {
                col = col.child(hint(tr("Já usava o app da Fifine? Em Perfil → Importar da Fifine, suas teclas vêm prontas.")));
            }
            return col.into_any_element();
        };

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(label(match g {
                Gesture::Tap => tr("AO APERTAR"),
                Gesture::Hold => tr("AO SEGURAR (MEIO SEGUNDO)"),
            }))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .id(SharedString::from(format!("change-behavior-{g:?}")))
                            .text_xs()
                            .text_color(rgb(ACCENT))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(TEXT)))
                            .tooltip(tip(tr("Escolher outra ação na lista (Ctrl+F)")))
                            .child(tr("Trocar ação"))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.find_action(&FindAction, window, cx))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("remove-behavior-{g:?}")))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(ERROR)))
                            .child(tr("Tirar ação"))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if g == Gesture::Hold {
                                    this.hold_open = false;
                                }
                                this.set_behavior(g, None, cx)
                            })),
                    ),
            );

        let body: AnyElement = match &behavior {
            Behavior::Action { action } => self.action_editor(Field::Value(g), action, window, cx, move |a| Behavior::Action { action: a }),
            Behavior::Multi { steps, mode } => {
                let current = *mode;
                let mut modes = div().flex().flex_wrap().gap_2();
                for (n, m) in [MultiMode::Sequence, MultiMode::Random, MultiMode::Cycle, MultiMode::Carousel { seconds: 3 }]
                    .into_iter()
                    .enumerate()
                {
                    let active = std::mem::discriminant(&m) == std::mem::discriminant(&current);
                    modes = modes.child(chip(("mode", n), m.label(), active).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.restructure(
                            |s| {
                                if let Some(Behavior::Multi { mode, .. }) = edit::behavior_mut(s, g) {
                                    if std::mem::discriminant(mode) != std::mem::discriminant(&m) {
                                        *mode = m;
                                    }
                                }
                            },
                            cx,
                        )
                    })));
                }
                let explain = match current {
                    MultiMode::Sequence => tr("Executa todos os passos em ordem, com as esperas."),
                    MultiMode::Random => tr("Cada toque executa uma das ações, sorteada. Esperas são ignoradas."),
                    MultiMode::Cycle => tr("Cada toque executa a próxima ação; depois da última, volta à primeira. A tecla mostra a próxima."),
                    MultiMode::Carousel { .. } => tr("A tecla mostra uma ação por vez e troca sozinha; o toque executa a que aparece."),
                };
                let mut col = div().flex().flex_col().gap_3().child(modes).child(hint(explain));
                if let MultiMode::Carousel { .. } = current {
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(hint(tr("Trocar a cada")))
                            .child(div().w(px(70.)).child(self.field(Field::Seconds(g), cx)))
                            .child(hint("segundos")),
                    );
                }
                col.child(self.step_list(g, List::Multi, steps, window, cx)).into_any_element()
            }
            Behavior::Toggle { first, second, alt } => {
                let alt_title = self.field(Field::AltTitle, cx);
                let mut swatches = div().flex().flex_wrap().gap_2();
                for (n, &color) in KEY_COLORS.iter().enumerate() {
                    swatches = swatches.child(
                        div()
                            .id(("alt-swatch", n))
                            .size_6()
                            .rounded_md()
                            .bg(rgb(color))
                            .border_2()
                            .border_color(rgb(if color == alt.color { 0xffffff } else { BORDER }))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.change_key(
                                    |s| {
                                        if let Some(Behavior::Toggle { alt, .. }) = edit::behavior_mut(s, g) {
                                            alt.color = color;
                                        }
                                    },
                                    true,
                                    cx,
                                )
                            })),
                    );
                }
                div()
                    .flex()
                    .flex_wrap()
                    .gap_6()
                    .child(div().flex_1().min_w(px(240.)).child(section(tr("1º toque"), self.step_list(g, List::First, first, window, cx))))
                    .child(div().flex_1().min_w(px(240.)).child(section(tr("2º toque"), self.step_list(g, List::Second, second, window, cx))))
                    .when(g == Gesture::Tap, |d| {
                        d.child(
                            div()
                                .w(px(220.))
                                .child(section(
                                    tr("Aparência no 2º estado"),
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(alt_title)
                                        .child(swatches)
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .size_10()
                                                        .flex_none()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .rounded_md()
                                                        .overflow_hidden()
                                                        .bg(rgb(alt.color))
                                                        .map(|d| match &alt.icon {
                                                            Some(path) => d.child(gpui::img(std::path::PathBuf::from(path)).size_full().object_fit(gpui::ObjectFit::Contain)),
                                                            None => d.child(crate::ui_icons::icon("image").size_4().text_color(rgb(MUTED))),
                                                        }),
                                                )
                                                .child(button("alt-image", if alt.icon.is_some() { tr("Trocar imagem") } else { tr("Imagem…") }).on_click(
                                                    cx.listener(|this, _: &ClickEvent, _, cx| this.pick_alt_image(cx)),
                                                ))
                                                .when(alt.icon.is_some(), |d| {
                                                    d.child(button("alt-image-remove", tr("Tirar")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                                        this.change_key(
                                                            |s| {
                                                                if let Some(Behavior::Toggle { alt, .. }) = &mut s.tap {
                                                                    alt.icon = None;
                                                                }
                                                            },
                                                            true,
                                                            cx,
                                                        )
                                                    })))
                                                }),
                                        ),
                                )),
                        )
                    })
                    .into_any_element()
            }
            Behavior::Folder { .. } => {
                let k = self.selected;
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(button("open-folder", tr("Abrir pasta")).on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::OpenFolder(k)))))
                    .child(hint(tr("Clique duas vezes na tecla para entrar. Dentro, a tecla 1 vira Voltar.")))
                    .into_any_element()
            }
            Behavior::Navigate { nav } => {
                let pages = self.snap.library.profiles[self.snap.location.profile].pages.len();
                let current = self.profile_id();
                // Only "Ir para a página" and "Trocar perfil" have something to choose.
                let options: Vec<(Nav, String)> = match nav {
                    Nav::Page { .. } => (0..pages).map(|i| (Nav::Page { index: i }, trf("Página {}", &[&(i + 1)]))).collect(),
                    Nav::Profile { .. } => self
                        .snap
                        .library
                        .profiles
                        .iter()
                        .filter(|p| p.id != current)
                        .map(|p| (Nav::Profile { id: p.id.clone() }, p.name.clone()))
                        .collect(),
                    _ => Vec::new(),
                };
                if options.is_empty() && !matches!(nav, Nav::Profile { .. }) {
                    let about = catalog::describe(&behavior);
                    return div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(header)
                        .when_some(about, |d, a| d.child(div().text_sm().text_color(rgb(KEY_TEXT)).child(a)))
                        .child(hint(tr("Esta ação não tem nada para configurar. Para outra, escolha na lista à direita.")))
                        .into_any_element();
                }
                let caption = if matches!(nav, Nav::Profile { .. }) { tr("Leva para o perfil") } else { tr("Leva para a página") };
                let missing = matches!(nav, Nav::Profile { id } if self.snap.library.profile_index(id).is_none());
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, (target, text)) in options.into_iter().enumerate() {
                    let active = *nav == target;
                    list = list.child(chip(("nav", n), text, active).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let nav = target.clone();
                        this.set_behavior(g, Some(Behavior::Navigate { nav }), cx)
                    })));
                }
                let note = if missing {
                    Some(if self.snap.library.profiles.len() > 1 {
                        tr("Escolha para qual perfil esta tecla leva.")
                    } else {
                        tr("Crie outro perfil (o + no topo) para esta tecla levar até ele.")
                    })
                } else {
                    None
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when_some(note, |d, t| d.child(div().text_sm().text_color(rgb(WARN)).child(t)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(caption))
                    .child(list)
                    .into_any_element()
            }
        };
        div().flex().flex_col().gap_4().child(header).child(body).into_any_element()
    }

    /// Editor for a single action. `wrap` rebuilds the containing behaviour or step.
    fn action_editor(
        &mut self,
        field: Field,
        action: &Action,
        _window: &mut Window,
        cx: &mut Context<Self>,
        wrap: impl Fn(Action) -> Behavior + Clone + 'static,
    ) -> AnyElement {
        let g = match field {
            Field::Value(g) | Field::Step(g, ..) => g,
            _ => Gesture::Tap,
        };
        let set = move |this: &mut Self, a: Action, cx: &mut Context<Self>| {
            let b = wrap(a);
            this.set_behavior(g, Some(b), cx)
        };
        // Inside a multi-action the step's chips are the only way to pick the variant (there is no
        // list to drag from), so they stay. For the key's own action the list on the right
        // picks it: here we only show what can be set.
        let in_steps = matches!(field, Field::Step(..));
        let fixed = matches!(
            action,
            Action::Media { .. }
                | Action::Spotify { .. }
                | Action::Audio { command: AudioCommand::ToggleMute | AudioCommand::ToggleMic, .. }
                | Action::System { .. }
                | Action::StopSounds
                | Action::DeckSleep
        ) || matches!(action, Action::Mouse { action } if !matches!(action, MouseAction::MoveTo { .. }))
            || matches!(action, Action::Obs { command } if deckcore::ObsCommand::SIMPLE.contains(command));
        if fixed && !in_steps {
            let about = catalog::describe(&Behavior::Action { action: action.clone() });
            let obs_off = matches!(action, Action::Obs { .. }) && !self.obs.connected;
            let extra = match action {
                Action::Obs { .. } if obs_off && !self.snap.library.obs.enabled => Some(tr("O OBS ainda não está ligado ao Portfifine: ative em Sistema → OBS Studio.")),
                Action::Obs { .. } if obs_off => Some(tr("O OBS não está aberto agora; a tecla funciona assim que ele abrir.")),
                Action::Audio { .. } => Some(tr("Usa os dispositivos padrão do Windows. A tecla mostra o estado atual, mesmo se mudar por fora (Discord, teclado…).")),
                Action::DeckSleep => Some(tr("O próximo toque em qualquer tecla só acende o deck de novo.")),
                _ => None,
            };
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .when_some(about, |d, a| d.child(div().text_sm().text_color(rgb(KEY_TEXT)).child(a)))
                .when_some(extra, |d, e| d.child(hint(e)))
                .child(hint(tr("Esta ação não tem nada para configurar. Para outra, escolha na lista à direita.")))
                .into_any_element();
        }
        match action {
            Action::Hotkey { keys } => {
                let input = self.field(field, cx);
                let recording = self.recording == Some(field);
                let status = match parse_hotkey(keys) {
                    Ok(_) => div().text_xs().text_color(rgb(OK)).child(tr("Atalho válido")),
                    Err(e) => div().text_xs().text_color(rgb(if keys.is_empty() { MUTED } else { ERROR })).child(e),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().child(input))
                            .child(
                                chip(SharedString::from(format!("rec-{field:?}")), if recording { tr("● Aperte as teclas… (Esc cancela)") } else { tr("● Gravar") }, recording)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.start_recording(field, window, cx))),
                            ),
                    )
                    .child(status)
                    .into_any_element()
            }
            Action::Open { .. } => {
                let input = self.field(field, cx);
                let row = div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(input))
                    .child(button(SharedString::from(format!("browse-{field:?}")), tr("Procurar…")).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_open_target(field, cx)),
                    ));
                match field {
                    Field::Value(g) => div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(row)
                        .child(self.field(Field::Args(g), cx))
                        .child(hint(tr("Argumentos só valem para programas (.exe). Ex.: chrome.exe com --incognito abre uma janela anônima.")))
                        .into_any_element(),
                    _ => row.into_any_element(),
                }
            }
            Action::Text { text, enter } => {
                let (text, on) = (text.clone(), *enter);
                let set = set.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.field(field, cx))
                    .child(
                        div().flex().child(switch(SharedString::from(format!("text-enter-{field:?}")), tr("Apertar Enter no final"), on).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::Text { text: text.clone(), enter: !on }, cx)),
                        )),
                    )
                    .child(hint(tr("Digita na janela que estiver em foco. Com Enter, serve para mandar mensagens no chat, buscas e comandos.")))
                    .into_any_element()
            }
            Action::Media { key } => {
                let current = *key;
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, mk) in MediaKey::ALL.into_iter().enumerate() {
                    let set = set.clone();
                    list = list.child(
                        chip(SharedString::from(format!("media-{field:?}-{n}")), mk.label(), mk == current)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::Media { key: mk }, cx))),
                    );
                }
                list.into_any_element()
            }
            Action::Spotify { command } => {
                let current = *command;
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, sc) in SpotifyCommand::ALL.into_iter().enumerate() {
                    let set = set.clone();
                    list = list.child(
                        chip(SharedString::from(format!("spot-{field:?}-{n}")), sc.label(), sc == current)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::Spotify { command: sc }, cx))),
                    );
                }
                list.into_any_element()
            }
            Action::Audio { command, amount } => {
                let current = *command;
                let amount = *amount;
                // Step of Volume +/−, or the level of "Volume exato".
                let (title, options, default): (&str, &[u8], u8) = match current {
                    AudioCommand::VolumeUp | AudioCommand::VolumeDown => (tr("Quanto muda a cada toque"), &[2, 5, 10, 20], deckcore::action::VOLUME_STEP),
                    AudioCommand::SetVolume => (tr("Deixar o volume em"), &[0, 10, 25, 50, 75, 100], deckcore::action::VOLUME_LEVEL),
                    _ => ("", &[], 0),
                };
                let mut amounts = seg_group();
                for (n, v) in options.iter().copied().enumerate() {
                    let set = set.clone();
                    let active = amount.unwrap_or(default) == v;
                    amounts = amounts.child(seg(SharedString::from(format!("aamount-{field:?}-{n}")), format!("{v}%"), active).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::Audio { command: current, amount: Some(v) }, cx)),
                    ));
                }
                if !in_steps {
                    return div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_xs().text_color(rgb(MUTED)).child(title))
                        .child(div().flex().child(amounts))
                        .child(hint(tr("Usa a saída de som padrão do Windows. A tecla mostra o volume atual.")))
                        .into_any_element();
                }
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, ac) in AudioCommand::ALL.into_iter().enumerate() {
                    let set = set.clone();
                    list = list.child(
                        chip(SharedString::from(format!("audio-{field:?}-{n}")), ac.label(), ac == current)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::Audio { command: ac, amount: None }, cx))),
                    );
                }
                let list = div().flex().flex_col().gap_2().child(list).when(!options.is_empty(), |d| d.child(div().flex().child(amounts)));
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(list)
                    .child(hint(tr("Usa os dispositivos padrão do Windows. A tecla mostra o estado atual, mesmo se mudar por fora (Discord, teclado…).")))
                    .into_any_element()
            }
            Action::Sound { volume, .. } => {
                let current = *volume;
                let input = self.field(field, cx);
                let mut volumes = div().flex().gap_2();
                for (n, v) in [25u8, 50, 75, 100].into_iter().enumerate() {
                    volumes = volumes.child(chip(SharedString::from(format!("svol-{field:?}-{n}")), format!("{v}%"), v == current).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.change_key(
                                |s| {
                                    let set_vol = |a: &mut Action| {
                                        if let Action::Sound { volume, .. } = a {
                                            *volume = v;
                                        }
                                    };
                                    match (field, edit::behavior_mut(s, g)) {
                                        (Field::Value(_), Some(Behavior::Action { action })) => set_vol(action),
                                        (Field::Step(_, list, i), Some(b)) => {
                                            if let Some(Step::Run { action }) = edit::steps_mut(b, list).and_then(|st| st.get_mut(i)) {
                                                set_vol(action)
                                            }
                                        }
                                        _ => {}
                                    }
                                },
                                true,
                                cx,
                            )
                        }),
                    ));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().child(input))
                            .child(button(SharedString::from(format!("sbrowse-{field:?}")), tr("Procurar…")).on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_open_target(field, cx)),
                            )),
                    )
                    .child(div().flex().items_center().gap_2().child(hint(tr("Volume"))).child(volumes))
                    .child(hint(tr("WAV, MP3, OGG ou FLAC. Vários sons podem tocar juntos; use \"Parar sons\" para cortar.")))
                    .into_any_element()
            }
            Action::StopSounds => hint(tr("Para todos os sons iniciados por \"Tocar som\".")).into_any_element(),
            Action::Discord { command } => {
                use deckcore::DiscordCommand;
                let current = command.clone();
                let mut list = div().flex().flex_wrap().gap_2();
                let options = [
                    DiscordCommand::ToggleMute,
                    DiscordCommand::ToggleDeafen,
                    DiscordCommand::LeaveVoice,
                    DiscordCommand::JoinVoice { channel: String::new() },
                ];
                for (n, option) in options.into_iter().enumerate() {
                    let set = set.clone();
                    let active = std::mem::discriminant(&option) == std::mem::discriminant(&current);
                    // Switching to "join" keeps a channel typed before.
                    let next = match (&option, &current) {
                        (DiscordCommand::JoinVoice { .. }, DiscordCommand::JoinVoice { channel }) => DiscordCommand::JoinVoice { channel: channel.clone() },
                        _ => option.clone(),
                    };
                    list = list.child(
                        chip(SharedString::from(format!("discord-{field:?}-{n}")), option.label(), active)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::Discord { command: next.clone() }, cx))),
                    );
                }
                let mut col = div().flex().flex_col().gap_2().child(list);
                if let DiscordCommand::JoinVoice { channel } = &current {
                    let chosen = self.discord.channel(channel).map(|c| format!("{} · {}", c.name, c.server));
                    let open = self.menu.is_some_and(|(k, _)| k == MenuKind::DiscordChannels(field));
                    let has_list = !self.discord.channels.is_empty();
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id(SharedString::from(format!("discord-pick-{field:?}")))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .px_3()
                                    .py_1p5()
                                    .rounded_lg()
                                    .bg(rgb(SURFACE))
                                    .border_1()
                                    .border_color(rgb(if open { ACCENT } else { BORDER }))
                                    .text_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.border_color(rgb(ACCENT)))
                                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(match (&chosen, channel.is_empty()) {
                                        (Some(name), _) => name.clone(),
                                        (None, true) => tr("Escolher canal…").to_string(),
                                        (None, false) => trf("Canal {}", &[&channel]),
                                    }))
                                    .child(crate::ui_icons::icon("chevron-down").size_3p5().text_color(rgb(MUTED)))
                                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                        this.menu = Some((MenuKind::DiscordChannels(field), ev.position()));
                                        cx.notify()
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("discord-refresh-{field:?}")))
                                    .flex_none()
                                    .text_xs()
                                    .text_color(rgb(ACCENT))
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .child(tr("Atualizar lista"))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.send_discord(deckcore::DiscordRequest::RefreshChannels))),
                            ),
                    );
                    if !has_list {
                        // Without a list (not connected yet): the id can still be pasted.
                        col = col
                            .child(self.field(field, cx))
                            .child(hint(tr("No Discord: Configurações → Avançado → ative o Modo desenvolvedor. Depois, botão direito no canal de voz → Copiar ID do canal.")));
                    } else if self.discord.in_channel(channel) {
                        col = col.child(hint(tr("Você está neste canal agora: a tecla fica acesa.")));
                    }
                }
                if !self.discord.ready() {
                    col = col.child(hint(tr("O Discord ainda não está conectado: configure em Sistema → Discord.")));
                }
                col.into_any_element()
            }
            Action::Timer { seconds, sound } => {
                let (seconds, sound) = (*seconds, sound.clone());
                let pick = set.clone();
                let clear = set.clone();
                let sound_row = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(MUTED)).w(px(90.)).flex_none().child(tr("Som ao zerar")))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_xs()
                            .child(sound.as_deref().map(|p| file_name(std::path::Path::new(p))).unwrap_or_else(|| tr("Nenhum").into())),
                    )
                    .child(button(SharedString::from(format!("tsound-{field:?}")), if sound.is_some() { tr("Trocar…") } else { tr("Escolher…") }).on_click(
                        cx.listener(move |_, _: &ClickEvent, _, cx| {
                            let pick = pick.clone();
                            let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("Usar som").into()) });
                            cx.spawn(async move |this, cx| {
                                if let Ok(Ok(Some(paths))) = paths.await {
                                    if let Some(path) = paths.into_iter().next() {
                                        let path = path.to_string_lossy().into_owned();
                                        let _ = this.update(cx, |this, cx| pick(this, Action::Timer { seconds, sound: Some(path) }, cx));
                                    }
                                }
                            })
                            .detach();
                        }),
                    ))
                    .when(sound.is_some(), |d| {
                        d.child(button(SharedString::from(format!("tsound-x-{field:?}")), tr("Tirar")).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| clear(this, Action::Timer { seconds, sound: None }, cx)),
                        ))
                    });
                div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().w(px(140.)).child(self.field(field, cx)))
                .child(sound_row)
                .child(hint(tr("Tempo em minutos:segundos (5:00) ou horas (1:30:00). Tocar inicia e pausa; depois de zerar, tocar reinicia. A tecla mostra o tempo restante.")))
                .into_any_element()
            }
            Action::DeckSleep => hint(tr("Apaga a tela de todas as teclas. O próximo toque em qualquer tecla só acende o deck de novo.")).into_any_element(),
            Action::CloseApp { .. } => {
                let input = self.field(field, cx);
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().child(input))
                            .child(button(SharedString::from(format!("close-browse-{field:?}")), tr("Procurar…")).on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_open_target(field, cx)),
                            )),
                    )
                    .child(hint(tr("O nome do programa, como aparece no Gerenciador de Tarefas → Detalhes (ex.: chrome.exe). Ele recebe o pedido de fechar, como no X da janela, e pode perguntar se quer salvar.")))
                    .into_any_element()
            }
            Action::System { command } => {
                let current = *command;
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, sc) in SystemCommand::ALL.into_iter().enumerate() {
                    let set = set.clone();
                    list = list.child(
                        chip(SharedString::from(format!("sys-{field:?}-{n}")), sc.label(), sc == current)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::System { command: sc }, cx))),
                    );
                }
                list.into_any_element()
            }
            Action::Mouse { action: current } => {
                let current = *current;
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, ma) in MouseAction::PRESETS.into_iter().enumerate() {
                    let set = set.clone();
                    list = list.child(
                        chip(SharedString::from(format!("mouse-{field:?}-{n}")), ma.label(), ma.same_kind(current))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::Mouse { action: ma }, cx))),
                    );
                }
                let mut col = div().flex().flex_col().gap_2().when(in_steps, |d| d.child(list));
                if let MouseAction::MoveTo { .. } = current {
                    col = col
                        .child(self.field(field, cx))
                        .child(hint(tr("Posição em pixels a partir do canto superior esquerdo da tela principal.")));
                }
                col.into_any_element()
            }
            Action::Obs { command } => self.obs_editor(field, command, set.clone(), cx),
            Action::Plugin { plugin, action, context, settings } => {
                let info = self.plugins.iter().find(|p| p.uuid == *plugin);
                let act = info.and_then(|p| p.actions.iter().find(|a| a.uuid == *action));
                let name = act.map(|a| a.name.clone()).unwrap_or_else(|| action.clone());
                let plugin_name = info.map(|p| p.name.clone()).unwrap_or_else(|| plugin.clone());
                let status = info.map(|p| p.status.clone()).unwrap_or_else(|| tr("Plugin não instalado").into());
                let running = status == "Rodando";
                let has_page = act.and_then(|a| a.inspector.clone()).is_some();
                let (p, a, c, s) = (plugin.clone(), action.clone(), context.clone(), settings.clone());
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_sm().child(format!("{plugin_name} → {name}")))
                    .child(div().text_xs().text_color(rgb(if running { OK } else { ERROR })).child(deckcore::i18n::tr_dyn(&status)));
                if let Some(tip) = act.map(|a| a.tooltip.clone()).filter(|t| !t.is_empty()) {
                    col = col.child(hint(tip));
                }
                if has_page {
                    col = col.child(
                        button(SharedString::from(format!("pi-{field:?}")), tr("Configurar…"))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_inspector(p.clone(), a.clone(), c.clone(), s.clone(), cx))),
                    );
                } else {
                    col = col.child(hint(tr("Este plugin não tem página de configuração.")));
                }
                col.into_any_element()
            }
            Action::Brightness { change, level } => {
                let (change, level) = (*change, *level);
                // Mode: up / down / exact level, then its value.
                let mut modes = seg_group();
                for (n, (text, is_active, next)) in [
                    (tr("Aumentar"), level.is_none() && change >= 0, Action::Brightness { change: change.abs().max(5), level: None }),
                    (tr("Diminuir"), level.is_none() && change < 0, Action::Brightness { change: -change.abs().max(5), level: None }),
                    (tr("Valor exato"), level.is_some(), Action::Brightness { change: 0, level: Some(level.unwrap_or(50)) }),
                ]
                .into_iter()
                .enumerate()
                {
                    let set = set.clone();
                    modes = modes.child(seg(SharedString::from(format!("bmode-{field:?}-{n}")), text, is_active).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| set(this, next.clone(), cx)),
                    ));
                }
                let mut values = seg_group();
                let (caption, list): (&str, Vec<(u8, Action)>) = match level {
                    Some(_) => (tr("Deixar o brilho em"), [10u8, 25, 50, 75, 100].into_iter().map(|v| (v, Action::Brightness { change: 0, level: Some(v) })).collect()),
                    None => (
                        tr("Quanto muda a cada toque"),
                        [5u8, 10, 20, 25]
                            .into_iter()
                            .map(|v| (v, Action::Brightness { change: if change < 0 { -(v as i8) } else { v as i8 }, level: None }))
                            .collect(),
                    ),
                };
                for (n, (v, next)) in list.into_iter().enumerate() {
                    let set = set.clone();
                    let active = match level {
                        Some(l) => l == v,
                        None => change.unsigned_abs() == v,
                    };
                    values = values.child(seg(SharedString::from(format!("bval-{field:?}-{n}")), format!("{v}%"), active).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| set(this, next.clone(), cx)),
                    ));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().flex().child(modes))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(caption))
                    .child(div().flex().child(values))
                    .into_any_element()
            }
        }
    }

    /// Editor for OBS actions: picks scenes, sources and audio inputs from the live OBS.
    fn obs_editor(
        &mut self,
        field: Field,
        command: &deckcore::ObsCommand,
        set: impl Fn(&mut Self, Action, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use deckcore::ObsCommand as C;
        let connected = self.obs.connected;
        let offline_hint = || {
            hint(if self.snap.library.obs.enabled {
                tr("O OBS não está conectado: abra o OBS para escolher da lista (ou digite o nome).")
            } else {
                tr("Conecte o OBS na aba Sistema para escolher da lista.")
            })
        };
        let id = |name: &str, n: usize| SharedString::from(format!("obs-{name}-{field:?}-{n}"));
        match command {
            C::SetScene { scene } => {
                let current = scene.clone();
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, name) in self.obs.scenes.clone().into_iter().enumerate() {
                    let set = set.clone();
                    let active = name == current;
                    list = list.child(chip(id("scene", n), name.clone(), active).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        set(this, Action::Obs { command: C::SetScene { scene: name.clone() } }, cx)
                    })));
                }
                let mut col = div().flex().flex_col().gap_2();
                if connected { col = col.child(list) } else { col = col.child(offline_hint()) }
                col.child(self.field(field, cx)).into_any_element()
            }
            C::ToggleSource { scene, source } => {
                if !connected {
                    return div().flex().flex_col().gap_2().child(offline_hint()).child(hint(trf("Atual: {} / {}", &[&scene, &source]))).into_any_element();
                }
                let (cur_scene, cur_source) = (scene.clone(), source.clone());
                let mut scenes = div().flex().flex_wrap().gap_2();
                for (n, name) in self.obs.scenes.clone().into_iter().enumerate() {
                    let set = set.clone();
                    scenes = scenes.child(chip(id("sscene", n), name.clone(), name == cur_scene).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| set(this, Action::Obs { command: C::ToggleSource { scene: name.clone(), source: String::new() } }, cx),
                    )));
                }
                let mut sources = div().flex().flex_wrap().gap_2();
                let items: Vec<_> = self.obs.items.iter().filter(|i| i.scene == cur_scene).cloned().collect();
                for (n, item) in items.into_iter().enumerate() {
                    let set = set.clone();
                    let label = format!("{}{}", item.source, if item.enabled { "" } else { tr(" (oculta)") });
                    sources = sources.child(chip(id("source", n), label, item.source == cur_source).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            set(this, Action::Obs { command: C::ToggleSource { scene: item.scene.clone(), source: item.source.clone() } }, cx)
                        },
                    )));
                }
                let mut col = div().flex().flex_col().gap_2().child(hint(tr("Cena"))).child(scenes);
                if !cur_scene.is_empty() {
                    col = col.child(hint(tr("Fonte"))).child(sources);
                }
                col.into_any_element()
            }
            C::ToggleMute { input } => {
                let current = input.clone();
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, inp) in self.obs.inputs.clone().into_iter().enumerate() {
                    let set = set.clone();
                    let label = format!("{}{}", inp.name, if inp.muted { tr(" (mudo)") } else { "" });
                    list = list.child(chip(id("input", n), label, inp.name == current).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        set(this, Action::Obs { command: C::ToggleMute { input: inp.name.clone() } }, cx)
                    })));
                }
                let mut col = div().flex().flex_col().gap_2();
                if connected { col = col.child(list) } else { col = col.child(offline_hint()) }
                col.child(self.field(field, cx)).into_any_element()
            }
            simple => {
                let current = simple.clone();
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, c) in C::SIMPLE.into_iter().enumerate() {
                    let set = set.clone();
                    let active = c == current;
                    list = list.child(chip(id("cmd", n), c.label(), active).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        set(this, Action::Obs { command: c.clone() }, cx)
                    })));
                }
                let mut col = div().flex().flex_col().gap_2().child(list);
                if !connected {
                    col = col.child(offline_hint());
                }
                col.into_any_element()
            }
        }
    }

    fn step_list(&mut self, g: Gesture, list: List, steps: &[Step], window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut col = div().flex().flex_col().gap_2();
        if steps.is_empty() {
            col = col.child(hint(tr("Nenhum passo ainda. Adicione abaixo.")));
        }
        let count = steps.len();
        for (i, step) in steps.iter().enumerate() {
            let field = Field::Step(g, list, i);
            let editor: AnyElement = match step {
                Step::Wait { .. } => div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(90.)).child(self.field(field, cx)))
                    .child(hint("ms"))
                    .into_any_element(),
                Step::Run { action } => {
                    // Changing a chip inside a step rewrites just that step.
                    let wrap = {
                        let slot = self.slot(self.selected).cloned().unwrap_or_default();
                        let base = edit::behavior(&slot, g).cloned();
                        move |a: Action| {
                            let mut b = base.clone().unwrap_or(Behavior::Multi { steps: Vec::new(), mode: Default::default() });
                            if let Some(s) = edit::steps_mut(&mut b, list).and_then(|s| s.get_mut(i)) {
                                *s = Step::Run { action: a };
                            }
                            b
                        }
                    };
                    self.action_editor(field, action, window, cx, wrap)
                }
            };
            let id = |name: &str| SharedString::from(format!("{name}-{g:?}-{list:?}-{i}"));
            col = col.child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .p_2()
                    .rounded_lg()
                    .bg(rgb(SURFACE))
                    .child(div().w(px(22.)).pt_1().text_xs().text_color(rgb(MUTED)).child(format!("{}.", i + 1)))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(rgb(MUTED)).child(edit::step_summary(step)))
                            .child(editor),
                    )
                    .child(
                        div()
                            .flex()
                            .when(i > 0, |d| {
                                d.child(icon_button(id("up"), "↑").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.edit_steps(g, list, |s| s.swap(i, i - 1), cx)
                                })))
                            })
                            .when(i + 1 < count, |d| {
                                d.child(icon_button(id("down"), "↓").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.edit_steps(g, list, |s| s.swap(i, i + 1), cx)
                                })))
                            })
                            .child(icon_button(id("del"), "✕").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.edit_steps(g, list, |s| {
                                    s.remove(i);
                                }, cx)
                            }))),
                    ),
            );
        }
        let mut add = div().flex().flex_wrap().gap_2().pt_1();
        for (n, (text, template)) in catalog::step_templates().into_iter().enumerate() {
            add = add.child(
                chip(SharedString::from(format!("add-{g:?}-{list:?}-{n}")), trf("+ {}", &[&text]), false).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        let t = template.clone();
                        this.edit_steps(g, list, |s| s.push(t), cx)
                    },
                )),
            );
        }
        col.child(add)
    }
}

impl Render for DeckStudio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.header(window.is_maximized(), cx);
        let store_screen = self.store_open.then(|| self.store_screen(cx));
        let breadcrumb = self.breadcrumb(cx);
        let deck = self.deck(cx);
        let dots = self.page_dots(cx);
        let inspector = self.inspector(window, cx);
        let side = self.side_panel(cx);
        let notice = self.notice_bar(cx);
        let menu = self.menu_overlay(cx);
        // The notice sits over whichever screen is showing.
        let (store_notice, notice) = if self.store_open { (notice, None) } else { (None, notice) };
        // The title bar sits outside the focusable area: a focusable ancestor swallows the
        // mouse-down (to move focus), and then Windows never gets it to drag the window.
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::copy_key))
            .on_action(cx.listener(Self::paste_key))
            .on_action(cx.listener(Self::delete_key))
            .on_action(cx.listener(Self::undo_edit))
            .on_action(cx.listener(|this, _: &TabActions, _, cx| this.switch_tab(SideTab::Actions, "ctrl+1", cx)))
            .on_action(cx.listener(|this, _: &TabIcons, _, cx| this.switch_tab(SideTab::Icons, "ctrl+2", cx)))
            .on_action(cx.listener(|this, _: &TabPlugins, _, cx| this.switch_tab(SideTab::Plugins, "ctrl+3", cx)))
            .on_action(cx.listener(|this, _: &TabProfile, _, cx| this.switch_tab(SideTab::Profile, "ctrl+4", cx)))
            .on_action(cx.listener(|this, _: &TabSystem, _, cx| this.switch_tab(SideTab::System, "ctrl+5", cx)))
            .on_action(cx.listener(Self::find_action))
            .on_key_down(cx.listener(Self::on_key_down))
            .children(menu)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_4()
                    .p_4()
                    .when_some(store_screen, |d, screen| {
                        d.child(div().relative().flex_1().min_w_0().min_h_0().flex().child(screen).children(store_notice))
                    })
                    .when(!self.store_open, |d| d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                // Only as tall as the deck: the inspector below gets all the extra height.
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_3()
                                    .py_3()
                                    .relative()
                                    .rounded_2xl()
                                    .bg(rgb(CANVAS))
                                    .child(breadcrumb)
                                    .child(deck)
                                    .child(dots)
                                    .when_some(notice, |d, n| d.child(n)),
                            )
                            .child(inspector),
                    ))
                    .child(side),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family("Segoe UI")
            .child(header)
            .child(body)
    }
}

/// A small label over a full-width text field (a field beside other things gets squeezed).
fn field_row(label: &'static str, input: Entity<TextInput>) -> gpui::Div {
    div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(label)).child(input)
}

/// Files the deck can show on a key or as a page background.
fn is_image(p: &std::path::Path) -> bool {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "gif" | "svg"))
}

/// "agora", "há 5 min", "há 3 h", "há 2 dias" for a Unix time.
fn ago(stamp: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(stamp);
    let s = now.saturating_sub(stamp);
    match s {
        0..=59 => "agora".into(),
        60..=3599 => trf("há {} min", &[&(s / 60)]),
        3600..=86_399 => trf("há {} h", &[&(s / 3600)]),
        86_400..=172_799 => "ontem".into(),
        _ => trf("há {} dias", &[&(s / 86_400)]),
    }
}

/// File name for messages ("perfil.portfifine").
fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// "1 tecla configurada" / "3 teclas configuradas".
fn teclas(n: usize) -> String {
    if n == 1 { tr("1 tecla configurada").into() } else { trf("{} teclas configuradas", &[&n]) }
}

const KEY_COLOR_NAMES: [&str; 10] = ["Grafite", "Preto", "Vermelho", "Laranja", "Amarelo", "Verde", "Azul-petróleo", "Azul", "Roxo", "Rosa"];


/// "Loja" button (opens the store screen).
fn store_button(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1p5()
        .px_3()
        .py_1p5()
        .rounded_lg()
        .text_sm()
        .bg(rgb(ACCENT_BG))
        .border_1()
        .border_color(rgb(ACCENT))
        .text_color(rgb(0xffffff))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SURFACE_HI)))
        .child(tr("Loja"))
}

/// Contents of the "?" popup: every keyboard shortcut of the editor.
fn shortcuts_help() -> gpui::Div {
    let groups: [(&str, &[(&str, &str)]); 3] = [
        (
            tr("Deck"),
            &[
                ("← ↑ → ↓", tr("Escolher a tecla")),
                ("Enter", tr("Abrir a pasta")),
                ("Esc", tr("Sair da pasta")),
                (tr("PgUp / PgDn"), tr("Página anterior / próxima")),
                (tr("Clique direito"), tr("Menu da tecla")),
            ],
        ),
        (
            tr("Editar"),
            &[
                (tr("Ctrl+C / Ctrl+V"), tr("Copiar e colar a tecla")),
                ("Del", tr("Limpar a tecla")),
                ("Ctrl+Z", tr("Desfazer")),
                (tr("Arrastar"), tr("Mover ou trocar teclas")),
            ],
        ),
        (tr("Painel"), &[("Ctrl+F", tr("Buscar uma ação")), (tr("Ctrl+1 … Ctrl+5"), tr("Ações, Ícones, Plugins, Perfil, Sistema"))]),
    ];
    let mut col = div().flex().flex_col().gap_3().p_2().child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Atalhos do teclado")));
    for (title, rows) in groups {
        let mut list = div().flex().flex_col().gap_1p5();
        for (keys, what) in rows {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(130.))
                            .flex_none()
                            .child(div().px_1p5().py_0p5().rounded_md().bg(rgb(BG)).border_1().border_color(rgb(BORDER)).text_xs().child(*keys)),
                    )
                    .child(div().text_xs().text_color(rgb(KEY_TEXT)).child(*what)),
            );
        }
        col = col.child(div().flex().flex_col().gap_2().child(label(title.to_uppercase())).child(list));
    }
    col
}
