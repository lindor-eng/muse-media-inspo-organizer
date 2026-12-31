//! Pieces several parts of the window share.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, Bounds, Context, Div, ElementId, Entity, EntityId, FocusHandle,
    Global, HitboxBehavior, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollHandle, SharedString, Stateful, Window, anchored, canvas,
    deferred, div, point, prelude::*, px,
};

use crate::input::Input;
use crate::tabbing::*;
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
    let (scrolls, view) = (handle.clone(), window.current_view());
    div()
        .relative()
        .size_full()
        .child(
            div()
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(handle)
                .reveals(handle, move |cx| self::reached(id, &scrolls, view, cx))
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
    let keyed = handle.clone();
    let bar = div().absolute().top_0().right_0().h_full().w(r(BAR)).child(
        // Whether it fits is only known once it's laid out.
        canvas(
            move |_, window, cx| {
                if (watch.max_offset().y > px(0.5)) != drawn {
                    cx.defer(move |cx| cx.notify(view));
                }
                window.insert_hitbox(watch.bounds(), HitboxBehavior::Normal)
            },
            move |_, room, window, _| {
                window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                    if phase.capture() {
                        let pressed = room.is_hovered(window);
                        Keyed::pressed(id, &keyed, view, pressed, cx);
                    }
                });
            },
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

/// What the keys scroll: whatever was last clicked in, as in a browser.
#[derive(Default)]
struct Keyed {
    room: Option<(&'static str, ScrollHandle, EntityId)>,
    /// From where to where, and since when.
    going: Option<(Pixels, Pixels, Instant)>,
}
impl Global for Keyed {}

impl Keyed {
    fn pressed(
        id: &'static str,
        handle: &ScrollHandle,
        view: EntityId,
        inside: bool,
        cx: &mut App,
    ) {
        let keyed = cx.default_global::<Self>();
        keyed.going = None;
        let ours = keyed.room.as_ref().is_some_and(|(was, ..)| *was == id);
        if inside {
            keyed.room = Some((id, handle.clone(), view));
        } else if ours {
            keyed.room = None;
        }
    }
}

/// Tab has come to something in there, or to all of it.
pub fn reached(id: &'static str, handle: &ScrollHandle, view: EntityId, cx: &mut App) {
    Keyed::pressed(id, handle, view, true, cx);
}

/// Scrolls as a browser does for this key. Gives whether it's one that scrolls.
pub fn scroll_by_key(pressed: &Keystroke, window: &mut Window, cx: &mut App) -> bool {
    let keyed = cx.default_global::<Keyed>();
    let Some((_, handle, _)) = &keyed.room else {
        return false;
    };
    let (tall, most) = (handle.bounds().size.height, handle.max_offset().y);
    let line = px(40.) * (f32::from(window.rem_size()) / 16.);
    let page = (tall * 0.875).max(tall - line / 2.);
    let now = -handle.offset().y;
    let to = keyed.going.map_or(now, |(_, to, _)| to);
    let to = match pressed.key.as_str() {
        "up" => to - line,
        "down" => to + line,
        "pageup" => to - page,
        "space" if pressed.modifiers.shift => to - page,
        "pagedown" | "space" => to + page,
        "home" => px(0.),
        "end" => most,
        _ => return false,
    };
    let moving = keyed.going.is_some();
    keyed.going = Some((now, to.clamp(px(0.), most), Instant::now()));
    if !moving {
        keep_scrolling(window, cx);
    }
    true
}

fn keep_scrolling(window: &mut Window, cx: &mut App) {
    const TIME: Duration = Duration::from_millis(150);
    let keyed = cx.default_global::<Keyed>();
    let (Some((_, handle, view)), Some((from, to, since))) = (&keyed.room, keyed.going) else {
        return;
    };
    let part = (since.elapsed().as_secs_f32() / TIME.as_secs_f32()).min(1.);
    let at = from + (to - from) * gpui::ease_in_out(part);
    handle.set_offset(point(handle.offset().x, -at));
    let view = *view;
    if part >= 1. {
        keyed.going = None;
    } else {
        window.on_next_frame(keep_scrolling);
    }
    cx.notify(view);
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
    /// How thick its line is. A browser's own is 8.
    pub line: f32,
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
    slider_then(id, range, value, window, cx, changed, |_, _| {})
}

/// A slider that says when it's been let go of, or a key that moved it has.
pub fn slider_then(
    id: &'static str,
    range: Range,
    value: f32,
    window: &mut Window,
    cx: &mut App,
    changed: impl Fn(f32, &mut Window, &mut App) + 'static,
    let_go: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let let_go = Rc::new(let_go);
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
        .key_context("Slider")
        .placed()
        .ringed()
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            let by = match event.keystroke.key.as_str() {
                "left" | "down" => -range.step,
                "right" | "up" => range.step,
                _ => return,
            };
            cx.stop_propagation();
            changed((value + by).clamp(range.min, range.max), window, cx);
        })
        .on_key_up({
            let let_go = let_go.clone();
            move |_, window, cx| let_go(window, cx)
        })
        .on_mouse_down(MouseButton::Left, {
            let (state, to, focus) = (state.clone(), to.clone(), focus.clone());
            move |event, window, cx| {
                // Which would have given it the keyboard, and taken it from whatever had it.
                cx.stop_propagation();
                window.focus(&focus, cx);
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
                .h(r(range.line))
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
                move |window, cx| {
                    state.update(cx, |state, cx| {
                        state.held = false;
                        cx.notify();
                    });
                    let_go(window, cx);
                },
            ))
        })
}

// MARK: - Menus

/// A browser's `<select>` in our colours. Its choices are a menu of the computer's own.
pub fn select(
    id: &'static str,
    names: Vec<String>,
    at: usize,
    disabled: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(usize, &mut App) + 'static,
) -> Stateful<Div> {
    let place = window.use_keyed_state(id, cx, |_, _| Bounds::<Pixels>::default());
    let bounds = *place.read(cx);
    let then = Rc::new(then);
    let shown = names.get(at).cloned().unwrap_or_default();
    div()
        .id(id)
        .relative()
        .flex_none()
        .bg(c(GRAY_900))
        .border(r(1.))
        .border_color(c(GRAY_700))
        .rounded(r(6.))
        .pl(r(12.))
        .pr(r(24.))
        .py(r(6.))
        .xs()
        .text_color(c(GRAY_200))
        .child(line(shown))
        .child(
            div()
                .absolute()
                .right(r(0.3))
                .top(r(6.75))
                .child(icon("chevron_down", 14.5).text_color(c(GRAY_200))),
        )
        .child(
            canvas(
                move |bounds, _, cx| place.update(cx, |place, _| *place = bounds),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .when(!disabled, |select| {
            let select = select.focus(|look| look.border_color(c(BLUE_500)));
            select.opens(move |window, cx| {
                let then = then.clone();
                crate::platform::choose(
                    names.clone(),
                    at,
                    bounds,
                    12.,
                    window,
                    cx,
                    move |n, cx| then(n, cx),
                );
            })
        })
}

/// A right-click menu at the pointer.
pub fn menu(
    at: Point<Pixels>,
    width: f32,
    order: isize,
    items: Vec<AnyElement>,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    deferred(
        anchored()
            .position(at)
            .anchor(Anchor::TopLeft)
            .snap_to_window()
            .child(
                div().part(order).child(
                    div()
                        .id("menu")
                        .starts(false)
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
