//! Windows' own pieces, still to be written. Until then the window opens without them.

use std::ops::Range;
use std::path::{Path, PathBuf};

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use futures::channel::oneshot;
use gpui::{App, Bounds, Entity, Pixels, Size, Window};
use muse_core::extension::Browser;

use super::{Drag, Smart, Substitute};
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

pub fn app_name() -> Option<String> {
    Some("Muse".into())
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
    pub fn new(_: &Path, _: bool, _: &mut Window, _: &mut App) -> anyhow::Result<Self> {
        anyhow::bail!("videos don't play here yet")
    }
    pub fn view(&self) -> gpui::AnyElement {
        gpui::IntoElement::into_any_element(gpui::Empty)
    }
    pub fn set_filling(&self, _: bool) {}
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

fn choose_files(folders: bool, cx: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    let (say, heard) = oneshot::channel();
    let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: folders,
        multiple: folders,
        prompt: None,
    });
    cx.foreground_executor()
        .spawn(async move {
            if let Ok(Ok(Some(files))) = chosen.await {
                say.send(files).ok();
            }
        })
        .detach();
    heard
}

pub fn ask_for_files(cx: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    choose_files(true, cx)
}

pub fn ask_for_library(cx: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    choose_files(false, cx)
}

pub fn ask_where_to_export(name: &str, cx: &App) -> oneshot::Receiver<PathBuf> {
    let (say, heard) = oneshot::channel();
    let home = std::env::home_dir().unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&home, Some(name));
    cx.foreground_executor()
        .spawn(async move {
            if let Ok(Ok(Some(to))) = chosen.await {
                say.send(to).ok();
            }
        })
        .detach();
    heard
}

pub fn misspelled(_: &str) -> oneshot::Receiver<Vec<Range<usize>>> {
    oneshot::channel().1
}

pub fn is_smart(_: Smart) -> bool {
    false
}

pub fn toggle_smart(_: Smart) {}

pub fn substitutes(_: &str) -> Vec<Substitute> {
    vec![]
}

pub fn offer(_: &str, _: Bounds<Pixels>, _: &Window, _: impl FnOnce(Option<String>) + 'static) {}

pub fn end_offer(_: &Window) {}

pub fn show_substitutions() {}

pub fn read_aloud(_: &str) {}

pub fn stop_reading() {}

pub fn is_reading() -> bool {
    false
}

pub fn default_browser() -> Option<Browser> {
    None
}

pub fn open_with(_: &Path, _: &str) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
