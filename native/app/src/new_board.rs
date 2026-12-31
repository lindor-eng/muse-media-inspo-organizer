//! A new board, empty or filled by the AI: 1.6.0's `MoodboardDialog.tsx`.

use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Subscription, Task, Window, div, prelude::*,
};
use muse_core::ai::search::{BoardStage, moodboard};
use muse_core::db::{folders, images};

use crate::dialogs::{away, backdrop, checkbox, cross, some_bold};
use crate::input::{Down, Input, Said, Up};
use crate::parts::{Frame, boxed};
use crate::store::{Store, View};
use crate::theme::*;

const LEAST: usize = 3;
const MOST: usize = 100;
const USUAL: usize = 24;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Ai,
    Empty,
}

#[derive(Clone)]
enum Stage {
    Closed,
    Form,
    Searching(Option<BoardStage>),
    /// With this many pictures.
    Creating(usize),
    Done {
        board: String,
        name: String,
        count: usize,
        wanted: Option<usize>,
    },
    Failed(String),
}

pub struct NewBoard {
    store: Entity<Store>,
    stage: Stage,
    work: Task<()>,
    mode: Mode,
    prompt: Entity<Input>,
    count: Entity<Input>,
    name: Entity<Input>,
    empty_name: Entity<Input>,
    /// Kept from one time to the next.
    accurate: bool,
    _watch: Vec<Subscription>,
}

/// The first few words of what was asked for, as a title.
fn name_from(prompt: &str) -> String {
    let plain: String = prompt
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let title = |word: &str| {
        let mut letters = word.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        first.chain(letters).collect::<String>()
    };
    let words: Vec<_> = plain.split_whitespace().take(5).map(title).collect();
    let name = words.join(" ");
    if name.is_empty() {
        return "Moodboard".into();
    }
    if name.chars().count() <= 40 {
        return name;
    }
    let short: String = name.chars().take(40).collect();
    format!("{}…", short.trim_end())
}

impl NewBoard {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hint = "e.g. moody sunset landscapes with warm oranges and silhouetted trees";
        let prompt = cx.new(|cx| Input::new(hint, window, cx).lines());
        let count = cx.new(|cx| Input::new("", window, cx));
        let name = cx.new(|cx| Input::new("Derived from prompt if empty", window, cx));
        let empty_name = cx.new(|cx| Input::new("Untitled board", window, cx));
        let _watch = vec![
            cx.observe_in(&store, window, |this, store, window, cx| {
                if store.read(cx).new_board {
                    store.update(cx, |store, _| store.new_board = false);
                    this.open(window, cx);
                }
            }),
            cx.observe(&prompt, |_, _, cx| cx.notify()),
            cx.observe(&name, |_, _, cx| cx.notify()),
            cx.observe(&empty_name, |_, _, cx| cx.notify()),
            cx.subscribe(&count, |this, _, said, cx| {
                if *said == Said::Changed {
                    this.keep_count(0, cx);
                }
            }),
            cx.subscribe(&empty_name, |this, _, said, cx| {
                if *said == Said::Enter {
                    this.submit(cx);
                }
            }),
        ];
        Self {
            store,
            stage: Stage::Closed,
            work: Task::ready(()),
            mode: Mode::Ai,
            prompt,
            count,
            name,
            empty_name,
            accurate: false,
            _watch,
        }
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Closed) {
            return;
        }
        for input in [&self.prompt, &self.name, &self.empty_name] {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        let usual = USUAL.to_string();
        self.count
            .update(cx, |count, cx| count.set_text(&usual, cx));
        self.stage = Stage::Form;
        self.choose(Mode::Ai, window, cx);
    }

    fn choose(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != mode {
            // One name, whichever kind of board it's for.
            let (from, to) = match mode {
                Mode::Ai => (&self.empty_name, &self.name),
                Mode::Empty => (&self.name, &self.empty_name),
            };
            let name = from.read(cx).text().to_string();
            to.update(cx, |to, cx| to.set_text(&name, cx));
        }
        self.mode = mode;
        let field = match mode {
            Mode::Ai => &self.prompt,
            Mode::Empty => &self.empty_name,
        };
        field.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    fn wanted(&self, cx: &App) -> usize {
        self.count.read(cx).text().parse().unwrap_or(0)
    }

    /// Keeps the number one that's allowed, `by` more than it was.
    fn keep_count(&mut self, by: isize, cx: &mut Context<Self>) {
        let typed: String = self
            .count
            .read(cx)
            .text()
            .chars()
            .filter(char::is_ascii_digit)
            .take(6)
            .collect();
        let count = typed
            .parse::<usize>()
            .unwrap_or(0)
            .saturating_add_signed(by);
        let count = count.clamp(LEAST, MOST).to_string();
        self.count
            .update(cx, |input, cx| input.set_text(&count, cx));
        cx.notify();
    }

    fn busy(&self) -> bool {
        matches!(self.stage, Stage::Searching(_) | Stage::Creating(_))
    }

    /// Esc, clicking outside, and every button that closes it.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.busy() && !matches!(self.stage, Stage::Closed) {
            self.stage = Stage::Closed;
            cx.notify();
        }
    }

    fn ready(&self, cx: &App) -> bool {
        let field = match self.mode {
            Mode::Ai => &self.prompt,
            Mode::Empty => &self.empty_name,
        };
        matches!(self.stage, Stage::Form) && !field.read(cx).text().trim().is_empty()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let muse = self.store.read(cx).muse.clone();
        let (steps, ending) = match self.mode {
            Mode::Empty => {
                let name = self.empty_name.read(cx).text().trim().to_string();
                self.stage = Stage::Creating(0);
                away(&muse, cx, move |muse, _: &mut dyn FnMut(Stage)| {
                    let board = folders::create(&muse.connect()?, &name, None)?.id;
                    Ok(Stage::Done {
                        board,
                        name,
                        count: 0,
                        wanted: None,
                    })
                })
            }
            Mode::Ai => {
                let prompt = self.prompt.read(cx).text().trim().to_string();
                let name = self.name.read(cx).text().trim().to_string();
                let (wanted, accurate) = (self.wanted(cx), self.accurate);
                self.stage = Stage::Searching(None);
                away(&muse, cx, move |muse, say| {
                    let db = muse.connect()?;
                    let found =
                        moodboard(&db, muse.ollama(), &prompt, wanted, accurate, |stage| {
                            say(Stage::Searching(Some(stage)))
                        })?;
                    let count = found.len();
                    if count == 0 {
                        return Ok(Stage::Failed(
                            "Nothing in your library matched this prompt strongly enough. Try \
                             broader wording, or check that images have finished indexing."
                                .into(),
                        ));
                    }
                    say(Stage::Creating(count));
                    let name = if name.is_empty() {
                        name_from(&prompt)
                    } else {
                        name
                    };
                    let board = folders::create(&db, &name, None)?.id;
                    for one in found {
                        let changes = images::Changes {
                            folder_id: Some(Some(board.clone())),
                            ..Default::default()
                        };
                        images::update(&db, &one.id, changes)?;
                    }
                    Ok(Stage::Done {
                        board,
                        name,
                        count,
                        wanted: Some(wanted),
                    })
                })
            }
        };
        self.follow(steps, ending, cx);
        cx.notify();
    }

    fn follow(
        &mut self,
        mut steps: UnboundedReceiver<Stage>,
        ending: Task<anyhow::Result<Stage>>,
        cx: &mut Context<Self>,
    ) {
        self.work = cx.spawn(async move |this, cx| {
            while let Some(stage) = steps.next().await {
                this.update(cx, |this, cx| {
                    this.stage = stage;
                    cx.notify();
                })
                .ok();
            }
            let ended = ending.await.unwrap_or_else(|e| {
                log::error!("couldn't make a board: {e:#}");
                Stage::Failed(e.to_string())
            });
            this.update(cx, |this, cx| {
                this.stage = ended;
                this.store.update(cx, |store, cx| store.refresh(cx));
                cx.notify();
            })
            .ok();
        });
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        if let Stage::Done { board, .. } = &self.stage {
            let board = View::Board(board.clone());
            self.store.update(cx, |store, cx| store.show(board, cx));
        }
        self.dismiss(cx);
    }

    fn try_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stage = Stage::Form;
        self.choose(self.mode, window, cx);
    }

    // MARK: Drawing

    fn form(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let kinds = [("AI moodboard", Mode::Ai), ("Empty board", Mode::Empty)];
        let kinds = kinds.map(|(label, mode)| {
            let chosen = self.mode == mode;
            let here = cx.weak_entity();
            let picked = ease_to(
                (label, 0_usize),
                if chosen { 1. } else { 0. },
                Duration::from_millis(150),
                ease_in_out,
                window,
                cx,
            );
            hot(label, window, cx, |button, t| {
                let resting = mix(c(GRAY_400), c(GRAY_200), t);
                button
                    .flex_1()
                    .flex()
                    .justify_center()
                    .py(r(6.))
                    .rounded(r(6.))
                    .bg(mix(ca(GRAY_700, 0.), c(GRAY_700), picked))
                    .text_color(mix(resting, c(GRAY_100), picked))
                    .child(label)
            })
            .press(move |window, cx| {
                here.update(cx, |this, cx| this.choose(mode, window, cx))
                    .ok();
            })
        });
        let kinds = div()
            .flex()
            .items_center()
            .gap(r(4.))
            .p(r(2.))
            .bg(ca(GRAY_800, 0.6))
            .rounded(r(8.))
            .xs()
            .children(kinds);

        let here = cx.weak_entity();
        let cancel = quiet("Cancel", window, cx).press(move |_, cx| {
            here.update(cx, |this, cx| this.dismiss(cx)).ok();
        });
        let ready = self.ready(cx);
        let ai = self.mode == Mode::Ai;
        let label = if ai {
            "Generate moodboard"
        } else {
            "Create board"
        };
        let here = cx.weak_entity();
        let submit = blue(label, ai.then_some("sparkles"), ready, window, cx).press_if(
            ready,
            move |_, cx| {
                here.update(cx, |this, cx| this.submit(cx)).ok();
            },
        );
        body()
            .gap(r(16.))
            .child(kinds)
            .map(|form| match self.mode {
                Mode::Ai => self.brief(form, window, cx),
                Mode::Empty => form.child(labelled(
                    "Board name",
                    None,
                    &self.empty_name,
                    boxed(&self.empty_name, FIELD, window, cx).sm(),
                )),
            })
            .child(row().pt(r(4.)).child(cancel).child(submit))
    }

    fn brief(&self, form: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let hint = "Muse searches your library semantically — describe subject, mood, colors, \
                    composition, or lighting.";
        let prompt = labelled(
            "Describe the moodboard",
            None,
            &self.prompt,
            boxed(&self.prompt, FIELD, window, cx).h(r(98.)).sm(),
        )
        .child(tiny().mt(r(10.)).mr(r(-4.)).child(hint));

        let here = cx.weak_entity();
        let accurate = move |_: &mut Window, cx: &mut App| {
            here.update(cx, |this, cx| {
                this.accurate = !this.accurate;
                cx.notify();
            })
            .ok();
        };
        let accurate = div()
            .id("high accuracy")
            .group("high accuracy")
            .flex()
            .items_start()
            .gap(r(10.))
            .cursor_pointer()
            .child(
                checkbox(self.accurate)
                    .id("accurate")
                    .mt(r(2.))
                    .press(accurate.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .xs()
                            .medium()
                            .text_color(c(GRAY_300))
                            .group_hover("high accuracy", |label| label.text_color(c(GRAY_100)))
                            .child("High accuracy"),
                    )
                    .child(tiny().child(
                        "AI visually double-checks borderline matches before adding them. Slower \
                         (up to a minute or two) but noticeably more on-theme.",
                    )),
            )
            .tap(accurate);

        let name = labelled(
            "Board name",
            Some("(optional)"),
            &self.name,
            boxed(&self.name, FIELD, window, cx).sm(),
        );
        let mut name = name.flex_1().min_w_0();
        name.style().flex_grow = Some(2.);
        form.child(prompt).child(accurate).child(
            div()
                .flex()
                .items_end()
                .gap(r(12.))
                .child(self.number(window, cx).flex_1().min_w_0())
                .child(name),
        )
    }

    /// A number the arrow keys and two small buttons change as well.
    fn number(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let over = window.use_keyed_state("number over", cx, |_, _| false);
        let shown = *over.read(cx) || self.count.read(cx).is_focused(window);
        let step = |id: &'static str, by: isize, cx: &mut Context<Self>| {
            let arrow = icon("number_down", 7.).text_color(gpui::white());
            div()
                .id(id)
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .child(if by > 0 { turned(arrow, 180.) } else { arrow })
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.count.update(cx, |count, cx| count.focus(window, cx));
                        this.keep_count(by, cx);
                    }),
                )
        };
        let steps = shown.then(|| {
            div()
                .absolute()
                .right(r(13.))
                .top(r(9.))
                .w(r(15.))
                .h(r(20.))
                .flex()
                .flex_col()
                .bg(srgb(0x424242))
                .child(step("more", 1, cx))
                .child(step("fewer", -1, cx))
        });
        let field = div()
            .id("number")
            .relative()
            .capture_action(cx.listener(|this, _: &Up, _, cx| {
                cx.stop_propagation();
                this.keep_count(1, cx);
            }))
            .capture_action(cx.listener(|this, _: &Down, _, cx| {
                cx.stop_propagation();
                this.keep_count(-1, cx);
            }))
            .on_hover(move |hovered, _, cx| {
                over.update(cx, |over, cx| {
                    *over = *hovered;
                    cx.notify();
                })
            })
            .child(boxed(&self.count, FIELD, window, cx).sm())
            .children(steps);
        labelled("Number of images", None, &self.count, field)
    }

    fn done(
        &self,
        name: &str,
        count: usize,
        wanted: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let bold = FontWeight::SEMIBOLD;
        let number = count.to_string();
        let s = if count == 1 { "" } else { "s" };
        let to = format!(" image{s} to ");
        let said = if count > 0 {
            let parts = [
                ("Added ", false),
                (&*number, true),
                (&*to, false),
                (name, true),
                (".", false),
            ];
            some_bold(&parts, bold, None)
        } else {
            some_bold(
                &[("Created ", false), (name, true), (".", false)],
                bold,
                None,
            )
        };
        let short = wanted.filter(|wanted| count < *wanted).map(|_| {
            div().xs().text_color(c(GRAY_500)).child(format!(
                "Only {count} of your library's images matched the prompt strongly — weaker \
                 matches were left out to keep the board on-theme."
            ))
        });
        let (close, open) = (cx.weak_entity(), cx.weak_entity());
        body()
            .gap(r(16.))
            .child(div().sm().text_color(c(GRAY_200)).child(said))
            .children(short)
            .child(
                row()
                    .child(quiet("Close", window, cx).press(move |_, cx| {
                        close.update(cx, |this, cx| this.dismiss(cx)).ok();
                    }))
                    .child(
                        blue("Open board", None, true, window, cx).press(move |_, cx| {
                            open.update(cx, |this, cx| this.show(cx)).ok();
                        }),
                    ),
            )
    }

    fn failed(&self, why: &str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (close, again) = (cx.weak_entity(), cx.weak_entity());
        body()
            .gap(r(16.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(r(8.))
                    .sm()
                    .text_color(c(RED_300))
                    .child(icon("alert_circle", 16.).text_color(c(RED_300)).mt(r(2.)))
                    .child(div().min_w_0().child(why.to_string())),
            )
            .child(
                row()
                    .child(quiet("Close", window, cx).press(move |_, cx| {
                        close.update(cx, |this, cx| this.dismiss(cx)).ok();
                    }))
                    .child(
                        blue("Try again", None, true, window, cx).press(move |window, cx| {
                            again.update(cx, |this, cx| this.try_again(window, cx)).ok();
                        }),
                    ),
            )
    }

    fn dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let working = |text: String| {
            body()
                .pt(r(8.))
                .flex_row()
                .items_center()
                .gap(r(12.))
                .sm()
                .text_color(c(GRAY_300))
                .child(spinning(
                    icon("loader2", 16.).text_color(c(BLUE_400)),
                    "making a board",
                    1.,
                ))
                .child(text)
        };
        let inside = match self.stage.clone() {
            Stage::Closed => return None,
            Stage::Form => self.form(window, cx),
            Stage::Searching(stage) => working(match stage {
                Some(BoardStage::Analyzing) => "Understanding your prompt…".into(),
                Some(BoardStage::Verifying { current, total }) => {
                    format!("Visually checking matches… {current}/{total}")
                }
                _ => "Scanning your library for the best matches…".into(),
            }),
            Stage::Creating(0) => working("Creating board…".into()),
            Stage::Creating(count) => {
                let s = if count == 1 { "" } else { "s" };
                working(format!("Adding {count} image{s} to the board…"))
            }
            Stage::Done {
                name,
                count,
                wanted,
                ..
            } => self.done(&name, count, wanted, window, cx),
            Stage::Failed(why) => self.failed(&why, window, cx),
        };
        let here = cx.weak_entity();
        let gone = move |_: &mut Window, cx: &mut App| {
            here.update(cx, |this, cx| this.dismiss(cx)).ok();
        };
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .px(r(20.))
            .pt(r(16.))
            .pb(r(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(r(8.))
                    .child(icon("sparkles", 16.).text_color(c(BLUE_400)))
                    .child(
                        div()
                            .sm()
                            .semibold()
                            .text_color(c(GRAY_100))
                            .child("New board"),
                    ),
            )
            .child(
                cross("close new board", 14., window, cx)
                    .p(r(4.))
                    .m(r(-4.))
                    .when(self.busy(), |close| close.opacity(0.4))
                    .press_if(!self.busy(), gone.clone()),
            );
        let card = div()
            .w(r(520.))
            .max_w(window.viewport_size().width * 0.92)
            .bg(c(GRAY_900))
            .border(r(1.))
            .border_color(c(GRAY_700))
            .rounded(r(12.))
            .drop_2xl()
            .child(head)
            .child(inside);
        let behind = backdrop("new board", black(0.55), 70, Some(gone), card, window);
        Some(behind.into_any_element())
    }
}

const FIELD: Frame = Frame {
    bg: GRAY_800,
    border: GRAY_700,
    radius: 6.,
    pad: (12., 8.),
};

fn body() -> Div {
    div().flex().flex_col().px(r(20.)).pb(r(20.)).pt(r(4.))
}

fn row() -> Div {
    div().flex().items_center().justify_end().gap(r(8.))
}

fn tiny() -> Div {
    div()
        .text_size(r(11.))
        .line_height(r(16.5))
        .text_color(c(GRAY_500))
}

/// A field with its name over it, which puts the cursor there too.
fn labelled(
    label: &'static str,
    more: Option<&'static str>,
    input: &Entity<Input>,
    field: impl IntoElement,
) -> Div {
    let input = input.clone();
    let label = div()
        .id(label)
        .h(r(24.))
        .flex()
        .items_center()
        .gap(r(3.5))
        .xs()
        .medium()
        .text_color(c(GRAY_400))
        .child(label)
        .children(more.map(|more| div().text_color(c(GRAY_600)).child(more)))
        .tap(move |window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
    div().child(label).child(div().mt(r(6.)).child(field))
}

fn quiet(label: &'static str, window: &mut Window, cx: &mut App) -> gpui::Stateful<Div> {
    hot(label, window, cx, |button, t| {
        // This changes at once in 1.6.0.
        let color = if t > 0. { GRAY_200 } else { GRAY_400 };
        button
            .px(r(12.))
            .py(r(6.))
            .xs()
            .text_color(c(color))
            .child(label)
    })
}

fn blue(
    label: &'static str,
    sign: Option<&'static str>,
    ready: bool,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<Div> {
    hot(label, window, cx, |button, t| {
        let (bg, text) = match (ready, t > 0.) {
            (false, _) => (c(GRAY_700), c(GRAY_500)),
            (true, true) => (c(BLUE_500), gpui::white()),
            (true, false) => (c(BLUE_600), gpui::white()),
        };
        button
            .flex()
            .items_center()
            .gap(r(6.))
            .px(r(12.))
            .py(r(6.))
            .xs()
            .rounded(r(6.))
            .bg(bg)
            .text_color(text)
            .children(sign.map(|sign| icon(sign, 12.).text_color(text)))
            .child(label)
    })
}

impl Render for NewBoard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().absolute().children(self.dialog(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::name_from;

    #[test]
    fn names_a_board() {
        for (prompt, name) in [
            (
                "moody sunset landscapes, with warm oranges",
                "Moody Sunset Landscapes With Warm",
            ),
            ("Café naïve été", "Café Naïve Été"),
            ("don't", "Don T"),
            ("!?", "Moodboard"),
            (
                "extraordinarily photographic representations everywhere",
                "Extraordinarily Photographic Representat…",
            ),
        ] {
            assert_eq!(name_from(prompt), name);
        }
    }
}
