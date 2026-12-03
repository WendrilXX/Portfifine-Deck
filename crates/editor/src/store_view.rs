//! The "Loja" screen inside the editor: lists the store catalog and installs plugins, icon
//! packs and ready-made profiles through the same code as files picked by hand.
use deckcore::i18n::{tr, trf};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{div, prelude::*, px, rgb, ClickEvent, Context, Entity, SharedString, Window};

use super::DeckStudio;
use crate::store::{self, Item, Kind};
use crate::text_input::{TextChanged, TextInput};
use crate::theme::*;
use deckcore::Edit;

const CARD_W: f32 = 280.;

pub enum List {
    Loading,
    Ready { items: Vec<Item>, stale: bool },
    Failed(String),
}

pub enum Job {
    Waiting,
    Downloading { done: Arc<AtomicU64>, total: Arc<AtomicU64> },
    Done,
    Failed(String),
}

pub struct StoreState {
    pub kind: Kind,
    pub lists: HashMap<Kind, List>,
    pub category: Option<String>,
    pub recent: bool,
    pub search: Entity<TextInput>,
    pub jobs: HashMap<String, Job>,
    pub thumbs: HashMap<String, PathBuf>,
    thumbs_loading: HashMap<Kind, bool>,
    _search_sub: gpui::Subscription,
}

impl StoreState {
    pub fn new(kind: Kind, cx: &mut Context<DeckStudio>) -> Self {
        let search = cx.new(|cx| TextInput::new(tr("Buscar na loja…"), cx));
        let sub = cx.subscribe(&search, |_, _, _: &TextChanged, cx| cx.notify());
        Self {
            kind,
            lists: HashMap::new(),
            category: None,
            recent: false,
            search,
            jobs: HashMap::new(),
            thumbs: HashMap::new(),
            thumbs_loading: HashMap::new(),
            _search_sub: sub,
        }
    }
}

/// What a finished download turned into.
enum Outcome {
    Installed,
    Profile(deckcore::Profile, Vec<String>),
}

/// What the button on a card shows.
enum Installed {
    No,
    Yes,
    /// Installed with another version.
    Other(String),
}

impl DeckStudio {
    pub(super) fn open_store(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if self.store.is_none() {
            self.store = Some(StoreState::new(kind, cx));
        }
        if let Some(s) = self.store.as_mut() {
            s.kind = kind;
            s.category = None;
        }
        self.store_open = true;
        self.load_catalog(kind, false, cx);
        cx.notify();
    }

    pub(super) fn close_store(&mut self, cx: &mut Context<Self>) {
        self.store_open = false;
        cx.notify();
    }

    fn load_catalog(&mut self, kind: Kind, force: bool, cx: &mut Context<Self>) {
        let Some(s) = self.store.as_mut() else { return };
        if !force && matches!(s.lists.get(&kind), Some(List::Ready { .. } | List::Loading)) {
            return;
        }
        s.lists.insert(kind, List::Loading);
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { store::catalog(kind, force) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(s) = this.store.as_mut() {
                    s.lists.insert(
                        kind,
                        match result {
                            Ok(c) => List::Ready { items: c.items, stale: c.stale },
                            Err(e) => List::Failed(e),
                        },
                    );
                }
                this.load_thumbnails(kind, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetches the thumbnails of a list a few at a time in the background (cached on disk).
    fn load_thumbnails(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let Some(s) = self.store.as_mut() else { return };
        if s.thumbs_loading.get(&kind).copied().unwrap_or(false) {
            return;
        }
        let Some(List::Ready { items, .. }) = s.lists.get(&kind) else { return };
        let mut wanted: Vec<(String, String)> = items.iter().filter_map(|i| Some((i.id.clone(), i.icon.clone()?))).collect();
        wanted.retain(|(id, _)| !s.thumbs.contains_key(id));
        if wanted.is_empty() {
            return;
        }
        s.thumbs_loading.insert(kind, true);
        cx.spawn(async move |this, cx| {
            for chunk in wanted.chunks(6) {
                let chunk = chunk.to_vec();
                let got = cx
                    .background_executor()
                    .spawn(async move { chunk.into_iter().filter_map(|(id, url)| Some((id, store::thumbnail(&url)?))).collect::<Vec<_>>() })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    if let Some(s) = this.store.as_mut() {
                        s.thumbs.extend(got);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, _| {
                if let Some(s) = this.store.as_mut() {
                    s.thumbs_loading.insert(kind, false);
                }
            });
        })
        .detach();
    }

    fn installed(&self, kind: Kind, item: &Item) -> Installed {
        if item.folder.is_empty() {
            return Installed::No;
        }
        let folder = item.folder.to_lowercase();
        match kind {
            Kind::Plugins => {
                let found = self.plugins.iter().find(|p| {
                    std::path::Path::new(&p.dir).file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == folder)
                });
                match found {
                    None => Installed::No,
                    Some(p) if item.version.is_empty() || same_version(&p.version, &item.version) => Installed::Yes,
                    Some(p) => Installed::Other(p.version.clone()),
                }
            }
            Kind::Icons => {
                if crate::icons::is_installed(&item.folder) {
                    Installed::Yes
                } else {
                    Installed::No
                }
            }
            // A profile becomes a copy in the library; it can be added again.
            Kind::Profiles => Installed::No,
        }
    }

    /// Plugins ask first (they are programs); icon packs and profiles install right away.
    fn start_install(&mut self, kind: Kind, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.store.as_mut() {
            if matches!(s.jobs.get(&item.id), Some(Job::Waiting | Job::Downloading { .. })) {
                return;
            }
            s.jobs.insert(item.id.clone(), Job::Waiting);
        }
        cx.notify();
        if kind != Kind::Plugins {
            self.run_install(kind, item, cx);
            return;
        }
        let url = item.download.clone();
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let size = cx.background_executor().spawn(async move { store::size(&url) }).await;
            let detail = format!(
                "{}versão {}{}.\n\nPlugins são programas de terceiros e rodam no seu PC com as suas permissões. Instale só se confiar no autor. O arquivo vem do servidor oficial da Mirabox (StreamDock), por HTTPS.",
                if item.author.is_empty() { String::new() } else { trf("Por {} · ", &[&item.author]) },
                if item.version.is_empty() { "?" } else { &item.version },
                size.map(|b| format!(" · {}", store::human_size(b))).unwrap_or_default(),
            );
            let title = trf("Instalar o plugin \"{}\"?", &[&item.title]);
            let answer = window_handle.update(cx, |_, window, cx| {
                window.prompt(gpui::PromptLevel::Warning, &title, Some(&detail), &[tr("Instalar"), tr("Cancelar")], cx)
            });
            let ok = match answer {
                Ok(rx) => rx.await == Ok(0),
                Err(_) => false,
            };
            let _ = this.update(cx, |this, cx| {
                if ok {
                    this.run_install(kind, item, cx);
                } else if let Some(s) = this.store.as_mut() {
                    s.jobs.remove(&item.id);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run_install(&mut self, kind: Kind, item: Item, cx: &mut Context<Self>) {
        let (done, total) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        if let Some(s) = self.store.as_mut() {
            s.jobs.insert(item.id.clone(), Job::Downloading { done: done.clone(), total: total.clone() });
        }
        cx.notify();
        let id = item.id.clone();
        let name = item.title.clone();
        // Profile keys that use an installed plugin keep working.
        let plugin_actions: HashMap<String, String> =
            self.plugins.iter().flat_map(|p| p.actions.iter().map(move |a| (a.uuid.to_lowercase(), p.uuid.clone()))).collect();
        let task = cx.background_executor().spawn(async move {
            let zip = store::download(&item, kind, |d, t| {
                done.store(d, Ordering::Relaxed);
                total.store(t.unwrap_or(0), Ordering::Relaxed);
            })?;
            let result = match kind {
                Kind::Plugins => crate::plugin_install::install(&zip).map(|_| Outcome::Installed),
                Kind::Icons => crate::icons::import(&zip).map(|_| Outcome::Installed),
                Kind::Profiles => {
                    let tag: String = format!("store{}", item.id).chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                    crate::import::import_archive(&zip, &tag, plugin_actions).map(|(mut profile, unsupported)| {
                        profile.name = item.title.clone();
                        Outcome::Profile(profile, unsupported)
                    })
                }
            };
            let _ = std::fs::remove_file(&zip);
            result
        });
        // Repaint the progress bar while the download runs.
        let ticker_id = id.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let busy = this
                .update(cx, |this, cx| {
                    cx.notify();
                    this.store.as_ref().is_some_and(|s| matches!(s.jobs.get(&ticker_id), Some(Job::Downloading { .. })))
                })
                .unwrap_or(false);
            if !busy {
                break;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let job = match &result {
                    Ok(_) => Job::Done,
                    Err(e) => Job::Failed(e.clone()),
                };
                if let Some(s) = this.store.as_mut() {
                    s.jobs.insert(id.clone(), job);
                }
                match (result, kind) {
                    (Ok(Outcome::Profile(profile, unsupported)), _) => {
                        let keys: usize = profile.pages.iter().map(|p| p.keys.iter().flatten().count()).sum();
                        this.push_log(trf("Loja: perfil \"{}\" adicionado ({} teclas)", &[&name, &keys]));
                        if !unsupported.is_empty() {
                            this.push_log(trf("⚠ Sem ação no Portfifine (mantidas só com imagem/título): {}", &[&(unsupported.join(", "))]));
                        }
                        this.send(Edit::ImportProfile { profile });
                        let extra = if unsupported.is_empty() { String::new() } else { trf(" · {} sem equivalente (veja o registro)", &[&(unsupported.len())]) };
                        this.show_notice(trf("Perfil \"{}\" adicionado e ativado ({}){}", &[&name, &(super::teclas(keys)), &extra]), false, cx);
                    }
                    (Ok(_), Kind::Plugins) => {
                        this.send(Edit::ReloadPlugins);
                        this.push_log(trf("Loja: plugin \"{}\" instalado", &[&name]));
                        this.show_notice(trf("Plugin \"{}\" instalado: as ações já estão na biblioteca", &[&name]), false, cx);
                    }
                    (Ok(_), _) => {
                        this.packs = Some(crate::icons::scan());
                        this.pack_filter = None;
                        this.push_log(trf("Loja: pacote \"{}\" instalado", &[&name]));
                        this.show_notice(trf("Pacote \"{}\" instalado: veja na aba Ícones", &[&name]), false, cx);
                    }
                    (Err(e), _) => this.show_error(trf("\"{}\" não foi instalado: {}", &[&name, &e]), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn store_screen(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(s) = self.store.as_ref() else { return panel() };
        let kind = s.kind;
        let query = s.search.read(cx).text().trim().to_lowercase();

        let mut kinds = div().flex().items_center().gap_1();
        for (n, (k, label)) in [(Kind::Plugins, tr("Plugins")), (Kind::Icons, tr("Ícones")), (Kind::Profiles, tr("Perfis"))].into_iter().enumerate() {
            kinds = kinds.child(tab(("store-kind", n), label, kind == k).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.open_store(k, cx);
            })));
        }
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .id("store-back")
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(SURFACE_HI)).text_color(rgb(TEXT)))
                            .child(crate::ui_icons::icon("chevron-left").text_color(rgb(MUTED)))
                            .child(tr("Voltar ao deck"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_store(cx))),
                    )
                    .child(div().text_lg().font_weight(gpui::FontWeight::BOLD).child(tr("Loja")))
                    .child(kinds),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(220.)).child(s.search.clone()))
                    .child(chip("store-popular", tr("Mais baixados"), !s.recent).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(s) = this.store.as_mut() {
                            s.recent = false;
                        }
                        cx.notify()
                    })))
                    .child(chip("store-recent", tr("Mais recentes"), s.recent).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(s) = this.store.as_mut() {
                            s.recent = true;
                        }
                        cx.notify()
                    })))
                    .child(
                        div()
                            .id("store-refresh")
                            .p_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(SURFACE_HI)))
                            .tooltip(tip(tr("Buscar a lista de novo")))
                            .child(crate::ui_icons::icon("repeat").text_color(rgb(MUTED)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.load_catalog(kind, true, cx))),
                    ),
            );

        let body: gpui::AnyElement = match s.lists.get(&kind) {
            None | Some(List::Loading) => centered(hint(tr("Carregando a loja…"))).into_any_element(),
            Some(List::Failed(e)) => centered(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(div().text_sm().child(tr("Não foi possível abrir a loja")))
                    .child(hint(format!("{e}. Confira a internet e tente de novo.")))
                    .child(button("store-retry", tr("Tentar de novo")).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.load_catalog(kind, true, cx)))),
            )
            .into_any_element(),
            Some(List::Ready { items, stale }) => self.store_grid(kind, items, *stale, &query, cx).into_any_element(),
        };

        panel().flex_1().min_w_0().min_h_0().flex().flex_col().overflow_hidden().child(header).child(body)
    }

    fn store_grid(&self, kind: Kind, items: &[Item], stale: bool, query: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.as_ref().expect("store open");
        // Categories in catalog order, with counts.
        let mut cats: Vec<(String, usize)> = Vec::new();
        for i in items.iter().filter(|i| !i.category.is_empty()) {
            match cats.iter_mut().find(|(c, _)| *c == i.category) {
                Some((_, n)) => *n += 1,
                None => cats.push((i.category.clone(), 1)),
            }
        }
        let mut chips = div().flex().flex_wrap().gap_2().child(
            chip("cat-all", trf("Todas ({})", &[&(items.len())]), s.category.is_none()).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some(s) = this.store.as_mut() {
                    s.category = None;
                }
                cx.notify()
            })),
        );
        for (n, (c, count)) in cats.into_iter().enumerate() {
            let active = s.category.as_deref() == Some(c.as_str());
            let label = category_label(kind, &c);
            chips = chips.child(chip(("cat", n), format!("{label} ({count})"), active).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(s) = this.store.as_mut() {
                    s.category = if active { None } else { Some(c.clone()) };
                }
                cx.notify()
            })));
        }

        let mut shown: Vec<&Item> = items
            .iter()
            .filter(|i| s.category.as_ref().is_none_or(|c| *c == i.category))
            .filter(|i| query.is_empty() || [&i.title, &i.author, &i.description, &i.category].iter().any(|t| t.to_lowercase().contains(query)))
            .collect();
        if s.recent {
            shown.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.downloads.cmp(&a.downloads)));
        } else {
            shown.sort_by(|a, b| b.downloads.cmp(&a.downloads));
        }
        if kind == Kind::Profiles {
            // 15-key layouts (like the D6) first; the order above is kept within each group.
            shown.sort_by_key(|i| !i.category.starts_with("293"));
        }

        let mut grid = div().flex().flex_wrap().gap_3();
        for item in &shown {
            grid = grid.child(self.store_card(kind, item, cx));
        }
        let note = if stale {
            tr("Sem conexão com a loja: mostrando a última lista salva.")
        } else if kind == Kind::Profiles {
            tr("Perfis prontos da Mirabox. Cada um vira um perfil novo no Portfifine; nada do que você já tem é alterado.")
        } else {
            tr("Catálogo da Mirabox (o mesmo da loja da Fifine). Os arquivos só vêm do servidor oficial deles, por HTTPS.")
        };
        div().id("store-scroll").flex_1().min_h_0().overflow_y_scroll().p_4().child(
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(div().text_xs().text_color(rgb(if stale { WARN } else { MUTED })).child(note))
                .child(chips)
                .child(if shown.is_empty() { hint(tr("Nada encontrado.")).into_any_element() } else { grid.into_any_element() }),
        )
    }

    fn store_card(&self, kind: Kind, item: &Item, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.as_ref().expect("store open");
        let thumb = s.thumbs.get(&item.id).cloned();
        let installed = self.installed(kind, item);

        let action: gpui::AnyElement = match (s.jobs.get(&item.id), &installed) {
            (Some(Job::Waiting), _) => status(MUTED, tr("Preparando…")).into_any_element(),
            (Some(Job::Downloading { done, total }), _) => {
                let (d, t) = (done.load(Ordering::Relaxed), total.load(Ordering::Relaxed));
                let frac = if t > 0 { (d as f32 / t as f32).clamp(0., 1.) } else { 0. };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(90.))
                            .h_1p5()
                            .rounded_full()
                            .bg(rgb(SURFACE_HI))
                            .child(div().h_full().rounded_full().bg(rgb(ACCENT)).w(gpui::relative(frac.max(0.04)))),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(if t > 0 { format!("{:.0}%", frac * 100.) } else { store::human_size(d) }))
                    .into_any_element()
            }
            (Some(Job::Done), _) if kind == Kind::Profiles => status(OK, tr("Adicionado")).into_any_element(),
            (Some(Job::Done), _) | (None, Installed::Yes) => status(OK, tr("Instalado")).into_any_element(),
            (Some(Job::Failed(e)), _) => {
                let item = item.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().id(SharedString::from(format!("err-{}", item.id))).tooltip(tip(e.clone())).child(status(ERROR, tr("Falhou"))))
                    .child(install_button(&item.id, tr("Tentar de novo")).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.start_install(kind, item.clone(), window, cx)
                    })))
                    .into_any_element()
            }
            (None, Installed::Other(v)) => {
                let item = item.clone();
                install_button(&item.id, tr("Atualizar"))
                    .tooltip(tip(trf("Você tem a versão {}; a loja tem a {}", &[&v, &item.version])))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.start_install(kind, item.clone(), window, cx)))
                    .into_any_element()
            }
            (None, Installed::No) => {
                let item = item.clone();
                install_button(&item.id, if kind == Kind::Profiles { tr("Adicionar") } else { tr("Instalar") })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.start_install(kind, item.clone(), window, cx)))
                    .into_any_element()
            }
        };

        let mut about = item.description.clone();
        if !item.compatibility.is_empty() {
            about.push_str("\n\n");
            about.push_str(&item.compatibility);
        }
        let meta = [
            (!item.author.is_empty()).then(|| trf("por {}", &[&item.author])),
            (!item.version.is_empty()).then(|| format!("v{}", item.version)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let help = item.help.clone();
        let fallback = match kind {
            Kind::Plugins => "layers",
            Kind::Icons => "image",
            Kind::Profiles => "keyboard",
        };

        div()
            .id(SharedString::from(format!("card-{}", item.id)))
            .w(px(CARD_W))
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_xl()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .size_12()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_lg()
                            .overflow_hidden()
                            .bg(rgb(SURFACE_HI))
                            .map(|d| match thumb {
                                Some(p) => d.child(gpui::img(p).size_full().object_fit(gpui::ObjectFit::Contain)),
                                None => d.child(crate::ui_icons::icon(fallback).size_5().text_color(rgb(MUTED))),
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).overflow_hidden().whitespace_nowrap().text_ellipsis().child(item.title.clone()))
                            .child(div().text_xs().text_color(rgb(MUTED)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(meta))
                            .child(div().text_xs().text_color(rgb(ACCENT)).child(category_label(kind, &item.category))),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("about-{}", item.id)))
                    .h(px(34.))
                    .text_xs()
                    .text_color(rgb(KEY_TEXT))
                    .line_clamp(2)
                    .text_ellipsis()
                    .overflow_hidden()
                    .tooltip(tip(about))
                    .child(item.description.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("{} downloads", store::human_count(item.downloads)))
                            .when_some(help, |d, url| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("help-{}", item.id)))
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(rgb(TEXT)))
                                        .tooltip(tip(url.clone()))
                                        .child(tr("Ajuda"))
                                        .on_click(move |_, _, _| {
                                            let _ = std::process::Command::new("explorer").arg(&url).spawn();
                                        }),
                                )
                            }),
                    )
                    .child(action),
            )
    }
}

fn install_button(id: &str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(format!("install-{id}")))
        .px_3()
        .py_1()
        .rounded_lg()
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .bg(rgb(ACCENT))
        .text_color(rgb(0xffffff))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .child(label)
}

/// Profile categories are device codes; say what they mean for the D6.
fn category_label(kind: Kind, category: &str) -> String {
    if kind != Kind::Profiles {
        return category.to_string();
    }
    let up = category.to_uppercase();
    if up.starts_with("293") {
        format!("{category} · 15 teclas, como o D6")
    } else if up == "N3" {
        tr("N3 · 6 teclas e botões").to_string()
    } else {
        category.to_string()
    }
}

fn centered(content: impl IntoElement) -> gpui::Div {
    div().flex_1().flex().items_center().justify_center().p_8().child(content)
}

/// "1.5.260827" vs "v1.5.260827 " → same.
fn same_version(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().trim_start_matches(['v', 'V']).trim().to_string();
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_compare_loosely() {
        assert!(super::same_version("v2.0.0", "2.0.0 "));
        assert!(!super::same_version("1.0.0", "2.0.0"));
    }
}
