//! Draws one key of the on-screen deck so it looks like the physical key.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use deckcore::{FaceIcon, KeyFace, KeySlot, SpotifyCommand, TitlePos};
use gpui::{div, img, prelude::*, px, rgb, Div, Image, ImageFormat, ObjectFit};

use crate::edit;
use crate::theme::*;

pub const SIZE: f32 = 104.0;

fn spotify_icon(cmd: SpotifyCommand) -> Arc<Image> {
    static ICONS: OnceLock<Vec<(SpotifyCommand, Arc<Image>)>> = OnceLock::new();
    macro_rules! png {
        ($f:literal) => {
            include_bytes!(concat!("../../../assets/spotify/", $f)).to_vec()
        };
    }
    let icons = ICONS.get_or_init(|| {
        let raw: Vec<(SpotifyCommand, Vec<u8>)> = vec![
            (SpotifyCommand::Open, png!("spotify.png")),
            (SpotifyCommand::PlayPause, png!("playpause.png")),
            (SpotifyCommand::Previous, png!("previous.png")),
            (SpotifyCommand::Next, png!("next.png")),
            (SpotifyCommand::VolumeDown, png!("voldown.png")),
            (SpotifyCommand::VolumeUp, png!("volup.png")),
            (SpotifyCommand::Mute, png!("voldown.png")),
            (SpotifyCommand::NowPlaying, png!("nowplaying.png")),
        ];
        raw.into_iter().map(|(c, b)| (c, Arc::new(Image::from_bytes(ImageFormat::Png, b)))).collect()
    });
    icons.iter().find(|(c, _)| *c == cmd).map(|(_, i)| i.clone()).unwrap_or_else(|| icons[0].1.clone())
}

pub struct KeyState {
    pub selected: bool,
    pub held: bool,
}

/// Visual body of a key (no interaction; the caller adds ids and handlers).
pub fn keycap(face: &KeyFace, slot: Option<&KeySlot>, index: usize, state: KeyState) -> Div {
    let picture: Option<gpui::AnyElement> = match &face.icon {
        FaceIcon::File(path) => Some(img(PathBuf::from(path)).size_full().object_fit(ObjectFit::Cover).into_any_element()),
        FaceIcon::Spotify(cmd) => Some(img(spotify_icon(*cmd)).size_full().into_any_element()),
        FaceIcon::Art(_) => Some(img(spotify_icon(SpotifyCommand::NowPlaying)).size_full().into_any_element()),
        _ => None,
    };
    // Line icon, as the deck draws it (see the core's keyart).
    let symbol: Option<(String, u32)> = match &face.icon {
        FaceIcon::Symbol { name, tint } => Some((name.clone(), *tint)),
        FaceIcon::Back | FaceIcon::PreviousPage => Some(("arrow-left".into(), 0xffffff)),
        FaceIcon::NextPage => Some(("arrow-right".into(), 0xffffff)),
        FaceIcon::Profile => Some(("layers".into(), 0xffffff)),
        FaceIcon::Folder => Some(("folder".into(), 0xf2c14e)),
        _ => None,
    };

    let border = if state.held {
        0xffffff
    } else if state.selected {
        ACCENT
    } else {
        0x2a2e36
    };

    // Keys without a picture of their own let the page background (drawn behind the deck) show.
    let see_through = face.background.is_some();
    let title_color = rgb(face.title_color.unwrap_or(0xffffff));
    let mut key = div()
        .relative()
        .size(px(SIZE))
        .rounded_xl()
        .overflow_hidden()
        .when(!see_through, |d| d.bg(rgb(face.color)))
        .border_2()
        .border_color(rgb(border))
        .when(state.held, |d| d.opacity(0.7))
        .when(face.inactive, |d| d.opacity(0.4))
        .when(state.selected, |d| d.shadow_lg());

    if let Some(p) = picture {
        key = key.child(div().absolute().inset_0().child(p));
        if !face.title.is_empty() {
            let band = div()
                .absolute()
                .left_0()
                .right_0()
                .px_1()
                .py_0p5()
                .when(!face.title_plain, |d| d.bg(gpui::rgba(0x000000c0)))
                .text_xs()
                .text_center()
                .text_color(title_color)
                .overflow_hidden()
                .child(face.title.clone());
            key = key.child(match face.title_pos {
                Some(TitlePos::Top) => band.top_0(),
                Some(TitlePos::Middle) => band.top(px(SIZE / 2.0 - 10.0)),
                _ => band.bottom_0(),
            });
        }
        return key;
    }

    if let Some((name, tint)) = symbol {
        // Icon in the middle (a bit higher with a title), title under it: the physical layout.
        let has_title = !face.title.is_empty();
        let icon = gpui::svg()
            .path(format!("icons/{name}.svg"))
            .size(px(if has_title { 34.0 } else { 41.0 }))
            .text_color(rgb(tint));
        let mut body = div().size_full().flex().flex_col().items_center().justify_center().gap_1p5().px_1().child(icon);
        if has_title {
            body = body.child(
                div()
                    .w_full()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_center()
                    .text_color(title_color)
                    .truncate()
                    .child(face.title.clone()),
            );
        }
        key = key.child(body);
        if slot.is_some_and(|s| s.hold.is_some()) {
            key = key.child(div().absolute().top_1().right_1p5().text_xs().text_color(rgb(WARN)).child("⏱"));
        }
        return key;
    }

    let mut body = div().size_full().flex().flex_col().items_center().gap_1().px_1();
    body = match face.title_pos {
        Some(TitlePos::Top) => body.justify_start().pt_2(),
        Some(TitlePos::Bottom) => body.justify_end().pb_2(),
        _ => body.justify_center(),
    };
    if !face.title.is_empty() {
        body = body.child(
            div()
                .text_base()
                .font_weight(gpui::FontWeight::BOLD)
                .text_center()
                .text_color(title_color)
                .child(face.title.clone()),
        );
    }
    match slot.and_then(|s| s.tap.as_ref()) {
        Some(b) => {
            body = body.child(div().text_xs().text_center().text_color(rgb(KEY_TEXT)).child(edit::summary(b)));
        }
        None if face.title.is_empty() => {
            body = body.child(div().text_sm().text_color(rgb(MUTED)).child(format!("{}", index + 1)));
        }
        _ => {}
    }
    key = key.child(body);
    if slot.is_some_and(|s| s.hold.is_some()) {
        key = key.child(div().absolute().top_1().right_1p5().text_xs().text_color(rgb(WARN)).child("⏱"));
    }
    key
}

/// Floating preview while dragging an action or a key.
pub struct DragPreview {
    pub text: String,
}

impl gpui::Render for DragPreview {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(rgb(ACCENT_BG))
            .border_1()
            .border_color(rgb(ACCENT))
            .text_sm()
            .text_color(rgb(0xffffff))
            .shadow_lg()
            .child(self.text.clone())
    }
}
