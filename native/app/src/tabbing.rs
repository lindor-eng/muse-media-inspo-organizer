//! Going through the window with Tab, as a browser does.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    App, Bounds, BoxShadow, FocusHandle, Global, Hsla, InteractiveElement, IntoElement, KeyContext,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, ScrollHandle, Stateful, Styled,
    Window, actions, canvas, point, px,
};

use crate::theme::*;

actions!(tabbing, [Reveal]);

/// Whether a key was used since the mouse was pressed. GPUI's own forgets it when the mouse moves.
static KEYS: AtomicBool = AtomicBool::new(false);

pub fn by_keys() -> bool {
    KEYS.load(Ordering::Relaxed)
}

pub fn used(keys: bool, window: &mut Window) {
    if KEYS.swap(keys, Ordering::Relaxed) != keys {
        window.refresh();
    }
}

/// Hears of the mouse being pressed anywhere, also on what covers the rest.
pub fn mouse_used() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseDownEvent, phase, window, cx| {
                if phase.capture() && by_keys() {
                    // Clicking what has the keyboard already leaves its ring.
                    let had = window.focused(cx);
                    window.defer(cx, move |window, cx| {
                        if window.focused(cx) != had {
                            used(false, window);
                        }
                    });
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// How round the ring is about something that isn't.
const CORNER: f32 = 2.;

/// The parts of the window, in the order Tab goes through them.
pub mod part {
    pub const SIDEBAR: isize = 0;
    pub const SIDEBAR_MENU: isize = 1;
    pub const TOOLBAR: isize = 2;
    pub const GRID: isize = 3;
    pub const GRID_MENU: isize = 4;
    pub const OPEN: isize = 5;
    pub const DETAILS: isize = 6;
    /// And after it the dialogs, by how far in front they are.
    pub const DIALOGS: isize = 10;
}

#[derive(Default)]
struct Tabbing {
    /// Where what has the keyboard is, once it's been asked to show itself.
    place: Option<Bounds<Pixels>>,
    /// What Tab went to last, until it's heard.
    came: Option<FocusHandle>,
}
impl Global for Tabbing {}

/// To the next thing the keys can use, or the one before, which is then scrolled to.
pub fn go(back: bool, window: &mut Window, cx: &mut App) {
    if back {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    let came = window.focused(cx);
    *cx.default_global() = Tabbing { place: None, came };
    window.dispatch_action(Box::new(Reveal), cx);
}

/// Whether it was Tab that just came here. True once.
pub fn came(to: &FocusHandle, cx: &mut App) -> bool {
    let tabbing = cx.default_global::<Tabbing>();
    let here = tabbing.came.as_ref() == Some(to);
    if here {
        tabbing.came = None;
    }
    here
}

#[cfg(feature = "driver")]
pub fn place(cx: &mut App) -> Option<Bounds<Pixels>> {
    cx.default_global::<Tabbing>().place
}

/// A line just outside, `width` thick. Our copy of GPUI's renderer draws one for a shadow whose blur
/// is below zero; its bounds come out right as GPUI adds three times the blur to them.
pub fn outline(width: f32, color: Hsla) -> BoxShadow {
    let mac = cfg!(target_os = "macos");
    let width = px(width);
    BoxShadow {
        color,
        offset: Point::default(),
        blur_radius: if mac { -width } else { px(0.) },
        spread_radius: if mac { width * 5. } else { width },
        inset: !mac,
    }
}

/// What a browser puts round whatever has the keyboard: a light line half outside, and a dark one
/// round that.
pub fn focus_ring<S: Styled>(look: S) -> S {
    let light = srgb(0x99c8ff);
    let inside = BoxShadow {
        color: light,
        offset: Point::default(),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: true,
    };
    let outside = [outline(2., srgb(0x101010)), outline(1., light)];
    let outside = outside.into_iter().filter(|_| cfg!(target_os = "macos"));
    // A border would be drawn over the half that's inside.
    look.shadow(outside.chain([inside]).collect())
        .border_color(light)
}

pub trait Tabbed: InteractiveElement + ParentElement + Sized {
    /// Says where it is when Tab comes to it.
    fn placed(self) -> Self {
        let place = Rc::new(Cell::new(Bounds::default()));
        let seen = place.clone();
        self.on_action(move |_: &Reveal, _, cx| {
            cx.propagate();
            // The innermost hears of it first.
            cx.default_global::<Tabbing>()
                .place
                .get_or_insert(place.get());
        })
        .child(
            canvas(move |bounds, _, _| seen.set(bounds), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
    }

    /// Tab stops here and draws a ring.
    fn tabbed(self) -> Self {
        self.tab_index(0).placed().ringed()
    }

    /// Draws a ring when it has the keyboard, and the keys were what was used last.
    fn ringed(mut self) -> Self {
        let square = self
            .interactivity()
            .base_style
            .corner_radii
            .top_left
            .is_none();
        if !by_keys() {
            return self;
        }
        self.focus(|look| {
            let look = focus_ring(look);
            if square {
                look.rounded(r(CORNER))
            } else {
                look
            }
        })
    }

    /// The same for a button, which Space presses rather than scrolling.
    fn button(self) -> Self {
        self.key_context(KeyContext::parse("Button").unwrap_or_default())
            .tabbed()
    }

    /// Scrolls to what Tab came to: to the middle if none of it could be seen.
    fn reveals(self, handle: &ScrollHandle, then: impl Fn(&mut App) + 'static) -> Self {
        let handle = handle.clone();
        self.on_action(move |_: &Reveal, window, cx| {
            cx.propagate();
            then(cx);
            let Some(place) = cx.default_global::<Tabbing>().place else {
                return;
            };
            let (room, most, now) = (handle.bounds(), handle.max_offset(), handle.offset());
            // A browser leaves it be with this much of its width showing.
            let shown = place.right().min(room.right()) - place.left().max(room.left());
            let across = if shown >= px(32.) {
                px(0.)
            } else {
                shift(
                    (place.left(), place.right()),
                    (room.left(), room.right()),
                    (now.x, most.x),
                )
            };
            let down = shift(
                (place.top(), place.bottom()),
                (room.top(), room.bottom()),
                (now.y, most.y),
            );
            let by = point(across, down);
            if by != Point::default() {
                handle.set_offset(now + by);
                cx.default_global::<Tabbing>().place = Some(place + by);
                window.refresh();
            }
        })
    }

    /// One of the parts of the window, whose own come before the next part's.
    fn part(self, n: isize) -> Self {
        self.tab_index(n).tab_group()
    }
}

impl<T: InteractiveElement + ParentElement> Tabbed for T {}

pub trait Pressed: InteractiveElement + Sized {
    /// Where Tab goes on from once this has been clicked in: its first, or whatever's after it.
    fn starts(self, after: bool) -> Self {
        self.tab_index(if after { 9 } else { -1 }).tab_stop(false)
    }

    /// It goes on to the first of what's in this, or whatever comes after.
    fn starts_here(self) -> Self {
        self.tab_index(0).tab_stop(false)
    }
}

pub trait Opens: Sized {
    /// Something with a menu, which the keys open as well.
    fn opens(self, open: impl Fn(&mut Window, &mut App) + 'static) -> Self;
}

impl Opens for Stateful<gpui::Div> {
    fn opens(self, open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        let open = Rc::new(open);
        let pressed = open.clone();
        self.key_context(KeyContext::parse("Select").unwrap_or_default())
            .tab_index(0)
            .placed()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| pressed(window, cx))
            .on_key_down(move |event, window, cx| {
                let pressed = &event.keystroke;
                let opens = ["space", "up", "down"].contains(&pressed.key.as_str());
                if opens && !pressed.modifiers.modified() {
                    cx.stop_propagation();
                    open(window, cx);
                }
            })
    }
}

impl Pressed for Stateful<gpui::Div> {}

/// How far to scroll along one side.
fn shift(place: (Pixels, Pixels), room: (Pixels, Pixels), (now, most): (Pixels, Pixels)) -> Pixels {
    let by = if place.0 >= room.0 && place.1 <= room.1 {
        return px(0.);
    } else if place.1 <= room.0 || place.0 >= room.1 {
        ((room.0 + room.1) - (place.0 + place.1)) / 2.
    } else if place.0 < room.0 {
        room.0 - place.0
    } else {
        room.1 - place.1
    };
    (now + by).clamp(-most.max(px(0.)), px(0.)) - now
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_no_further_than_it_has_to() {
        let room = (px(100.), px(200.));
        let by =
            |from: f32, to: f32| f32::from(shift((px(from), px(to)), room, (px(-50.), px(80.))));
        // All of it can be seen, part of it, and none.
        assert_eq!(by(100., 120.), 0.);
        assert_eq!(by(90., 110.), 10.);
        assert_eq!(by(190., 210.), -10.);
        assert_eq!(by(205., 215.), -30.);
        assert_eq!(by(70., 80.), 50.);
    }
}
