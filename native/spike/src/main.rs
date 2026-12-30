//! Step 1 of the Rust port: the parts GPUI might not manage, each in the smallest form that
//! proves it. Usage: `muse-spike grid <folder of thumbnails>` or `muse-spike video <clip>`.
//! `MUSE_SPIKE_BENCH=<seconds>` scrolls the grid by itself, prints frame times, and quits.

mod grid;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod video;

use gpui::{App, Bounds, TaskExt as _, WindowBounds, WindowOptions, prelude::*, px, size};
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    let Some(path) = args.next().map(PathBuf::from) else {
        eprintln!("usage: muse-spike grid <folder> | video <clip>");
        std::process::exit(2);
    };
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1400.), px(900.)), cx);
        let mut options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        // GPUI holds windows that aren't in front to about 30 fps, which is what we want in the
        // app but would spoil a benchmark started from a terminal.
        if std::env::var_os("MUSE_SPIKE_BENCH").is_some() {
            options.inactive_frame_interval = None;
        }
        match mode.as_str() {
            "grid" => cx
                .open_window(options, |window, cx| {
                    cx.new(|cx| grid::Grid::new(path, window, cx))
                })
                .detach_and_log_err(cx),
            #[cfg(target_os = "macos")]
            "video" => cx
                .open_window(options, |window, cx| {
                    cx.new(|cx| video::Player::new(path, window, cx))
                })
                .detach_and_log_err(cx),
            other => panic!("unknown mode {other:?} on this system"),
        }
        cx.activate(true);
    });
}
