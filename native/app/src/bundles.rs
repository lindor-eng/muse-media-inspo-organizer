//! Exporting and importing a whole library: 1.6.0's `LibraryExport.tsx` and `LibraryImportDialog.tsx`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    AnyElement, Bounds, Context, Div, Entity, ObjectFit, Pixels, SharedString, Subscription, Task,
    Window, deferred, div, img, prelude::*,
};
use muse_core::bundle::{self, Applied, Exported, Incoming, Phase, Side, Step};
use muse_core::{Event, Muse};

use crate::parts::{backdrop, checkbox, progress_bar};
use crate::pictures::{Picture, Pictures, Wanted};
use crate::store::Store;
use crate::theme::*;

enum Export {
    Idle,
    Working(Step),
    Done(Exported),
    Failed(String),
}

enum Import {
    Idle,
    Inspecting,
    Reviewing {
        incoming: Box<Incoming>,
        at: usize,
        replace: HashSet<String>,
    },
    Applying {
        done: usize,
        total: usize,
    },
    Done(Applied),
    Failed(String),
}

pub struct Bundles {
    store: Entity<Store>,
    export: Export,
    exporting: Task<()>,
    import: Import,
    importing: Task<()>,
    to_rest: bool,
    /// The grid, which the toast is in the middle of.
    pub over: Bounds<Pixels>,
    _watch: Subscription,
}

/// Runs `work` away from the window. The steps it goes through come first, then how it ended.
fn away<T: Send + 'static>(
    muse: &Muse,
    cx: &Context<Bundles>,
    work: impl FnOnce(&Muse, &mut dyn FnMut(Step)) -> anyhow::Result<T> + Send + 'static,
) -> (UnboundedReceiver<Step>, Task<anyhow::Result<T>>) {
    let (say, steps) = unbounded();
    let muse = muse.clone();
    let ending =
        cx.background_spawn(async move { work(&muse, &mut |step| drop(say.unbounded_send(step))) });
    (steps, ending)
}

fn size(bytes: u64) -> String {
    let n = bytes as f64;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..0x10_0000 => format!("{:.1} KB", n / 1024.),
        0x10_0000..0x4000_0000 => format!("{:.1} MB", n / 1024. / 1024.),
        _ => format!("{:.2} GB", n / 1024. / 1024. / 1024.),
    }
}

impl Bundles {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let _watch = cx.subscribe(&store, |this, _, event, cx| {
            if let Event::Bundle(path) = event {
                this.import(path.clone(), cx);
            }
        });
        Self {
            store,
            export: Export::Idle,
            exporting: Task::ready(()),
            import: Import::Idle,
            importing: Task::ready(()),
            to_rest: false,
            over: Bounds::default(),
            _watch,
        }
    }

    // MARK: Export

    pub fn choose_export(&mut self, cx: &mut Context<Self>) {
        if matches!(self.export, Export::Working(_)) {
            return;
        }
        let home = std::env::home_dir().unwrap_or_default();
        let name = format!("Muse Library {}.muse", bundle::today());
        let chosen = cx.prompt_for_new_path(&home.join("Documents"), Some(&name));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(mut to))) = chosen.await {
                if to.extension().is_none() {
                    to.set_extension("muse");
                }
                this.update(cx, |this, cx| this.export(to, cx)).ok();
            }
        })
        .detach();
    }

    pub fn export(&mut self, to: PathBuf, cx: &mut Context<Self>) {
        if matches!(self.export, Export::Working(_)) {
            return;
        }
        self.export = Export::Working(Step {
            phase: Phase::Snapshot,
            current: 0,
            total: 1,
        });
        let muse = self.store.read(cx).muse.clone();
        let (mut steps, ending) = away(&muse, cx, move |muse, say| {
            bundle::export(&muse.connect()?, muse.library(), &to, say)
        });
        self.exporting = cx.spawn(async move |this, cx| {
            let show = |cx: &mut gpui::AsyncApp, export| {
                this.update(cx, |this, cx| {
                    this.export = export;
                    cx.notify();
                })
                .ok();
            };
            while let Some(step) = steps.next().await {
                show(cx, Export::Working(step));
            }
            let ended = match ending.await {
                Ok(exported) => Export::Done(exported),
                Err(e) => Export::Failed(format!("{e:#}")),
            };
            show(cx, ended);
            cx.background_executor().timer(Duration::from_secs(3)).await;
            show(cx, Export::Idle);
        });
        cx.notify();
    }

    fn toast(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let head = |picture: AnyElement, text: String| {
            let text = div().sm().text_color(c(GRAY_200)).child(text);
            div()
                .flex()
                .items_center()
                .gap(r(8.))
                .child(picture)
                .child(text)
        };
        let body = match &self.export {
            Export::Idle => return None,
            Export::Working(step) => {
                let label = match step.phase {
                    Phase::Snapshot => "Snapshotting library…".into(),
                    Phase::Archive => {
                        format!("Packaging files ({} / {})…", step.current, step.total)
                    }
                    _ => "Finalizing bundle…".into(),
                };
                let picture = pulsing(icon("archive", 14.).text_color(c(BLUE_400)), "archiving");
                div()
                    .child(head(picture.into_any_element(), label).mb(r(8.)))
                    .child(progress_bar(
                        "exported",
                        step.current,
                        step.total,
                        window,
                        cx,
                    ))
            }
            Export::Done(done) => {
                let picture = icon("archive", 14.).text_color(c(GREEN_400));
                let what = if done.originals == 1 {
                    "image"
                } else {
                    "images"
                };
                let about = format!("{} {what} · {}", done.originals, size(done.bytes));
                div()
                    .child(head(picture.into_any_element(), "Library exported".into()).mb(r(4.)))
                    .child(div().xs().text_color(c(GRAY_500)).child(about))
            }
            Export::Failed(why) => wrong(why, 14.),
        };
        let bottom = window.viewport_size().height - self.over.bottom();
        let card = div()
            .bg(c(GRAY_800))
            .border(r(1.))
            .border_color(c(GRAY_700))
            .rounded(r(8.))
            .drop_xl()
            .px(r(20.))
            .py(r(12.))
            .min_w(r(300.))
            .max_w(r(360.))
            .child(body);
        let place = div()
            .absolute()
            .left(self.over.left())
            .w(self.over.size.width)
            .bottom(bottom + r(24.).to_pixels(window.rem_size()))
            .flex()
            .justify_center()
            .child(fade_in_y("exporting", card));
        Some(deferred(place).with_priority(41).into_any_element())
    }

    // MARK: Import

    pub fn choose_import(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(mut files))) = chosen.await
                && let Some(file) = files.pop()
            {
                this.update(cx, |this, cx| this.import(file, cx)).ok();
            }
        })
        .detach();
    }

    fn busy(&self) -> bool {
        !matches!(
            self.import,
            Import::Idle | Import::Done(_) | Import::Failed(_)
        )
    }

    pub fn import(&mut self, from: PathBuf, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.import = Import::Inspecting;
        self.to_rest = false;
        let muse = self.store.read(cx).muse.clone();
        let (_, opening) = away(&muse, cx, move |muse, say| {
            bundle::inspect(&muse.connect()?, &from, say)
        });
        self.importing = cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |this, cx| {
                match opened {
                    Ok(incoming) if incoming.duplicates.is_empty() => {
                        this.apply(incoming, HashSet::new(), cx)
                    }
                    Ok(incoming) => {
                        this.import = Import::Reviewing {
                            incoming: Box::new(incoming),
                            at: 0,
                            replace: HashSet::new(),
                        }
                    }
                    Err(e) => this.import = Import::Failed(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn apply(&mut self, incoming: Incoming, replace: HashSet<String>, cx: &mut Context<Self>) {
        self.import = Import::Applying {
            done: 0,
            total: incoming.total,
        };
        let muse = self.store.read(cx).muse.clone();
        let (mut steps, ending) = away(&muse, cx, move |muse, say| {
            incoming.apply(&muse.connect()?, muse.library(), &replace, say)
        });
        self.importing = cx.spawn(async move |this, cx| {
            while let Some(step) = steps.next().await {
                this.update(cx, |this, cx| {
                    this.import = Import::Applying {
                        done: step.current,
                        total: step.total,
                    };
                    cx.notify();
                })
                .ok();
            }
            let ended = ending.await;
            this.update(cx, |this, cx| {
                this.import = match ended {
                    Ok(applied) => Import::Done(applied),
                    Err(e) => Import::Failed(format!("{e:#}")),
                };
                this.store.update(cx, |store, cx| store.refresh(cx));
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn decide(&mut self, replacing: bool, cx: &mut Context<Self>) {
        let Import::Reviewing {
            incoming,
            at,
            replace,
        } = &mut self.import
        else {
            return;
        };
        let last = incoming.duplicates.len();
        let through = if self.to_rest { last } else { *at + 1 };
        if replacing {
            replace.extend(
                incoming.duplicates[*at..through]
                    .iter()
                    .map(|d| d.hash.clone()),
            );
        }
        *at = through;
        cx.notify();
        if through < last {
            return;
        }
        if let Import::Reviewing {
            incoming, replace, ..
        } = std::mem::replace(&mut self.import, Import::Idle)
        {
            self.apply(*incoming, replace, cx);
        }
    }

    /// Esc, and clicking outside.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        // Letting go of what was opened cancels it.
        if !matches!(self.import, Import::Inspecting | Import::Applying { .. }) {
            self.import = Import::Idle;
            cx.notify();
        }
    }

    fn dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = || {
            div()
                .bg(c(GRAY_900))
                .border(r(1.))
                .border_color(c(GRAY_700))
                .rounded(r(12.))
                .drop_2xl()
                .max_w(window.viewport_size().width * 0.92)
        };
        let small = || card().px(r(20.)).py(r(16.)).min_w(r(320.));
        let text = |text: &'static str| div().sm().text_color(c(GRAY_200)).child(text);
        let mut leaves = true;
        let inside = match &self.import {
            Import::Idle => return None,
            Import::Inspecting => {
                leaves = false;
                small().child(text("Reading library bundle…"))
            }
            Import::Applying { done, total } => {
                leaves = false;
                let (done, total) = (*done, *total);
                small()
                    .child(text("Importing library…").mb(r(8.)))
                    .child(progress_bar("imported", done, total, window, cx))
                    .child(
                        div()
                            .xs()
                            .text_color(c(GRAY_500))
                            .mt(r(6.))
                            .child(format!("{done} / {total}")),
                    )
            }
            Import::Done(applied) => {
                let counts = [
                    (applied.added, "added"),
                    (applied.replaced, "replaced"),
                    (applied.kept, "kept"),
                ];
                let counts = counts.iter().filter(|(n, _)| *n > 0);
                let counts: Vec<_> = counts.map(|(n, what)| format!("{n} {what}")).collect();
                let counts = if counts.is_empty() {
                    "Nothing changed".into()
                } else {
                    counts.join(" · ")
                };
                small()
                    .child(text("Import complete").mb(r(4.)))
                    .child(div().xs().text_color(c(GRAY_400)).child(counts))
                    .child(self.closing("Done", window, cx))
            }
            Import::Failed(why) => small()
                .child(wrong(why, 16.).mb(r(8.)))
                .child(self.closing("Close", window, cx)),
            Import::Reviewing { incoming, at, .. } => card()
                .w(r(640.))
                .child(self.review(incoming, *at, window, cx)),
        };
        let here = cx.weak_entity();
        let gone = leaves.then_some(move |_: &mut Window, cx: &mut gpui::App| {
            here.update(cx, |this, cx| this.dismiss(cx)).ok();
        });
        Some(backdrop("bundle", 0.55, 60, gone, inside, window).into_any_element())
    }

    fn closing(&self, label: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let here = cx.weak_entity();
        let button = solid(label, false, window, cx).press(move |_, cx| {
            here.update(cx, |this, cx| this.dismiss(cx)).ok();
        });
        div().mt(r(12.)).flex().justify_end().child(button)
    }

    fn review(
        &self,
        incoming: &Incoming,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = incoming.duplicates.len();
        let duplicate = &incoming.duplicates[at];
        let remaining = count - at - 1;
        let here = cx.weak_entity();
        let does = |what: fn(&mut Self, &mut Context<Self>)| {
            let here = here.clone();
            move |_: &mut Window, cx: &mut gpui::App| {
                here.update(cx, what).ok();
            }
        };
        let rest = match remaining {
            0 => "Apply this choice (no further duplicates)".into(),
            1 => "Apply this choice to the remaining 1 duplicate".into(),
            n => format!("Apply this choice to the remaining {n} duplicates"),
        };
        let leave = hot("leave", window, cx, |button, t| {
            let color = mix(c(GRAY_500), c(GRAY_200), t);
            button.p(r(2.)).child(icon("x", 16.).text_color(color))
        });
        let cancel = hot("cancel import", window, cx, |button, t| {
            button
                .px(r(12.))
                .py(r(6.))
                .xs()
                .text_color(mix(c(GRAY_400), c(GRAY_200), t))
                .child("Cancel import")
        });
        let here_too = here.clone();
        div()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(r(20.))
                    .py(r(12.))
                    .border_b(r(1.))
                    .border_color(c(GRAY_800))
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .sm()
                                    .medium()
                                    .text_color(c(GRAY_200))
                                    .child("Duplicate found"),
                            )
                            .child(div().xs().text_color(c(GRAY_500)).child(format!(
                                "{} of {count} · {}",
                                at + 1,
                                duplicate.filename
                            ))),
                    )
                    .child(leave.press(does(|this, cx| this.dismiss(cx)))),
            )
            .child(
                div()
                    .flex()
                    .gap(r(16.))
                    .px(r(20.))
                    .py(r(16.))
                    .child(side("Keep this (current)", &duplicate.local, window, cx))
                    .child(side(
                        "Replace with this (incoming)",
                        &duplicate.incoming,
                        window,
                        cx,
                    )),
            )
            .child(
                div().px(r(20.)).pb(r(16.)).flex().child(
                    div()
                        .id("to the rest")
                        .flex()
                        .items_center()
                        .gap(r(8.))
                        .xs()
                        .text_color(c(GRAY_400))
                        .cursor_pointer()
                        .child(checkbox(self.to_rest))
                        .child(rest)
                        .press(move |_, cx| {
                            here_too
                                .update(cx, |this, cx| {
                                    this.to_rest = !this.to_rest;
                                    cx.notify();
                                })
                                .ok();
                        }),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(r(8.))
                    .px(r(20.))
                    .py(r(12.))
                    .border_t(r(1.))
                    .border_color(c(GRAY_800))
                    .bg(ca(GRAY_950, 0.4))
                    .rounded_b(r(12.))
                    .child(cancel.press(does(|this, cx| this.dismiss(cx))))
                    .child(
                        solid("Keep current", false, window, cx)
                            .press(does(|this, cx| this.decide(false, cx))),
                    )
                    .child(
                        solid("Replace with incoming", true, window, cx)
                            .press(does(|this, cx| this.decide(true, cx))),
                    ),
            )
    }
}

/// What went wrong, with a red sign.
fn wrong(why: &str, sign: f32) -> Div {
    div()
        .flex()
        .items_start()
        .gap(r(8.))
        .child(icon("alert_circle", sign).text_color(c(RED_400)).mt(r(2.)))
        .child(
            div()
                .min_w_0()
                .sm()
                .text_color(c(GRAY_200))
                .child(why.to_string()),
        )
}

fn solid(
    label: &'static str,
    main: bool,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::Stateful<Div> {
    hot(label, window, cx, |button, t| {
        let (from, to, text) = if main {
            (c(BLUE_600), c(BLUE_500), gpui::white())
        } else {
            (c(GRAY_700), c(GRAY_600), c(GRAY_200))
        };
        button
            .px(r(12.))
            .py(r(6.))
            .xs()
            .rounded(r(6.))
            // These change at once in 1.6.0.
            .bg(if t > 0. { to } else { from })
            .text_color(text)
            .child(label)
    })
}

fn side(label: &'static str, side: &Side, window: &mut Window, cx: &mut gpui::App) -> Div {
    let tiny = || div().text_size(r(10.)).line_height(r(15.));
    let picture = side.thumbnail.as_ref();
    let picture =
        picture.and_then(
            |path| match Pictures::get(&Wanted::all(path.clone()), window, cx) {
                Picture::Ready(picture) => Some(picture),
                _ => None,
            },
        );
    let square = r(291.);
    let title = if side.title.is_empty() {
        "Untitled".into()
    } else {
        SharedString::from(side.title.clone())
    };
    let more = side.tags.len().saturating_sub(6);
    div()
        .w(square)
        .flex_none()
        .flex()
        .flex_col()
        .gap(r(8.))
        .child(
            tiny()
                .text_color(c(GRAY_500))
                .child(spaced(&label.to_uppercase(), 0.5)),
        )
        .child(
            div()
                .size(square)
                .bg(c(GRAY_800))
                .rounded(r(6.))
                .border(r(1.))
                .border_color(c(GRAY_700))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .map(|frame| match picture {
                    Some(picture) => frame.child(
                        img(picture)
                            .size_full()
                            .aspect_square()
                            .rounded(r(5.))
                            .object_fit(ObjectFit::Cover),
                    ),
                    None => frame.child(icon("image_off", 20.).text_color(c(GRAY_600))),
                }),
        )
        .child(line(title).xs().text_color(c(GRAY_200)))
        .child(
            tiny()
                .flex()
                .items_center()
                .gap(r(6.))
                .min_h(r(16.))
                .text_color(c(GRAY_500))
                .children(side.board.clone().map(|board| {
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(r(4.))
                        .child(icon("folder_open", 10.).text_color(ca(YELLOW_500, 0.8)))
                        .child(line(board))
                }))
                .when(side.is_trashed, |about| {
                    about.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(r(4.))
                            .text_color(ca(RED_400, 0.8))
                            .child(icon("trash2", 10.).text_color(ca(RED_400, 0.8)))
                            .child("Trashed"),
                    )
                }),
        )
        .child(if side.tags.is_empty() {
            tiny().italic().text_color(c(GRAY_600)).child("No tags")
        } else {
            div()
                .flex()
                .flex_wrap()
                .gap(r(4.))
                .children(side.tags.iter().take(6).map(|tag| {
                    line(tag.clone())
                        .text_size(r(10.))
                        .line_height(r(15.))
                        .text_color(c(GRAY_300))
                        .bg(c(GRAY_800))
                        .border(r(1.))
                        .border_color(c(GRAY_700))
                        .px(r(6.))
                        .py(r(2.))
                        .rounded_full()
                        .max_w(r(128.))
                }))
                .when(more > 0, |tags| {
                    tags.child(tiny().text_color(c(GRAY_500)).child(format!("+{more}")))
                })
        })
}

impl Render for Bundles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (toast, dialog) = (self.toast(window, cx), self.dialog(window, cx));
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .children(toast)
            .children(dialog)
    }
}
