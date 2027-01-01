//! Lets a script use Muse without its window showing. Reads one JSON object a line from standard
//! input, does it, and answers each with a line of its own. `parity/window.mjs` sends the same to
//! 1.6.0 and compares the pictures.

use std::io::BufRead;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    App, AsyncApp, ClipboardItem, Image, ImageFormat, KeyUpEvent, Keystroke, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    OperatingSystem, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, WindowHandle, point,
    px,
};
use muse_core::updates::Update;
use muse_core::{Event, Work};
use serde::Deserialize;

use crate::platform::{Drag, Dropped, Web};
use crate::shell::Shell;
use crate::theme::to_srgb;

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
enum Step {
    Move {
        x: f32,
        y: f32,
    },
    Down {
        x: f32,
        y: f32,
        #[serde(default)]
        right: bool,
        #[serde(default)]
        count: usize,
    },
    Up {
        x: f32,
        y: f32,
        #[serde(default)]
        right: bool,
        #[serde(default)]
        count: usize,
    },
    Scroll {
        x: f32,
        y: f32,
        by: f32,
    },
    /// Scrolls so many points a second for so long, a little with every frame the screen shows, and
    /// says when each was and how many cards in it had no picture yet. The window has to be shown.
    Glide {
        x: f32,
        y: f32,
        speed: f32,
        ms: u64,
        to: PathBuf,
    },
    /// As key bindings are written: `cmd-c`, `escape`.
    Key {
        key: String,
    },
    Type {
        text: String,
    },
    /// Presses Tab so many times, and says where each one led.
    Tabs {
        times: usize,
        #[serde(default)]
        back: bool,
        to: PathBuf,
    },
    /// Holds or lets go of keys: `cmd`.
    Hold {
        keys: String,
    },
    Over {
        x: f32,
        y: f32,
    },
    Leave,
    Drop {
        x: f32,
        y: f32,
        #[serde(default)]
        files: Vec<PathBuf>,
        #[serde(default)]
        addresses: Vec<String>,
    },
    /// Starts dragging the card there.
    Carry {
        x: f32,
        y: f32,
    },
    /// Pastes this rather than what's been copied.
    Paste {
        #[serde(default)]
        text: String,
        #[serde(default)]
        file: Option<PathBuf>,
    },
    /// Clicks a pop-up menu's button, or presses this key, and chooses this one of them.
    Choose {
        x: f32,
        y: f32,
        n: usize,
        #[serde(default)]
        key: Option<String>,
    },
    /// A menu item, and the file it asks for if it does.
    Menu {
        item: String,
        #[serde(default)]
        path: PathBuf,
    },
    /// As though Muse had said it, by the name 1.6.0 gives it.
    Tell {
        channel: String,
        #[serde(default)]
        value: serde_json::Value,
    },
    Wait {
        ms: u64,
    },
    Shot {
        to: PathBuf,
    },
    /// The window and the menu bar as the system has them.
    About {
        to: PathBuf,
    },
    /// The red button, then the icon in the Dock.
    Close,
    Reopen,
    /// As though the computer had been asleep.
    Wake,
    Quit,
}

#[derive(Deserialize)]
struct Counted {
    current: usize,
    total: usize,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Offered {
    version: String,
    notes: String,
    pkg_url: String,
    size: u64,
    filename: String,
}

fn event(channel: &str, value: serde_json::Value) -> Result<Event> {
    let work = |value| {
        let Counted {
            current: done,
            total,
            status,
        } = serde_json::from_value(value)?;
        Ok::<_, anyhow::Error>(Work {
            done,
            total,
            status,
        })
    };
    Ok(match channel {
        "sync:state" => Event::Sync(serde_json::from_value(value)?),
        "sync:summary" => Event::Synced(serde_json::from_value(value)?),
        "autotag:progress" => Event::Tagging(work(value)?),
        "embedding:progress" => Event::Indexing(work(value)?),
        "update:available" => {
            let Offered {
                version,
                notes,
                pkg_url: address,
                size,
                filename,
            } = serde_json::from_value(value)?;
            Event::Update(Update {
                sum: None,
                version,
                notes,
                address,
                size,
                filename,
            })
        }
        "files-imported" => Event::LibraryChanged,
        other => bail!("nothing here says {other}"),
    })
}

struct Driver {
    window: WindowHandle<Shell>,
    held: Modifiers,
    pressed: Option<MouseButton>,
}

pub fn listen(window: WindowHandle<Shell>, cx: &mut App) {
    static LISTENING: AtomicBool = AtomicBool::new(false);
    if LISTENING.swap(true, Ordering::Relaxed) {
        return;
    }
    let (say, mut heard) = mpsc::unbounded();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if say.unbounded_send(line).is_err() {
                return;
            }
        }
    });
    cx.spawn(async move |cx| {
        let size = window
            .update(cx, |_, window, _| window.viewport_size())
            .unwrap_or_default();
        println!(
            "{{\"ready\":[{},{}]}}",
            f32::from(size.width),
            f32::from(size.height)
        );
        in_front(window, cx).await;
        let mut driver = Driver {
            window,
            held: Modifiers::default(),
            pressed: None,
        };
        while let Some(line) = heard.next().await {
            let result = match serde_json::from_str(&line) {
                Ok(Step::Quit) => break,
                Ok(step) => driver.take(step, cx).await,
                Err(e) => Err(e.into()),
            };
            match result {
                Ok(()) => println!("{{\"ok\":true}}"),
                Err(e) => println!("{}", serde_json::json!({ "error": format!("{e:#}") })),
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Milliseconds since it began, cards drawn, and those without their picture.
type Seen = (f64, u32, u32);

struct Glide {
    at: Point<Pixels>,
    speed: f32,
    length: Duration,
    began: Instant,
    frames: Vec<Seen>,
    say: futures::channel::oneshot::Sender<Vec<Seen>>,
}

impl Glide {
    fn go_on(mut self, window: &mut gpui::Window) {
        window.on_next_frame(move |window, cx| {
            let now = self.began.elapsed();
            let (cards, blank) = crate::grid::CARDS.take();
            let ms = now.as_secs_f64() * 1000.;
            let since = self.frames.last().map_or(0., |(last, ..)| ms - last);
            self.frames.push((ms, cards, blank));
            if now >= self.length {
                self.say.send(self.frames).ok();
                return;
            }
            let by = self.speed * since as f32 / 1000.;
            let event = ScrollEvent {
                position: self.at,
                delta: ScrollDelta::Pixels(point(px(0.), px(-by))),
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::Scroll(event), cx);
            // As something that's animating does.
            window.refresh();
            self.go_on(window);
        });
    }
}

/// Not from inside the window's own turn, as it's told straight away.
async fn in_front(window: WindowHandle<Shell>, cx: &mut AsyncApp) {
    #[cfg(target_os = "macos")]
    if let Ok(act) = window.update(cx, |_, window, _| crate::driver_mac::act_in_front(window)) {
        act();
    }
    cx.background_executor()
        .timer(Duration::from_millis(50))
        .await;
}

impl Driver {
    /// Draws what would have been the next frame.
    fn frame(&self, cx: &mut AsyncApp) -> Result<()> {
        self.window.update(cx, |_, window, cx| {
            window.simulate_next_frame(cx);
        })?;
        cx.update(|cx| {
            self.window.update(cx, |_, window, _| window.refresh())?;
            gpui::AnyWindowHandle::from(self.window)
                .update(cx, |_, window, cx| window.draw(cx).clear(cx))
        })
    }

    fn send(&self, event: PlatformInput, cx: &mut AsyncApp) -> Result<()> {
        gpui::AnyWindowHandle::from(self.window).update(cx, |_, window, cx| {
            window.dispatch_event(event, cx);
        })?;
        self.frame(cx)
    }

    async fn wait(&self, ms: u64, cx: &mut AsyncApp) -> Result<()> {
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            // It may have been closed.
            if self.window.update(cx, |_, _, _| ()).is_ok() {
                self.frame(cx)?;
            }
        }
        Ok(())
    }

    fn drag(&self, drag: Drag, cx: &mut AsyncApp) -> Result<()> {
        self.window
            .update(cx, |shell, _, cx| shell.drag(drag, cx))?;
        self.frame(cx)
    }

    async fn take(&mut self, step: Step, cx: &mut AsyncApp) -> Result<()> {
        let at = |x: f32, y: f32| -> Point<Pixels> { point(px(x), px(y)) };
        let button = |right: bool| {
            if right {
                MouseButton::Right
            } else {
                MouseButton::Left
            }
        };
        let modifiers = self.held;
        match step {
            Step::Move { x, y } => {
                let event = MouseMoveEvent {
                    position: at(x, y),
                    pressed_button: self.pressed,
                    modifiers,
                };
                self.send(PlatformInput::MouseMove(event), cx)?;
            }
            Step::Down { x, y, right, count } => {
                self.pressed = Some(button(right));
                let event = MouseDownEvent {
                    button: button(right),
                    position: at(x, y),
                    modifiers,
                    click_count: count.max(1),
                    first_mouse: false,
                };
                self.send(PlatformInput::MouseDown(event), cx)?;
            }
            Step::Up { x, y, right, count } => {
                self.pressed = None;
                let event = MouseUpEvent {
                    button: button(right),
                    position: at(x, y),
                    modifiers,
                    click_count: count.max(1),
                };
                self.send(PlatformInput::MouseUp(event), cx)?;
            }
            Step::Scroll { x, y, by } => {
                let event = ScrollEvent {
                    position: at(x, y),
                    delta: ScrollDelta::Pixels(at(0., -by)),
                    modifiers,
                    ..Default::default()
                };
                self.send(PlatformInput::Scroll(event), cx)?;
            }
            Step::Glide {
                x,
                y,
                speed,
                ms,
                to,
            } => {
                let (say, done) = futures::channel::oneshot::channel();
                let glide = Glide {
                    at: at(x, y),
                    speed,
                    length: Duration::from_millis(ms),
                    began: Instant::now(),
                    frames: vec![],
                    say,
                };
                crate::grid::CARDS.take();
                self.window.update(cx, |_, window, _| glide.go_on(window))?;
                std::fs::write(to, serde_json::to_string(&done.await?)?)?;
            }
            Step::Key { key } => {
                let key = Keystroke::parse_with_os(&key, OperatingSystem::Mac)
                    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                self.press(key, cx)?;
            }
            Step::Type { text } => {
                for letter in text.chars() {
                    let key = if letter == ' ' {
                        "space".to_string()
                    } else {
                        letter.to_lowercase().to_string()
                    };
                    let shift = letter.is_uppercase();
                    let key_char = Some(letter.to_string());
                    self.press(
                        Keystroke {
                            modifiers: Modifiers {
                                shift,
                                ..Default::default()
                            },
                            key,
                            key_char,
                        },
                        cx,
                    )?;
                }
            }
            Step::Tabs { times, back, to } => {
                let mut places = vec![];
                for _ in 0..times {
                    let key = if back { "shift-tab" } else { "tab" };
                    let key = Keystroke::parse_with_os(key, OperatingSystem::Mac)
                        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                    self.press(key, cx)?;
                    self.frame(cx)?;
                    let place = cx.update(crate::tabbing::place).unwrap_or_default();
                    let (at, size) = (place.origin, place.size);
                    places.push([at.x, at.y, size.width, size.height].map(f32::from));
                }
                std::fs::write(to, serde_json::to_string(&places)?)?;
            }
            Step::Hold { keys } => {
                self.held = match keys.as_str() {
                    "" => Modifiers::default(),
                    "cmd" => Modifiers::command(),
                    other => bail!("can't hold {other}"),
                };
                let event = ModifiersChangedEvent {
                    modifiers: self.held,
                    capslock: Default::default(),
                };
                self.send(PlatformInput::ModifiersChanged(event), cx)?;
            }
            Step::Over { x, y } => self.drag(
                Drag::Over {
                    at: at(x, y),
                    importable: true,
                },
                cx,
            )?,
            Step::Leave => self.drag(Drag::Left, cx)?,
            Step::Drop {
                x,
                y,
                files,
                addresses,
            } => {
                let what = if files.is_empty() {
                    Dropped::Web(Web {
                        addresses,
                        ..Default::default()
                    })
                } else {
                    Dropped::Files(files)
                };
                self.drag(Drag::Dropped { at: at(x, y), what }, cx)?;
                self.pressed = None;
                self.drag(Drag::Ended, cx)?;
            }
            Step::Carry { x, y } => {
                let press = MouseDownEvent {
                    button: MouseButton::Left,
                    position: at(x, y),
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                };
                self.send(PlatformInput::MouseDown(press), cx)?;
                for by in [4., 8., 12.] {
                    let event = MouseMoveEvent {
                        position: at(x + by, y),
                        pressed_button: Some(MouseButton::Left),
                        modifiers,
                    };
                    self.send(PlatformInput::MouseMove(event), cx)?;
                }
            }
            Step::Paste { text, file } => {
                let copied = match file {
                    Some(file) => ClipboardItem::new_image(&Image::from_bytes(
                        ImageFormat::Png,
                        std::fs::read(file)?,
                    )),
                    None => ClipboardItem::new_string(text),
                };
                self.window
                    .update(cx, |shell, _, cx| shell.pasted(&copied, cx))?;
                self.frame(cx)?;
            }
            Step::Choose { x, y, n, key } => {
                crate::platform::will_choose(n);
                if let Some(key) = key {
                    let key = Keystroke::parse_with_os(&key, OperatingSystem::Mac)
                        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                    return self.press(key, cx);
                }
                let press = MouseDownEvent {
                    button: MouseButton::Left,
                    position: at(x, y),
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                };
                self.send(PlatformInput::MouseDown(press), cx)?;
            }
            Step::Menu { item, path } => {
                self.window
                    .update(cx, |shell, window, cx| match item.as_str() {
                        "Export Library…" => {
                            shell.bundles.update(cx, |b, cx| b.export(path, cx));
                        }
                        "Import Library…" => {
                            shell.bundles.update(cx, |b, cx| b.import(path, cx));
                        }
                        "Update AI Model…" => shell.models.update(cx, |m, cx| m.open(cx)),
                        "Check for Updates…" => shell.updating.update(cx, |u, cx| u.check(cx)),
                        "Install Browser Extension…" => {
                            let muse = shell.store().read(cx).muse.clone();
                            crate::extension::offer(&muse, window, cx);
                        }
                        other => log::error!("no menu item called {other}"),
                    })?;
                self.frame(cx)?;
            }
            Step::Tell { channel, value } => {
                let event = event(&channel, value)?;
                self.window.update(cx, |shell, _, cx| {
                    shell.store().update(cx, |store, cx| store.heard(event, cx));
                })?;
                self.frame(cx)?;
            }
            Step::Wait { ms } => self.wait(ms, cx).await?,
            Step::Shot { to } => {
                self.frame(cx)?;
                let mut picture = self
                    .window
                    .update(cx, |_, window, _| window.render_to_image())??;
                for p in picture.pixels_mut() {
                    let [r, g, b, a] = p.0;
                    let [r, g, b] = to_srgb([r, g, b]);
                    p.0 = [r, g, b, a];
                }
                picture
                    .save(&to)
                    .with_context(|| format!("couldn't save {}", to.display()))?;
            }
            #[cfg(target_os = "macos")]
            Step::About { to } => {
                let about = self
                    .window
                    .update(cx, |_, window, _| crate::driver_mac::about(window))?
                    .context("there's no window")?;
                std::fs::write(to, serde_json::to_string_pretty(&about)?)?;
            }
            #[cfg(target_os = "macos")]
            Step::Close => {
                // It tells the app it's closing, which must be free to hear it.
                let window = self.window;
                cx.update(|cx| {
                    cx.defer(move |cx| {
                        window
                            .update(cx, |_, window, _| crate::driver_mac::close(window))
                            .ok();
                    })
                });
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                if self.window.update(cx, |_, _, _| ()).is_ok() {
                    bail!("the window is still open");
                }
            }
            #[cfg(target_os = "macos")]
            Step::Reopen => {
                crate::driver_mac::reopen();
                cx.background_executor()
                    .timer(Duration::from_millis(1200))
                    .await;
                self.window = cx.update(crate::shown_window).context("no window opened")?;
                in_front(self.window, cx).await;
                self.frame(cx)?;
            }
            #[cfg(target_os = "macos")]
            Step::Wake => crate::driver_mac::wake(),
            #[cfg(not(target_os = "macos"))]
            Step::About { .. } | Step::Close | Step::Reopen | Step::Wake => {
                bail!("only on a Mac")
            }
            Step::Quit => unreachable!("handled above"),
        }
        Ok(())
    }

    fn press(&self, key: Keystroke, cx: &mut AsyncApp) -> Result<()> {
        gpui::AnyWindowHandle::from(self.window).update(cx, |_, window, cx| {
            window.dispatch_keystroke(key.clone(), cx);
            // Which is when a button takes it as pressed.
            window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: key }), cx);
        })?;
        self.frame(cx)
    }
}
