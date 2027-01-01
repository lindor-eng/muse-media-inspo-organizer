//! Getting the AI's engine and models: 1.6.0's `ModelSetup.tsx`, at launch, and
//! `ModelUpdateDialog.tsx`, from the File menu.

use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{AnyElement, AsyncApp, Context, Div, Entity, Task, WeakEntity, Window, div, prelude::*};
use muse_core::Muse;
use muse_core::ai::engine::Failure;
use muse_core::ai::ollama::{EMBED_MODEL, Pull, VISION_MODEL};

use crate::dialogs::*;
use crate::store::Store;
use crate::theme::*;

/// About what a picture takes, to say how long a library will.
const SECONDS_EACH: f64 = 7.;

/// What's being downloaded, and how far it has got.
#[derive(Clone)]
struct Pulling {
    what: &'static str,
    pull: Option<Pull>,
}

const ENGINE: &str = "AI engine";
const VISION: &str = "vision model";
const EMBEDDING: &str = "embedding model";

impl Default for Pulling {
    fn default() -> Self {
        Self {
            what: if cfg!(windows) { ENGINE } else { VISION },
            pull: None,
        }
    }
}

/// What the AI still needs.
enum Lacks {
    Nothing,
    Models,
    /// And the models, unless they're there from before.
    Engine(u64),
}

/// Has the engine running, if there is one.
fn look(muse: &Muse) -> Result<Lacks, Failure> {
    if let Some(size) = muse.engine_to_fetch() {
        return Ok(Lacks::Engine(size));
    }
    muse.start_engine()?;
    Ok(if has_both(muse) {
        Lacks::Nothing
    } else {
        Lacks::Models
    })
}

enum Setup {
    Checking,
    Ready,
    Down(Failure),
    /// The engine as well, if there's a size.
    Needed(Option<u64>),
    Downloading(Pulling),
    Done,
}

enum Update {
    Closed,
    Checking,
    Down(Failure),
    Downloading(Pulling),
    Failed(String),
    /// Everything's there. How many pictures there are to describe again.
    Confirm(i64),
    Started,
}

pub struct Models {
    store: Entity<Store>,
    setup: Setup,
    setting_up: Task<()>,
    update: Update,
    updating: Task<()>,
}

/// Downloads the engine if it isn't there, and then whichever model isn't.
fn pull_missing(muse: &Muse, say: &mut dyn FnMut(Pulling)) -> anyhow::Result<()> {
    if muse.engine_to_fetch().is_some() {
        muse.fetch_engine(&mut |pull| {
            say(Pulling {
                what: ENGINE,
                pull: Some(pull),
            })
        })?;
        muse.start_engine()
            .map_err(|why| anyhow::anyhow!("{}", why.reason))?;
    }
    for (model, what) in [(VISION_MODEL, VISION), (EMBED_MODEL, EMBEDDING)] {
        if !muse.ollama().has_model(model) {
            muse.ollama().pull(model, |pull| {
                say(Pulling {
                    what,
                    pull: Some(pull),
                })
            })?;
        }
    }
    Ok(())
}

fn has_both(muse: &Muse) -> bool {
    let status = muse.ai_status();
    status.has_vision_model && status.has_embed_model
}

/// "about 12 minutes".
fn duration(seconds: f64) -> String {
    let some = |n: f64, what: &str| format!("about {n} {what}{}", if n == 1. { "" } else { "s" });
    let minutes = (seconds / 60.).round();
    let (hours, rest) = ((minutes / 60.).floor(), minutes % 60.);
    if seconds < 90. {
        format!("about {} seconds", seconds.round().max(1.))
    } else if minutes < 60. {
        some(minutes, "minute")
    } else if rest == 0. {
        some(hours, "hour")
    } else {
        format!("about {hours}h {rest}m")
    }
}

async fn follow(
    mut steps: UnboundedReceiver<Pulling>,
    this: &WeakEntity<Models>,
    cx: &mut AsyncApp,
    show: fn(&mut Models, Pulling),
) {
    while let Some(step) = steps.next().await {
        this.update(cx, |this, cx| {
            show(this, step);
            cx.notify();
        })
        .ok();
    }
}

impl Models {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            store,
            setup: Setup::Ready,
            setting_up: Task::ready(()),
            update: Update::Closed,
            updating: Task::ready(()),
        };
        // A script says when it wants to see this.
        if !crate::driven() || std::env::var_os("MUSE_KEEP_SETUP").is_some() {
            this.check(cx);
        }
        this
    }

    fn muse(&self, cx: &Context<Self>) -> Muse {
        self.store.read(cx).muse.clone()
    }

    // MARK: At launch

    fn check(&mut self, cx: &mut Context<Self>) {
        self.setup = Setup::Checking;
        let (_, checked) = away::<(), _>(&self.muse(cx), cx, |muse, _| look(muse));
        self.setting_up = cx.spawn(async move |this, cx| {
            let checked = checked.await;
            this.update(cx, |this, cx| {
                this.setup = match checked {
                    Ok(Lacks::Nothing) => Setup::Ready,
                    Ok(Lacks::Models) => Setup::Needed(None),
                    Ok(Lacks::Engine(size)) => Setup::Needed(Some(size)),
                    Err(why) => Setup::Down(why),
                };
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        self.setup = Setup::Downloading(Pulling::default());
        let muse = self.muse(cx);
        let (steps, pulled) = away(&muse, cx, pull_missing);
        self.setting_up = cx.spawn(async move |this, cx| {
            follow(steps, &this, cx, |this, step| {
                this.setup = Setup::Downloading(step)
            })
            .await;
            let pulled = pulled.await;
            let show = |setup, cx: &mut AsyncApp| {
                this.update(cx, |this, cx| {
                    this.setup = setup;
                    cx.notify();
                })
                .ok();
            };
            if let Err(e) = pulled {
                log::error!("couldn't download the models: {e:#}");
                let (_, left) =
                    cx.update(|cx| away::<(), _>(&muse, cx, |muse, _| muse.engine_to_fetch()));
                return show(Setup::Needed(left.await), cx);
            }
            show(Setup::Done, cx);
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            show(Setup::Ready, cx);
        });
        cx.notify();
    }

    fn without(&mut self, cx: &mut Context<Self>) {
        self.setup = Setup::Ready;
        cx.notify();
    }

    // MARK: From the menu

    pub fn open(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update, Update::Checking | Update::Downloading(_)) {
            return;
        }
        self.update = Update::Checking;
        let muse = self.muse(cx);
        let started = away::<(), _>(&muse, cx, |muse, _| look(muse));
        self.updating = cx.spawn(async move |this, cx| {
            let show = |update, cx: &mut AsyncApp| {
                this.update(cx, |this, cx| {
                    this.update = update;
                    cx.notify();
                })
                .ok();
            };
            match started.1.await {
                Ok(Lacks::Nothing) => {}
                Ok(Lacks::Models | Lacks::Engine(_)) => {
                    show(Update::Downloading(Pulling::default()), cx);
                    let (steps, pulled) = cx.update(|cx| away(&muse, cx, pull_missing));
                    follow(steps, &this, cx, |this, step| {
                        this.update = Update::Downloading(step)
                    })
                    .await;
                    if let Err(e) = pulled.await {
                        log::error!("couldn't download the models: {e:#}");
                        return show(Update::Failed(e.to_string()), cx);
                    }
                }
                Err(why) => return show(Update::Down(why), cx),
            }
            let (_, counted) = cx.update(|cx| {
                away::<(), _>(&muse, cx, |muse, _| {
                    let sql = "SELECT COUNT(*) FROM images WHERE is_trashed = 0";
                    anyhow::Ok(muse.connect()?.query_row(sql, [], |row| row.get(0))?)
                })
            });
            match counted.await {
                Ok(count) => show(Update::Confirm(count), cx),
                Err(e) => {
                    log::error!("couldn't count the pictures: {e:#}");
                    show(Update::Closed, cx);
                }
            }
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.update = Update::Closed;
        cx.notify();
    }

    fn reanalyze(&mut self, cx: &mut Context<Self>) {
        self.update = Update::Started;
        let (_, queued) = away::<(), _>(&self.muse(cx), cx, |muse, _| muse.reanalyze_all());
        self.updating = cx.spawn(async move |this, cx| {
            if let Err(e) = queued.await {
                log::error!("couldn't have everything described again: {e:#}");
            }
            // The AI toast says how it goes from here.
            cx.background_executor()
                .timer(Duration::from_millis(1800))
                .await;
            this.update(cx, |this, cx| this.close(cx)).ok();
        });
        cx.notify();
    }

    // MARK: Drawing

    fn downloading(
        &self,
        going: &Pulling,
        dots: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (done, total) = going
            .pull
            .as_ref()
            .map_or((0, 0), |pull| (pull.completed, pull.total));
        let status = going.pull.as_ref().map(|pull| pull.status.clone());
        let status = status.filter(|status| !status.is_empty());
        div()
            .child(
                para(format!(
                    "Downloading {}{dots} This may take a few minutes.",
                    going.what
                ))
                .mb(r(16.)),
            )
            .child(download(
                done,
                total,
                status.unwrap_or_else(|| format!("Starting{dots}")),
                "0%".into(),
                window,
                cx,
            ))
    }

    fn setup(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let here = cx.weak_entity();
        let does = |what: fn(&mut Self, &mut Context<Self>)| {
            let here = here.clone();
            move |_: &mut Window, cx: &mut gpui::App| {
                here.update(cx, what).ok();
            }
        };
        let body = match &self.setup {
            Setup::Checking | Setup::Ready => return None,
            Setup::Down(why) => div()
                .child(trouble(
                    AMBER_400,
                    why.reason.to_string(),
                    why.detail.as_deref(),
                ))
                .child(
                    wide(
                        Kind::Plain,
                        Some(("refresh_cw", 15.)),
                        "Try again",
                        window,
                        cx,
                    )
                    .press(does(Self::check)),
                )
                .child(
                    aside(
                        "Muse works without AI — tagging, alt text, and smart search stay \
                         unavailable until the engine starts.",
                    )
                    .mt(r(12.)),
                )
                .child(
                    wide(Kind::Quiet, None, "Continue without AI", window, cx)
                        .press(does(Self::without)),
                ),
            Setup::Needed(engine) => div()
                .child(
                    para(format!(
                        "Muse uses local AI models for auto-tagging, alt text, and search: \
                         Qwen3-VL for vision (~6 GB) and nomic-embed-text for similarity (~274 MB).{}",
                        engine.map_or_else(String::new, |size| format!(
                            " The engine that runs them is another {:.1} GB.",
                            size as f64 / 1e9
                        ))
                    ))
                    .mb(r(24.)),
                )
                .child(
                    wide(
                        Kind::Main,
                        Some(("download", 16.)),
                        "Download AI Model",
                        window,
                        cx,
                    )
                    .press(does(Self::download)),
                )
                .child(aside("You can skip this and use Muse without AI features").mt(r(12.)))
                .child(
                    wide(Kind::Quiet, None, "Skip for now", window, cx).press(does(Self::without)),
                ),
            Setup::Downloading(going) => self.downloading(going, "...", window, cx),
            Setup::Done => finished("AI model ready!", None),
        };
        let sheet = sheet("sparkles", "AI Setup", "One-time download", None, window).child(body);
        Some(behind("ai setup", 102, sheet, window))
    }

    fn update(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let here = cx.weak_entity();
        let does = |what: fn(&mut Self, &mut Context<Self>)| {
            let here = here.clone();
            move |_: &mut Window, cx: &mut gpui::App| {
                here.update(cx, what).ok();
            }
        };
        let mut leaves = false;
        let body = match &self.update {
            Update::Closed => return None,
            Update::Checking => doing("Starting the local AI engine…"),
            Update::Down(why) => {
                leaves = true;
                div()
                    .child(trouble(
                        AMBER_400,
                        why.reason.to_string(),
                        why.detail.as_deref(),
                    ))
                    .child(
                        wide(
                            Kind::Plain,
                            Some(("refresh_cw", 15.)),
                            "Try again",
                            window,
                            cx,
                        )
                        .press(does(Self::open)),
                    )
            }
            Update::Downloading(going) => self.downloading(going, "…", window, cx),
            Update::Failed(why) => {
                leaves = true;
                let why = why.trim_end_matches('.');
                let why = format!(
                    "The model download didn't finish: {why}. Check your connection and try again."
                );
                div().child(trouble(RED_400, why, None)).child(
                    wide(
                        Kind::Again,
                        Some(("download", 15.)),
                        "Retry download",
                        window,
                        cx,
                    )
                    .press(does(Self::open)),
                )
            }
            Update::Confirm(count) => {
                leaves = true;
                let count = *count;
                let there = div()
                    .flex()
                    .items_center()
                    .gap(r(8.))
                    .mb(r(16.))
                    .sm()
                    .text_color(c(GREEN_400))
                    .child(icon("check", 16.).text_color(c(GREEN_400)))
                    .child("Vision model is installed and up to date.");
                if count == 0 {
                    div()
                        .child(there)
                        .child(
                            para(
                                "Your library is empty — nothing to re-analyze yet. New images \
                                 are analyzed automatically as you add them.",
                            )
                            .mb(r(24.)),
                        )
                        .child(wide(Kind::Plain, None, "Done", window, cx).press(does(Self::close)))
                } else {
                    let s = if count == 1 { "" } else { "s" };
                    let ask = "Re-analyze your library with the current model? This rebuilds AI \
                               descriptions, tags, and search data for all ";
                    let number = count.to_string();
                    div()
                        .child(there)
                        .child(
                            para(some_bold(
                                &[
                                    (ask, false),
                                    (&number, true),
                                    (&format!(" image{s}."), false),
                                ],
                                gpui::FontWeight::MEDIUM,
                                Some(c(GRAY_200)),
                            ))
                            .mb(r(8.)),
                        )
                        .child(div().xs().text_color(c(GRAY_600)).mb(r(24.)).child(format!(
                            "Takes {} and runs in the background. Your manual tags and \
                                     edited notes are kept.",
                            duration(count as f64 * SECONDS_EACH)
                        )))
                        .child(
                            wide(
                                Kind::Main,
                                Some(("refresh_cw", 16.)),
                                format!("Re-analyze all {count} image{s}"),
                                window,
                                cx,
                            )
                            .press(does(Self::reanalyze)),
                        )
                        .child(
                            wide(Kind::Quiet, None, "Not now", window, cx).press(does(Self::close)),
                        )
                }
            }
            Update::Started => finished(
                "Re-analysis started",
                Some("Progress shows in the status toast."),
            ),
        };
        let close = leaves.then(|| cross("close models", 18., window, cx).press(does(Self::close)));
        let about = "Vision model & library re-analysis";
        let sheet = sheet("sparkles", "Update AI Model", about, close, window).child(body);
        Some(behind("ai update", 100, sheet, window))
    }
}

impl Render for Models {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (setup, update) = (self.setup(window, cx), self.update(window, cx));
        div().absolute().children(update).children(setup)
    }
}

#[cfg(test)]
mod tests {
    use super::duration;

    #[test]
    fn says_how_long() {
        for (seconds, said) in [
            (7., "about 7 seconds"),
            (89., "about 89 seconds"),
            (91., "about 2 minutes"),
            (3570., "about 1 hour"),
            (3600. * 2.5, "about 2h 30m"),
            (7200., "about 2 hours"),
        ] {
            assert_eq!(duration(seconds), said);
        }
    }
}
