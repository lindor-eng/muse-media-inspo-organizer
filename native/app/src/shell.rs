//! The window: 1.6.0's `AppShell.tsx`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::StreamExt as _;
use gpui::{
    ClipboardEntry, ClipboardItem, Context, Entity, FocusHandle, KeystrokeEvent,
    ModifiersChangedEvent, Subscription, Task, Window, deferred, div, prelude::*,
};

use crate::bundles::Bundles;
use crate::details::Details;
use crate::focus::Focus;
use crate::grid::Grid;
use crate::input;
use crate::menus::StopSpeaking;
use crate::models::Models;
use crate::new_board::NewBoard;
use crate::pairing::Pairing;
use crate::parts::scroll_by_key;
use crate::platform::{self, Drag, is_address};
use crate::settings::Settings;
use crate::sidebar::Sidebar;
use crate::store::Store;
use crate::tabbing::*;
use crate::theme::*;
use crate::toasts::AiToast;
use crate::updating::Updating;

/// What + and − change thumbnails by.
const STEP: f32 = 24.;

pub struct Shell {
    pub store: Entity<Store>,
    sidebar: Entity<Sidebar>,
    grid: Entity<Grid>,
    open: Entity<Focus>,
    details: Entity<Details>,
    ai: Entity<AiToast>,
    pub bundles: Entity<Bundles>,
    new_board: Entity<NewBoard>,
    settings: Entity<Settings>,
    pairing: Entity<Pairing>,
    pub models: Entity<Models>,
    pub updating: Entity<Updating>,
    focus: FocusHandle,
    /// While something's being read aloud, which can then be stopped.
    speaking: Option<Task<()>>,
    _watch: Vec<Subscription>,
}

impl Shell {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let here = cx.weak_entity();
        let window_id = window.window_handle().window_id();
        let _watch = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            // 1.6.0's parts all heard every key, whatever had the keyboard.
            cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle().window_id() == window_id {
                    here.update(cx, |this, cx| this.key(event, window, cx)).ok();
                }
            }),
            // What had the keyboard has gone, such as a dialog that was closed.
            cx.on_focus_lost(window, |this, window, cx| {
                let near = window.focus_lost_restore_target(cx);
                window.focus(&near.unwrap_or_else(|| this.focus.clone()), cx);
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    // A key let go of elsewhere isn't heard here.
                    this.grid.update(cx, |grid, cx| grid.set_picking(false, cx));
                }
            }),
        ];
        let mut drags = platform::catch_drags(window);
        cx.spawn(async move |this, cx| {
            while let Some(drag) = drags.next().await {
                if this.update(cx, |this, cx| this.drag(drag, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        Self {
            sidebar: cx.new(|cx| Sidebar::new(store.clone(), window, cx)),
            grid: cx.new(|cx| Grid::new(store.clone(), window, cx)),
            open: cx.new(|cx| Focus::new(store.clone(), window, cx)),
            details: cx.new(|cx| Details::new(store.clone(), window, cx)),
            ai: cx.new(|cx| AiToast::new(store.clone(), cx)),
            bundles: cx.new(|cx| Bundles::new(store.clone(), cx)),
            new_board: cx.new(|cx| NewBoard::new(store.clone(), window, cx)),
            settings: cx.new(|cx| Settings::new(store.clone(), window, cx)),
            pairing: cx.new(|cx| Pairing::new(store.clone(), cx)),
            models: cx.new(|cx| Models::new(store.clone(), cx)),
            updating: cx.new(|cx| Updating::new(store.clone(), cx)),
            store,
            focus,
            speaking: None,
            _watch,
        }
    }

    #[cfg(feature = "driver")]
    pub fn store(&self) -> &Entity<Store> {
        &self.store
    }

    pub fn drag(&mut self, drag: Drag, cx: &mut Context<Self>) {
        if let Drag::Over { at, .. } | Drag::Dropped { at, .. } = &drag {
            let carrying = self.store.read(cx).carrying.is_some();
            let board = carrying
                .then(|| self.sidebar.read(cx).board_at(*at, cx))
                .flatten();
            if self.store.read(cx).over_board != board {
                self.store.update(cx, |store, cx| {
                    store.over_board = board;
                    cx.notify();
                });
            }
        }
        self.store.update(cx, |store, cx| store.dragged(drag, cx));
    }

    /// Whether that sort of control has the keyboard.
    fn has_keys(what: &str, window: &Window) -> bool {
        let within = window.context_stack();
        within.iter().any(|context| context.contains(what))
    }

    fn key(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        let pressed = &event.keystroke;
        if !(pressed.modifiers.platform || pressed.modifiers.control || pressed.modifiers.alt) {
            used(true, window);
        }
        if pressed.key == "escape" {
            // Only that, as the browser kept this one to itself.
            if self.open.update(cx, |open, cx| open.leave_full(window, cx)) {
                cx.stop_propagation();
                return;
            }
            // So did the name being typed in Settings.
            if self
                .settings
                .update(cx, |settings, cx| settings.leave_name(window, cx))
            {
                cx.stop_propagation();
                return;
            }
            self.store.update(cx, |store, cx| {
                store.incoming = false;
                store.close_settings(cx);
            });
            self.grid.update(cx, |grid, cx| grid.escape(cx));
            self.open.update(cx, |open, cx| open.close(cx));
            self.bundles.update(cx, |bundles, cx| bundles.dismiss(cx));
            self.new_board.update(cx, |board, cx| board.dismiss(cx));
        }
        let by = match pressed.key.as_str() {
            "left" => -1,
            "right" => 1,
            _ => 0,
        };
        if by != 0 && self.store.read(cx).open.is_some() && !Self::has_keys("Text", window) {
            // Not for the zoom slider, if that has the keyboard.
            cx.stop_propagation();
            self.open.update(cx, |open, cx| {
                if !open.nudge(by, window, cx) {
                    open.step(by, cx);
                }
            });
            return;
        }
        let held = pressed.modifiers;
        if pressed.key == "tab" && !held.platform && !held.control && !held.alt {
            cx.stop_propagation();
            go(held.shift, window, cx);
            return;
        }
        if pressed.key == "space" && Self::has_keys("Button", window) {
            return;
        }
        if held.platform
            || held.control
            || held.alt
            || Self::has_keys("Text", window)
            || Self::has_keys("Slider", window)
            || (Self::has_keys("Select", window)
                && ["space", "up", "down"].contains(&pressed.key.as_str()))
            || self.store.read(cx).open.is_some()
        {
            return;
        }
        if scroll_by_key(pressed, window, cx) {
            cx.stop_propagation();
            return;
        }
        let by = match pressed.key_char.as_deref().unwrap_or(&pressed.key) {
            "+" | "=" => STEP,
            "-" | "_" => -STEP,
            _ => return,
        };
        self.store.update(cx, |store, cx| {
            store.set_choices(|choices| choices.thumb_height += by, cx)
        });
    }

    /// Reads out what's in the window, or thereabouts, as nothing's selected.
    fn read_aloud(&self, cx: &Context<Self>) {
        let store = self.store.read(cx);
        let counts = &store.counts;
        let mut words = vec![
            format!("All, {}", counts.total),
            format!("Untagged, {}", counts.untagged),
            format!("Trash, {}", counts.trashed),
        ];
        words.push("Boards".into());
        words.extend(store.boards.iter().map(|board| board.name.clone()));
        words.push("Tags".into());
        words.extend(store.tags.iter().map(|tag| tag.name.clone()));
        words.push(format!("{} items", store.total));
        if let Some(shown) = store.shown.as_ref().filter(|_| store.open.is_some()) {
            words.push(shown.image.title.clone());
            words.push(shown.image.alt_text.clone());
            words.extend(shown.tags.iter().map(|tag| tag.tag.name.clone()));
        }
        platform::read_aloud(&words.join(".\n"));
    }

    /// Lets it be stopped until it's over.
    fn follow_speech(&mut self, cx: &mut Context<Self>) {
        self.speaking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                if !platform::is_reading() {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.speaking = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// ⌘V anywhere but in a text field: a copied picture, or the address of one.
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(copied) = cx.read_from_clipboard() {
            self.pasted(&copied, cx);
        }
    }

    pub fn pasted(&mut self, copied: &ClipboardItem, cx: &mut Context<Self>) {
        for entry in copied.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or(Duration::ZERO);
                    let kind = image.format.mime_type();
                    let kind = kind.split('/').nth(1).unwrap_or("png");
                    let name = format!("clipboard-{}.{kind}", now.as_millis());
                    self.store.update(cx, |store, cx| {
                        store.import_bytes(image.bytes.clone(), name, cx)
                    });
                    return;
                }
                ClipboardEntry::String(text) => {
                    let text = text.text().trim().to_string();
                    if is_address(&text) {
                        self.store
                            .update(cx, |store, cx| store.import_addresses(vec![text], None, cx));
                        return;
                    }
                }
                ClipboardEntry::ExternalPaths(_) => {}
            }
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        window.set_rem_size(gpui::px(16. * store.choices.scale()));
        let incoming = store.incoming;
        let canvas = self.grid.read(cx).canvas();
        self.bundles.update(cx, |bundles, _| bundles.over = canvas);
        let below = window.viewport_size().height - canvas.bottom();
        let toolbar = self
            .grid
            .update(cx, |grid, cx| grid.toolbar(window, cx).into_any_element());
        let behind = self.grid.read(cx).behind(window, cx);
        let muse = div()
            .id("muse")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .overflow_hidden()
            .text_color(c(GRAY_200))
            .font_family(".SystemUIFont")
            .base()
            .child(mouse_used())
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                let down = event.modifiers.platform || event.modifiers.control;
                this.grid.update(cx, |grid, cx| grid.set_picking(down, cx));
            }))
            .on_action(cx.listener(|this, _: &input::Paste, _, cx| this.paste(cx)))
            .capture_action(cx.listener(|this, _: &input::StartSpeaking, _, cx| {
                this.follow_speech(cx);
            }))
            .on_action(cx.listener(|this, _: &input::StartSpeaking, _, cx| this.read_aloud(cx)))
            .when(self.speaking.is_some(), |shell| {
                shell.on_action(|_: &StopSpeaking, _, _| platform::stop_reading())
            })
            .on_action(cx.listener(|this, _: &input::Copy, _, cx| {
                this.open.update(cx, |open, cx| open.copy(cx));
            }))
            .child(
                div()
                    .part(part::SIDEBAR)
                    .flex_none()
                    .h_full()
                    .child(self.sidebar.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .relative()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(self.grid.clone())
                    .child(
                        div()
                            .part(part::TOOLBAR)
                            .absolute()
                            .top_0()
                            .right_0()
                            .child(toolbar),
                    )
                    .child(self.open.clone()),
            )
            .child(self.details.clone())
            .child(
                deferred(
                    div()
                        .absolute()
                        .left(canvas.left())
                        .w(canvas.size.width)
                        .bottom(below + gpui::px(24. * f32::from(window.rem_size()) / 16.))
                        .flex()
                        .justify_center()
                        .child(self.ai.clone()),
                )
                .with_priority(40),
            )
            .child(self.bundles.clone())
            .child(self.new_board.clone())
            .child(self.settings.clone())
            .child(self.pairing.clone())
            .child(self.models.clone())
            .child(self.updating.clone())
            .when(incoming, |shell| {
                shell.child(
                    deferred(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .bg(ca(BLUE_500, 0.1))
                            .border(r(2.))
                            .border_dashed()
                            .border_color(c(BLUE_500))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .bg(c(GRAY_900))
                                    .px(r(24.))
                                    .py(r(16.))
                                    .rounded(r(12.))
                                    .border(r(1.))
                                    .border_color(c(BLUE_500))
                                    .drop_2xl()
                                    .sm()
                                    .medium()
                                    .text_color(c(BLUE_400))
                                    .child("Drop images, folders, or zips to import"),
                            ),
                    )
                    .with_priority(45),
                )
            });
        div()
            .size_full()
            .relative()
            .bg(srgb(0x0a0a0f))
            .children(behind)
            .child(muse)
    }
}
