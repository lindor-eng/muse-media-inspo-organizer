//! Settings: 1.6.0's `components/settings`, but for pairing, which is over everything.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    Action, AnyElement, App, Context, Div, Entity, FocusHandle, ScrollHandle, SharedString,
    Stateful, Subscription, Task, Window, div, prelude::*, relative,
};
use muse_core::db::folders::Folder;
use muse_core::db::similarity::{Changes, Likeness};
use muse_core::preferences::{Preferences, TRASH_DAYS};
use muse_core::sync::engine::{PeerState, Status, SyncEngine};
use muse_core::{AiStatus, LibraryInfo, VERSION};

use crate::dialogs::backdrop;
use crate::input::{Input, Said};
use crate::menus;
use crate::parts::{Frame, Range, boxed, grouped, scroller, select, slider_then};
use muse_core::{OTHER, THIS};

use crate::platform::{self, Day};
use crate::store::{Section, Store};
use crate::syncing::{GOOD, OFF, WARN, dot};
use crate::tabbing::*;
use crate::theme::CONTROL;
use crate::theme::*;

const SECTIONS: [(Section, &str, &str); 6] = [
    (Section::General, "General", "sliders_horizontal"),
    (Section::Sync, "Sync", "refresh_cw"),
    (Section::Library, "Library", "library"),
    (Section::Ai, "AI", "bot"),
    (Section::Extension, "Browser extension", "puzzle"),
    (Section::Shortcuts, "Shortcuts", "keyboard"),
];

/// The strip's own names for how alike pictures have to be, loosest first.
const LIKENESSES: [(&str, Option<Likeness>); 4] = [
    ("Wide", None),
    ("Narrow", Some(Likeness::Broad)),
    ("Close", Some(Likeness::Balanced)),
    ("Strict", Some(Likeness::Strict)),
];

pub struct Settings {
    store: Entity<Store>,
    /// What's drawn now, to tell when that changes.
    section: Option<Section>,
    prefs: Preferences,
    library: Option<LibraryInfo>,
    ai: Option<AiStatus>,
    /// Pictures there are to describe.
    count: Option<i64>,
    /// Asking whether to really re-analyze, or to stop syncing.
    sure: bool,
    started: bool,
    /// Where the slider has been dragged to.
    most: Option<i64>,
    /// Kept while the switch is off, for when it's turned back on.
    days: u32,
    listening: Option<bool>,
    asking: Task<()>,
    name: Entity<Input>,
    switching: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _minutes: Task<()>,
    _watch: Vec<Subscription>,
}

// MARK: - Pieces

fn switch(
    id: &'static str,
    on: bool,
    disabled: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let target = if on { 1. } else { 0. };
    let length = Duration::from_millis(150);
    let t = ease_to((id, 0_usize), target, length, ease_in_out, window, cx);
    div()
        .id(id)
        .relative()
        .w(r(38.))
        .h(r(22.))
        .flex_none()
        .rounded_full()
        .bg(mix(c(GRAY_700), c(BLUE_500), t))
        .when(disabled, |switch| switch.opacity(0.5))
        .child(
            div()
                .absolute()
                .top(r(2.))
                .left(r(2. + 16. * t))
                .size(r(18.))
                .rounded_full()
                .bg(mix(c(GRAY_300), gpui::white(), t)),
        )
}

fn heading(text: &str) -> Div {
    div()
        .text_size(r(11.))
        .line_height(r(16.5))
        .semibold()
        .text_color(c(GRAY_500))
        .child(spaced(&text.to_uppercase(), 0.55))
}

fn titled(text: &str, what: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(r(8.))
        .child(heading(text))
        .child(what)
}

fn page(
    title: &'static str,
    about: Option<(&'static str, f32)>,
    action: Option<AnyElement>,
) -> Div {
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(r(4.))
        .child(
            div()
                .text_size(r(18.))
                .line_height(r(28.))
                .semibold()
                .text_color(c(GRAY_100))
                .child(title),
        )
        .children(about.map(|(about, width)| {
            div()
                .sm()
                .line_height(r(19.25))
                .max_w(r(width))
                .text_color(c(GRAY_400))
                .child(about)
        }));
    div()
        .min_h_full()
        .px(r(32.))
        .py(r(24.))
        .flex()
        .flex_col()
        .gap(r(20.))
        .child(
            div()
                .flex()
                .items_start()
                .gap(r(16.))
                .pr(r(32.))
                .child(words)
                .children(action),
        )
}

fn frame() -> Div {
    div()
        .bg(ca(GRAY_950, 0.4))
        .border(r(1.))
        .border_color(c(GRAY_800))
        .rounded(r(8.))
}

/// Rows with lines between them.
fn card(rows: Vec<AnyElement>) -> Div {
    let rows = rows.into_iter().enumerate().map(|(n, row)| {
        div()
            .when(n > 0, |row| row.border_t(r(1.)).border_color(c(GRAY_800)))
            .child(row)
    });
    frame().flex().flex_col().children(rows)
}

fn note(text: impl IntoElement) -> Div {
    div()
        .xs()
        .line_height(r(19.5))
        .text_color(c(GRAY_500))
        .child(text)
}

/// What something is, and beside it whatever changes it.
fn row(label: impl Into<SharedString>, about: Option<AnyElement>) -> Row {
    let words = div()
        .id("words")
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(r(2.))
        .child(
            div()
                .sm()
                .medium()
                .text_color(c(GRAY_100))
                .child(label.into()),
        )
        .children(about);
    Row {
        words,
        controls: vec![],
    }
}

struct Row {
    words: Stateful<Div>,
    controls: Vec<AnyElement>,
}

impl Row {
    fn with(mut self, control: impl IntoElement) -> Self {
        self.controls.push(control.into_any_element());
        self
    }

    /// Pressing the words does it as well, as a browser's `<label>` does.
    fn pressed(mut self, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.words = self.words.cursor_pointer().tap(action);
        self
    }

    fn build(self, id: &'static str) -> AnyElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(r(12.))
            .px(r(16.))
            .py(r(12.))
            .child(self.words)
            .children(self.controls)
            .into_any_element()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Plain,
    Main,
}

fn button(
    label: &'static str,
    tone: Tone,
    disabled: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    hot(label, window, cx, |button, t| {
        let button = button
            .flex_none()
            .py(r(6.))
            .xs()
            .medium()
            .rounded(r(6.))
            .when(disabled, |button| button.opacity(0.5))
            .child(label);
        match tone {
            Tone::Plain => button
                .px(r(12.))
                .text_color(c(GRAY_200))
                .bg(mix(c(GRAY_800), c(GRAY_700), t))
                .border(r(1.))
                .border_color(c(GRAY_700)),
            Tone::Main => {
                button
                    .px(r(14.))
                    .text_color(gpui::white())
                    .bg(mix(c(BLUE_600), c(BLUE_500), t))
            }
        }
    })
}

/// One that's sure, in a colour of its own.
fn sure(label: &'static str, color: u32, hovered: u32) -> Stateful<Div> {
    div()
        .id(label)
        .flex_none()
        .px(r(12.))
        .py(r(6.))
        .xs()
        .medium()
        .rounded(r(6.))
        .text_color(gpui::white())
        .bg(c(color))
        .hover(move |button| button.bg(c(hovered)))
        .child(label)
}

/// Turning, beside what's going on.
fn busy(text: impl Into<SharedString>) -> Div {
    let turning = icon("loader2", 11.).text_color(c(BLUE_300));
    div()
        .xs()
        .flex()
        .items_center()
        .gap(r(6.))
        .text_color(c(BLUE_300))
        .child(spinning(turning, "busy", 1.))
        .child(text.into())
}

fn quiet(text: &'static str, color: u32) -> Div {
    div().flex_none().xs().text_color(c(color)).child(text)
}

/// Opens what a menu item does.
fn does(action: impl Action + Clone) -> impl Fn(&mut Window, &mut App) + 'static {
    move |window, cx| window.dispatch_action(action.boxed_clone(), cx)
}

// MARK: - Words

fn checked(at: i64) -> String {
    match platform::day(at) {
        Day::Today => format!("today at {}", platform::time(at)),
        Day::Yesterday => format!("yesterday at {}", platform::time(at)),
        Day::Other(day) => day,
    }
}

fn last_synced(at: Option<i64>, now: i64) -> String {
    let Some(at) = at.filter(|at| *at != 0) else {
        return "never synced".into();
    };
    match ((now - at) as f64 / 60_000.).round() as i64 {
        ..1 => return "synced just now".into(),
        1 => return "synced 1 minute ago".into(),
        minutes @ ..60 => return format!("synced {minutes} minutes ago"),
        _ => {}
    }
    match platform::day(at) {
        Day::Today => format!("synced today at {}", platform::time(at)),
        Day::Yesterday => format!("synced yesterday at {}", platform::time(at)),
        Day::Other(day) => format!("last synced {day}"),
    }
}

fn size(bytes: u64) -> String {
    let bytes = bytes as f64;
    let kb = 1024.;
    if bytes < kb * kb {
        format!("{} KB", (bytes / kb).round().max(1.))
    } else if bytes < kb * kb * kb {
        format!("{} MB", (bytes / kb / kb).round())
    } else {
        format!("{:.1} GB", bytes / kb / kb / kb)
    }
}

/// "~/Library/…" for "/Users/someone/Library/…".
fn short(path: &str) -> String {
    match path.strip_prefix("/Users/").and_then(|p| p.split_once('/')) {
        Some((someone, rest)) if !someone.is_empty() => format!("~/{rest}"),
        _ => path.into(),
    }
}

/// Every board as "Posters / Swiss", in order.
fn paths(boards: &[Folder]) -> Vec<(String, String)> {
    let by_id: HashMap<_, _> = boards.iter().map(|b| (b.id.as_str(), b)).collect();
    let mut paths: Vec<_> = boards
        .iter()
        .map(|board| {
            let above = |board: &&Folder| by_id.get(board.parent_id.as_deref()?).copied();
            let mut names: Vec<_> = std::iter::successors(Some(board), above)
                .take(20)
                .map(|board| board.name.as_str())
                .collect();
            names.reverse();
            (board.id.clone(), names.join(" / "))
        })
        .collect();
    paths.sort_by(|a, b| platform::in_order(&a.1, &b.1));
    paths
}

// MARK: -

impl Settings {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| Input::new("", window, cx).at_most(60));
        let _watch = vec![
            cx.observe_in(&store, window, |this, _, window, cx| this.look(window, cx)),
            cx.subscribe_in(&name, window, |this, _, said, window, cx| match said {
                Said::Enter => {
                    window.focus(&this.focus, cx);
                    this.save_name(cx);
                }
                Said::Left => this.save_name(cx),
                _ => cx.notify(),
            }),
        ];
        // So "synced 3 minutes ago" keeps up.
        let _minutes = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                let kept_up = this.update(cx, |this, cx| {
                    if this.section == Some(Section::Sync) {
                        cx.notify();
                    }
                });
                if kept_up.is_err() {
                    return;
                }
            }
        });
        Self {
            store,
            section: None,
            prefs: Preferences::default(),
            library: None,
            ai: None,
            count: None,
            sure: false,
            started: false,
            most: None,
            days: 30,
            listening: None,
            asking: Task::ready(()),
            name,
            switching: false,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _minutes,
            _watch,
        }
    }

    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let section = self.store.read(cx).settings;
        if section != self.section {
            if self.section.is_none() {
                self.scroll = ScrollHandle::new();
            }
            self.section = section;
            match section {
                Some(section) => self.enter(section, cx),
                None => self.asking = Task::ready(()),
            }
        }
        if !self.name.read(cx).is_focused(window) {
            self.show_name(cx);
        }
        if section.is_some() {
            cx.notify();
        }
    }

    /// Each section starts afresh, with things as they are now.
    fn enter(&mut self, section: Section, cx: &mut Context<Self>) {
        self.prefs = self.store.read(cx).muse.preferences();
        (self.sure, self.started, self.most) = (false, false, None);
        (self.library, self.ai, self.count, self.listening) = (None, None, None, None);
        self.days = match self.prefs.empty_trash_after_days {
            0 => 30,
            days => days,
        };
        match section {
            Section::Library => self.find(
                cx,
                |muse| muse.library_info(),
                |this, info| this.library = Some(info),
            ),
            Section::Ai => {
                self.store.update(cx, |store, cx| store.load_likeness(cx));
                self.find(
                    cx,
                    |muse| Ok(muse.ai_status()),
                    |this, ai| this.ai = Some(ai),
                );
                self.find(
                    cx,
                    |muse| {
                        let count = "SELECT COUNT(*) FROM images WHERE is_trashed = 0";
                        Ok(muse.connect()?.query_row(count, [], |row| row.get(0))?)
                    },
                    |this, count| this.count = Some(count),
                );
            }
            Section::Extension => self.ask_if_listening(cx),
            Section::General | Section::Sync | Section::Shortcuts => {}
        }
    }

    fn find<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&muse_core::Muse) -> anyhow::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T) + 'static,
    ) {
        let muse = self.store.read(cx).muse.clone();
        let found = cx.background_spawn(async move { job(&muse) });
        cx.spawn(async move |this, cx| match found.await {
            Ok(found) => {
                this.update(cx, |this, cx| {
                    then(this, found);
                    cx.notify();
                })
                .ok();
            }
            Err(e) => log::warn!("Settings couldn't find something out: {e:#}"),
        })
        .detach();
    }

    fn change(
        &mut self,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Preferences) + Send + 'static,
    ) {
        change(&mut self.prefs);
        cx.notify();
        self.find(
            cx,
            move |muse| Ok(muse.change_preferences(change)),
            |this, prefs| this.prefs = prefs,
        );
    }

    /// It starts or stops as the switch changes, so shortly after.
    fn ask_if_listening(&mut self, cx: &mut Context<Self>) {
        self.asking = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            this.update(cx, |this, cx| {
                this.listening = Some(this.store.read(cx).muse.is_listening_for_captures());
                cx.notify();
            })
            .ok();
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.close_settings(cx));
    }

    // MARK: The name other computers see

    fn show_name(&self, cx: &mut Context<Self>) {
        let name = self.store.read(cx).sync.name.clone();
        self.name.update(cx, |field, cx| field.set_text(&name, cx));
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() || name == self.store.read(cx).sync.name {
            self.show_name(cx);
        } else {
            self.sync(cx, move |sync| sync.set_name(&name));
        }
        cx.notify();
    }

    /// Esc puts the name back. Says whether it was being typed.
    pub fn leave_name(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.section != Some(Section::Sync) || !self.name.read(cx).is_focused(window) {
            return false;
        }
        self.show_name(cx);
        window.focus(&self.focus, cx);
        true
    }

    fn sync(&self, cx: &mut Context<Self>, ask: impl FnOnce(&SyncEngine) + Send + 'static) {
        let ask = |muse: &muse_core::Muse| {
            if let Some(sync) = muse.sync() {
                ask(sync);
            }
            Ok(())
        };
        self.find(cx, ask, |this, ()| this.switching = false);
    }

    fn switch_sync(&mut self, cx: &mut Context<Self>) {
        if !self.switching {
            let on = !self.store.read(cx).sync.enabled;
            self.switching = true;
            self.sync(cx, move |sync| sync.set_enabled(on));
            cx.notify();
        }
    }

    // MARK: Drawing

    /// A switch and what pressing it, or the words beside it, does.
    fn switched(
        &self,
        row: Row,
        id: &'static str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        let here = cx.weak_entity();
        let press = move |_: &mut Window, cx: &mut App| {
            here.update(cx, |this, cx| change(this, cx)).ok();
        };
        let switch = switch(id, on, false, window, cx).press(press.clone());
        row.pressed(press).with(switch).build(id)
    }

    fn general(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let last = match &self.prefs.last_update_check {
            None => dot(OFF, "Not checked yet"),
            Some(check) => match &check.latest_version {
                _ if check.error.is_some() => {
                    dot(WARN, format!("Couldn't check {}", checked(check.at)))
                }
                _ if check.up_to_date => {
                    dot(GOOD, format!("Up to date · checked {}", checked(check.at)))
                }
                latest => dot(
                    WARN,
                    format!("Muse {} is out", latest.as_deref().unwrap_or_default()),
                ),
            },
        };
        let badge = div()
            .size(r(52.))
            .flex_none()
            .rounded(r(12.))
            .bg(c(GRAY_800))
            .text_color(c(GRAY_50))
            .text_size(r(26.))
            .line_height(r(39.))
            .font_weight(gpui::FontWeight::BOLD)
            .flex()
            .items_center()
            .justify_center()
            .child("m");
        let about = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(r(4.))
            .child(
                div()
                    .text_size(r(15.))
                    .line_height(r(22.5))
                    .semibold()
                    .text_color(c(GRAY_100))
                    .child(format!("Muse {VERSION}")),
            )
            .child(last);
        let check = button("Check for Updates", Tone::Plain, false, window, cx)
            .press(does(menus::CheckForUpdates));
        let on = self.prefs.check_updates_on_launch;
        let at_launch = self.switched(
            row(
                "Check for updates when Muse opens",
                Some(
                    note("Muse tells you when one is out. It never installs without asking.")
                        .into_any_element(),
                ),
            ),
            "auto-check",
            on,
            window,
            cx,
            move |this, cx| this.change(cx, move |prefs| prefs.check_updates_on_launch = !on),
        );
        let notes = div()
            .id("release notes")
            .xs()
            .text_color(c(BLUE_400))
            .hover(|link| link.text_color(c(BLUE_300)))
            .child("Release notes")
            .press(|_, cx| {
                if !crate::driven() {
                    cx.open_url(&muse_core::updates::notes_page(VERSION));
                }
            });
        let new = row(
            format!("What's new in {VERSION}"),
            Some(note("The release notes on GitHub").into_any_element()),
        );
        let packaged = self.store.read(cx).muse.is_packaged();
        page("General", None, None)
            .child(
                frame()
                    .flex()
                    .items_center()
                    .gap(r(16.))
                    .p(r(16.))
                    .child(badge)
                    .child(about)
                    .child(check),
            )
            .child(card(vec![at_launch, new.with(notes).build("new")]))
            .when(!packaged, |page| {
                page.child(
                    div()
                        .xs()
                        .text_color(c(GRAY_500))
                        .child("This is a development copy, so it never checks on its own."),
                )
            })
    }

    fn library(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let store = self.store.read(cx);
        let path = store.muse.library().to_path_buf();
        let both = store.sync.enabled && store.sync.paired;
        let place = note(short(&path.to_string_lossy()))
            .font_family(crate::theme::MONO)
            .into_any_element();
        let finder = button(SHOW_IN, Tone::Plain, false, window, cx).press(move |_, cx| {
            if !crate::driven() {
                cx.open_with_system(&path);
            }
        });
        let number =
            |what: fn(&LibraryInfo) -> String| self.library.as_ref().map_or("…".into(), what);
        let numbers = [
            ("Items", number(|info| grouped(info.items))),
            ("On disk", number(|info| size(info.bytes))),
            ("In the Trash", number(|info| grouped(info.trashed))),
        ]
        .map(|(label, value)| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(r(2.))
                .child(
                    div()
                        .text_size(r(11.))
                        .line_height(r(16.5))
                        .text_color(c(GRAY_500))
                        .child(spaced(&label.to_uppercase(), 0.55)),
                )
                .child(div().base().semibold().text_color(c(GRAY_100)).child(value))
        });
        let numbers = div()
            .flex()
            .gap(r(12.))
            .px(r(16.))
            .py(r(14.))
            .children(numbers);
        let copies = frame()
            .flex()
            .items_center()
            .gap(r(12.))
            .px(r(16.))
            .py(r(12.))
            .child(
                note(
                    "A .muse file holds everything: images, videos, boards, tags, notes and AI \
                     descriptions. Importing one asks what to do about anything you already have.",
                )
                .flex_1()
                .min_w_0()
                .text_color(c(GRAY_400)),
            )
            .child(
                button("Export Library…", Tone::Plain, false, window, cx)
                    .press(does(menus::ExportLibrary)),
            )
            .child(
                button("Import Library…", Tone::Plain, false, window, cx)
                    .press(does(menus::ImportLibrary)),
            );

        let on = self.prefs.empty_trash_after_days != 0;
        let choices: Vec<_> = TRASH_DAYS.into_iter().filter(|days| *days > 0).collect();
        let at = choices.iter().position(|days| *days == self.days);
        let names = choices.iter().map(|d| format!("after {d} days")).collect();
        let here = cx.weak_entity();
        let after = select(
            "how long",
            names,
            at.unwrap_or_default(),
            false,
            window,
            cx,
            move |n, cx| {
                let days = choices[n];
                here.update(cx, |this, cx| {
                    this.days = days;
                    if this.prefs.empty_trash_after_days != 0 {
                        this.change(cx, move |prefs| prefs.empty_trash_after_days = days);
                    }
                    cx.notify();
                })
                .ok();
            },
        );
        let about = format!(
            "Items are deleted for good once they've been in the Trash this long.{}",
            if both {
                if cfg!(windows) {
                    " With sync on, that's on every computer."
                } else {
                    " With sync on, that's on every Mac."
                }
            } else {
                ""
            }
        );
        let empties = self.switched(
            row(
                "Empty the Trash automatically",
                Some(note(about).into_any_element()),
            )
            // As wide as its longest.
            .with(after.w(r(113.))),
            "auto-empty",
            on,
            window,
            cx,
            move |this, cx| {
                let days = if on { 0 } else { this.days };
                this.change(cx, move |prefs| prefs.empty_trash_after_days = days);
            },
        );
        page("Library", None, None)
            .child(card(vec![
                row("Stored in", Some(place)).with(finder).build("stored"),
                numbers.into_any_element(),
            ]))
            .child(titled("Copies", copies))
            .child(titled("Trash", card(vec![empties])))
    }

    fn ai(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let engine = match self.ai {
            None => quiet("Checking…", GRAY_500),
            Some(ai) if ai.running => dot(GOOD, "Running"),
            Some(_) => dot(WARN, "Not running"),
        };
        let model = |has: fn(&AiStatus) -> bool| match self.ai.as_ref().map(has) {
            None => quiet("…", GRAY_500),
            Some(true) => quiet("Installed", GRAY_400),
            Some(false) => quiet("Not downloaded", AMBER_300),
        };
        let about = |text| Some(note(text).into_any_element());
        let sees = row(
            "Qwen3-VL 8B",
            about("Describes and tags images and clips · about 6 GB"),
        )
        .with(model(|ai| ai.has_vision_model));
        let finds = row(
            "nomic-embed-text",
            about("Search and similar images · 274 MB"),
        )
        .with(model(|ai| ai.has_embed_model));

        let words = |text: String, color| note(text).flex_1().min_w_0().text_color(c(color));
        let again = div()
            .flex()
            .items_center()
            .gap(r(10.))
            .px(r(16.))
            .py(r(12.));
        let again = if self.sure {
            let count = self.count.map(grouped).unwrap_or_default();
            again
                .child(words(
                    format!(
                        "Rebuild descriptions, tags and search data for all {count} images? It \
                         runs in the background, and your own tags and edited notes are kept."
                    ),
                    GRAY_300,
                ))
                .child(
                    button("Cancel", Tone::Plain, false, window, cx)
                        .button()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sure = false;
                            cx.notify();
                        })),
                )
                .child(
                    sure("Re-analyze", PURPLE_600, PURPLE_500)
                        .button()
                        .on_click(cx.listener(|this, _, _, cx| {
                            (this.sure, this.started) = (false, true);
                            this.find(cx, |muse| muse.reanalyze_all(), |_, _| ());
                            cx.notify();
                        })),
                )
        } else {
            let can = self.ai.is_some_and(|ai| ai.running) && self.count.unwrap_or(0) > 0;
            let about = if self.started {
                "Re-analysis started. Progress shows at the bottom of the window."
            } else {
                "Re-analyzing rebuilds descriptions, tags and search data in the background. Your \
                 own tags and edited notes are kept."
            };
            let update = button("Update AI Model…", Tone::Plain, false, window, cx)
                .press(does(menus::UpdateModel));
            let redo = button("Re-analyze Library…", Tone::Plain, !can, window, cx);
            again
                .child(words(about.into(), GRAY_400))
                .child(update)
                .child(redo.when(can, |redo| {
                    redo.button().on_click(cx.listener(|this, _, _, cx| {
                        this.sure = true;
                        cx.notify();
                    }))
                }))
        };

        let on = self.prefs.describe_imports;
        let describes = self.switched(
            row(
                "Describe and tag new imports",
                about("Off: imports skip the AI and stay out of search until you re-analyze them."),
            ),
            "describe-imports",
            on,
            window,
            cx,
            move |this, cx| this.change(cx, move |prefs| prefs.describe_imports = !on),
        );

        let likeness = self.store.read(cx).likeness;
        let choices = LIKENESSES.map(|(label, floor)| {
            let chosen = likeness.floor == floor;
            let store = self.store.clone();
            div()
                .id(label)
                .px(r(10.))
                .py(r(4.))
                .xs()
                .rounded(r(4.))
                .child(label)
                .map(|choice| {
                    if chosen {
                        choice.bg(c(BLUE_600)).text_color(gpui::white())
                    } else {
                        choice
                            .text_color(c(GRAY_400))
                            .hover(|choice| choice.text_color(c(GRAY_200)))
                    }
                })
                .press(move |_, cx| {
                    let changes = Changes {
                        floor: Some(floor),
                        ..Default::default()
                    };
                    store.update(cx, |store, cx| store.set_likeness(changes, cx));
                })
        });
        let choices = div()
            .flex()
            .flex_none()
            .gap(r(2.))
            .p(r(2.))
            .bg(c(GRAY_900))
            .border(r(1.))
            .border_color(c(GRAY_700))
            .rounded(r(6.))
            .children(choices);
        let alike = row(
            "How alike they have to be",
            Some(
                note("The strip under an image starts here. You can still change it there.")
                    .mr(r(-4.))
                    .into_any_element(),
            ),
        )
        .with(choices);

        let most = self.most.unwrap_or(likeness.max_results);
        let range = Range {
            min: 4.,
            max: 36.,
            step: 1.,
            line: 8.,
        };
        let (moved, let_go) = (cx.weak_entity(), cx.weak_entity());
        let slider = slider_then(
            "max suggestions",
            range,
            most as f32,
            window,
            cx,
            move |most, _, cx| {
                moved
                    .update(cx, |this, cx| {
                        this.most = Some(most as i64);
                        cx.notify();
                    })
                    .ok();
            },
            move |_, cx| {
                let_go
                    .update(cx, |this, cx| {
                        let Some(most) = this.most.take() else { return };
                        let changes = Changes {
                            max_results: Some(most),
                            ..Default::default()
                        };
                        this.store
                            .update(cx, |store, cx| store.set_likeness(changes, cx));
                        cx.notify();
                    })
                    .ok();
            },
        );
        let number = div()
            .w(r(24.))
            .flex_none()
            .text_right()
            .sm()
            .text_color(c(GRAY_300))
            .child(most.to_string());
        let many = row("How many to show", None)
            .with(slider.w(r(180.)).flex_none())
            .with(number);

        let about = "Runs entirely on this Mac. Nothing is sent anywhere to describe or search \
                     your library.";
        page("AI", Some((about, 480.)), None)
            .child(card(vec![
                row("AI engine", None).with(engine).build("engine"),
                sees.build("sees"),
                finds.build("finds"),
                again.into_any_element(),
            ]))
            .child(card(vec![describes]))
            .child(titled(
                "Similar images",
                card(vec![alike.build("alike"), many.build("many")]),
            ))
    }

    fn extension(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let muse = self.store.read(cx).muse.clone();
        let install = button("Install…", Tone::Main, false, window, cx)
            .press(move |window, cx| crate::extension::offer(&muse, window, cx));
        let installs = row(
            "Install Send to Muse",
            Some(
                note(
                    "Opens your browser's Extensions page and walks you through loading it. Works \
                     in Chrome, Arc, Brave, Edge and Vivaldi.",
                )
                .into_any_element(),
            ),
        )
        .with(install);

        let on = self.prefs.accept_captures;
        let status = self.listening.map(|listening| {
            let status = match (on, listening) {
                (true, true) => dot(
                    GOOD,
                    if cfg!(windows) {
                        "Listening. Only Send to Muse, on this PC, can reach it."
                    } else {
                        "Listening. Only Send to Muse, on this Mac, can reach it."
                    },
                ),
                (true, false) => dot(WARN, "Couldn't start: another copy of Muse may be open."),
                (false, _) => dot(OFF, "Off. The extension says Muse isn't open."),
            };
            status.into_any_element()
        });
        let accepts = self.switched(
            row("Accept images from the extension", status),
            "accept-captures",
            on,
            window,
            cx,
            move |this, cx| {
                this.change(cx, move |prefs| prefs.accept_captures = !on);
                this.ask_if_listening(cx);
            },
        );

        let boards = paths(&self.store.read(cx).boards);
        let chosen = self.prefs.capture_folder_id.as_ref();
        let at = boards.iter().position(|(id, _)| Some(id) == chosen);
        let names = std::iter::once("No board".to_string())
            .chain(boards.iter().map(|(_, path)| path.clone()))
            .collect();
        let here = cx.weak_entity();
        let board = select(
            "capture-folder",
            names,
            at.map_or(0, |at| at + 1),
            false,
            window,
            cx,
            move |n, cx| {
                let board = n.checked_sub(1).map(|n| boards[n].0.clone());
                here.update(cx, |this, cx| {
                    this.change(cx, move |prefs| prefs.capture_folder_id = board.clone())
                })
                .ok();
            },
        );
        let puts = row(
            "Put captures in",
            Some(note("Pick a board, or leave them in All with no board.").into_any_element()),
        )
        .with(board.w(r(220.)));

        let about = "Send to Muse adds a button to your browser: click it, hover any image or \
                     video on a page, and click to add it here.";
        page("Browser extension", Some((about, 480.)), None)
            .child(card(vec![installs.build("installs")]))
            .child(card(vec![accepts, puts.build("puts")]))
    }

    /// Everything Muse does from the keyboard. Keep in step with the sidebar's ?.
    fn shortcuts(&mut self) -> Div {
        type Line = (&'static str, &'static [&'static str], &'static str);
        let group = |title: &str, lines: &[Line]| {
            let lines = lines.iter().enumerate().map(|(n, (what, keys, then))| {
                let keys = keys.iter().map(|key| {
                    div()
                        .font_family(crate::theme::MONO)
                        .text_size(r(11.))
                        .line_height(r(16.5))
                        .px(r(6.))
                        .py(r(2.))
                        .rounded(r(4.))
                        .border(r(1.))
                        .border_color(c(GRAY_700))
                        .bg(c(GRAY_800))
                        .text_color(c(GRAY_200))
                        .child(*key)
                });
                let keys = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(r(4.))
                    .children(keys)
                    .when(!then.is_empty(), |keys| keys.child(quiet(then, GRAY_500)));
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(r(12.))
                    .py(r(8.))
                    .when(n > 0, |line| line.border_t(r(1.)).border_color(c(GRAY_800)))
                    .child(div().min_w_0().sm().text_color(c(GRAY_300)).child(*what))
                    .child(keys)
            });
            titled(
                title,
                frame()
                    .flex()
                    .flex_col()
                    .px(r(14.))
                    .py(r(6.))
                    .children(lines),
            )
        };
        let anywhere = group(
            "Anywhere",
            &[
                ("Import files or folders", &[CONTROL, "O"], ""),
                ("Paste an image or link to import it", &[CONTROL, "V"], ""),
                ("Settings", &[CONTROL, ","], ""),
            ],
        );
        let grid = group(
            "Grid",
            &[
                ("Bigger thumbnails", &["+"], ""),
                ("Smaller thumbnails", &["−"], ""),
                ("Select several", &[CONTROL], "+ click"),
                ("Clear the selection", &["Esc"], ""),
            ],
        );
        let one = group(
            "Viewing one image",
            &[
                ("Previous image", &["←"], ""),
                ("Next image", &["→"], ""),
                ("Copy the image", &[CONTROL, "C"], ""),
                ("Back to the grid", &["Esc"], ""),
            ],
        );
        let half = || div().flex_1().w(relative(0.)).min_w_0().flex().flex_col();
        let about = "The ? beside the gear still shows the short version.";
        page("Shortcuts", Some((about, 480.)), None).child(
            div()
                .flex()
                .items_start()
                .gap(r(16.))
                .child(half().gap(r(16.)).child(anywhere).child(grid))
                .child(half().child(one)),
        )
    }

    // MARK: Sync

    fn peer(&self, peer: &PeerState, window: &mut Window, cx: &mut App) -> Div {
        if peer.status == Status::Syncing {
            let Some(files) = peer.progress.filter(|files| files.total > 0) else {
                return busy("Syncing…");
            };
            let (done, total) = (files.done as i64, files.total as i64);
            let part = (done as f32 / total as f32 * 100.).round().min(100.) / 100.;
            let part = ease_to(
                SharedString::from(format!("progress {}", peer.device_id)),
                part,
                Duration::from_millis(300),
                ease_in_out,
                window,
                cx,
            );
            let bar = div()
                .w(r(200.))
                .h(r(4.))
                .rounded(r(4.))
                .bg(c(GRAY_800))
                .child(
                    div()
                        .h(r(4.))
                        .rounded_l(r(4.))
                        .bg(c(BLUE_500))
                        .w(relative(part)),
                );
            let left = div()
                .xs()
                .text_color(c(BLUE_300))
                .child(format!("{} files left", grouped(total - done)));
            return div()
                .flex()
                .items_center()
                .gap(r(10.))
                .child(bar)
                .child(left);
        }
        if peer.sending {
            return busy(format!("Sending to {}…", peer.name));
        }
        match &peer.error {
            Some(error) if peer.status == Status::Error => {
                div().xs().text_color(c(RED_400)).child(error.clone())
            }
            _ if peer.online => dot(GOOD, "Up to date"),
            _ => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default();
                let last = last_synced(peer.last_synced_at, now.as_millis() as i64);
                dot(OFF, format!("Not on this network · {last}"))
            }
        }
    }

    fn sync_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let sync = self.store.read(cx).sync.clone();
        let now = (sync.enabled && sync.paired).then(|| {
            button("Sync now", Tone::Plain, false, window, cx)
                .button()
                .on_click(cx.listener(|this, _, _, cx| this.sync(cx, SyncEngine::sync_now)))
                .into_any_element()
        });
        let about = "Keeps this library the same on your other Macs whenever they're on the same \
                     Wi-Fi with Muse open.";
        let what = if sync.enabled {
            "Images, videos, folders, tags, notes and AI descriptions"
        } else {
            if cfg!(windows) {
                "Off. Nothing leaves this PC, and other computers can't see it."
            } else {
                "Off. Nothing leaves this Mac, and other Macs can't see it."
            }
        };
        let here = cx.weak_entity();
        let press = move |_: &mut Window, cx: &mut App| {
            here.update(cx, |this, cx| this.switch_sync(cx)).ok();
        };
        let toggle = switch("sync-enabled", sync.enabled, self.switching, window, cx);
        let what = note(what).line_height(r(16.)).into_any_element();
        let mut rows = vec![
            row("Sync this library", Some(what))
                .pressed(press.clone())
                .with(toggle.press_if(!self.switching, press))
                .build("sync"),
        ];
        if sync.enabled {
            let look = Frame {
                bg: GRAY_900,
                border: GRAY_700,
                radius: 6.,
                pad: (10., 6.),
            };
            let field = boxed(&self.name, look, window, cx).w(r(220.)).sm();
            let name = self.name.clone();
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(r(12.))
                    .px(r(16.))
                    .py(r(10.))
                    .child(
                        div()
                            .id("name")
                            .flex_1()
                            .sm()
                            .medium()
                            .text_color(c(GRAY_100))
                            .child(format!("This {THIS}'s name"))
                            .tap(move |window, cx| {
                                name.update(cx, |name, cx| name.focus(window, cx))
                            }),
                    )
                    .child(field)
                    .into_any_element(),
            );
        }
        let page = page("Sync", Some((about, 444.)), now).child(card(rows));
        if !sync.enabled {
            return page.child(how_it_works()).child(
                note(
                    "The first time you turn it on, macOS asks to let Muse find devices on your \
                     local network. Choose Allow.",
                )
                .mt_auto()
                .max_w(r(560.))
                .text_color(c(GRAY_400)),
            );
        }

        let computer = |dim: bool| {
            let color = if dim { GRAY_600 } else { GRAY_400 };
            div()
                .size(r(34.))
                .flex_none()
                .rounded(r(8.))
                .bg(c(GRAY_800))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("monitor", 18.).text_color(c(color)))
        };
        let other = |icon: Div, name: &str, color: u32, gap: f32, status: Div| {
            div()
                .flex()
                .items_center()
                .gap(r(12.))
                .px(r(16.))
                .py(r(12.))
                .child(icon)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(r(gap))
                        .child(line(name.to_string()).sm().medium().text_color(c(color)))
                        .child(status),
                )
        };
        let peers: Vec<_> = sync
            .peers
            .iter()
            .map(|peer| {
                let color = if peer.online { GRAY_100 } else { GRAY_300 };
                let status = div()
                    .id(SharedString::from(peer.device_id.clone()))
                    .child(self.peer(peer, window, cx));
                let row = other(
                    computer(!peer.online),
                    &peer.name,
                    color,
                    4.,
                    div().child(status),
                );
                row.into_any_element()
            })
            .collect();
        let pairing = sync.outgoing_pair.is_some();
        let nearby: Vec<_> = sync
            .nearby
            .iter()
            .map(|mac| {
                let status = div()
                    .xs()
                    .text_color(c(GRAY_400))
                    .child(format!("Has sync on, not paired with this {THIS}"));
                let id = mac.device_id.clone();
                let pair = button("Pair…", Tone::Main, pairing, window, cx);
                let pair = pair.when(!pairing, |pair| {
                    pair.button().on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.sync(cx, move |sync| sync.pair(&id));
                    }))
                });
                div()
                    .id(SharedString::from(mac.device_id.clone()))
                    .child(other(computer(false), &mac.name, GRAY_100, 2., status).child(pair))
                    .into_any_element()
            })
            .collect();
        let nearby = if !nearby.is_empty() {
            card(nearby)
        } else {
            let text = div()
                .sm()
                .line_height(r(22.75))
                .max_w(r(520.))
                .text_color(c(GRAY_500));
            if sync.listening {
                let turning = icon("loader2", 12.).text_color(c(GRAY_500));
                // The first line leaves room for what's turning.
                let words = "\u{2003}\u{2005}Looking… Open Muse on your other Mac, on this Wi-Fi, \
                             and turn on sync there too.";
                text.relative().child(words).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(r(5.))
                        .child(spinning(turning, "looking", 1.)),
                )
            } else {
                text.child(format!("Not listening for other {OTHER}s."))
            }
        };
        page.children(sync.error.map(|error| {
            div()
                .flex()
                .items_start()
                .gap(r(8.))
                .sm()
                .text_color(c(RED_400))
                .child(icon("alert_triangle", 15.).mt(r(2.)).text_color(c(RED_400)))
                .child(div().min_w_0().child(error))
        }))
        .when(!peers.is_empty(), |page| {
            page.child(titled("Syncing with", card(peers)))
        })
        .child(titled(
            if cfg!(windows) {
                "Other computers on this network"
            } else {
                "Other Macs on this network"
            },
            nearby,
        ))
        .child(self.leaving(sync.paired, window, cx))
    }

    /// At the bottom: what sync keeps to itself, and the way out of it.
    fn leaving(&mut self, paired: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let foot = div()
            .mt_auto()
            .pt(r(14.))
            .border_t(r(1.))
            .border_color(c(GRAY_800))
            .flex()
            .items_center();
        if self.sure {
            return foot
                .gap(r(12.))
                .child(
                    note(
                        "This Mac stops syncing and forgets the Macs it synced with. Its library \
                         stays as it is, and so do theirs.",
                    )
                    .flex_1()
                    .min_w_0()
                    .text_color(c(GRAY_300)),
                )
                .child(
                    button("Cancel", Tone::Plain, false, window, cx)
                        .font_weight(gpui::FontWeight::NORMAL)
                        .button()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sure = false;
                            cx.notify();
                        })),
                )
                .child(
                    sure("Stop Syncing", RED_600, RED_500)
                        .button()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sure = false;
                            this.sync(cx, SyncEngine::leave);
                            cx.notify();
                        })),
                );
        }
        let stop = paired.then(|| {
            hot("stop syncing", window, cx, |button, t| {
                button
                    .flex_none()
                    .px(r(12.))
                    .py(r(6.))
                    .xs()
                    .medium()
                    .rounded(r(6.))
                    .text_color(mix(c(RED_400), c(RED_300), t))
                    .border(r(1.))
                    .border_color(mix(ca(RED_900, 0.6), c(RED_800), t))
                    .child(format!("Stop syncing this {THIS}…"))
            })
            .button()
            .on_click(cx.listener(|this, _, _, cx| {
                this.sure = true;
                cx.notify();
            }))
        });
        foot.gap(r(16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(r(8.))
                    .child(icon("lock", 13.).mt(r(2.)).text_color(c(GRAY_400)))
                    .child(
                        note(
                            "Only Macs you pair can connect, and everything they send each other \
                             is encrypted.",
                        )
                        .min_w_0()
                        .mr(r(-4.))
                        .text_color(c(GRAY_400)),
                    ),
            )
            .children(stop)
    }
}

const SHOW_IN: &str = if cfg!(windows) {
    "Show in Explorer"
} else {
    "Show in Finder"
};

fn how_it_works() -> Div {
    let steps = [
        if cfg!(windows) {
            "Turn sync on here and in Muse on your other computer."
        } else {
            "Turn sync on here and in Muse on your other Mac."
        },
        if cfg!(windows) {
            "Each computer lists the other. Click Pair on one and check both show the same six digits."
        } else {
            "Each Mac lists the other. Click Pair on one and check both show the same six digits."
        },
        "The two libraries merge. From then on, anything added, moved, tagged, edited or deleted \
         on one Mac shows up on the other within seconds while both are on the same network. A Mac \
         that was away catches up when it's back.",
    ];
    let steps = steps.into_iter().enumerate().map(|(n, step)| {
        let number = div()
            .size(r(22.))
            .flex_none()
            .rounded_full()
            .bg(c(GRAY_800))
            .xs()
            .semibold()
            .text_color(c(BLUE_300))
            .flex()
            .items_center()
            .justify_center()
            .child((n + 1).to_string());
        div().flex().items_start().gap(r(12.)).child(number).child(
            div()
                .min_w_0()
                .sm()
                .line_height(r(22.75))
                .text_color(c(GRAY_300))
                .child(step),
        )
    });
    div()
        .pt(r(4.))
        .flex()
        .flex_col()
        .gap(r(12.))
        .child(heading("How it works"))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(r(12.))
                .max_w(r(520.))
                .children(steps),
        )
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(section) = self.section else {
            return div().absolute();
        };
        let shown = match section {
            Section::General => self.general(window, cx),
            Section::Sync => self.sync_section(window, cx),
            Section::Library => self.library(window, cx),
            Section::Ai => self.ai(window, cx),
            Section::Extension => self.extension(window, cx),
            Section::Shortcuts => self.shortcuts(),
        };
        let handle = self.scroll.clone();
        let shown = scroller("settings page", &handle, window, cx, |room| {
            div()
                .min_h_full()
                .flex()
                .flex_col()
                .pr(room)
                .child(shown.flex_1())
        });
        let names = SECTIONS.map(|(which, label, sign)| {
            let on = which == section;
            let store = self.store.clone();
            hot(label, window, cx, |row, t| {
                let color = if on {
                    c(BLUE_200)
                } else {
                    mix(c(GRAY_400), c(GRAY_200), t)
                };
                let bg = if on {
                    ca(BLUE_500, 0.15)
                } else {
                    white(0.05 * t)
                };
                row.flex()
                    .items_center()
                    .gap(r(10.))
                    .px(r(10.))
                    .py(r(6.))
                    .rounded(r(6.))
                    .sm()
                    .text_color(color)
                    .bg(bg)
                    .child(icon(sign, 15.).text_color(color))
                    .child(label)
            })
            .press(move |_, cx| store.update(cx, |store, cx| store.open_settings(Some(which), cx)))
        });
        let nav = div()
            .w(r(200.))
            .flex_none()
            .bg(ca(GRAY_950, 0.4))
            .rounded_l(r(11.))
            .border_r(r(1.))
            .border_color(c(GRAY_800))
            .px(r(10.))
            .py(r(16.))
            .flex()
            .flex_col()
            .gap(r(2.))
            .child(
                div()
                    .px(r(10.))
                    .pb(r(12.))
                    .text_size(r(15.))
                    .line_height(r(22.5))
                    .semibold()
                    .text_color(c(GRAY_100))
                    .child("Settings"),
            )
            .children(names);
        let cross = hot("close settings", window, cx, |cross, t| {
            let color = mix(c(GRAY_500), c(GRAY_300), t);
            cross.child(icon("x", 16.).text_color(color))
        })
        .absolute()
        .top(r(12.))
        .right(r(12.))
        .p(r(4.))
        .button()
        .on_click(cx.listener(|this, _, _, cx| this.close(cx)));
        let (room, unit) = (window.viewport_size(), window.rem_size());
        let sheet = div()
            // Pressing anywhere but the name leaves it.
            .track_focus(&self.focus)
            .relative()
            .w(r(880.).to_pixels(unit).min(room.width * 0.94))
            .h(r(640.).to_pixels(unit).min(room.height * 0.9))
            .bg(c(GRAY_900))
            .border(r(1.))
            .border_color(c(GRAY_700))
            .rounded(r(12.))
            .drop_2xl()
            .flex()
            .child(nav)
            .child(div().flex_1().min_w_0().h_full().child(shown))
            .child(cross);
        let here = cx.weak_entity();
        let gone = Some(move |_: &mut Window, cx: &mut App| {
            here.update(cx, |this, cx| this.close(cx)).ok();
        });
        div()
            .absolute()
            .child(backdrop("settings", black(0.55), 70, gone, sheet, window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_when_and_how_much() {
        let now = 1_767_225_600_000;
        assert_eq!(last_synced(None, now), "never synced");
        assert_eq!(last_synced(Some(now - 29_000), now), "synced just now");
        assert_eq!(last_synced(Some(now - 31_000), now), "synced 1 minute ago");
        assert_eq!(
            last_synced(Some(now - 59 * 60_000), now),
            "synced 59 minutes ago"
        );
        let sizes = [1, 300 * 1024, 1_600_000, 5_000_000_000];
        assert_eq!(sizes.map(size), ["1 KB", "300 KB", "2 MB", "4.7 GB"]);
        assert_eq!(short("/Users/someone/Library/Muse"), "~/Library/Muse");
        assert_eq!(short("/Volumes/Big/Muse"), "/Volumes/Big/Muse");
    }
}
