//! The editor window: deck canvas, action library and key inspector.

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
use crate::text_input::{TextChanged, TextInput};
use crate::theme::*;

#[path = "store_view.rs"]
mod store_view;

actions!(studio, [CopyKey, PasteKey, DeleteKey, UndoEdit]);

const CONTEXT: &str = "DeckStudio";
const CORE_EXE: &str = "portfifine.exe";
const MAX_LOG: usize = 10;
const MAX_UNDO: usize = 50;
const MAX_ICONS_SHOWN: usize = 120;
const SLEEP_OPTIONS: [(u32, &str); 5] = [(0, "Nunca"), (1, "1 min"), (5, "5 min"), (10, "10 min"), (30, "30 min")];

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-c", CopyKey, Some(CONTEXT)),
        KeyBinding::new("ctrl-v", PasteKey, Some(CONTEXT)),
        KeyBinding::new("delete", DeleteKey, Some(CONTEXT)),
        KeyBinding::new("ctrl-z", UndoEdit, Some(CONTEXT)),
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
    Hold,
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

/// Short message under the deck, optionally with "Desfazer".
struct Notice {
    text: SharedString,
    undo: bool,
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
    /// Installed plugins (from the core) and the port their settings pages connect to.
    plugins: Vec<deckcore::PluginInfo>,
    plugin_port: u16,
    /// The open settings window, if any.
    inspector: Option<std::process::Child>,
    obs_host: Entity<TextInput>,
    obs_port: Entity<TextInput>,
    obs_password: Entity<TextInput>,
    obs_password_visible: bool,
    autostart: bool,
    log: VecDeque<SharedString>,
    focus: FocusHandle,
    side_tab: SideTab,
    inspector_tab: InspectorTab,
    search: Entity<TextInput>,
    icon_search: Entity<TextInput>,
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
    undo: Vec<Undo>,
    notice: Option<Notice>,
    notice_gen: u64,
    /// The store screen (created the first time it is opened).
    store: Option<store_view::StoreState>,
    store_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for DeckStudio {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DeckStudio {
    pub fn new(snap: Snapshot, requests: Sender<Request>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Buscar ação…", cx));
        let icon_search = cx.new(|cx| TextInput::new("Buscar ícone (nome ou etiqueta)…", cx));
        let profile_name_input = cx.new(|cx| TextInput::new("Nome do perfil", cx));
        let apps_input = cx.new(|cx| TextInput::new("obs64.exe, chrome.exe", cx));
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
            let mut i = TextInput::new("Senha do servidor WebSocket", cx);
            i.set_masked(true);
            i.set_text(obs_cfg.password.clone(), cx);
            i
        });
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, _: &TextChanged, cx| cx.notify()),
            cx.subscribe(&icon_search, |_, _, _: &TextChanged, cx| cx.notify()),
            cx.subscribe(&profile_name_input, |this, input, _: &TextChanged, cx| {
                let name = input.read(cx).text().to_string();
                this.send(Edit::RenameProfile { id: this.profile_id(), name });
            }),
            cx.subscribe(&apps_input, |this, input, _: &TextChanged, cx| {
                let apps = input.read(cx).text().split(',').map(str::to_string).collect();
                this.send(Edit::SetProfileApps { id: this.profile_id(), apps });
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
            plugins: Vec::new(),
            plugin_port: 0,
            inspector: None,
            obs_host,
            obs_port,
            obs_password,
            obs_password_visible: false,
            autostart: winsys::autostart_enabled(),
            log: VecDeque::new(),
            focus: cx.focus_handle(),
            side_tab: SideTab::Actions,
            inspector_tab: InspectorTab::Tap,
            search,
            icon_search,
            packs: None,
            pack_filter: None,
            importing: false,
            profile_name_input,
            apps_input,
            fields: HashMap::new(),
            field_subscriptions: Vec::new(),
            recording: None,
            clipboard: None,
            undo: Vec::new(),
            notice: None,
            notice_gen: 0,
            store: None,
            store_open: false,
            _subscriptions: subscriptions,
        };
        view.sync_profile_inputs(cx);
        let first = if view.snap.in_folder { 1 } else { 0 };
        view.select(first, cx);
        view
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
                let moved = snapshot.location != self.snap.location;
                let profile_changed = snapshot.location.profile != self.snap.location.profile
                    || snapshot.library.profiles.len() != self.snap.library.profiles.len();
                self.snap = *snapshot;
                if profile_changed {
                    self.sync_profile_inputs(cx);
                }
                if moved {
                    let sel = if self.snap.in_folder && self.selected == 0 { 1 } else { self.selected };
                    self.select(sel, cx);
                }
            }
            Event::Connected { serial, devices } => {
                self.push_log("Deck conectado");
                self.link = Link::Online(serial);
                self.devices = devices;
            }
            Event::Disconnected { fifine: true } => {
                if !matches!(self.link, Link::Fifine) {
                    self.push_log("O fifine Control Deck está usando o deck");
                }
                self.link = Link::Fifine;
            }
            Event::Disconnected { fifine: false } => {
                self.push_log("Deck desconectado");
                self.link = Link::Searching;
            }
            Event::Key { index, down } => {
                if let Some(h) = self.held.get_mut(index) {
                    *h = down;
                }
                if down {
                    self.push_log(format!("Tecla {} pressionada", index + 1));
                }
            }
            Event::Plugins { plugins, port } => {
                self.plugins = plugins;
                self.plugin_port = port;
            }
            Event::Obs { status } => {
                if status.connected && !self.obs.connected {
                    self.push_log(format!("OBS conectado (websocket {})", status.version));
                }
                self.obs = status;
            }
            Event::Fifine { running } => {
                if running && !self.fifine_running {
                    self.push_log("⚠ O fifine Control Deck está aberto e também controla o deck");
                }
                self.fifine_running = running;
            }
            Event::Log { message } => self.push_log(format!("⚠ {message}")),
            Event::Focus => window.activate_window(),
            Event::Shutdown => cx.quit(),
        }
        cx.notify();
    }

    /// The core died: show it while the editor restarts it.
    pub fn core_lost(&mut self, cx: &mut Context<Self>) {
        self.link = Link::CoreLost;
        self.push_log("⚠ O núcleo parou; reiniciando…");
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
        self.push_log("Núcleo reiniciado");
        cx.notify();
    }

    fn close_fifine(&mut self, cx: &mut Context<Self>) {
        let closed = winsys::process::terminate(winsys::process::FIFINE_EXE);
        winsys::log::info(format!("closed {closed} fifine Control Deck process(es) at the user's request"));
        self.push_log(if closed > 0 { "fifine Control Deck fechado; conectando ao deck…" } else { "O fifine Control Deck já estava fechado" });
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

    fn sync_profile_inputs(&mut self, cx: &mut Context<Self>) {
        let p = &self.snap.library.profiles[self.snap.location.profile];
        let (name, apps) = (p.name.clone(), p.apps.join(", "));
        self.profile_name_input.update(cx, |i, cx| i.set_text(name, cx));
        self.apps_input.update(cx, |i, cx| i.set_text(apps, cx));
    }

    fn select(&mut self, k: usize, cx: &mut Context<Self>) {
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

    fn drop_behavior(&mut self, k: usize, behavior: Behavior, cx: &mut Context<Self>) {
        if self.is_back_key(k) {
            return;
        }
        let mut slot = self.slot(k).cloned().unwrap_or_default();
        let mut behavior = behavior;
        self.plugin_defaults(&mut behavior, &mut slot);
        slot.tap = Some(behavior);
        self.set_keys(vec![(k, Some(slot))], true, cx);
        self.select(k, cx);
        self.inspector_tab = InspectorTab::Tap;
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
            self.push_log(format!("Tecla {} copiada", self.selected + 1));
            cx.notify();
        }
    }

    fn paste_key(&mut self, _: &PasteKey, _: &mut Window, cx: &mut Context<Self>) {
        if self.record_instead("ctrl+v", cx) {
            return;
        }
        if let Some(slot) = self.clipboard.clone() {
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
                self.show_notice("Alteração desfeita", false, cx);
            }
            Undo::Page { profile, index, page } => {
                self.send(Edit::RestorePage { profile, index, page });
                self.show_notice(format!("Página {} restaurada", index + 1), false, cx);
            }
            Undo::Profile { index, profile } => {
                let name = profile.name.clone();
                self.send(Edit::RestoreProfile { index, profile });
                self.show_notice(format!("Perfil \"{name}\" restaurado"), false, cx);
            }
        }
    }

    /// Shows a message under the deck for a few seconds.
    fn show_notice(&mut self, text: impl Into<SharedString>, undo: bool, cx: &mut Context<Self>) {
        self.notice_gen += 1;
        let generation = self.notice_gen;
        self.notice = Some(Notice { text: text.into(), undo });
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
            &format!("Remover a página {}?", index + 1),
            Some(&format!("{} nesta página {}. Você pode desfazer com Ctrl+Z.", teclas(used), if used == 1 { "será apagada" } else { "serão apagadas" })),
            &["Remover página", "Cancelar"],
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
        self.show_notice(format!("Página {} removida", index + 1), true, cx);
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
            if pages == 1 { "página" } else { "páginas" },
            teclas(used)
        );
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &format!("Remover o perfil \"{}\"?", profile.name),
            Some(&detail),
            &["Remover perfil", "Cancelar"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| {
                    let name = profile.name.clone();
                    this.push_undo(Undo::Profile { index, profile });
                    this.send(Edit::RemoveProfile { id });
                    this.show_notice(format!("Perfil \"{name}\" removido"), true, cx);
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
            prompt: Some("Usar imagem".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                if let Some(path) = paths.into_iter().next() {
                    let path = path.to_string_lossy().into_owned();
                    let _ = this.update(cx, |this, cx| this.change_key(|s| s.appearance.icon = Some(path), true, cx));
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
            prompt: Some("Escolher".into()),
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

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (dot, status): (u32, SharedString) = match &self.link {
            Link::Online(serial) => (
                OK,
                format!("AmpliGame D6{}", serial.as_ref().map(|s| format!(" · {s}")).unwrap_or_default()).into(),
            ),
            Link::Searching => (WARN, "Procurando o deck…".into()),
            Link::Fifine => (ERROR, "O fifine Control Deck está usando o deck".into()),
            Link::CoreLost => (ERROR, "Reiniciando o núcleo…".into()),
        };
        let fifine = matches!(self.link, Link::Fifine) || self.fifine_running;
        let (dot, status) = if self.fifine_running && matches!(self.link, Link::Online(_)) {
            (WARN, SharedString::from("O fifine Control Deck também está controlando o deck"))
        } else {
            (dot, status)
        };
        let mut profiles = div().flex().items_center().gap_2();
        for (n, p) in self.snap.library.profiles.iter().enumerate() {
            let id = p.id.clone();
            let mut name = p.name.clone();
            let auto = !p.apps.is_empty();
            if auto {
                name.push_str(" ⚡");
            }
            let help = if auto {
                format!("Ativa sozinho quando {} estiver em foco", p.apps.join(", "))
            } else {
                "Clique para mostrar este perfil no deck".to_string()
            };
            profiles = profiles.child(
                chip(("profile", n), name, n == self.snap.location.profile)
                    .tooltip(tip(help))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SelectProfile { id: id.clone() }))),
            );
        }
        profiles = profiles.child(
            chip("profile-add", "+", false)
                .tooltip(tip("Novo perfil"))
                .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::AddProfile { name: String::new() }))),
        );

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_6()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(div().text_lg().font_weight(gpui::FontWeight::BOLD).child("Portfifine"))
                            .child(div().text_xs().text_color(rgb(MUTED)).child("Deck Studio")),
                    )
                    .child(profiles),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id("saved")
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .tooltip(tip("Cada mudança é gravada na hora. Fechar a janela não perde nada."))
                            .child(crate::ui_icons::icon("check").size_3().text_color(rgb(OK)))
                            .child("Salvo automaticamente"),
                    )
                    .child(
                div()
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
                            chip("close-fifine", "Fechar a Fifine", true)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_fifine(cx))),
                        )
                    }),
                    ),
            )
    }

    fn breadcrumb(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let profile = &self.snap.library.profiles[self.snap.location.profile];
        let pages = profile.pages.len();
        let mut crumbs = div().flex().items_center().gap_2().text_sm().text_color(rgb(MUTED));
        crumbs = crumbs.child(div().text_color(rgb(TEXT)).child(profile.name.clone()));
        crumbs = crumbs.child("›").child(format!("Página {} de {}", self.snap.location.page + 1, pages));
        if self.snap.in_folder {
            crumbs = crumbs.child("›").child(div().text_color(rgb(FOLDER)).child("Pasta"));
        }
        if self.snap.auto_switched {
            crumbs = crumbs.child(div().ml_2().text_xs().text_color(rgb(ACCENT)).child("⚡ ativado pelo app em foco"));
        }

        let mut actions = div().flex().gap_2();
        if self.snap.in_folder {
            actions = actions.child(
                chip("leave-folder", "← Sair da pasta", false)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::Navigate(Nav::Back)))),
            );
        } else {
            actions = actions
                .child(nav_button("prev", "chevron-left").tooltip(tip("Página anterior (PgUp)")).on_click(
                    cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::Navigate(Nav::PreviousPage))),
                ))
                .child(nav_button("next", "chevron-right").tooltip(tip("Próxima página (PgDn)")).on_click(
                    cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::Navigate(Nav::NextPage))),
                ))
                .child(chip("page-add", "+ Página", false).on_click(cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::AddPage))));
            if pages > 1 {
                actions = actions.child(
                    chip("page-del", "Remover página", false)
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.remove_page(window, cx))),
                );
            }
        }
        let has_bg = self.snap.background.is_some();
        actions = actions.child(chip("page-bg", if has_bg { "Trocar fundo" } else { "Fundo da página…" }, false).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| this.pick_background(cx)),
        ));
        if has_bg {
            actions = actions.child(
                chip("page-bg-del", "Sem fundo", false)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::SetBackground(None)))),
            );
        }
        let cols = deckcore::layout::grid(self.snap.library.rotation).0 as f32;
        let width = (keycap::SIZE * cols + (cols - 1.0) * 14.0 + 48.0).max(700.0);
        div().flex().flex_wrap().gap_2().items_center().justify_between().w(px(width)).child(crumbs).child(actions)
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
                    .unwrap_or_else(|| format!("Tecla {}", i + 1));

                let mut cell = div()
                    .id(("key", i))
                    .rounded_xl()
                    .cursor_pointer()
                    .child(keycap::keycap(face, slot, i, KeyState { selected: i == self.selected, held: self.held[i] }))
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
            prompt: Some("Usar como fundo".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                if let Some(path) = paths.into_iter().next() {
                    let path = path.to_string_lossy().into_owned();
                    let _ = this.update(cx, |this, _| this.send(Edit::SetBackground(Some(path))));
                }
            }
        })
        .detach();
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
                    .rounded_full()
                    .bg(rgb(SURFACE_HI))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .shadow_lg()
                    .text_sm()
                    .child(n.text.clone())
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
                                .child("Desfazer")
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
            .child(tab("tab-actions", "Ações", self.side_tab == SideTab::Actions).px_2().on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.side_tab = SideTab::Actions;
                    cx.notify()
                }),
            ))
            .child(tab("tab-icons", "Ícones", self.side_tab == SideTab::Icons).px_2().on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| this.open_icons(cx)),
            ))
            .child(tab("tab-plugins", "Plugins", self.side_tab == SideTab::Plugins).px_2().on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.side_tab = SideTab::Plugins;
                    cx.notify()
                }),
            ))
            .child(tab("tab-profile", "Perfil", self.side_tab == SideTab::Profile).px_2().on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.side_tab = SideTab::Profile;
                    cx.notify()
                }),
            ))
            .child(tab("tab-system", "Sistema", self.side_tab == SideTab::System).px_2().on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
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
        panel()
            .w(px(360.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(tabs)
            .child(div().id("side-scroll").flex_1().min_h_0().overflow_y_scroll().p_4().child(body))
    }

    fn library(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).text().to_string();
        let entries: Vec<_> = catalog::entries().into_iter().filter(|e| catalog::matches(e, &query)).collect();
        let mut col = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.search.clone())
            .child(hint("Arraste uma ação até uma tecla, ou clique para aplicar na tecla selecionada."));
        if entries.is_empty() {
            col = col.child(hint("Nenhuma ação encontrada."));
        }
        for category in Category::ALL {
            let items: Vec<_> = entries.iter().filter(|e| e.category == category).collect();
            if items.is_empty() {
                continue;
            }
            let mut list = div().flex().flex_col().gap_1();
            for (n, entry) in items.into_iter().enumerate() {
                let drag = LibraryDrag { name: entry.name.into(), behavior: entry.behavior.clone() };
                let behavior = entry.behavior.clone();
                let accent = if category == Category::Spotify { SPOTIFY } else { ACCENT };
                list = list.child(
                    div()
                        .id(SharedString::from(format!("lib-{}-{n}", category.label())))
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .cursor_grab()
                        .hover(|s| s.bg(rgb(SURFACE)))
                        .child(
                            div()
                                .size_7()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .bg(rgb(SURFACE_HI))
                                .child(crate::ui_icons::icon(catalog::icon(entry)).text_color(rgb(accent))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_sm().child(entry.name))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(entry.description)),
                        )
                        .on_drag(drag, |d: &LibraryDrag, _, _, cx| cx.new(|_| DragPreview { text: d.name.clone() }))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let k = this.selected;
                            this.drop_behavior(k, behavior.clone(), cx)
                        })),
                );
            }
            col = col.child(section(category.label(), list));
        }
        // Actions of the enabled plugins.
        for plugin in self.plugins.iter().filter(|p| p.enabled && p.kind != deckcore::PluginKind::Unsupported) {
            let q = query.trim().to_lowercase();
            let actions: Vec<_> = plugin
                .actions
                .iter()
                .filter(|a| q.is_empty() || a.name.to_lowercase().contains(&q) || plugin.name.to_lowercase().contains(&q))
                .collect();
            if actions.is_empty() {
                continue;
            }
            let mut list = div().flex().flex_col().gap_1();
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
                let icon = a.image.clone().or_else(|| plugin.icon.clone());
                list = list.child(
                    div()
                        .id(SharedString::from(format!("plug-{}-{n}", plugin.uuid)))
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .cursor_grab()
                        .hover(|s| s.bg(rgb(SURFACE)))
                        .child(
                            div().size_7().rounded_md().overflow_hidden().bg(rgb(SURFACE_HI)).when_some(icon, |d, path| {
                                d.child(gpui::img(std::path::PathBuf::from(path)).size_full().object_fit(gpui::ObjectFit::Contain))
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_sm().child(a.name.clone()))
                                .when(!a.tooltip.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(a.tooltip.clone()))),
                        )
                        .on_drag(drag, |d: &LibraryDrag, _, _, cx| cx.new(|_| DragPreview { text: d.name.clone() }))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let k = this.selected;
                            this.drop_behavior(k, behavior.clone(), cx)
                        })),
                );
            }
            col = col.child(section(format!("Plugin · {}", plugin.name), list));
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(hint("Plugins do Stream Deck / StreamDock. As ações aparecem na aba Ações.")))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap_2()
                            .child(store_button("store-plugins").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_store(crate::store::Kind::Plugins, cx))))
                            .child(button("install-plugin", "Arquivo…").tooltip(tip("Instalar um arquivo .streamDeckPlugin")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.install_plugin(cx)))),
                    ),
            );
        if self.plugins.is_empty() {
            return col.child(hint("Nenhum plugin encontrado. Instale um arquivo .streamDeckPlugin."));
        }
        for (n, p) in self.plugins.iter().enumerate() {
            let source = match p.source {
                deckcore::PluginSource::Portfifine => "Portfifine",
                deckcore::PluginSource::Fifine => "Fifine",
                deckcore::PluginSource::Elgato => "Elgato",
            };
            let color = match p.status.as_str() {
                "Rodando" => OK,
                "Iniciando…" | "Desativado" | "Parado" => MUTED,
                _ => ERROR,
            };
            let (uuid, enabled) = (p.uuid.clone(), p.enabled);
            let mut buttons = div().flex().items_center().justify_between().gap_2().pt_1().child(
                switch(("plug-toggle", n), "Ativado", enabled).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, _| this.send(Edit::SetPluginEnabled { plugin: uuid.clone(), enabled: !enabled }),
                )),
            );
            if p.source == deckcore::PluginSource::Portfifine {
                let (uuid, name) = (p.uuid.clone(), p.name.clone());
                buttons = buttons.child(
                    div()
                        .id(("plug-remove", n))
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(ERROR)))
                        .child("Desinstalar…")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.confirm_uninstall(uuid.clone(), name.clone(), window, cx))),
                );
            }
            let author = p.author.replace(';', ", ");
            let count = match p.actions.len() {
                1 => "1 ação".to_string(),
                n => format!("{n} ações"),
            };
            let meta = if author.trim().is_empty() {
                format!("v{} · {count} · {source}", p.version)
            } else {
                format!("por {author} · v{} · {count} · {source}", p.version)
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
                                    .child(div().flex_none().child(status(color, p.status.clone()))),
                            )
                            .child(hint(meta))
                            .child(buttons),
                    ),
            );
        }
        col.child(hint("Plugins da Fifine são usados direto da pasta dela: aqui você só ativa ou desativa. Para remover, use o app da Fifine."))
    }

    fn install_plugin(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Instalar".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let results: Vec<_> = paths.iter().map(|p| (p.clone(), crate::plugin_install::install(p))).collect();
            let _ = this.update(cx, |this, cx| {
                for (path, r) in results {
                    match r {
                        Ok(folder) => this.push_log(format!("Plugin instalado: {folder}")),
                        Err(e) => this.push_log(format!("⚠ {}: {e}", path.display())),
                    }
                }
                this.send(Edit::ReloadPlugins);
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_uninstall(&mut self, uuid: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &format!("Desinstalar o plugin \"{name}\"?"),
            Some("As teclas que usam este plugin ficam sem ação até ele ser instalado de novo."),
            &["Desinstalar", "Cancelar"],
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
            "application": {"font": "Segoe UI", "language": "pt", "platform": "windows", "platformVersion": "10.0", "version": "6.5.0"},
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
            Err(e) => self.push_log(format!("⚠ Não foi possível abrir a configuração do plugin: {e}")),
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
            prompt: Some("Importar".into()),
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
                for r in results {
                    match r {
                        Ok(name) => this.push_log(format!("Pacote de ícones \"{name}\" importado")),
                        Err(e) => this.push_log(format!("⚠ Pacote não importado: {e}")),
                    }
                }
                this.packs = Some(icons::scan());
                this.pack_filter = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn icons_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.icon_search.read(cx).text().trim().to_lowercase();
        let packs = self.packs.as_deref().unwrap_or(&[]);

        let mut filters = div().flex().flex_wrap().gap_2();
        filters = filters.child(chip("pack-all", "Todos", self.pack_filter.is_none()).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.pack_filter = None;
                cx.notify()
            },
        )));
        for (n, pack) in packs.iter().enumerate() {
            filters = filters.child(
                chip(("pack", n), format!("{} ({})", pack.name, pack.icons.len()), self.pack_filter == Some(n))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.pack_filter = Some(n);
                        cx.notify()
                    })),
            );
        }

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
        let mut grid = div().flex().flex_wrap().gap_2();
        for (n, (_, icon)) in matching.into_iter().take(MAX_ICONS_SHOWN).enumerate() {
            let path = icon.path.to_string_lossy().into_owned();
            let drag = IconDrag { path: path.clone(), name: icon.name.clone() };
            grid = grid.child(
                div()
                    .id(("icon", n))
                    .w(px(64.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .p_1()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(PANEL))
                    .cursor_grab()
                    .hover(|s| s.border_color(rgb(ACCENT)).bg(rgb(SURFACE)))
                    .child(
                        div()
                            .size(px(54.))
                            .rounded_md()
                            .overflow_hidden()
                            .bg(rgb(SURFACE))
                            .child(gpui::img(icon.path.clone()).size_full().object_fit(gpui::ObjectFit::Contain)),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(26.))
                            .overflow_hidden()
                            .text_center()
                            .text_color(rgb(MUTED))
                            .text_size(px(10.))
                            .line_height(px(13.))
                            .child(icon.name.clone()),
                    )
                    .on_drag(drag, |d: &IconDrag, _, _, cx| cx.new(|_| DragPreview { text: d.name.clone() }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let k = this.selected;
                        this.set_icon(k, path.clone(), cx)
                    })),
            );
        }

        let import_label = if self.importing { "Importando…" } else { "Arquivo…" };
        let mut col = div().flex().flex_col().gap_4().child(self.icon_search.clone()).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().flex_1().min_w_0().child(hint("Clique para aplicar na tecla selecionada ou arraste até uma tecla.")))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap_2()
                        .child(store_button("store-icons").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_store(crate::store::Kind::Icons, cx))))
                        .child(button("import-pack", import_label).tooltip(tip("Importar um arquivo .streamDeckIconPack")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if !this.importing {
                                this.import_pack(cx)
                            }
                        }))),
                ),
        );
        if packs.is_empty() {
            return col.child(hint(
                "Nenhum pacote ainda. Pegue um na Loja ou importe um arquivo .streamDeckIconPack (os do Marketplace da Elgato funcionam).",
            ));
        }
        col = col.child(filters).child(grid);
        if total > MAX_ICONS_SHOWN {
            col = col.child(hint(format!("Mostrando {MAX_ICONS_SHOWN} de {total}. Busque para encontrar outros.")));
        } else if total == 0 {
            col = col.child(hint("Nenhum ícone encontrado."));
        }
        col
    }


    fn import_profiles(&mut self, cx: &mut Context<Self>) {
        self.push_log("Importando perfis…");
        cx.notify();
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
                    this.push_log("Nenhum perfil da Fifine ou do Elgato encontrado");
                }
                for profile in report.profiles {
                    let keys: usize = profile.pages.iter().map(|p| p.keys.iter().flatten().count()).sum();
                    this.push_log(format!("Perfil \"{}\" importado ({keys} teclas)", profile.name));
                    this.send(Edit::ImportProfile { profile });
                }
                if !report.unsupported.is_empty() {
                    this.push_log(format!("⚠ Sem ação no Portfifine (mantidas só com imagem/título): {}", report.unsupported.join(", ")));
                }
                this.side_tab = SideTab::System; // the event log shows the result
                cx.notify();
            });
        })
        .detach();
    }

    fn profile_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.profile_id();
        let is_default = self.snap.library.default_profile == id;
        let mut buttons = div().flex().flex_wrap().gap_2();
        if !is_default {
            let id = id.clone();
            buttons = buttons.child(button("default", "Usar ao iniciar").on_click(
                cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetDefaultProfile { id: id.clone() })),
            ));
        }
        if self.snap.library.profiles.len() > 1 {
            buttons = buttons.child(button("remove-profile", "Remover perfil…").on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| this.remove_profile(id.clone(), window, cx)),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(section("Nome", self.profile_name_input.clone()))
            .child(section(
                "Ativar automaticamente",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.apps_input.clone())
                    .child(hint("Quando um destes programas estiver em foco, o deck muda para este perfil e volta ao sair. Separe por vírgula.")),
            ))
            .when(is_default, |d| d.child(hint("Este é o perfil mostrado ao iniciar.")))
            .child(buttons)
            .child(section(
                "Importar",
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
                            .child(button("import-profiles", "Importar da Fifine / Elgato").on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.import_profiles(cx)),
                            )),
                    )
                    .child(hint("Loja: perfis prontos (Photoshop, Excel, Premiere…). Importar: traz os perfis do fifine Control Deck e do Elgato Stream Deck deste PC. Tudo entra como perfil novo; os originais não são alterados.")),
            ))
            .child(section(
                "Arquivo",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(button("export-profile", "Exportar este perfil…").on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.export_profile(cx)),
                            ))
                            .child(button("import-file", "Importar arquivo…").on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.import_profile_file(cx)),
                            )),
                    )
                    .child(hint("Um arquivo .portfifine leva o perfil com todas as imagens, GIFs e sons — para backup ou outro PC.")),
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
            let result = crate::profile_file::export(&profile, &path);
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(n) => this.push_log(format!("Perfil \"{}\" exportado ({n} arquivo(s)) para {}", profile.name, path.display())),
                    Err(e) => this.push_log(format!("⚠ Não foi possível exportar: {e}")),
                }
                this.side_tab = SideTab::System;
                cx.notify();
            });
        })
        .detach();
    }

    fn import_profile_file(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Importar".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(root) = winsys::app_dir().map(|d| d.join("images")) else { return };
            let _ = this.update(cx, |this, cx| {
                for path in paths {
                    match crate::profile_file::import(&path, &root) {
                        Ok(profile) => {
                            this.push_log(format!("Perfil \"{}\" importado", profile.name));
                            this.send(Edit::ImportProfile { profile });
                        }
                        Err(e) => this.push_log(format!("⚠ {}: {e}", path.display())),
                    }
                }
                this.side_tab = SideTab::System;
                cx.notify();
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
        settings.port = self.obs_port.read(cx).text().trim().parse().unwrap_or(4455);
        settings.password = self.obs_password.read(cx).text().to_string();
        self.snap.library.obs = settings.clone();
        self.send(Edit::SetObs(settings));
        cx.notify();
    }

    fn obs_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.snap.library.obs.enabled;
        let (color, status): (u32, String) = if !enabled {
            (MUTED, "Desligado".into())
        } else if self.obs.connected {
            (OK, format!("Conectado (obs-websocket {})", self.obs.version))
        } else {
            (ERROR, self.obs.error.clone().unwrap_or_else(|| "Conectando…".into()))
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
            .child(div().flex().gap_2().child(div().flex_1().child(self.obs_host.clone())).child(div().w(px(80.)).child(self.obs_port.clone())))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(self.obs_password.clone()))
                    .child(
                        div()
                            .id("obs-reveal")
                            .flex_none()
                            .p_1p5()
                            .rounded_md()
                            .text_color(rgb(if self.obs_password_visible { ACCENT } else { MUTED }))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(SURFACE_HI)))
                            .tooltip(tip(if self.obs_password_visible { "Ocultar a senha" } else { "Mostrar a senha" }))
                            .child(crate::ui_icons::icon("eye").text_color(rgb(if self.obs_password_visible { ACCENT } else { MUTED })))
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
                    .child(button("obs-connect", if enabled { "Salvar e reconectar" } else { "Conectar" }).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.save_obs(true, cx)),
                    ))
                    .when(enabled, |d| {
                        d.child(button("obs-off", "Desligar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_obs(false, cx))))
                    }),
            )
            .child(hint("No OBS: Ferramentas → Configurações do servidor WebSocket → ative e copie a senha. A senha fica salva só neste PC."))
    }

    fn device_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let serial = match &self.link {
            Link::Online(Some(s)) => s.clone(),
            _ => "—".into(),
        };
        let mut col = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_sm().child("fifine AmpliGame D6"))
            .child(hint(format!("Número de série: {serial}")))
            .child(hint("Firmware: o D6 não informa a versão ao computador (só pelo app da Fifine)."));
        if self.devices.len() > 1 {
            let preferred = self.snap.library.device.clone();
            let mut list = div().flex().flex_wrap().gap_2();
            for (n, s) in self.devices.clone().into_iter().enumerate() {
                let active = preferred.as_deref() == Some(s.as_str()) || (preferred.is_none() && s == serial);
                list = list.child(chip(("dev", n), s.clone(), active).on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                    this.send(Edit::SetDevice(Some(s.clone())))
                })));
            }
            col = col.child(hint("Vários decks conectados — escolha qual usar:")).child(list);
        }
        col.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(button("open-folder", "Abrir pasta do app").on_click(cx.listener(|_, _: &ClickEvent, _, _| {
                    if let Some(dir) = winsys::app_dir() {
                        let _ = std::process::Command::new("explorer").arg(dir).spawn();
                    }
                })))
                .child(button("reset-all", "Restaurar padrão…").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.confirm_reset(window, cx)))),
        )
    }

    /// Asks first, then keeps a copy of the current library before resetting.
    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            "Restaurar o Portfifine para o padrão?",
            Some("Todos os perfis, páginas e teclas serão apagados. A conexão do OBS, a rotação e o deck escolhido são mantidos. Uma cópia de segurança é salva na pasta do app."),
            &["Restaurar", "Cancelar"],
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
                match backup {
                    Some(to) => this.push_log(format!("Cópia de segurança: {}", to.display())),
                    None => this.push_log("⚠ Sem cópia de segurança (nenhuma configuração salva ainda)"),
                }
                this.send(Edit::ResetSettings);
                this.push_log("Configurações restauradas");
                cx.notify();
            });
        })
        .detach();
    }

    fn rotation_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.snap.library.rotation;
        let mut list = div().flex().gap_2();
        for (n, (deg, text)) in [(0u16, "Normal"), (90, "90° ↻"), (180, "180°"), (270, "90° ↺")].into_iter().enumerate() {
            list = list.child(
                chip(("rot", n), text, current == deg)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetRotation(deg)))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(list)
            .child(hint("Para usar o deck de lado ou de cabeça para baixo. Imagens e toques giram junto."))
    }

    fn system_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.autostart;
        let brightness = self.snap.library.brightness;
        let mut sleep = div().flex().flex_wrap().gap_2();
        for (n, (minutes, text)) in SLEEP_OPTIONS.into_iter().enumerate() {
            sleep = sleep.child(
                chip(("sleep", n), text, self.snap.library.sleep_minutes == minutes)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetSleep(minutes)))),
            );
        }
        let mut log = div().flex().flex_col().gap_1().text_xs().text_color(rgb(MUTED));
        if self.log.is_empty() {
            log = log.child("Nenhum evento ainda");
        }
        for line in &self.log {
            log = log.child(line.clone());
        }
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(section(
                "Brilho",
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon_button("dim", "−").on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                        this.send(Edit::SetBrightness(brightness.saturating_sub(10)))
                    })))
                    .child(
                        div()
                            .flex_1()
                            .h_2()
                            .rounded_full()
                            .bg(rgb(SURFACE_HI))
                            .child(div().h_full().rounded_full().bg(rgb(ACCENT)).w(gpui::relative(brightness as f32 / 100.0))),
                    )
                    .child(icon_button("bright", "+").on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                        this.send(Edit::SetBrightness((brightness + 10).min(100)))
                    })))
                    .child(div().w(px(40.)).text_sm().text_right().child(format!("{brightness}%"))),
            ))
            .child(section("Desligar a tela após", sleep))
            .child(section("Rotação do deck", self.rotation_picker(cx)))
            .child(section("Aparelho", self.device_section(cx)))
            .child(section("OBS Studio", self.obs_settings(cx)))
            .child(section(
                "Iniciar com o Windows",
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(hint("O núcleo inicia oculto, só com o ícone na bandeja."))
                    .child(chip("autostart", if on { "Ligado" } else { "Desligado" }, on).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            let result = winsys::sibling_exe(CORE_EXE)
                                .ok_or_else(|| "caminho do app desconhecido".to_string())
                                .and_then(|core| winsys::set_autostart(!on, &core));
                            match result {
                                Ok(()) => this.autostart = winsys::autostart_enabled(),
                                Err(e) => this.push_log(format!("⚠ {e}")),
                            }
                            cx.notify();
                        },
                    ))),
            ))
            .child(hint("Fechar esta janela não para o deck: o núcleo continua na bandeja usando pouca memória."))
            .child(section("Eventos", log))
    }

    // ---------- inspector ----------

    fn inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = self.selected;
        let title = if self.is_back_key(k) {
            "Tecla 1 · Voltar".to_string()
        } else {
            match self.slot(k).and_then(|s| s.tap.as_ref()).map(edit::summary).filter(|t| !t.is_empty()) {
                Some(what) => format!("Tecla {} · {what}", k + 1),
                None => format!("Tecla {}", k + 1),
            }
        };
        let has_hold = self.slot(k).is_some_and(|s| s.hold.is_some());

        let mut tabs = div().flex().items_center().gap_1();
        for (n, (t, label)) in [(InspectorTab::Appearance, "Aparência"), (InspectorTab::Tap, "Ao tocar"), (InspectorTab::Hold, "Ao segurar")]
            .into_iter()
            .enumerate()
        {
            let label = if t == InspectorTab::Hold && has_hold { "Ao segurar ⏱" } else { label };
            tabs = tabs.child(tab(("itab", n), label, self.inspector_tab == t).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.inspector_tab = t;
                    this.recording = None;
                    cx.notify()
                },
            )));
        }

        let body: AnyElement = if self.is_back_key(k) {
            hint("Dentro de uma pasta, a tecla 1 é sempre \"Voltar\". Use as outras 14 teclas.").into_any_element()
        } else {
            match self.inspector_tab {
                InspectorTab::Appearance => self.appearance_editor(cx).into_any_element(),
                InspectorTab::Tap => self.behavior_editor(Gesture::Tap, window, cx).into_any_element(),
                InspectorTab::Hold => self.behavior_editor(Gesture::Hold, window, cx).into_any_element(),
            }
        };

        panel()
            .w_full()
            .h(px(300.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(div().min_w_0().max_w(px(260.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                            .child(tabs),
                    )
                    .child(
                        div()
                            .id("shortcuts")
                            .flex_none()
                            .p_1()
                            .rounded_md()
                            .text_color(rgb(MUTED))
                            .hover(|s| s.bg(rgb(SURFACE_HI)).text_color(rgb(TEXT)))
                            .tooltip(tip("Atalhos: setas escolhem a tecla · Enter abre a pasta · PgUp/PgDn trocam de página · Ctrl+C/Ctrl+V copiam e colam · Del apaga · Ctrl+Z desfaz"))
                            .child(crate::ui_icons::icon("help").text_color(rgb(MUTED))),
                    ),
            )
            .child(div().id("inspector-scroll").flex_1().min_h_0().overflow_y_scroll().p_4().child(body))
    }

    fn appearance_editor(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let slot = self.slot(self.selected).cloned().unwrap_or_default();
        let title = self.field(Field::Title, cx);
        let mut swatches = div().flex().flex_wrap().gap_2();
        for (n, &color) in KEY_COLORS.iter().enumerate() {
            swatches = swatches.child(
                div()
                    .id(("swatch", n))
                    .tooltip(tip(KEY_COLOR_NAMES.get(n).copied().unwrap_or("Cor")))
                    .size_7()
                    .rounded_md()
                    .bg(rgb(color))
                    .border_2()
                    .border_color(rgb(if color == slot.appearance.color { 0xffffff } else { BORDER }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.color = color, true, cx))),
            );
        }
        let image = match &slot.appearance.icon {
            Some(path) => div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().text_xs().text_color(rgb(MUTED)).overflow_hidden().child(path.clone()))
                .child(button("image-change", "Trocar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_image(cx))))
                .child(button("image-remove", "Remover").on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.icon = None, true, cx)),
                )),
            None => div()
                .flex()
                .items_center()
                .gap_3()
                .child(button("image-gallery", "Galeria de ícones").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_icons(cx))))
                .child(button("image-pick", "Arquivo…").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_image(cx))))
                .child(hint("PNG, JPG, GIF ou SVG. Ajustada para 128×128.")),
        };
        let look = slot.appearance.clone();
        let mut positions = div().flex().gap_2();
        for (n, (pos, text)) in [(None, "Auto"), (Some(TitlePos::Top), "Topo"), (Some(TitlePos::Middle), "Meio"), (Some(TitlePos::Bottom), "Base")]
            .into_iter()
            .enumerate()
        {
            positions = positions.child(chip(("tpos", n), text, look.title_pos == pos).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.title_pos = pos, true, cx)),
            ));
        }
        let mut sizes = div().flex().gap_2();
        for (n, size) in [None, Some(16u8), Some(20), Some(26), Some(34), Some(44)].into_iter().enumerate() {
            let text = size.map(|v| v.to_string()).unwrap_or_else(|| "Auto".into());
            sizes = sizes.child(chip(("tsize", n), text, look.title_size == size).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.title_size = size, true, cx)),
            ));
        }
        let mut colors = div().flex().gap_2();
        for (n, (c, name)) in [
            (None, "Automática (contrasta com o fundo)"),
            (Some(0xffffffu32), "Branco"),
            (Some(0x111111), "Preto"),
            (Some(0xf2c14e), "Amarelo"),
            (Some(0xff5a5a), "Vermelho"),
            (Some(0x4ade80), "Verde"),
            (Some(0x5b8cff), "Azul"),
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
                    .when(c.is_none(), |d| d.flex().items_center().justify_center().text_xs().child("A"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.change_key(|s| s.appearance.title_color = c, true, cx))),
            );
        }
        let title_options = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().items_center().gap_2().child(div().w(px(64.)).child(hint("Posição"))).child(positions))
            .child(div().flex().items_center().gap_2().child(div().w(px(64.)).child(hint("Tamanho"))).child(sizes))
            .child(div().flex().items_center().gap_2().child(div().w(px(64.)).child(hint("Cor"))).child(colors));
        div()
            .flex()
            .flex_wrap()
            .gap_8()
            .child(
                div()
                    .w(px(340.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(section("Título", div().flex().flex_col().gap_3().child(title).child(title_options)))
                    .child(section("Imagem", image)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(section("Cor de fundo", swatches))
                    .child(hint("GIFs animam no deck (até 15 quadros/s). Para uma imagem atrás de todas as teclas, use \"Fundo da página…\" acima do deck.")),
            )
    }

    fn behavior_editor(&mut self, g: Gesture, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let slot = self.slot(self.selected).cloned().unwrap_or_default();
        let Some(behavior) = edit::behavior(&slot, g).cloned() else {
            let intro = match g {
                Gesture::Tap => "Esta tecla não faz nada ao tocar. Arraste uma ação da biblioteca até ela, ou comece por aqui:",
                Gesture::Hold => "Segurar a tecla por meio segundo pode fazer outra coisa — algo que o D6 permite por avisar quando a tecla é solta. Escolha:",
            };
            let mut quick = div().flex().flex_wrap().gap_2();
            for (n, entry) in catalog::entries().into_iter().filter(|e| {
                matches!(e.name, "Atalho de teclado" | "Abrir" | "Multi-ação" | "Pasta") && e.category != Category::Spotify
            }).enumerate() {
                let b = entry.behavior.clone();
                quick = quick.child(
                    chip(("quick", n), entry.name, false)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_behavior(g, Some(b.clone()), cx))),
                );
            }
            let mut col = div().flex().flex_col().gap_3().child(hint(intro)).child(quick);
            if g == Gesture::Tap && self.snap.library.profiles.len() == 1 && self.snap.view.iter().all(|k| k.is_none()) {
                col = col.child(hint("Já usava o app da Fifine? Em Perfil → Importar da Fifine, suas teclas vêm prontas."));
            }
            return col.into_any_element();
        };

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(edit::summary(&behavior)))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .when(g == Gesture::Tap, |d| {
                        let k = self.selected;
                        d.child(button("test", "▶ Testar").on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::Trigger(k)))))
                    })
                    .child(button("remove-behavior", "Remover").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_behavior(g, None, cx)))),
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
                    MultiMode::Sequence => "Executa todos os passos em ordem, com as esperas.",
                    MultiMode::Random => "Cada toque executa uma das ações, sorteada. Esperas são ignoradas.",
                    MultiMode::Cycle => "Cada toque executa a próxima ação; depois da última, volta à primeira. A tecla mostra a próxima.",
                    MultiMode::Carousel { .. } => "A tecla mostra uma ação por vez e troca sozinha; o toque executa a que aparece.",
                };
                let mut col = div().flex().flex_col().gap_3().child(modes).child(hint(explain));
                if let MultiMode::Carousel { .. } = current {
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(hint("Trocar a cada"))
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
                    .gap_6()
                    .child(div().flex_1().child(section("1º toque", self.step_list(g, List::First, first, window, cx))))
                    .child(div().flex_1().child(section("2º toque", self.step_list(g, List::Second, second, window, cx))))
                    .when(g == Gesture::Tap, |d| {
                        d.child(
                            div()
                                .w(px(220.))
                                .child(section("Aparência no 2º estado", div().flex().flex_col().gap_2().child(alt_title).child(swatches))),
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
                    .child(button("open-folder", "Abrir pasta").on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::OpenFolder(k)))))
                    .child(hint("Clique duas vezes na tecla para entrar. Dentro, a tecla 1 vira Voltar."))
                    .into_any_element()
            }
            Behavior::Navigate { nav } => {
                let pages = self.snap.library.profiles[self.snap.location.profile].pages.len();
                let mut options = vec![
                    (Nav::NextPage, "Próxima página".to_string()),
                    (Nav::PreviousPage, "Página anterior".to_string()),
                    (Nav::Indicator, "Indicador de página".to_string()),
                ];
                options.extend((0..pages).map(|i| (Nav::Page { index: i }, format!("Ir para a página {}", i + 1))));
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, (target, text)) in options.into_iter().enumerate() {
                    let active = *nav == target;
                    list = list.child(chip(("nav", n), text, active).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let nav = target.clone();
                        this.set_behavior(g, Some(Behavior::Navigate { nav }), cx)
                    })));
                }
                list.into_any_element()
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
        match action {
            Action::Hotkey { keys } => {
                let input = self.field(field, cx);
                let recording = self.recording == Some(field);
                let status = match parse_hotkey(keys) {
                    Ok(_) => div().text_xs().text_color(rgb(OK)).child("Atalho válido"),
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
                                chip(SharedString::from(format!("rec-{field:?}")), if recording { "● Aperte as teclas… (Esc cancela)" } else { "● Gravar" }, recording)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.start_recording(field, window, cx))),
                            ),
                    )
                    .child(status)
                    .into_any_element()
            }
            Action::Open { .. } => {
                let input = self.field(field, cx);
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(input))
                    .child(button(SharedString::from(format!("browse-{field:?}")), "Procurar…").on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_open_target(field, cx)),
                    ))
                    .into_any_element()
            }
            Action::Text { .. } => self.field(field, cx).into_any_element(),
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
            Action::Audio { command } => {
                let current = *command;
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, ac) in AudioCommand::ALL.into_iter().enumerate() {
                    let set = set.clone();
                    list = list.child(
                        chip(SharedString::from(format!("audio-{field:?}-{n}")), ac.label(), ac == current)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::Audio { command: ac }, cx))),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(list)
                    .child(hint("Usa os dispositivos padrão do Windows. A tecla mostra o estado atual, mesmo se mudar por fora (Discord, teclado…)."))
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
                            .child(button(SharedString::from(format!("sbrowse-{field:?}")), "Procurar…").on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_open_target(field, cx)),
                            )),
                    )
                    .child(div().flex().items_center().gap_2().child(hint("Volume")).child(volumes))
                    .child(hint("WAV, MP3, OGG ou FLAC. Vários sons podem tocar juntos; use \"Parar sons\" para cortar."))
                    .into_any_element()
            }
            Action::StopSounds => hint("Para todos os sons iniciados por \"Tocar som\".").into_any_element(),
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
                let mut col = div().flex().flex_col().gap_2().child(list);
                if let MouseAction::MoveTo { .. } = current {
                    col = col
                        .child(self.field(field, cx))
                        .child(hint("Posição em pixels a partir do canto superior esquerdo da tela principal."));
                }
                col.into_any_element()
            }
            Action::Obs { command } => self.obs_editor(field, command, set.clone(), cx),
            Action::Plugin { plugin, action, context, settings } => {
                let info = self.plugins.iter().find(|p| p.uuid == *plugin);
                let act = info.and_then(|p| p.actions.iter().find(|a| a.uuid == *action));
                let name = act.map(|a| a.name.clone()).unwrap_or_else(|| action.clone());
                let plugin_name = info.map(|p| p.name.clone()).unwrap_or_else(|| plugin.clone());
                let status = info.map(|p| p.status.clone()).unwrap_or_else(|| "Plugin não instalado".into());
                let running = status == "Rodando";
                let has_page = act.and_then(|a| a.inspector.clone()).is_some();
                let (p, a, c, s) = (plugin.clone(), action.clone(), context.clone(), settings.clone());
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_sm().child(format!("{plugin_name} → {name}")))
                    .child(div().text_xs().text_color(rgb(if running { OK } else { ERROR })).child(status));
                if let Some(tip) = act.map(|a| a.tooltip.clone()).filter(|t| !t.is_empty()) {
                    col = col.child(hint(tip));
                }
                if has_page {
                    col = col.child(
                        button(SharedString::from(format!("pi-{field:?}")), "Configurar…")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_inspector(p.clone(), a.clone(), c.clone(), s.clone(), cx))),
                    );
                } else {
                    col = col.child(hint("Este plugin não tem página de configuração."));
                }
                col.into_any_element()
            }
            Action::Brightness { change } => {
                let current = *change;
                let mut list = div().flex().gap_2();
                for (n, (c, text)) in [(10i8, "Aumentar"), (-10, "Diminuir")].into_iter().enumerate() {
                    let set = set.clone();
                    list = list.child(
                        chip(SharedString::from(format!("bri-{field:?}-{n}")), text, c == current)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| set(this, Action::Brightness { change: c }, cx))),
                    );
                }
                list.into_any_element()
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
                "O OBS não está conectado: abra o OBS para escolher da lista (ou digite o nome)."
            } else {
                "Conecte o OBS na aba Sistema para escolher da lista."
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
                    return div().flex().flex_col().gap_2().child(offline_hint()).child(hint(format!("Atual: {scene} / {source}"))).into_any_element();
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
                    let label = format!("{}{}", item.source, if item.enabled { "" } else { " (oculta)" });
                    sources = sources.child(chip(id("source", n), label, item.source == cur_source).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            set(this, Action::Obs { command: C::ToggleSource { scene: item.scene.clone(), source: item.source.clone() } }, cx)
                        },
                    )));
                }
                let mut col = div().flex().flex_col().gap_2().child(hint("Cena")).child(scenes);
                if !cur_scene.is_empty() {
                    col = col.child(hint("Fonte")).child(sources);
                }
                col.into_any_element()
            }
            C::ToggleMute { input } => {
                let current = input.clone();
                let mut list = div().flex().flex_wrap().gap_2();
                for (n, inp) in self.obs.inputs.clone().into_iter().enumerate() {
                    let set = set.clone();
                    let label = format!("{}{}", inp.name, if inp.muted { " (mudo)" } else { "" });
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
            col = col.child(hint("Nenhum passo ainda. Adicione abaixo."));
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
                chip(SharedString::from(format!("add-{g:?}-{list:?}-{n}")), format!("+ {text}"), false).on_click(cx.listener(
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
        let header = self.header(cx);
        let store_screen = self.store_open.then(|| self.store_screen(cx));
        let breadcrumb = self.breadcrumb(cx);
        let deck = self.deck(cx);
        let inspector = self.inspector(window, cx);
        let side = self.side_panel(cx);
        let notice = self.notice_bar(cx);
        // The notice sits over whichever screen is showing.
        let (store_notice, notice) = if self.store_open { (notice, None) } else { (None, notice) };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::copy_key))
            .on_action(cx.listener(Self::paste_key))
            .on_action(cx.listener(Self::delete_key))
            .on_action(cx.listener(Self::undo_edit))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(header)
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
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap_4()
                                    .relative()
                                    .rounded_2xl()
                                    .bg(rgb(CANVAS))
                                    .child(breadcrumb)
                                    .child(deck)
                                    .when_some(notice, |d, n| d.child(n)),
                            )
                            .child(inspector),
                    ))
                    .child(side),
            )
    }
}

/// "1 tecla configurada" / "3 teclas configuradas".
fn teclas(n: usize) -> String {
    if n == 1 { "1 tecla configurada".into() } else { format!("{n} teclas configuradas") }
}

const KEY_COLOR_NAMES: [&str; 10] = ["Grafite", "Preto", "Vermelho", "Laranja", "Amarelo", "Verde", "Azul-petróleo", "Azul", "Roxo", "Rosa"];

/// Round chevron button for page navigation.
fn nav_button(id: &'static str, icon: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size_8()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(BORDER))
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|s| s.border_color(rgb(ACCENT)))
        .child(crate::ui_icons::icon(icon).text_color(rgb(TEXT)))
}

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
        .child("Loja")
}
