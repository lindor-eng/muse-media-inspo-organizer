//! Pieces several parts of the window share.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Anchor, AnyElement, App, Bounds, Context, Div, ElementId, Entity, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle,
    SharedString, Stateful, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};

use crate::input::Input;
use crate::theme::*;

// MARK: - Scrolling

const BAR: f32 = 6.;

struct Grabbed(Option<Pixels>);

/// Something tall, with 1.6.0's thin scrollbar when it doesn't fit. `content` is given the room it
/// has to leave for the bar.
pub fn scroller(
    id: &'static str,
    handle: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
    content: impl FnOnce(gpui::Rems) -> Div,
) -> Div {
    let overflows = handle.max_offset().y > px(0.5);
    let room = if overflows { r(BAR) } else { r(0.) };
    div()
        .relative()
        .size_full()
        .child(
            div()
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(handle)
                .child(content(room)),
        )
        .child(scrollbar(id, handle, overflows, window, cx))
}

pub fn scrollbar(
    id: &'static str,
    handle: &ScrollHandle,
    drawn: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let name = |part: &'static str| ElementId::from((ElementId::from(id), part));
    let grabbed = window.use_keyed_state(name("grabbed"), cx, |_, _| Grabbed(None));
    let over = window.use_keyed_state(name("over"), cx, |_, _| false);
    let view = window.current_view();
    let watch = handle.clone();
    let bar = div().absolute().top_0().right_0().h_full().w(r(BAR)).child(
        // Whether it fits is only known once it's laid out.
        canvas(
            move |_, _, cx| {
                if (watch.max_offset().y > px(0.5)) != drawn {
                    cx.defer(move |cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        ),
    );
    if !drawn {
        return bar;
    }
    let (height, more) = (handle.bounds().size.height, handle.max_offset().y);
    let length = (height * (height / (height + more)))
        .max(px(20.))
        .min(height);
    let travel = height - length;
    let top = travel * (-handle.offset().y / more).clamp(0., 1.);
    let held = grabbed.read(cx).0.is_some();
    let color = if held || *over.read(cx) {
        srgb(0x4b5563)
    } else {
        srgb(0x374151)
    };
    let scroll_to = {
        let handle = handle.clone();
        move |top: Pixels| {
            let part = if travel > px(0.) {
                (top / travel).clamp(0., 1.)
            } else {
                0.
            };
            handle.set_offset(point(handle.offset().x, -more * part));
        }
    };
    let jump = {
        let (handle, scroll_to, grabbed) = (handle.clone(), scroll_to.clone(), grabbed.clone());
        move |event: &MouseDownEvent, _: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            let y = event.position.y - handle.bounds().top();
            let within = if y >= top && y <= top + length {
                y - top
            } else {
                length / 2.
            };
            scroll_to(y - within);
            grabbed.update(cx, |grabbed, cx| {
                grabbed.0 = Some(within);
                cx.notify();
            });
        }
    };
    let origin = handle.bounds().top();
    bar.occlude()
        .on_mouse_down(MouseButton::Left, jump)
        .child(
            div()
                .id(name("thumb"))
                .absolute()
                .top(top)
                .h(length)
                .w_full()
                .rounded(r(3.))
                .bg(color)
                .on_hover(move |hovered, _, cx| {
                    over.update(cx, |over, cx| {
                        *over = *hovered;
                        cx.notify();
                    })
                }),
        )
        .when(held, |bar| {
            bar.child(while_held(
                move |y, _, cx| {
                    scroll_to(y.y - origin - grabbed.read(cx).0.unwrap_or_default());
                    cx.notify(view);
                },
                {
                    let grabbed = window.use_keyed_state(name("grabbed"), cx, |_, _| Grabbed(None));
                    move |_, cx| {
                        grabbed.update(cx, |grabbed, cx| {
                            grabbed.0 = None;
                            cx.notify();
                        })
                    }
                },
            ))
        })
}

/// Follows the mouse anywhere in the window until its button is let go.
pub fn while_held(
    moved: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    let_go: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let let_go = Rc::new(let_go);
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let gone = let_go.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        moved(event.position, window, cx);
                    } else {
                        gone(window, cx);
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase.capture() && event.button == MouseButton::Left {
                    let_go(window, cx);
                }
            });
        },
    )
    .absolute()
}

// MARK: - Sliders

struct Sliding {
    bounds: Bounds<Pixels>,
    held: bool,
    focus: FocusHandle,
}

#[derive(Clone, Copy)]
pub struct Range {
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

/// Chromium's slider with a blue accent. Its thumb is 16 across.
pub fn slider(
    id: &'static str,
    range: Range,
    value: f32,
    window: &mut Window,
    cx: &mut App,
    changed: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let state = window.use_keyed_state(id, cx, |_, cx| Sliding {
        bounds: Bounds::default(),
        held: false,
        focus: cx.focus_handle().tab_stop(true),
    });
    let (held, focus) = (state.read(cx).held, state.read(cx).focus.clone());
    let changed = Rc::new(changed);
    // The light one even in the dark, which the browser chose as blue doesn't show well on the other.
    let (track, edge) = (0xefefef, srgb(0x767676).opacity(0.5));
    let thumb = 16. * f32::from(window.rem_size()) / 16.;
    let part = ((value - range.min) / (range.max - range.min)).clamp(0., 1.);
    let to = {
        let (state, changed) = (state.clone(), changed.clone());
        Rc::new(move |x: Pixels, window: &mut Window, cx: &mut App| {
            let bounds = state.read(cx).bounds;
            let part = (x - bounds.left() - px(thumb / 2.)) / (bounds.size.width - px(thumb));
            let steps = part.clamp(0., 1.) * (range.max - range.min) / range.step;
            let new = (range.min + steps.round() * range.step).min(range.max);
            if new != value {
                changed(new, window, cx);
            }
        })
    };
    let measure = state.clone();
    div()
        .id(id)
        .relative()
        .h(r(16.))
        .flex()
        .items_center()
        .cursor_pointer()
        .track_focus(&focus)
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            let by = match event.keystroke.key.as_str() {
                "left" | "down" => -range.step,
                "right" | "up" => range.step,
                _ => return,
            };
            cx.stop_propagation();
            changed((value + by).clamp(range.min, range.max), window, cx);
        })
        .on_mouse_down(MouseButton::Left, {
            let (state, to) = (state.clone(), to.clone());
            move |event, window, cx| {
                cx.stop_propagation();
                state.update(cx, |state, cx| {
                    state.held = true;
                    cx.notify();
                });
                to(event.position.x, window, cx);
            }
        })
        .child(
            canvas(
                move |bounds, _, cx| measure.update(cx, |state, _| state.bounds = bounds),
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .child(
            div()
                .relative()
                .w_full()
                .h(r(4.))
                .rounded_full()
                .bg(srgb(track))
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(c(BLUE_500))
                        .w(gpui::relative(part)),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded_full()
                        .border(r(1.))
                        .border_color(edge),
                ),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right(r(16.))
                .h_full()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left(gpui::relative(part))
                        .size(r(16.))
                        .rounded_full()
                        .bg(c(BLUE_500)),
                ),
        )
        .when(held, |slider| {
            slider.child(while_held(
                move |at, window, cx| to(at.x, window, cx),
                move |_, cx| {
                    state.update(cx, |state, cx| {
                        state.held = false;
                        cx.notify();
                    })
                },
            ))
        })
}

// MARK: - Menus

/// A right-click menu at the pointer.
pub fn menu(
    at: Point<Pixels>,
    width: f32,
    items: Vec<AnyElement>,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    deferred(
        anchored()
            .position(at)
            .anchor(Anchor::TopLeft)
            .snap_to_window()
            .child(
                div()
                    .id("menu")
                    .occlude()
                    .min_w(r(width))
                    .py(r(4.))
                    .bg(c(GRAY_800))
                    .border(r(1.))
                    .border_color(c(GRAY_700))
                    .rounded(r(8.))
                    .drop_xl()
                    .on_mouse_down_out(move |_, window, cx| close(window, cx))
                    .children(items),
            ),
    )
    .with_priority(50)
    .into_any_element()
}

/// A line in a menu.
pub fn choice(
    id: impl Into<ElementId>,
    picture: Option<&str>,
    label: impl Into<SharedString>,
    color: u32,
    window: &mut Window,
    cx: &mut App,
    action: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let picture = picture.map(|name| icon(name, 12.).text_color(c(color)));
    hot(id, window, cx, |row, t| {
        row.w_full()
            .flex()
            .items_center()
            .gap(r(8.))
            .px(r(12.))
            .py(r(6.))
            .sm()
            .text_color(c(color))
            .bg(mix(ca(GRAY_700, 0.), c(GRAY_700), t))
            .children(picture)
            .child(div().flex_1().whitespace_nowrap().child(label.into()))
    })
    .press(action)
    .into_any_element()
}

// MARK: - Text fields

pub struct Frame {
    pub bg: u32,
    pub border: u32,
    pub radius: f32,
    pub pad: (f32, f32),
}

/// The box around a one-line field, blue while it's being typed in. The text size is the caller's.
pub fn boxed(input: &Entity<Input>, frame: Frame, window: &Window, cx: &App) -> Div {
    let focused = input.read(cx).is_focused(window);
    div()
        .px(r(frame.pad.0))
        .py(r(frame.pad.1))
        .bg(c(frame.bg))
        .border(r(1.))
        .border_color(c(if focused { BLUE_500 } else { frame.border }))
        .rounded(r(frame.radius))
        .text_color(c(GRAY_200))
        .child(input.clone())
}

// MARK: - Tooltips

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // As macOS draws them in the dark.
        div().pt(r(8.)).child(
            div()
                .px(r(6.))
                .py(r(3.))
                .text_size(r(11.))
                .line_height(r(14.))
                .max_w(r(320.))
                .bg(srgb(0x3a3a3c))
                .border(r(1.))
                .border_color(white(0.15))
                .text_color(white(0.85))
                .rounded(r(4.))
                .drop_lg()
                .child(self.0.clone()),
        )
    }
}

pub trait Titled: StatefulInteractiveElement + Sized {
    /// What the browser showed for a `title`.
    fn title(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.tooltip(move |_, cx| cx.new(|_| Tip(text.clone())).into())
            .tooltip_show_delay(Duration::from_millis(800))
    }
}

impl<T: StatefulInteractiveElement> Titled for T {}

/// "1,234".
pub fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut text = String::from(if n < 0 { "-" } else { "" });
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

// MARK: - Dialogs

/// What's behind a dialog, over everything else. Pressing it, and not the dialog, is `gone`.
pub fn backdrop(
    id: &'static str,
    dark: f32,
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
                .bg(black(dark))
                .flex()
                .items_center()
                .justify_center()
                .when_some(gone, |behind, gone| {
                    behind.on_mouse_down(MouseButton::Left, move |_, window, cx| gone(window, cx))
                })
                .child(
                    div()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(dialog),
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
