//! Colours and small reusable building blocks for the editor.

use gpui::{div, prelude::*, px, rgb, AnyView, App, Div, SharedString, Stateful, Window};

pub const BG: u32 = 0x0e0f12;
pub const CANVAS: u32 = 0x121418;
pub const PANEL: u32 = 0x16181d;
pub const SURFACE: u32 = 0x1e2127;
pub const SURFACE_HI: u32 = 0x262a31;
pub const BORDER: u32 = 0x2a2e36;
pub const TEXT: u32 = 0xe8e9ec;
pub const MUTED: u32 = 0x8b909a;
pub const ACCENT: u32 = 0x5b8cff;
pub const ACCENT_BG: u32 = 0x1d2b4f;
pub const OK: u32 = 0x3ecf8e;
pub const WARN: u32 = 0xf2a33a;
pub const ERROR: u32 = 0xf06060;
/// Folders on the canvas and their breadcrumb.
pub const FOLDER: u32 = 0xf2c14e;
/// Secondary text drawn on top of a key.
pub const KEY_TEXT: u32 = 0xd0d3da;
/// The deck body around the keys.
pub const DECK: u32 = 0x08090b;
pub const DECK_EDGE: u32 = 0x23262d;

pub const KEY_COLORS: &[u32] = &[
    0x2b2f38, 0x111214, 0xd64545, 0xe07a2e, 0xd9b52c, 0x3aa564, 0x2f8f9d, 0x3b6fd6, 0x7a4fd1, 0xc2439b,
];

/// Pill button; `active` highlights it.
pub fn chip(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_full()
        .text_sm()
        .border_1()
        .border_color(rgb(if active { ACCENT } else { BORDER }))
        .bg(rgb(if active { ACCENT_BG } else { SURFACE }))
        .text_color(rgb(if active { 0xffffff } else { TEXT }))
        .cursor_pointer()
        .hover(|s| s.border_color(rgb(ACCENT)))
        .child(label.into())
}

/// Rectangular secondary button.
pub fn button(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1p5()
        .rounded_lg()
        .text_sm()
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(BORDER))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SURFACE_HI)))
        .child(label.into())
}

/// Small square icon button (↑ ↓ ✕ …).
pub fn icon_button(id: impl Into<gpui::ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size_7()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .text_sm()
        .text_color(rgb(MUTED))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SURFACE_HI)).text_color(rgb(TEXT)))
        .child(label)
}

pub fn hint(text: impl Into<SharedString>) -> Div {
    div().text_xs().text_color(rgb(MUTED)).child(text.into())
}

pub fn label(text: impl Into<SharedString>) -> Div {
    div().text_xs().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(MUTED)).child(text.into())
}

/// Titled block inside a panel.
pub fn section(title: impl Into<SharedString>, body: impl IntoElement) -> Div {
    let title: SharedString = title.into();
    div().flex().flex_col().gap_3().child(label(title.to_uppercase())).child(body)
}

pub fn panel() -> Div {
    div().bg(rgb(PANEL)).border_1().border_color(rgb(BORDER)).rounded_2xl()
}

pub fn tab(id: impl Into<gpui::ElementId>, text: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_2()
        .text_sm()
        .border_b_2()
        .border_color(rgb(if active { ACCENT } else { PANEL }))
        .text_color(rgb(if active { TEXT } else { MUTED }))
        .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
        .cursor_pointer()
        .hover(|s| s.text_color(rgb(TEXT)))
        .child(text)
}

/// Hover help: `.tooltip(tip("…"))` on any element with an id.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

pub struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(280.))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(SURFACE_HI))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow_md()
            .text_xs()
            .text_color(rgb(TEXT))
            .font_family("Segoe UI")
            .child(self.0.clone())
    }
}

/// On/off switch with its label on the left.
pub fn switch(id: impl Into<gpui::ElementId>, label_text: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let track = div()
        .w(px(34.))
        .h(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .px(px(3.))
        .rounded_full()
        .bg(rgb(if on { ACCENT } else { SURFACE_HI }))
        .border_1()
        .border_color(rgb(if on { ACCENT } else { BORDER }))
        .when(on, |d| d.justify_end())
        .child(div().size(px(12.)).rounded_full().bg(rgb(if on { 0xffffff } else { MUTED })));
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .text_sm()
        .text_color(rgb(if on { TEXT } else { MUTED }))
        .hover(|s| s.text_color(rgb(TEXT)))
        .child(track)
        .child(label_text.into())
}

/// Coloured dot + short status text.
pub fn status(color: u32, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .text_xs()
        .text_color(rgb(color))
        .child(div().size_1p5().flex_none().rounded_full().bg(rgb(color)))
        .child(text.into())
}

/// Container for a segmented control: `seg_group().child(seg(..)).child(seg(..))`.
pub fn seg_group() -> Div {
    div().flex().gap_0p5().p_0p5().rounded_lg().bg(rgb(BG)).border_1().border_color(rgb(BORDER))
}

/// One option of a segmented control.
pub fn seg(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_2p5()
        .py_1()
        .rounded_md()
        .text_xs()
        .bg(rgb(if active { SURFACE_HI } else { BG }))
        .text_color(rgb(if active { TEXT } else { MUTED }))
        .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
        .cursor_pointer()
        .hover(|s| s.text_color(rgb(TEXT)))
        .child(label.into())
}
