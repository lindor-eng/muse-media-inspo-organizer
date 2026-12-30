//! Windows' own pieces, still to be written. Until then the window opens without them.

use std::path::Path;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{App, Bounds, Entity, Pixels, Size, Window};
use muse_core::extension::Browser;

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

pub fn day(_: i64) -> super::Day {
    super::Day::Other(String::new())
}

pub fn time(_: i64) -> String {
    String::new()
}

pub fn in_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

pub fn ask_for_attention() {}

/// Videos show their still until step 6.
pub struct Clip;

impl Clip {
    pub fn new(_: &Path, _: &mut Window, _: &mut App) -> anyhow::Result<Self> {
        anyhow::bail!("videos don't play here yet")
    }
    pub fn view(&self) -> gpui::AnyElement {
        gpui::IntoElement::into_any_element(gpui::Empty)
    }
    pub fn set_behind(&self, _: gpui::Hsla, _: &mut App) {}
    pub fn showing(&self) -> bool {
        false
    }
    pub fn failed(&self) -> bool {
        true
    }
    pub fn position(&self) -> f64 {
        0.
    }
    pub fn length(&self) -> Option<f64> {
        None
    }
    pub fn seek(&self, _: f64, _: bool) {}
    pub fn set_playing(&self, _: bool) {}
    pub fn set_sound(&self, _: f32, _: bool) {}
}

pub fn hide_mouse() {}

pub fn default_browser() -> Option<Browser> {
    None
}

pub fn open_with(_: &Path, _: &str) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
