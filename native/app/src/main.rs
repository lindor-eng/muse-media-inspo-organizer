//! Muse.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod assets;
mod before;
mod bundles;
mod choices;
#[cfg(target_os = "macos")]
mod clip_mac;
mod details;
mod dialogs;
#[cfg(feature = "driver")]
mod driver;
#[cfg(all(feature = "driver", target_os = "macos"))]
mod driver_mac;
mod extension;
mod focus;
mod grid;
mod input;
mod menus;
mod models;
mod moving;
mod new_board;
mod pairing;
mod palette;
#[cfg(target_os = "macos")]
mod panels_mac;
mod parts;
mod pictures;
mod platform;
mod settings;
mod shell;
mod sidebar;
mod similar;
mod store;
mod syncing;
mod tabbing;
mod theme;
mod toasts;
mod updating;
mod video;
#[cfg(target_os = "macos")]
mod words_mac;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{env, process};

use anyhow::{Context as _, Result, bail};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    AnyWindowHandle, App, Bounds, Global, TitlebarOptions, WindowBounds, WindowHandle,
    WindowOptions, prelude::*, px, size,
};
use muse_core::{Event, Muse, Setup};

use crate::shell::Shell;
use crate::store::Store;

struct Log;

impl log::Log for Log {
    fn enabled(&self, about: &log::Metadata) -> bool {
        about.level() <= log::Level::Warn || about.target().starts_with("muse")
    }
    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!(
                "[{}] {}: {}",
                record.level().as_str().to_lowercase(),
                record.target(),
                record.args()
            );
        }
    }
    fn flush(&self) {}
}

/// Whether a script has the controls, and nothing should appear on screen.
pub fn driven() -> bool {
    cfg!(feature = "driver") && env::var_os("MUSE_DRIVE").is_some()
}

/// Where this Muse keeps its library, and where what came with it is.
fn setup() -> Result<Setup> {
    let program = env::current_exe()?;
    // `Muse.app/Contents/MacOS/Muse`.
    let contents = program.parent().and_then(Path::parent);
    let bundle = contents.filter(|contents| {
        contents
            .parent()
            .is_some_and(|app| app.extension().is_some_and(|e| e == "app"))
    });
    let chosen = env::var_os("MUSE_USER_DATA_DIR").map(PathBuf::from);
    if let Some(contents) = bundle {
        let own = || Some(env::home_dir()?.join("Library/Application Support/Muse"));
        let user_data = chosen.or_else(own).context("no home folder")?;
        return Ok(Setup::new(user_data, contents.join("Resources"), true));
    }
    let Some(user_data) = chosen else {
        // Without this it would open the installed Muse's library.
        bail!("set MUSE_USER_DATA_DIR to a folder for this copy of Muse to keep its library in");
    };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .context("no repo")?;
    let mut setup = Setup::new(user_data, repo.join("resources"), false);
    if let Some(resources) = env::var_os("MUSE_RESOURCES") {
        setup.resources = resources.into();
    }
    if let Ok(address) = env::var("MUSE_OLLAMA") {
        setup.ollama = address;
    }
    if let Ok(address) = env::var("MUSE_RELEASES") {
        setup.releases = address;
    }
    setup.sync_at = env::var("MUSE_SYNC_AT")
        .ok()
        .and_then(|address| address.parse().ok());
    if let Some(port) = env::var("MUSE_CAPTURE_PORT")
        .ok()
        .and_then(|port| port.parse().ok())
    {
        setup.capture_port = port;
    }
    Ok(setup)
}

/// The window there is, if there is one.
struct Open {
    muse: Muse,
    user_data: PathBuf,
    window: Option<WindowHandle<Shell>>,
    opening: bool,
}
impl Global for Open {}

/// A hidden window is never in front, but a script's menu items still mean it.
pub fn hidden_window(cx: &App) -> impl FnOnce() -> Option<AnyWindowHandle> + use<> {
    let window = cx.global::<Open>().window.filter(|_| driven());
    move || window.map(Into::into)
}

#[cfg(all(feature = "driver", target_os = "macos"))]
pub fn shown_window(cx: &mut App) -> Option<WindowHandle<Shell>> {
    let window = cx.global::<Open>().window?;
    window.update(cx, |_, _, _| window).ok()
}

/// Opens the window as it is when Muse starts, unless there already is one.
fn open_window(cx: &mut App) {
    let Open {
        muse,
        user_data,
        window,
        opening,
    } = cx.global::<Open>();
    let (muse, user_data, window) = (muse.clone(), user_data.clone(), *window);
    if *opening || window.is_some_and(|window| window.update(cx, |_, _, _| ()).is_ok()) {
        return;
    }
    cx.global_mut::<Open>().opening = true;
    // `show` is for what only the screen puts together, such as a video under its controls.
    let shown = !driven() || env::var_os("MUSE_DRIVE").is_some_and(|how| how == "show");
    let bounds = Bounds::centered(None, platform::within(size(px(1400.), px(900.))), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(platform::within(size(px(900.), px(600.)))),
        titlebar: Some(TitlebarOptions {
            title: Some("Muse".into()),
            ..Default::default()
        }),
        focus: !driven(),
        show: shown,
        ..Default::default()
    };
    let window = cx.open_window(options, |window, cx| {
        let store = cx.new(|cx| Store::new(muse, user_data, cx));
        cx.new(|cx| Shell::new(store, window, cx))
    });
    cx.spawn(async move |cx| {
        let window = window.await;
        cx.update(|cx| {
            let open = cx.global_mut::<Open>();
            open.opening = false;
            match window {
                Ok(window) => {
                    open.window = Some(window);
                    #[cfg(feature = "driver")]
                    if driven() {
                        driver::listen(window, cx);
                    }
                }
                Err(e) => log::error!("couldn't open the window: {e:#}"),
            }
        });
    })
    .detach();
}

fn start(setup: Setup, cx: &mut App) -> Result<()> {
    let (say, mut heard) = mpsc::unbounded::<Event>();
    let user_data = setup.user_data.clone();
    std::fs::create_dir_all(&user_data)?;
    let muse = Muse::open(
        setup,
        Arc::new(move |event| drop(say.unbounded_send(event))),
    )?;
    pictures::Pictures::setup(cx);
    cx.set_global(Open {
        muse: muse.clone(),
        user_data,
        window: None,
        opening: false,
    });
    menus::setup(cx);
    open_window(cx);
    cx.spawn(async move |cx| {
        let mut asked = false;
        while let Some(event) = heard.next().await {
            // Someone at the other computer is waiting for an answer.
            if let Event::Sync(state) = &event {
                let asking = pairing::is_asked(state);
                if asking && !asked {
                    platform::ask_for_attention();
                }
                asked = asking;
            }
            cx.update(|cx| {
                // With the window closed there's no one to tell, and it reads everything as it opens.
                if let Some(window) = cx.global::<Open>().window {
                    window
                        .update(cx, |shell, _, cx| {
                            shell.store.update(cx, |store, cx| store.heard(event, cx))
                        })
                        .ok();
                }
            });
        }
    })
    .detach();
    cx.on_system_wake({
        let muse = muse.clone();
        move |_| {
            if let Some(sync) = muse.sync() {
                sync.woke();
            }
        }
    })
    .detach();
    cx.on_app_quit({
        let muse = muse.clone();
        move |_| {
            muse.stop();
            async {}
        }
    })
    .detach();
    muse.start();
    if !driven() {
        cx.activate(true);
    }
    Ok(())
}

fn main() {
    if log::set_logger(&Log).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    let setup = setup().unwrap_or_else(|e| {
        eprintln!("Muse can't start: {e:#}");
        process::exit(2);
    });
    platform::prepare();
    let app = gpui_platform::application().with_assets(assets::Assets);
    app.on_reopen(open_window);
    app.run(move |cx| {
        if let Err(e) = start(setup, cx) {
            log::error!("Muse can't start: {e:#}");
            cx.quit();
        }
    });
}
