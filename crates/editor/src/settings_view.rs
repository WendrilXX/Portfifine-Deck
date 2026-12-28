//! Profile and System as a full-window screen (they don't need the deck beside them):
//! a rail on the left (the profiles with a miniature of each, or the settings categories) and
//! cards of "what it is → control" rows on the right.
//!
//! Widths are fixed on purpose: percentage widths collapsed inside scrolling areas.

use deckcore::i18n::{tr, trf};
use deckcore::{Behavior, Edit, Profile};
use gpui::{div, prelude::*, px, rgb, AnyElement, ClickEvent, Context, Div, SharedString, Stateful};

use super::{ago, teclas, store_button, DeckStudio, Link, MenuKind, SideTab, Updater, SLEEP_OPTIONS, CORE_EXE};
use crate::theme::*;

const RAIL: f32 = 268.;
const CONTENT: f32 = 720.;
const DANGER_BG: u32 = 0x2a1719;

/// Categories of the System screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SystemPage {
    #[default]
    General,
    Deck,
    Integrations,
    Data,
    About,
}

impl SystemPage {
    const ALL: [SystemPage; 5] = [SystemPage::General, SystemPage::Deck, SystemPage::Integrations, SystemPage::Data, SystemPage::About];

    fn title(self) -> &'static str {
        match self {
            SystemPage::General => tr("Geral"),
            SystemPage::Deck => "Deck",
            SystemPage::Integrations => tr("Integrações"),
            SystemPage::Data => tr("Dados e backup"),
            SystemPage::About => tr("Sobre"),
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            SystemPage::General => tr("Idioma e como o Portfifine começa"),
            SystemPage::Deck => tr("O aparelho conectado, o brilho e a tela"),
            SystemPage::Integrations => tr("Programas que o deck controla"),
            SystemPage::Data => tr("Seus perfis ficam só neste PC"),
            SystemPage::About => tr("Versão, atualizações e eventos"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            SystemPage::General => "settings",
            SystemPage::Deck => "deck",
            SystemPage::Integrations => "layers",
            SystemPage::Data => "folder",
            SystemPage::About => "help",
        }
    }
}

// ---------- building blocks ----------

/// A card: rows separated by hairlines.
fn card() -> Div {
    div().flex().flex_col().rounded_xl().bg(rgb(PANEL)).border_1().border_color(rgb(BORDER))
}

/// Small heading above a card.
fn heading(text: &'static str) -> Div {
    div().pt_2().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(text)
}

/// "What it is" on the left, its control on the right. `first` rows have no line above.
fn row(first: bool, title: impl Into<SharedString>, detail: impl Into<SharedString>, control: impl IntoElement) -> Div {
    let detail: SharedString = detail.into();
    div()
        .flex()
        .items_center()
        .gap_6()
        .px_5()
        .py_4()
        .when(!first, |d| d.border_t_1().border_color(rgb(BORDER)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().child(title.into()))
                .when(!detail.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(detail))),
        )
        .child(div().flex_none().child(control))
}

/// Rounded status with a dot.
fn pill(color: u32, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .px_2p5()
        .py_1()
        .rounded_full()
        .bg(rgb(SURFACE))
        .text_xs()
        .child(div().size_2().flex_none().rounded_full().bg(rgb(color)))
        .child(text.into())
}

/// Primary (filled) button.
fn primary(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    button(id, label).bg(rgb(ACCENT)).border_color(rgb(ACCENT)).text_color(rgb(0xffffff)).hover(|s| s.bg(rgb(ACCENT)).opacity(0.9))
}

/// Top of an integration card: brand tile, name, what it does and the state.
fn integration_header(icon: &'static str, tint: u32, tile_bg: u32, name: &'static str, what: &'static str, color: u32, state: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_5()
        .py_4()
        .child(
            div()
                .size_12()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_xl()
                .bg(rgb(tile_bg))
                .child(crate::ui_icons::icon(icon).size_6().text_color(rgb(tint))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_base().font_weight(gpui::FontWeight::BOLD).child(name))
                .child(div().text_xs().text_color(rgb(MUTED)).child(what)),
        )
        .child(pill(color, state))
}

/// Row of live values.
fn tiles() -> Div {
    div().flex().gap_2().px_5().pb_4()
}

/// One live value; the dot carries its state.
fn tile(label: &'static str, value: String, dot: Option<u32>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2p5()
        .rounded_lg()
        .bg(rgb(SURFACE))
        .child(div().text_xs().text_color(rgb(MUTED)).child(label))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .when_some(dot, |d, color| d.child(div().size_2().flex_none().rounded_full().bg(rgb(color))))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(value)),
        )
}

/// A problem or a next step, in its colour.
fn notice_line(color: u32, text: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .mx_5()
        .mb_4()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(rgb(SURFACE))
        .border_l_2()
        .border_color(rgb(color))
        .text_xs()
        .child(div().flex_1().min_w_0().child(text))
}

/// Invitation to do something: a sentence and its button.
fn cta(text: &'static str, action: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_5()
        .pb_4()
        .child(div().flex_1().min_w_0().text_sm().text_color(rgb(KEY_TEXT)).child(text))
        .child(div().flex_none().child(action))
}

/// The setup area of a card.
fn setup() -> Div {
    div().flex().flex_col().gap_4().px_5().py_4().border_t_1().border_color(rgb(BORDER)).bg(rgb(CANVAS))
}

/// A numbered step, with its control under the text.
fn step(n: u8, text: &'static str, control: Option<AnyElement>) -> Div {
    div()
        .flex()
        .gap_3()
        .child(
            div()
                .size_6()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(rgb(ACCENT_BG))
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(rgb(ACCENT))
                .child(n.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().pt_0p5().text_sm().child(text))
                .children(control),
        )
}

/// The profile's first page as a tiny deck: each used key in the colour of what it does.
fn miniature(profile: &Profile, cell: f32) -> Div {
    let keys = profile.pages.first().map(|p| p.keys.as_slice()).unwrap_or(&[]);
    let mut grid = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(cell * 0.25))
        .p(px(cell * 0.45))
        .rounded(px(cell * 0.55))
        .bg(rgb(DECK))
        .border_1()
        .border_color(rgb(DECK_EDGE));
    for r in 0..3 {
        let mut line = div().flex().gap(px(cell * 0.25));
        for c in 0..5 {
            let color = match keys.get(r * 5 + c).and_then(|k| k.as_ref()) {
                None => SURFACE_HI,
                Some(slot) if slot.appearance.color != deckcore::model::DEFAULT_COLOR => slot.appearance.color,
                Some(slot) => match &slot.tap {
                    Some(Behavior::Folder { .. }) => FOLDER,
                    Some(b) => deckcore::symbol::symbol(b).map(|(_, tint)| tint).unwrap_or(ACCENT),
                    None => ACCENT,
                },
            };
            line = line.child(div().size(px(cell)).rounded(px(cell * 0.25)).bg(rgb(color)));
        }
        grid = grid.child(line);
    }
    grid
}

impl DeckStudio {
    /// Opens Profile or System, refreshing what can change outside the app.
    pub(super) fn open_settings(&mut self, tab: SideTab, cx: &mut Context<Self>) {
        if tab == SideTab::System {
            self.autostart = winsys::autostart_enabled();
            self.autostart_editor = winsys::autostart_shows_editor();
            self.fifine_prompt = winsys::fifine_prompt_enabled();
        }
        self.store_open = false;
        self.side_tab = tab;
        cx.notify();
    }

    /// The whole screen below the title bar.
    pub(super) fn settings_screen(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let profiles = self.side_tab == SideTab::Profile;
        let content: AnyElement = if profiles {
            self.profile_page(cx).into_any_element()
        } else {
            self.system_page_view(cx).into_any_element()
        };
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .child(self.settings_rail(cx))
            .child(
                // One scroll position per page, so switching starts at the top.
                div()
                    .id(SharedString::from(if profiles { "settings-profile".to_string() } else { format!("settings-{:?}", self.system_page) }))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(div().flex().justify_center().px_6().pt_6().pb_8().child(div().w(px(CONTENT)).flex_none().child(content))),
            )
    }

    fn settings_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let profiles = self.side_tab == SideTab::Profile;
        let mut switcher = seg_group();
        for (n, (tab, text)) in [(SideTab::Profile, tr("Perfis")), (SideTab::System, tr("Sistema"))].into_iter().enumerate() {
            switcher = switcher.child(
                seg(("settings-tab", n), text, self.side_tab == tab)
                    .flex_1()
                    .flex()
                    .justify_center()
                    .py_1p5()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_settings(tab, cx))),
            );
        }
        let back = div()
            .id("settings-back")
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_lg()
            .text_sm()
            .text_color(rgb(MUTED))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(SURFACE)).text_color(rgb(TEXT)))
            .child(crate::ui_icons::icon("chevron-left").size_4().text_color(rgb(MUTED)))
            .child(tr("Voltar ao deck"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.side_tab = SideTab::Actions;
                cx.notify()
            }));
        let body: AnyElement = if profiles { self.profile_rail(cx).into_any_element() } else { self.system_rail(cx).into_any_element() };
        div()
            .w(px(RAIL))
            .flex_none()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(back)
            .child(switcher)
            .child(body)
    }

    fn system_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_0p5();
        for (n, page) in SystemPage::ALL.into_iter().enumerate() {
            let active = self.system_page == page;
            let badge = page == SystemPage::About && matches!(self.updater, Updater::Available(_));
            list = list.child(
                div()
                    .id(("system-page", n))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(ACCENT_BG)).font_weight(gpui::FontWeight::SEMIBOLD))
                    .when(!active, |d| d.text_color(rgb(KEY_TEXT)).hover(|s| s.bg(rgb(SURFACE))))
                    .child(crate::ui_icons::icon(page.icon()).size_4().text_color(rgb(if active { ACCENT } else { MUTED })))
                    .child(div().flex_1().child(page.title()))
                    .when(badge, |d| d.child(div().size_2().rounded_full().bg(rgb(ACCENT))))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.system_page = page;
                        cx.notify()
                    })),
            );
        }
        list
    }

    fn profile_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.snap.location.profile;
        let mut list = div().id("rail-profiles").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1();
        for (i, p) in self.snap.library.profiles.iter().enumerate() {
            let active = i == current;
            let id = p.id.clone();
            let mut tags = Vec::new();
            if self.snap.library.default_profile == p.id {
                tags.push(tr("inicial"));
            }
            if !p.apps.is_empty() {
                tags.push(tr("troca sozinho"));
            }
            list = list.child(
                div()
                    .id(("rail-profile", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(if active { ACCENT } else { PANEL }))
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(ACCENT_BG)))
                    .when(!active, |d| d.hover(|s| s.bg(rgb(SURFACE))))
                    .child(miniature(p, 6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(p.name.clone()))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(tags.join(" · "))),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.send(Edit::SelectProfile { id: id.clone() });
                        cx.notify()
                    })),
            );
        }
        let import = |id: &'static str, label: &'static str, help: &'static str| button(id, label).text_xs().flex_1().flex().justify_center().tooltip(tip(help));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(list)
            .child(primary("new-profile", tr("+ Novo perfil")).flex().justify_center().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.send(Edit::AddProfile { name: String::new() });
                cx.notify()
            })))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(div().text_xs().text_color(rgb(MUTED)).child(tr("Trazer perfis de:")))
                    .child(
                        div()
                            .flex()
                            .gap_1p5()
                            .child(store_button("store-profiles").text_xs().flex_1().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.side_tab = SideTab::Actions;
                                this.open_store(crate::store::Kind::Profiles, cx)
                            })))
                            .child(import("import-profiles", "Fifine", tr("Traz os perfis do fifine Control Deck e do Elgato Stream Deck deste PC")).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.import_profiles(cx)),
                            ))
                            .child(import("import-file", tr("Arquivo…"), tr("Um arquivo .portfifine exportado de outro PC")).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.import_profile_file(cx)),
                            )),
                    ),
            )
    }

    // ---------- profile ----------

    fn profile_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.profile_id();
        let index = self.snap.location.profile;
        let profile = &self.snap.library.profiles[index];
        let count = self.snap.library.profiles.len();
        let is_default = self.snap.library.default_profile == id;
        let pages = profile.pages.len();
        let keys: usize = profile.pages.iter().map(|p| p.keys.iter().flatten().count()).sum();
        let meta = format!(
            "{} · {}{}",
            if pages == 1 { tr("1 página").to_string() } else { trf("{} páginas", &[&pages]) },
            teclas(keys),
            if self.snap.auto_switched { tr(" · trocado agora pelo app em foco") } else { "" }
        );

        // Order and the rarely used actions.
        let mut actions = div().flex().items_center().gap_2();
        {
            let id = id.clone();
            actions = actions.child(button("dup-profile", tr("Duplicar")).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.send(Edit::DuplicateProfile { id: id.clone() });
                this.show_notice(tr("Perfil duplicado"), false, cx);
            })));
        }
        actions = actions.child(
            button("export-profile", tr("Exportar…"))
                .tooltip(tip(tr("Gera um arquivo .portfifine com teclas, imagens, GIFs e sons: serve de backup ou para levar a outro PC.")))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.export_profile(cx))),
        );
        if count > 1 {
            for (icon, help, delta, ok) in [("chevron-left", tr("Subir na lista"), -1, index > 0), ("chevron-right", tr("Descer na lista"), 1, index + 1 < count)] {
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
                actions = actions.child(if ok {
                    b.on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::MoveProfile { id: id.clone(), delta })))
                } else {
                    b.opacity(0.35)
                });
            }
        }
        let remove = (count > 1).then(|| {
            let id = id.clone();
            div()
                .id("remove-profile")
                .flex()
                .items_center()
                .gap_1p5()
                .px_3()
                .py_1p5()
                .rounded_lg()
                .text_sm()
                .text_color(rgb(MUTED))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(DANGER_BG)).text_color(rgb(ERROR)))
                .child(crate::ui_icons::icon("trash").size_3p5().text_color(rgb(MUTED)))
                .child(tr("Remover…"))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.remove_profile(id.clone(), window, cx)))
        });

        let header = div()
            .flex()
            .items_center()
            .gap_5()
            .child(miniature(profile, 22.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.profile_name_input.clone())
                    .child(div().text_xs().text_color(rgb(MUTED)).child(meta))
                    .child(div().flex().items_center().justify_between().child(actions).children(remove)),
            );

        // Start-up profile.
        let start = {
            let id = id.clone();
            row(
                true,
                tr("Perfil inicial"),
                if is_default {
                    tr("O deck mostra este perfil ao ligar. Para trocar, abra outro perfil e marque nele.")
                } else {
                    tr("Mostrar este perfil quando o deck liga.")
                },
                switch("profile-default", if is_default { tr("Ligado") } else { tr("Desligado") }, is_default).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, _| {
                        if !is_default {
                            this.send(Edit::SetDefaultProfile { id: id.clone() })
                        }
                    },
                )),
            )
        };

        // Programs that switch to this profile.
        let mut apps = card();
        if profile.apps.is_empty() {
            apps = apps.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .px_5()
                    .py_5()
                    .child(crate::ui_icons::icon("toggle").size_5().text_color(rgb(MUTED)))
                    .child(div().text_sm().child(tr("Nenhum programa ligado a este perfil")))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(tr("Adicione um abaixo: quando ele estiver em foco, o deck troca para cá."))),
            );
        }
        for (n, app) in profile.apps.iter().enumerate() {
            let (id, name) = (id.clone(), app.clone());
            let rest: Vec<String> = profile.apps.iter().filter(|a| **a != name).cloned().collect();
            apps = apps.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_5()
                    .py_2p5()
                    .when(n > 0, |d| d.border_t_1().border_color(rgb(BORDER)))
                    .child(crate::ui_icons::icon("monitor").size_4().text_color(rgb(ACCENT)))
                    .child(div().flex_1().min_w_0().text_sm().child(app.clone()))
                    .child(
                        div()
                            .id(("app-del", n))
                            .p_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(DANGER_BG)))
                            .tooltip(tip(tr("Tirar")))
                            .child(crate::ui_icons::icon("x").size_3p5().text_color(rgb(MUTED)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetProfileApps { id: id.clone(), apps: rest.clone() }))),
                    ),
            );
        }
        let open_apps = self.menu.is_some_and(|(k, _)| k == MenuKind::RunningApps);
        apps = apps.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_5()
                .py_3()
                .border_t_1()
                .border_color(rgb(BORDER))
                .child(
                    primary("app-running", tr("Programas abertos ▾"))
                        .when(open_apps, |d| d.opacity(0.85))
                        .tooltip(tip(tr("Escolher entre os programas abertos agora")))
                        .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                            this.running_apps = winsys::process::windowed_apps();
                            this.menu = Some((MenuKind::RunningApps, ev.position()));
                            cx.notify()
                        })),
                )
                .child(div().flex_1().min_w(px(200.)).child(self.apps_input.clone()))
                .child(button("app-add", tr("Adicionar")).tooltip(tip(tr("Adiciona o nome digitado (Enter também)"))).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        let text = this.apps_input.read(cx).text().to_string();
                        this.add_profile_app(&text, cx)
                    },
                )))
                .child(button("app-pick", tr("Procurar…")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_profile_app(cx)))),
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(header)
            .child(heading(tr("Ao ligar o deck")))
            .child(card().child(start))
            .child(heading(tr("Troca automática")))
            .child(apps)
    }

    // ---------- system ----------

    fn system_page_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.system_page;
        let body: AnyElement = match page {
            SystemPage::General => self.general_page(cx).into_any_element(),
            SystemPage::Deck => self.deck_page(cx).into_any_element(),
            SystemPage::Integrations => self.integrations_page(cx).into_any_element(),
            SystemPage::Data => self.data_page(cx).into_any_element(),
            SystemPage::About => self.about_page(cx).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child(page.title()))
                    .child(div().text_sm().text_color(rgb(MUTED)).child(page.subtitle())),
            )
            .child(body)
    }

    fn general_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.snap.library.language;
        let mut langs = seg_group();
        for (n, l) in deckcore::i18n::Language::ALL.into_iter().enumerate() {
            langs = langs.child(seg(("lang", n), l.label(), current == l).on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetLanguage(l)))));
        }
        let on = self.autostart;
        let show = self.autostart_editor;
        let mut start = card().child(row(
            true,
            tr("Iniciar com o Windows"),
            tr("O deck funciona assim que o PC liga. Também dá para mudar pelo menu do ícone da bandeja."),
            switch("autostart", if on { tr("Ligado") } else { tr("Desligado") }, on).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let result = winsys::sibling_exe(CORE_EXE)
                    .ok_or_else(|| tr("caminho do app desconhecido").to_string())
                    .and_then(|core| winsys::set_autostart(!on, &core));
                match result {
                    Ok(()) => this.autostart = winsys::autostart_enabled(),
                    Err(e) => this.show_error(trf("Não foi possível mudar o início com o Windows: {}", &[&e]), cx),
                }
                cx.notify();
            })),
        ));
        if on {
            start = start.child(row(
                false,
                tr("Abrir esta janela junto"),
                if show { tr("Abre esta janela junto com o Windows.") } else { tr("Começa minimizado, só com o ícone na bandeja.") },
                switch("autostart-editor", if show { tr("Ligado") } else { tr("Desligado") }, show).on_click(cx.listener(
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
                )),
            ));
        }
        let sleep_disp = self.snap.library.sleep_with_display;
        start = start.child(row(
            false,
            tr("Desligar o deck com a tela"),
            tr("Apaga o brilho do deck automaticamente quando o Windows desliga o monitor ou suspende."),
            switch("sleep-with-display", if sleep_disp { tr("Ligado") } else { tr("Desligado") }, sleep_disp).on_click(
                cx.listener(move |this, _: &ClickEvent, _, _cx| {
                    this.send(Edit::SetSleepWithDisplay(!sleep_disp));
                }),
            ),
        ));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(card().child(row(true, tr("Idioma"), tr("Automático segue o idioma do Windows."), langs)))
            .child(heading(tr("Ao ligar o PC")))
            .child(start)
            .child(heading(tr("App da Fifine")))
            .child(card().child(row(
                true,
                tr("Avisar quando ele abrir"),
                tr("Pergunta se pode fechá-lo: os dois controlando o deck fazem as teclas piscarem."),
                switch("fifine-prompt", if self.fifine_prompt { tr("Ligado") } else { tr("Desligado") }, self.fifine_prompt).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        let want = !this.fifine_prompt;
                        match winsys::set_fifine_prompt(want) {
                            Ok(()) => this.fifine_prompt = winsys::fifine_prompt_enabled(),
                            Err(e) => this.show_error(trf("Não foi possível salvar o aviso da Fifine: {}", &[&e]), cx),
                        }
                        cx.notify()
                    },
                )),
            )))
            .child(div().pt_1().text_xs().text_color(rgb(MUTED)).child(tr("Fechar esta janela não para o deck: ele continua funcionando pelo ícone da bandeja, usando pouca memória.")))
    }

    fn deck_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let serial = match &self.link {
            Link::Online(Some(s)) => s.clone(),
            _ => "—".into(),
        };
        let (dot, state) = match &self.link {
            Link::Online(_) if self.fifine_running => (WARN, tr("Conectado, mas o app da Fifine também está aberto")),
            Link::Online(_) => (OK, tr("Conectado")),
            Link::Searching if self.usb_slow => (WARN, tr("O Windows está demorando para listar o USB…")),
            Link::Searching if !self.unknown_decks.is_empty() => (ERROR, tr("Deck encontrado, mas este modelo ainda não é conhecido")),
            Link::Searching => (WARN, tr("Procurando… confira o cabo USB")),
            Link::Fifine => (ERROR, tr("O app da Fifine está usando o deck")),
            Link::CoreLost => (ERROR, tr("Reiniciando o núcleo…")),
        };
        let fifine = matches!(self.link, Link::Fifine) || self.fifine_running;
        let fact = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .child(div().text_xs().text_color(rgb(MUTED)).child(label))
                .child(div().text_sm().child(value))
        };
        let profile = &self.snap.library.profiles[self.snap.location.profile];
        let mut hero = card().child(
            div()
                .flex()
                .items_center()
                .gap_6()
                .p_5()
                .child(miniature(profile, 26.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().text_base().font_weight(gpui::FontWeight::BOLD).child(self.model.clone().unwrap_or_else(|| "fifine AmpliGame D6".into())))
                        .child(div().flex().child(pill(dot, state)))
                        .child(div().flex().gap_8().child(fact(tr("Número de série"), serial.clone())).child(fact("Firmware", self.firmware.clone().unwrap_or_else(|| "—".into())))),
                )
                .when(fifine, |d| d.child(primary("sys-close-fifine", tr("Fechar a Fifine")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_fifine(cx))))),
        );
        if self.devices.len() > 1 {
            let preferred = self.snap.library.device.clone();
            let mut list = div().flex().gap_2();
            for (n, s) in self.devices.clone().into_iter().enumerate() {
                let active = preferred.as_deref() == Some(s.as_str()) || (preferred.is_none() && s == serial);
                list = list.child(chip(("dev", n), s.clone(), active).on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetDevice(Some(s.clone()))))));
            }
            hero = hero.child(row(false, tr("Qual deck usar"), tr("Vários decks conectados."), list));
        }

        if self.usb_slow && matches!(self.link, Link::Searching) {
            hero = hero.child(notice_line(
                WARN,
                tr("O Windows está levando muito tempo para listar os dispositivos USB, então o deck ainda não foi encontrado. Isso costuma ser um dispositivo preso: desconecte e reconecte o cabo do deck (ou reinicie o PC).").to_string(),
            ));
        }
        if !self.unknown_decks.is_empty() {
            hero = hero.child(notice_line(
                ERROR,
                trf("Um deck USB {} apareceu, mas esta versão não conhece esse modelo e por isso não o usa. Abra uma issue em github.com/WendrilXX/Portfifine-Deck com esse número (e o resultado de d6_probe) para adicionarmos.", &[&crate::studio::format_ids(&self.unknown_decks)]),
            ));
        }

        // Brightness: ten clickable steps with − / +.
        let brightness = self.snap.library.brightness;
        let mut bar = div().w(px(220.)).flex().gap(px(3.)).h_5().items_center();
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
        let bright = div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon_button("dim", "−").on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetBrightness(brightness.saturating_sub(10))))))
            .child(bar)
            .child(icon_button("bright", "+").on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetBrightness((brightness + 10).min(100))))))
            .child(div().w(px(44.)).text_sm().text_right().child(format!("{brightness}%")));

        let mut sleep = seg_group();
        for (n, (minutes, text)) in SLEEP_OPTIONS.into_iter().enumerate() {
            sleep = sleep.child(
                seg(("sleep", n), tr(text), self.snap.library.sleep_minutes == minutes)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetSleep(minutes)))),
            );
        }
        let sync_rgb = self.snap.library.sync_rgb_with_windows;
        let rgb_sync = seg_group()
            .child(seg("rgb-sync-off", tr("Desativado"), !sync_rgb)
                .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::SetRgbSync(false)))))
            .child(seg("rgb-sync-on", tr("Ativado"), sync_rgb)
                .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.send(Edit::SetRgbSync(true)))));
        let rotation = self.snap.library.rotation;
        let mut turns = seg_group();
        for (n, (deg, text)) in [(0u16, tr("Normal")), (90, "90° ↻"), (180, "180°"), (270, "90° ↺")].into_iter().enumerate() {
            turns = turns.child(seg(("rot", n), text, rotation == deg).on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.send(Edit::SetRotation(deg)))));
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(hero)
            .child(heading(tr("Tela das teclas")))
            .child(
                card()
                    .child(row(true, tr("Brilho"), "", bright))
                    .child(row(false, tr("Desligar a tela após"), tr("Sem uso. O próximo toque só acende."), sleep))
                    .child(row(false, tr("Rotação"), tr("Para usar o deck de lado ou de cabeça para baixo."), turns)),
            )
            // Only for a connected deck whose side strip we can drive.
            .when(self.side_rgb && matches!(self.link, Link::Online(_)), |page| {
                page.child(heading(tr("Iluminação RGB"))).child(
                    card()
                        .child(row(true, tr("Sincronizar RGB com o Windows"), tr("A fita acompanha a cor de destaque do Windows."), rgb_sync))
                        .child(notice_line(MUTED, tr("AmpliGame D6 (rev. 1): pressione duas vezes o botão RGB traseiro para permitir o controle pelo PC.").to_string()))
                        .child(div().px_5().pb_4().text_xs().text_color(rgb(MUTED)).child(tr("Ao desativar, a fita mantém a última cor. Use o botão RGB para voltar aos efeitos do aparelho."))),
                )
            })
    }

    /// Back to the deck with the action library open on this category.
    fn show_actions(&mut self, category: &'static str, cx: &mut Context<Self>) {
        self.side_tab = SideTab::Actions;
        self.library_plugins = false;
        self.expanded.insert(format!("cat:{category}"));
        self.search.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    fn toggle_expanded(&mut self, key: &'static str, cx: &mut Context<Self>) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_string());
        }
        cx.notify();
    }

    /// Footer of an integration: what it puts on the deck, and the way there.
    fn integration_footer(
        &self,
        category: &'static str,
        tags: &[&'static str],
        connection: Option<(&'static str, bool)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = div().flex_1().min_w_0().flex().flex_wrap().gap_1p5();
        for t in tags {
            list = list.child(div().px_2().py_0p5().rounded_md().bg(rgb(SURFACE)).text_xs().text_color(rgb(KEY_TEXT)).child(*t));
        }
        let mut footer = div().flex().items_center().gap_3().px_5().py_3().border_t_1().border_color(rgb(BORDER)).child(list);
        if let Some((key, open)) = connection {
            footer = footer.child(
                div()
                    .id(SharedString::from(format!("{key}-toggle")))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .child(if open { tr("Ocultar conexão") } else { tr("Editar conexão") })
                    .child(crate::ui_icons::icon("chevron-down").size_3().text_color(rgb(MUTED)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_expanded(key, cx))),
            );
        }
        footer.child(
            button(SharedString::from(format!("show-{category}")), tr("Ver ações"))
                .flex_none()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show_actions(category, cx))),
        )
    }

    fn integrations_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.discord_card(cx))
            .child(self.obs_card(cx))
            .child(self.spotify_card(cx))
    }

    fn obs_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.snap.library.obs.enabled;
        let obs = &self.obs;
        let (color, state): (u32, &'static str) = if !enabled {
            (MUTED, tr("Desligado"))
        } else if obs.connected {
            (OK, tr("Conectado"))
        } else {
            (WARN, tr("Sem conexão"))
        };
        let mut c = card().child(integration_header(
            "record",
            deckcore::symbol::tint::OBS,
            0x2c1a1d,
            "OBS Studio",
            tr("Cenas, gravação, transmissão e áudio direto no deck"),
            color,
            state,
        ));
        let open = self.expanded.contains("int-obs");
        if obs.connected && enabled {
            let (rec_color, rec) = match (obs.recording, obs.record_paused) {
                (true, true) => (WARN, tr("Pausada")),
                (true, false) => (ERROR, tr("Gravando")),
                _ => (MUTED, tr("Parada")),
            };
            c = c.child(
                tiles()
                    .child(tile(tr("Cena atual"), if obs.scene.is_empty() { "—".into() } else { obs.scene.clone() }, None))
                    .child(tile(tr("Gravação"), rec.into(), Some(rec_color)))
                    .child(tile(
                        tr("Transmissão"),
                        if obs.streaming { tr("Ao vivo") } else { tr("Parada") }.into(),
                        Some(if obs.streaming { ERROR } else { MUTED }),
                    ))
                    .child(tile(
                        tr("Câmera virtual"),
                        if obs.virtual_cam { tr("Ligada") } else { tr("Desligada") }.into(),
                        Some(if obs.virtual_cam { OK } else { MUTED }),
                    )),
            );
        } else if enabled {
            let why = obs.error.clone().unwrap_or_else(|| tr("Conectando…").into());
            c = c.child(notice_line(WARN, why));
        }
        // Setup: always open while there is something to fix, on demand once connected.
        if open || (enabled && !obs.connected) {
            c = c.child(self.obs_setup(cx));
        } else if !enabled {
            c = c.child(cta(
                tr("Leva 1 minuto: ative o servidor WebSocket no OBS e cole a senha aqui."),
                primary("obs-start", tr("Configurar")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_expanded("int-obs", cx))),
            ));
        }
        let connection = (obs.connected && enabled).then_some(("int-obs", open));
        c.child(self.integration_footer(
            tr("OBS Studio"),
            &[tr("Gravar"), tr("Transmitir"), tr("Trocar de cena"), tr("Fontes"), tr("Áudio")],
            connection,
            cx,
        ))
    }

    fn obs_setup(&self, cx: &mut Context<Self>) -> Div {
        let enabled = self.snap.library.obs.enabled;
        let fields = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(super::field_row(tr("Endereço"), self.obs_host.clone())))
                    .child(div().w(px(120.)).flex_none().child(super::field_row(tr("Porta"), self.obs_port.clone()))),
            )
            .child(super::field_row(tr("Senha"), self.obs_password.clone()))
            .child(
                div()
                    .id("obs-reveal")
                    .flex()
                    .items_center()
                    .gap_1p5()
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
            );
        setup()
            .child(step(1, tr("No OBS, abra Ferramentas → Configurações do servidor WebSocket e ative o servidor."), None))
            .child(step(2, tr("Clique em Mostrar informações de conexão, copie a senha e cole aqui."), Some(fields.into_any_element())))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .when(enabled, |d| d.child(button("obs-off", tr("Desligar")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_obs(false, cx)))))
                    .child(primary("obs-connect", if enabled { tr("Salvar e reconectar") } else { tr("Conectar") }).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.save_obs(true, cx)),
                    )),
            )
    }

    fn discord_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use deckcore::DiscordState as S;
        let d = &self.discord;
        let (color, state): (u32, &'static str) = match d.state {
            S::NotConfigured => (MUTED, tr("Não configurado")),
            S::Closed => (WARN, tr("Discord fechado")),
            S::Elevated => (ERROR, tr("Como administrador")),
            S::Connecting => (WARN, tr("Conectando…")),
            S::NeedsAuthorization => (WARN, tr("Falta autorizar")),
            S::WaitingForApproval => (ACCENT, tr("Aguardando você")),
            S::Ready => (OK, tr("Conectado")),
        };
        let mut c = card().child(integration_header(
            "headphones",
            deckcore::symbol::tint::DISCORD,
            0x1d2146,
            "Discord",
            tr("Mutar, ensurdecer e trocar de canal de voz pelo deck"),
            color,
            state,
        ));
        if let Some(e) = d.error.clone() {
            c = c.child(notice_line(ERROR, e));
        }
        let open = self.expanded.contains("int-discord");
        match d.state {
            S::Ready => {
                let voice = d.voice.as_ref().map(|v| v.name.clone()).filter(|n| !n.is_empty());
                c = c.child(
                    tiles()
                        .child(tile(tr("Conta"), d.user.clone().unwrap_or_else(|| "—".into()), None))
                        .child(tile(
                            tr("Microfone"),
                            if d.mute || d.deaf { tr("Mutado") } else { tr("Ligado") }.into(),
                            Some(if d.mute || d.deaf { ERROR } else { OK }),
                        ))
                        .child(tile(
                            tr("Som"),
                            if d.deaf { tr("Ensurdecido") } else { tr("Ligado") }.into(),
                            Some(if d.deaf { ERROR } else { OK }),
                        ))
                        .child(tile(
                            tr("Canal de voz"),
                            voice.clone().unwrap_or_else(|| tr("Fora de canal").into()),
                            Some(if voice.is_some() { OK } else { MUTED }),
                        )),
                );
            }
            S::Closed => c = c.child(notice_line(WARN, tr("Abra o Discord: o Portfifine conecta sozinho.").into())),
            S::Elevated => {
                c = c.child(notice_line(
                    ERROR,
                    tr("O Discord está rodando como administrador, e o Windows não deixa um programa normal falar com ele. Feche o Discord pela bandeja (botão direito → Sair) e abra de novo normalmente, sem \"Executar como administrador\".").into(),
                ))
            }
            S::NeedsAuthorization => {
                c = c.child(cta(
                    tr("O Discord precisa da sua permissão uma vez."),
                    primary("discord-authorize", tr("Autorizar no Discord")).on_click(cx.listener(|this, _: &ClickEvent, _, _| {
                        this.send_discord(deckcore::DiscordRequest::Authorize)
                    })),
                ))
            }
            S::WaitingForApproval => c = c.child(notice_line(ACCENT, tr("Confirme no Discord: clique em Autorizar na janela que abriu").into())),
            S::NotConfigured if !open => {
                c = c.child(cta(
                    tr("Configuração única de uns 2 minutos, com um app seu no portal do Discord."),
                    primary("discord-start", tr("Configurar")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_expanded("int-discord", cx))),
                ))
            }
            _ => {}
        }
        if open {
            c = c.child(self.discord_setup(cx));
        }
        let connection = (d.state != S::NotConfigured || open).then_some(("int-discord", open));
        c.child(self.integration_footer(
            "Discord",
            &[tr("Mutar"), tr("Ensurdecer"), tr("Entrar no canal"), tr("Sair do canal")],
            connection,
            cx,
        ))
    }

    fn discord_setup(&self, cx: &mut Context<Self>) -> Div {
        let configured = self.discord.state != deckcore::DiscordState::NotConfigured;
        let portal = div()
            .flex()
            .child(button("discord-portal", tr("Abrir o portal do Discord")).on_click(|_, _, cx| cx.open_url("https://discord.com/developers/applications")));
        let redirect = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().px_3().py_1p5().rounded_lg().bg(rgb(BG)).border_1().border_color(rgb(BORDER)).text_sm().font_family("Consolas").child("http://localhost"))
            .child(button("discord-copy", tr("Copiar")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string("http://localhost".into()));
                this.show_notice(tr("Copiado"), false, cx);
            })));
        let fields = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(super::field_row("Client ID", self.discord_client_id.clone()))
            .child(super::field_row(
                if configured { tr("Client Secret (já salvo; cole outro só para trocar)") } else { tr("Client Secret") },
                self.discord_secret.clone(),
            ));
        setup()
            .child(step(1, tr("Crie um aplicativo no portal de desenvolvedores (o nome pode ser Portfifine)."), Some(portal.into_any_element())))
            .child(step(2, tr("Em OAuth2 → Redirects, adicione este endereço e salve:"), Some(redirect.into_any_element())))
            .child(step(3, tr("Ainda em OAuth2, copie o Client ID e o Client Secret e cole aqui:"), Some(fields.into_any_element())))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().flex_1().min_w_0().text_xs().text_color(rgb(MUTED)).child(tr("Guardados criptografados neste PC.")))
                    .when(configured, |d| {
                        d.child(button("discord-forget", tr("Desconectar")).text_color(rgb(ERROR)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.send_discord(deckcore::DiscordRequest::Forget);
                            this.discord_client_id.update(cx, |i, cx| i.set_text("", cx));
                            cx.notify()
                        })))
                    })
                    .child(primary("discord-save", tr("Salvar e conectar")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_discord(cx)))),
            )
    }

    fn spotify_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card()
            .child(integration_header(
                "music",
                deckcore::symbol::tint::AUDIO,
                0x142a1f,
                "Spotify",
                tr("Funciona sozinho com o app do Spotify aberto; não precisa de conta nem de configuração."),
                OK,
                tr("Sem configuração"),
            ))
            .child(self.integration_footer(
                tr("Spotify"),
                &[tr("Tocar/pausar"), tr("Próxima"), tr("Volume"), tr("Capa da música")],
                None,
                cx,
            ))
    }

    fn data_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = |sub: Option<&'static str>| {
            move |_: &ClickEvent, _: &mut gpui::Window, _: &mut gpui::App| {
                if let Some(dir) = winsys::app_dir() {
                    let dir = sub.map(|s| dir.join(s)).unwrap_or(dir);
                    let _ = std::process::Command::new("explorer").arg(dir).spawn();
                }
            }
        };
        let files = card()
            .child(row(true, tr("Pasta de dados"), tr("%APPDATA%\\Portfifine: perfis, imagens, ícones, plugins e registros"), button("open-folder", tr("Abrir")).on_click(open(None))))
            .child(row(false, tr("Registros"), tr("Arquivos de registro para diagnosticar problemas"), button("open-logs", tr("Abrir")).on_click(open(Some("logs")))));

        let mut backups = card();
        if self.backups.is_empty() {
            backups = backups.child(div().px_5().py_4().text_xs().text_color(rgb(MUTED)).child(tr("Nenhuma ainda. Uma é criada quando você restaura o padrão.")));
        }
        for (n, (path, stamp)) in self.backups.iter().take(5).enumerate() {
            let path = path.clone();
            backups = backups.child(row(
                n == 0,
                trf("Cópia de {}", &[&(ago(*stamp))]),
                "",
                button(("backup", n), tr("Restaurar")).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.confirm_restore(path.clone(), window, cx))),
            ));
        }
        let danger = card().border_color(rgb(0x4a2226)).child(row(
            true,
            tr("Restaurar padrão"),
            tr("Apaga perfis, páginas e teclas. Uma cópia de segurança é salva antes."),
            button("reset-all", tr("Restaurar padrão…"))
                .text_color(rgb(ERROR))
                .border_color(rgb(0x4a2226))
                .hover(|s| s.bg(rgb(DANGER_BG)))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.confirm_reset(window, cx))),
        ));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(files)
            .child(heading(tr("Cópias de segurança")))
            .child(backups)
            .child(heading(tr("Zona de risco")))
            .child(danger)
    }

    fn about_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hero = card().child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .p_5()
                .child(crate::ui_icons::logo().size(px(56.)).flex_none())
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(div().text_base().font_weight(gpui::FontWeight::BOLD).child("Portfifine"))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(trf("Versão {}", &[&(env!("CARGO_PKG_VERSION"))]))),
                )
                .child(button("open-github", "GitHub").on_click(|_, _, cx| cx.open_url("https://github.com/WendrilXX/Portfifine-Deck"))),
        );

        let check = |label: &'static str| button("update-check", label).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_update(true, cx)));
        let (title, detail, action): (SharedString, SharedString, Option<AnyElement>) = match &self.updater {
            Updater::Idle => (tr("Atualizações").into(), tr("Veja se há uma versão nova no GitHub.").into(), Some(check(tr("Procurar atualizações")).into_any_element())),
            Updater::Checking => (tr("Atualizações").into(), tr("Procurando…").into(), None),
            Updater::UpToDate => (tr("Você está na versão mais recente.").into(), "".into(), Some(check(tr("Procurar de novo")).into_any_element())),
            Updater::Failed(e) => (tr("Atualizações").into(), e.clone(), Some(check(tr("Tentar de novo")).into_any_element())),
            Updater::Downloading(pct) => (trf("Baixando a atualização… {}%", &[pct]).into(), "".into(), None),
            Updater::Available(release) => {
                let page = release.page.clone();
                (
                    trf("Portfifine {} disponível", &[&release.version]).into(),
                    tr("Seus perfis e configurações são mantidos.").into(),
                    Some(
                        div()
                            .flex()
                            .gap_2()
                            .child(button("update-notes", tr("Novidades")).on_click(move |_, _, cx| cx.open_url(&page)))
                            .child(primary("update-install", tr("Atualizar")).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.install_update(window, cx))))
                            .into_any_element(),
                    ),
                )
            }
        };
        let mut update = card().child(row(true, title, detail, div().children(action)));
        if let Updater::Downloading(pct) = self.updater {
            update = update.child(
                div().px_5().pb_4().child(div().w(px(CONTENT - 40.)).h(px(4.)).rounded_full().bg(rgb(SURFACE_HI)).child(
                    div().h_full().rounded_full().bg(rgb(ACCENT)).w(px((CONTENT - 40.) * pct as f32 / 100.0)),
                )),
            );
        }

        let mut log = card();
        if self.log.is_empty() {
            log = log.child(div().px_5().py_4().text_xs().text_color(rgb(MUTED)).child(tr("Nenhum evento ainda")));
        } else {
            let mut lines = div().flex().flex_col().gap_1().px_5().py_3().text_xs().text_color(rgb(MUTED));
            for line in &self.log {
                lines = lines.child(line.clone());
            }
            log = log.child(lines);
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(hero)
            .child(update)
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .child(heading(tr("Eventos")))
                    .when(!self.log.is_empty(), |d| {
                        d.child(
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
                        )
                    }),
            )
            .child(log)
    }
}
