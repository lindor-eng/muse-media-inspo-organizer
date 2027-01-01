//! What the dialogs have in common.

use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    AnyElement, App, Div, FontWeight, HighlightStyle, Hsla, MouseButton, Pixels, Point,
    SharedString, Stateful, StyledText, Task, Window, anchored, canvas, deferred, div, fill,
    prelude::*, px,
};
use muse_core::Muse;

use crate::tabbing::*;
use crate::theme::*;

/// Runs `work` away from the window. The steps it goes through come first, then how it ended.
pub fn away<S: Send + 'static, T: Send + 'static>(
    muse: &Muse,
    cx: &App,
    work: impl FnOnce(&Muse, &mut dyn FnMut(S)) -> T + Send + 'static,
) -> (UnboundedReceiver<S>, Task<T>) {
    let (say, steps) = unbounded();
    let muse = muse.clone();
    let ending =
        cx.background_spawn(async move { work(&muse, &mut |step| drop(say.unbounded_send(step))) });
    (steps, ending)
}

/// Blurs everything already drawn, all over the window, as our copy of GPUI's renderer does for a
/// colour with a hue below zero.
fn blurred(by: Pixels) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if cfg!(target_os = "macos") {
                let by = by * (f32::from(window.rem_size()) / 16.) * window.scale_factor();
                let asked = Hsla {
                    h: -f32::from(by),
                    s: 0.,
                    l: 0.,
                    a: 0.001,
                };
                window.paint_quad(fill(bounds, asked));
            }
        },
    )
    .absolute()
    .size_full()
}

/// What's behind a dialog, over everything else. Pressing it, and not the dialog, is `gone`.
pub fn backdrop(
    id: &'static str,
    dark: Hsla,
    order: usize,
    gone: Option<impl Fn(&mut Window, &mut App) + 'static>,
    dialog: impl IntoElement,
    window: &Window,
) -> impl IntoElement {
    let all = window.viewport_size();
    deferred(
        anchored().position(Point::default()).child(
            div()
                .w(all.width)
                .h(all.height)
                .id(id)
                .occlude()
                .child(blurred(px(8.)))
                .child(div().absolute().size_full().bg(dark))
                .flex()
                .items_center()
                .justify_center()
                .when_some(gone, |behind, gone| {
                    behind.on_mouse_down(MouseButton::Left, move |_, window, cx| gone(window, cx))
                })
                .child(
                    div().part(part::DIALOGS + order as isize).child(
                        div()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(div().id("dialog").starts(false).child(dialog)),
                    ),
                ),
        ),
    )
    .with_priority(order)
}

/// Filled in as far as `done` of `total`, catching up over 200 ms.
pub fn progress_bar(
    id: &'static str,
    done: usize,
    total: usize,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let part = if total > 0 {
        (done as f32 / total as f32 * 100.).round() / 100.
    } else {
        0.
    };
    let part = ease_to(
        id,
        part,
        Duration::from_millis(200),
        ease_in_out,
        window,
        cx,
    );
    div()
        .w_full()
        .h(r(6.))
        .rounded_full()
        .bg(c(GRAY_700))
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(c(BLUE_500))
                .w(gpui::relative(part)),
        )
}

/// Chromium's, in our blue.
pub fn checkbox(ticked: bool) -> Div {
    div()
        .flex_none()
        .size(r(13.))
        .rounded(r(2.5))
        .flex()
        .items_center()
        .justify_center()
        .map(|square| {
            if ticked {
                let tick = crate::theme::icon("tick", 11.).text_color(gpui::white());
                square.bg(srgb(0x0160f2)).child(tick)
            } else {
                square
                    .bg(srgb(0x3b3b3b))
                    .border(r(1.))
                    .border_color(srgb(0x858585))
            }
        })
}

// MARK: - The AI's and the updater's

/// Their card, with a purple sign beside the title.
pub fn sheet(
    sign: &str,
    title: &'static str,
    about: &'static str,
    close: Option<Stateful<Div>>,
    window: &Window,
) -> Div {
    let badge = div()
        .size(r(40.))
        .flex_none()
        .rounded(r(12.))
        .bg(ca(PURPLE_500, 0.2))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(sign, 20.).text_color(c(PURPLE_400)));
    let names = div()
        .flex_1()
        .child(
            div()
                .text_size(r(18.))
                .line_height(r(28.))
                .semibold()
                .text_color(c(GRAY_100))
                .child(title),
        )
        .child(div().xs().text_color(c(GRAY_500)).child(about));
    let room = window.viewport_size().width - r(32.).to_pixels(window.rem_size());
    div()
        .w(r(448.))
        .max_w(room)
        .bg(c(GRAY_900))
        .border(r(1.))
        .border_color(c(GRAY_800))
        .rounded(r(16.))
        .drop_2xl()
        .p(r(32.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(r(12.))
                .mb(r(16.))
                .child(badge)
                .child(names)
                .children(close),
        )
}

/// The backdrop behind a `sheet`, which pressing doesn't close.
pub fn behind(
    id: &'static str,
    order: usize,
    sheet: impl IntoElement,
    window: &Window,
) -> AnyElement {
    let gone = None::<fn(&mut Window, &mut App)>;
    backdrop(id, ca(GRAY_950, 0.9), order, gone, sheet, window).into_any_element()
}

pub fn cross(id: &'static str, size: f32, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    hot(id, window, cx, |button, t| {
        let color = mix(c(GRAY_500), c(GRAY_300), t);
        button.flex_none().child(icon("x", size).text_color(color))
    })
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// What the dialog is for.
    Main,
    /// The same, less tall.
    Again,
    Plain,
    /// Just words.
    Quiet,
}

/// A button as wide as the sheet.
pub fn wide(
    kind: Kind,
    sign: Option<(&'static str, f32)>,
    label: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let label = label.into();
    hot(label.clone(), window, cx, |button, t| {
        let text = match kind {
            Kind::Main | Kind::Again => gpui::white(),
            Kind::Plain => c(GRAY_200),
            Kind::Quiet => mix(c(GRAY_500), c(GRAY_300), t),
        };
        let button = button
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(r(8.))
            .px(r(16.))
            .rounded(r(8.))
            .text_color(text);
        let button = match kind {
            Kind::Main | Kind::Again => button.bg(mix(c(PURPLE_600), c(PURPLE_500), t)),
            Kind::Plain => button.bg(mix(c(GRAY_800), c(GRAY_700), t)),
            Kind::Quiet => button,
        };
        let button = match kind {
            Kind::Main => button.py(r(12.)).sm().medium(),
            Kind::Again | Kind::Plain => button.py(r(10.)).sm().medium(),
            Kind::Quiet => button.mt(r(8.)).py(r(8.)).xs(),
        };
        button
            .children(sign.map(|(name, size)| icon(name, size).text_color(text)))
            .child(label)
    })
}

/// What went wrong, and in small what someone helping would ask for.
pub fn trouble(color: u32, why: impl Into<SharedString>, detail: Option<&str>) -> Div {
    let words = div()
        .flex_1()
        .min_w_0()
        .child(para(why.into()))
        .children(detail.map(|detail| {
            div()
                .mt(r(8.))
                .xs()
                .font_family(crate::theme::MONO)
                .text_color(c(GRAY_600))
                .child(detail.to_string())
        }));
    div()
        .flex()
        .items_start()
        .gap(r(12.))
        .py(r(8.))
        .mb(r(20.))
        .child(icon("alert_triangle", 18.).text_color(c(color)).mt(r(2.)))
        .child(words)
}

pub fn para(text: impl IntoElement) -> Div {
    div().sm().text_color(c(GRAY_400)).child(text)
}

/// Small words in the middle, under a button.
pub fn aside(text: &'static str) -> Div {
    div().xs().text_color(c(GRAY_600)).text_center().child(text)
}

/// Something turning beside what's being done.
pub fn doing(text: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(r(8.))
        .py(r(24.))
        .sm()
        .text_color(c(GRAY_400))
        .child(spinning(
            icon("loader2", 16.).text_color(c(GRAY_400)),
            "doing",
            1.,
        ))
        .child(text)
}

/// A green tick over `text`.
pub fn finished(text: &'static str, more: Option<&'static str>) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .py(r(16.))
        .child(
            div()
                .size(r(48.))
                .rounded_full()
                .bg(ca(GREEN_500, 0.2))
                .flex()
                .items_center()
                .justify_center()
                .mb(r(12.))
                .child(icon("check", 24.).text_color(c(GREEN_400))),
        )
        .child(div().sm().text_color(c(GRAY_300)).child(text))
        .children(more.map(|more| {
            div()
                .mt(r(4.))
                .xs()
                .text_color(c(GRAY_500))
                .text_center()
                .child(more)
        }))
}

/// "6.1 GB", "274 MB".
pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / (1024. * 1024.);
    match bytes {
        0 => String::new(),
        _ if mb >= 1024. => format!("{:.1} GB", mb / 1024.),
        _ => format!("{mb:.0} MB"),
    }
}

/// How a download is going, with `what` it's doing under the bar.
pub fn download(
    done: u64,
    total: u64,
    what: String,
    unsized_: String,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let part = percent(done, total) as f32 / 100.;
    let part = ease_to(
        "downloaded",
        part,
        Duration::from_millis(300),
        ease_in_out,
        window,
        cx,
    );
    let turning = spinning(
        icon("loader2", 10.).text_color(c(GRAY_500)),
        "downloading",
        1.,
    );
    let amount = if total > 0 {
        format!("{} / {}", size(done), size(total))
    } else {
        unsized_
    };
    div()
        .child(
            div()
                .w_full()
                .h(r(8.))
                .mb(r(8.))
                .rounded_full()
                .bg(c(GRAY_800))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(c(PURPLE_500))
                        .w(gpui::relative(part)),
                ),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .xs()
                .text_color(c(GRAY_500))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(r(6.))
                        .child(turning)
                        .child(what),
                )
                .child(amount),
        )
}

pub fn percent(done: u64, total: u64) -> u32 {
    if total == 0 {
        return 0;
    }
    (done as f64 / total as f64 * 100.).round() as u32
}

/// Text in one flow, with the parts marked so heavier.
pub fn some_bold(parts: &[(&str, bool)], weight: FontWeight, color: Option<Hsla>) -> StyledText {
    let mut text = String::new();
    let mut heavier = vec![];
    for (part, bold) in parts {
        let from = text.len();
        text.push_str(part);
        if *bold {
            let style = HighlightStyle {
                font_weight: Some(weight),
                color,
                ..Default::default()
            };
            heavier.push((from..text.len(), style));
        }
    }
    StyledText::new(text).with_highlights(heavier)
}
