//! Windows' own pieces, still to be written. Until then the window opens without them.

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{App, Bounds, Entity, Pixels, Size, Window};

use super::Drag;
use crate::store::Store;

pub fn catch_drags(_: &Window) -> UnboundedReceiver<Drag> {
    unbounded().1
}

pub fn drag_out(_: &Entity<Store>, _: String, _: Vec<String>, window: &mut Window, cx: &mut App) {
    window.defer(cx, |window, cx| {
        cx.stop_active_drag(window);
    });
}

pub fn within(outside: Size<Pixels>) -> Size<Pixels> {
    outside
}

pub fn show_about() {}

pub fn bring_all_to_front() {}

pub fn prepare() {}

pub fn choose(
    _: Vec<String>,
    _: usize,
    _: Bounds<Pixels>,
    _: f32,
    _: &mut Window,
    _: &mut App,
    _: impl FnOnce(usize, &mut App) + 'static,
) {
}

pub fn short_date(sqlite: &str) -> String {
    sqlite.chars().take(10).collect()
}
