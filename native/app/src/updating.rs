//! Newer versions of Muse: 1.6.0's `UpdateDialog.tsx`.

use std::path::{Path, PathBuf};

use futures::StreamExt as _;
use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, ScrollHandle, Subscription, Task, Window, div,
    prelude::*,
};
use muse_core::release_notes::{self, Highlights};
use muse_core::updates::{self, Update};
use muse_core::{Event, Muse, VERSION};

use crate::dialogs::*;
use crate::parts::scrollbar;
use crate::store::Store;
use crate::theme::*;

enum State {
    Closed,
    Checking,
    UpToDate,
    CheckFailed(String),
    Available,
    Downloading { done: u64, total: u64 },
    DownloadFailed(String),
    Installing,
    InstallFailed(String),
}

pub struct Updating {
    store: Entity<Store>,
    state: State,
    work: Task<()>,
    update: Option<Update>,
    highlights: Highlights,
    /// Everything the release says, not only its headlines.
    all_notes: bool,
    notes: ScrollHandle,
    /// Kept so that installing can be tried again without downloading again.
    package: Option<PathBuf>,
    _watch: Subscription,
}

/// A script only gets as far as macOS asking for a password.
fn install(package: &Path) -> anyhow::Result<()> {
    if crate::driven() {
        std::thread::sleep(std::time::Duration::from_secs(2));
        anyhow::bail!("The installer said no.");
    }
    updates::install(package)
}

/// As the end of a sentence, before another.
fn ended(why: &str) -> &str {
    why.trim_end().trim_end_matches('.')
}

impl Updating {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let _watch = cx.subscribe(&store, |this, _, event, cx| {
            if let Event::Update(update) = event {
                this.found(update.clone(), cx);
            }
        });
        Self {
            store,
            state: State::Closed,
            work: Task::ready(()),
            update: None,
            highlights: Highlights::default(),
            all_notes: false,
            notes: ScrollHandle::new(),
            package: None,
            _watch,
        }
    }

    fn muse(&self, cx: &Context<Self>) -> Muse {
        self.store.read(cx).muse.clone()
    }

    fn know(&mut self, update: Update) {
        if self.update.as_ref().map(|u| &u.version) != Some(&update.version) {
            self.all_notes = false;
        }
        self.highlights = release_notes::summarize(&update.notes);
        self.update = Some(update);
    }

    /// Muse looked by itself, and there's something newer.
    fn found(&mut self, update: Update, cx: &mut Context<Self>) {
        if let State::Closed | State::UpToDate | State::CheckFailed(_) = self.state {
            self.know(update);
            self.state = State::Available;
            cx.notify();
        }
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        if let State::Checking | State::Downloading { .. } | State::Installing = self.state {
            return;
        }
        self.package = None;
        self.state = State::Checking;
        let (_, checked) = away::<(), _>(&self.muse(cx), cx, |muse, _| muse.check_for_update());
        self.work = cx.spawn(async move |this, cx| {
            let checked = checked.await;
            this.update(cx, |this, cx| {
                this.state = match checked {
                    Ok(Some(update)) => {
                        this.know(update);
                        State::Available
                    }
                    Ok(None) => State::UpToDate,
                    Err(e) => State::CheckFailed(e.to_string()),
                };
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(update) = self.update.clone() else {
            return;
        };
        self.state = State::Downloading {
            done: 0,
            total: update.size,
        };
        let (mut steps, ending) = away(&self.muse(cx), cx, move |_, say| {
            updates::download(&update, |done, total| say((done, total)))
        });
        self.work = cx.spawn(async move |this, cx| {
            // Many come at once, and only the last is worth drawing.
            while let Some(mut step) = steps.next().await {
                while let Ok(later) = steps.try_recv() {
                    step = later;
                }
                let (done, total) = step;
                this.update(cx, |this, cx| {
                    this.state = State::Downloading { done, total };
                    cx.notify();
                })
                .ok();
            }
            let ended = ending.await;
            this.update(cx, |this, cx| match ended {
                Ok(package) => {
                    this.package = Some(package);
                    this.install(cx);
                }
                Err(e) => {
                    log::error!("couldn't download the update: {e:#}");
                    this.state = State::DownloadFailed(e.to_string());
                    cx.notify();
                }
            })
            .ok();
        });
        cx.notify();
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        let Some(package) = self.package.clone() else {
            return;
        };
        self.state = State::Installing;
        let (_, installed) = away::<(), _>(&self.muse(cx), cx, move |_, _| install(&package));
        self.work = cx.spawn(async move |this, cx| match installed.await {
            // The new version is in place, and this one makes way for it.
            Ok(()) => cx.update(|cx| {
                // The installer there is waiting for it to go, and does the rest.
                if cfg!(windows) {
                    cx.quit()
                } else {
                    cx.restart()
                }
            }),
            Err(e) => {
                log::error!("couldn't install the update: {e:#}");
                this.update(cx, |this, cx| {
                    this.state = State::InstallFailed(e.to_string());
                    cx.notify();
                })
                .ok();
            }
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.state = State::Closed;
        cx.notify();
    }

    fn turn_notes(&mut self, cx: &mut Context<Self>) {
        self.all_notes = !self.all_notes;
        cx.notify();
    }

    // MARK: Drawing

    fn available(&self, update: &Update, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let here = cx.weak_entity();
        let does = |what: fn(&mut Self, &mut Context<Self>)| {
            let here = here.clone();
            move |_: &mut Window, cx: &mut gpui::App| {
                here.update(cx, what).ok();
            }
        };
        let name = format!("Muse {}", update.version);
        let named = some_bold(
            &[(&name, true), (" is available", false)],
            FontWeight::MEDIUM,
            Some(c(GRAY_200)),
        );
        let size = Some(size(update.size)).filter(|size| !size.is_empty());
        let Highlights {
            warning,
            items,
            more,
        } = &self.highlights;
        let short = warning.is_some() || !items.is_empty();
        let point = |text: &str| {
            div()
                .flex()
                .gap(r(8.))
                .child(div().flex_none().text_color(c(PURPLE_400)).child("•"))
                .child(div().min_w_0().child(text.to_string()))
        };
        let whole = short.then(|| {
            let label = if self.all_notes {
                "Hide full notes".into()
            } else if *more > 0 {
                format!("Full notes (+{more} more)")
            } else {
                "Full notes".into()
            };
            let turn = ease_to(
                "notes turn",
                if self.all_notes { 180. } else { 0. },
                std::time::Duration::from_millis(150),
                ease_in_out,
                window,
                cx,
            );
            let button = hot("full notes", window, cx, |button, t| {
                let color = mix(c(GRAY_500), c(GRAY_300), t);
                button
                    .flex()
                    .items_center()
                    .gap(r(4.))
                    .xs()
                    .text_color(color)
                    .child(turned(icon("chevron_down", 12.).text_color(color), turn))
                    .child(label)
            });
            div()
                .flex()
                .mb(r(16.))
                .child(button.press(does(Self::turn_notes)))
        });
        div()
            .child(
                para(div().flex().child(named).children(
                    size.map(|size| div().text_color(c(GRAY_600)).child(format!(" · {size}"))),
                ))
                .mb(r(4.)),
            )
            .child(
                div()
                    .xs()
                    .text_color(c(GRAY_600))
                    .mb(r(16.))
                    .child(format!("You're on {VERSION}.")),
            )
            .children(warning.as_ref().map(|warning| {
                div()
                    .flex()
                    .items_start()
                    .gap(r(8.))
                    .mb(r(16.))
                    .px(r(12.))
                    .py(r(10.))
                    .rounded(r(8.))
                    .bg(ca(AMBER_500, 0.1))
                    .border(r(1.))
                    .border_color(ca(AMBER_500, 0.3))
                    .child(
                        icon("alert_triangle", 15.)
                            .text_color(c(AMBER_400))
                            .mt(r(2.)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(r(12.))
                            .line_height(r(16.5))
                            .text_color(c(AMBER_200))
                            .child(warning.clone()),
                    )
            }))
            .when(!items.is_empty(), |body| {
                let items = items.iter().map(|item| point(item).line_height(r(19.25)));
                body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(r(6.))
                        .mb(r(12.))
                        .text_size(r(14.))
                        .text_color(c(GRAY_300))
                        .children(items),
                )
            })
            .children(whole)
            .when(self.all_notes || !short, |body| {
                body.child(self.changes(&update.notes, window, cx))
            })
            .child(
                wide(
                    Kind::Main,
                    Some(("download", 16.)),
                    "Update & Restart",
                    window,
                    cx,
                )
                .press(does(Self::download)),
            )
            .child(wide(Kind::Quiet, None, "Later", window, cx).press(does(Self::close)))
    }

    /// Everything the release says, with its headings and points marked as such.
    fn changes(&self, notes: &str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let lines = notes.split('\n').enumerate().map(|(n, line)| {
            let line = line.trim_end();
            let after = |marks: &str| {
                let rest = line.trim_start().strip_prefix(|c| marks.contains(c))?;
                rest.starts_with(char::is_whitespace)
                    .then(|| rest.trim_start().to_string())
            };
            let hashes = line.len() - line.trim_start_matches('#').len();
            let words = div().sm().text_color(c(GRAY_300));
            if line.trim().is_empty() {
                div().h(r(8.))
            } else if (1..=6).contains(&hashes) && line[hashes..].starts_with(char::is_whitespace) {
                let heading = line[hashes..].trim_start().to_uppercase();
                div()
                    .mt(r(if n == 0 { 8. } else { 4. }))
                    .xs()
                    .semibold()
                    .text_color(c(GRAY_400))
                    .child(heading)
            } else if let Some(point) = after("-*") {
                words
                    .flex()
                    .gap(r(8.))
                    .child(div().flex_none().text_color(c(PURPLE_400)).child("•"))
                    .child(div().min_w_0().child(point))
            } else {
                words.child(line.to_string())
            }
        });
        let nothing = notes.is_empty().then(|| {
            div()
                .sm()
                .italic()
                .text_color(c(GRAY_500))
                .child("No release notes provided.")
        });
        let overflows = self.notes.max_offset().y > gpui::px(0.5);
        let lines = div()
            .flex()
            .flex_col()
            .gap(r(4.))
            .p(r(12.))
            .when(overflows, |lines| lines.pr(r(16.)))
            .children(
                (!notes.is_empty())
                    .then(|| lines.collect::<Vec<_>>())
                    .into_iter()
                    .flatten(),
            )
            .children(nothing);
        div()
            .relative()
            .mb(r(20.))
            .rounded(r(8.))
            .bg(ca(GRAY_950, 0.6))
            .border(r(1.))
            .border_color(c(GRAY_800))
            .overflow_hidden()
            .child(
                div()
                    .id("release notes")
                    .max_h(r(190.))
                    .overflow_y_scroll()
                    .track_scroll(&self.notes)
                    .child(lines),
            )
            .child(scrollbar(
                "release notes",
                &self.notes,
                overflows,
                window,
                cx,
            ))
    }

    fn dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let here = cx.weak_entity();
        let does = |what: fn(&mut Self, &mut Context<Self>)| {
            let here = here.clone();
            move |_: &mut Window, cx: &mut gpui::App| {
                here.update(cx, what).ok();
            }
        };
        let again = Some(("refresh_cw", 15.));
        let body = match &self.state {
            State::Closed => return None,
            State::Checking => doing("Checking for updates…"),
            State::UpToDate => div()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(r(8.))
                        .py(r(8.))
                        .mb(r(20.))
                        .sm()
                        .text_color(c(GREEN_400))
                        .child(icon("check", 16.).text_color(c(GREEN_400)))
                        .child("You're on the latest version."),
                )
                .child(wide(Kind::Plain, None, "Done", window, cx).press(does(Self::close))),
            State::CheckFailed(why) => {
                let why = format!(
                    "Couldn't check for updates: {}. Check your connection and try again.",
                    ended(why)
                );
                div().child(trouble(AMBER_400, why, None)).child(
                    wide(Kind::Plain, again, "Try again", window, cx).press(does(Self::check)),
                )
            }
            State::Available => self.available(self.update.as_ref()?, window, cx),
            State::Downloading { done, total } => {
                let (done, total) = (*done, *total);
                let what = match total {
                    0 => "Starting…".into(),
                    _ => format!("{}%", percent(done, total)),
                };
                div()
                    .child(para("Downloading update…").mb(r(16.)))
                    .child(download(done, total, what, String::new(), window, cx))
            }
            State::DownloadFailed(why) => {
                let why = format!(
                    "The download didn't finish: {}. Check your connection and try again.",
                    ended(why)
                );
                let sign = Some(("download", 15.));
                div().child(trouble(RED_400, why, None)).child(
                    wide(Kind::Again, sign, "Retry download", window, cx)
                        .press(does(Self::download)),
                )
            }
            State::Installing => div()
                .flex()
                .flex_col()
                .items_center()
                .py(r(16.))
                .child(div().mb(r(12.)).child(spinning(
                    icon("loader2", 28.).text_color(c(PURPLE_400)),
                    "installing",
                    1.,
                )))
                .child(
                    div()
                        .sm()
                        .text_color(c(GRAY_300))
                        .child("Installing update…"),
                )
                .child(
                    div()
                        .w_full()
                        .mt(r(4.))
                        .xs()
                        .text_center()
                        .text_color(c(GRAY_500))
                        .child(if cfg!(windows) {
                            "Muse will close, and open again when it's done."
                        } else {
                            "Enter your password when macOS asks. Muse will restart automatically."
                        }),
                ),
            State::InstallFailed(why) => {
                let why = format!(
                    "{}. The download is saved, so you can try installing again.",
                    ended(why)
                );
                div()
                    .child(trouble(RED_400, why, None))
                    .child(
                        wide(Kind::Again, again, "Try install again", window, cx)
                            .press(does(Self::install)),
                    )
                    .child(wide(Kind::Quiet, None, "Cancel", window, cx).press(does(Self::close)))
            }
        };
        let busy = matches!(
            self.state,
            State::Checking | State::Downloading { .. } | State::Installing
        );
        let close =
            (!busy).then(|| cross("close update", 18., window, cx).press(does(Self::close)));
        let about = "Muse app updates";
        let sheet = sheet("arrow_up_circle", "Software Update", about, close, window).child(body);
        Some(behind("update", 101, sheet, window))
    }
}

impl Render for Updating {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().absolute().children(self.dialog(window, cx))
    }
}
