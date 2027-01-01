//! Pictures like the open one: 1.6.0's `SimilarImagesStrip.tsx` and `SimilarityInspectorPopover.tsx`.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, ObjectFit, Pixels, ScrollHandle, Subscription,
    Window, canvas, deferred, div, img, prelude::*,
};
use muse_core::ai::search::{NoneSimilar, likeness_percent};
use muse_core::db::images::Image;
use muse_core::db::similarity::{Changes, Likeness};

use crate::grid::picture_of;
use crate::parts::{self, Titled as _, slider};
use crate::pictures::{Picture, Pictures, Wanted};
use crate::store::Store;
use crate::tabbing::*;
use crate::theme::*;

const SIZE: f32 = 88.;
const COLORS_HELP: &str = "Similar colors: Re-ranks by extracted palette overlap and dominant-hue agreement. Useful when you want to find images that share the same chromatic mood, even if their subjects differ.";
const LENS_HELP: &str = "Strict tightest likeness cutoff (fewer neighbors). Close and Narrow are progressively looser. Wide (Default) applies no cutoff. With a lens, thumbnail % is headroom above that cutoff (0% at the floor). With Wide, % uses the full library scale. Likeness combines caption embeddings, perceptual hash, and palette overlap.";
const LENSES: [(&str, Option<Likeness>); 4] = [
    ("Strict", Some(Likeness::Strict)),
    ("Close", Some(Likeness::Balanced)),
    ("Narrow", Some(Likeness::Broad)),
    ("Wide (Default)", None),
];

pub struct Strip {
    store: Entity<Store>,
    /// How many to find, while it's being chosen.
    choosing: Option<i64>,
    of: Option<String>,
    lens: Bounds<Pixels>,
    _watch: Subscription,
}

fn tiny() -> Div {
    div().text_size(r(10.)).line_height(r(15.))
}

fn explain(none: Option<NoneSimilar>) -> &'static str {
    match none {
        // There it's downloaded, and there's no console to look in.
        Some(NoneSimilar::OllamaUnavailable) if cfg!(windows) => {
            "Ollama isn't running — the AI server is needed for similarity. Relaunch Muse, and download the AI model if it asks."
        }
        Some(NoneSimilar::OllamaUnavailable) => {
            "Ollama isn't running — the AI server is needed for similarity. Confirm the bundled Ollama process is up (check the main process console) or relaunch Muse."
        }
        Some(NoneSimilar::EmbeddingFailed) => {
            "Could not generate a caption embedding for this image. Re-analyze it from the right-click menu and try again."
        }
        Some(NoneSimilar::NothingToCompare) => {
            "You need at least two indexed images for matches (Trash excluded). Import another reference — indexing queues after import — wait a moment, then re-open this file."
        }
        Some(NoneSimilar::BelowThreshold) => {
            "Nothing met your likeness cutoff — widen the lens menu (toward Narrow, Close, or Wide), bump Max suggestions in settings, or clear strip filters."
        }
        None => {
            "No close neighbors for this image yet. Imports still indexing show up after a moment."
        }
    }
}

fn thumbnail(image: &Image, window: &mut Window, cx: &mut App) -> Option<gpui::Img> {
    match Pictures::get(&Wanted::all(picture_of(image)), window, cx) {
        Picture::Ready(picture) => Some(
            img(picture)
                .size_full()
                // Or it takes the picture's own shape, and is cut off at the bottom.
                .aspect_square()
                .rounded(r(5.))
                .object_fit(ObjectFit::Cover),
        ),
        _ => None,
    }
}

fn name(image: &Image) -> &str {
    if image.title.is_empty() {
        &image.filename
    } else {
        &image.title
    }
}

impl Strip {
    pub fn new(store: Entity<Store>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            _watch: cx.observe(&store, |this, store, cx| {
                let open = &store.read(cx).open;
                if this.of != *open {
                    this.of.clone_from(open);
                    this.choosing = None;
                }
                cx.notify();
            }),
            store,
            choosing: None,
            of: None,
            lens: Bounds::default(),
        }
    }

    fn lens(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let floor = self.store.read(cx).likeness.floor;
        let at = LENSES
            .iter()
            .position(|(_, lens)| *lens == floor)
            .unwrap_or_default();
        let (edge, color) = if floor.is_none() {
            (ca(AMBER_900, 0.7), ca(AMBER_500, 0.95))
        } else {
            (c(GRAY_800), c(GRAY_400))
        };
        let here = cx.entity();
        let store = self.store.clone();
        let bounds = self.lens;
        tiny()
            .id("lens")
            .relative()
            .flex_none()
            .rounded(r(4.))
            .border(r(1.))
            .border_color(edge)
            .bg(c(GRAY_950))
            .pl(r(8.))
            .pr(r(20.))
            .py(r(2.))
            .w(r(100.))
            .text_color(color)
            .cursor_pointer()
            .focus(|lens| lens.shadow(vec![outline(1., ca(BLUE_500, 0.6))]))
            .child(line(LENSES[at].0))
            .child(
                div()
                    .absolute()
                    .right(r(3.))
                    .bottom(r(2.))
                    .child(icon("chevron_down", 12.).text_color(c(GRAY_600))),
            )
            .child(
                canvas(
                    move |bounds, _, cx| here.update(cx, |this, _| this.lens = bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .opens(move |window, cx| {
                let store = store.clone();
                let names = LENSES.map(|(name, _)| name.to_string()).to_vec();
                crate::platform::choose(names, at, bounds, 10., window, cx, move |n, cx| {
                    store.update(cx, |store, cx| {
                        let floor = Some(LENSES[n].1);
                        store.set_likeness(
                            Changes {
                                floor,
                                ..Default::default()
                            },
                            cx,
                        )
                    });
                });
            })
    }

    fn colors(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on = self.store.read(cx).by_color;
        let store = self.store.clone();
        let help = if on {
            format!("{COLORS_HELP} Active — click again for likeness-only ranking.")
        } else {
            COLORS_HELP.into()
        };
        let chip = hot("by color", window, cx, |chip, t| {
            let (edge, bg, color) = if on {
                (ca(BLUE_700, 0.85), ca(BLUE_950, 0.55), c(BLUE_200))
            } else {
                (
                    mix(c(GRAY_800), c(GRAY_600), t),
                    CLEAR,
                    mix(c(GRAY_500), c(GRAY_400), t),
                )
            };
            chip.rounded(r(4.))
                .border(r(1.))
                .border_color(edge)
                .bg(bg)
                .px(r(6.))
                .text_size(r(10.))
                .line_height(r(12.5))
                .text_color(color)
                .child("Colors")
        })
        .title(help)
        .press(move |_, cx| store.update(cx, |store, cx| store.set_by_color(!on, cx)));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(r(4.))
            .child(icon("filter", 11.).text_color(if on { ca(BLUE_400, 0.9) } else { c(GRAY_600) }))
            .child(chip)
    }

    fn settings(
        &self,
        most: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let here = cx.weak_entity();
        let close = {
            let here = here.clone();
            move |_: &mut Window, cx: &mut App| {
                here.update(cx, |this, cx| {
                    this.choosing = None;
                    cx.notify();
                })
                .ok();
            }
        };
        let store = self.store.clone();
        let others = store.read(cx).alike.others;
        let range = parts::Range {
            min: 4.,
            max: 36.,
            step: 1.,
            line: 4.,
        };
        let small = |text: &'static str| tiny().medium().text_color(c(GRAY_400)).child(text);
        let button = |id: &'static str| {
            div()
                .id(id)
                .flex_1()
                .py(r(4.))
                .flex()
                .justify_center()
                .text_size(r(11.))
                .line_height(r(16.5))
                .rounded(r(4.))
        };
        let away = here.clone();
        div()
            .id("choosing suggestions")
            .occlude()
            // The strip itself can be used meanwhile.
            .on_mouse_down_out(move |event, window, cx| {
                let strip = window.viewport_size().height - r(138.).to_pixels(window.rem_size());
                if event.position.y < strip {
                    away.update(cx, |this, cx| {
                        this.choosing = None;
                        cx.notify();
                    })
                    .ok();
                }
            })
            .w(r(352.))
            .rounded(r(8.))
            .border(r(1.))
            .border_color(c(GRAY_700))
            .bg(c(GRAY_900))
            .drop_xl()
            .px(r(12.))
            .py(r(10.))
            .flex()
            .flex_col()
            .gap(r(10.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_start()
                    .gap(r(8.))
                    .child(
                        div()
                            .text_size(r(11.))
                            .line_height(r(13.75))
                            .medium()
                            .text_color(c(GRAY_300))
                            .child("Similar suggestions"),
                    )
                    .child(
                        tiny()
                            .id("close suggestions")
                            .text_color(c(GRAY_500))
                            .hover(|text| text.text_color(c(GRAY_300)))
                            .child("Close")
                            .press(close.clone()),
                    ),
            )
            .child(
                div()
                    .child(
                        tiny()
                            .flex()
                            .justify_between()
                            .text_color(c(GRAY_500))
                            .mb(r(4.))
                            .child("Max suggestions")
                            .child(div().text_color(c(GRAY_400)).child(most.to_string())),
                    )
                    .child(
                        slider("most", range, most as f32, window, cx, {
                            let here = here.clone();
                            move |most, _, cx| {
                                here.update(cx, |this, cx| {
                                    this.choosing = Some(most as i64);
                                    cx.notify();
                                })
                                .ok();
                            }
                        })
                        .w_full(),
                    ),
            )
            .child(
                div()
                    .rounded(r(4.))
                    .border(r(1.))
                    .border_color(c(GRAY_800))
                    .bg(ca(GRAY_950, 0.55))
                    .p(r(8.))
                    .flex()
                    .flex_col()
                    .gap(r(4.))
                    .text_size(r(10.))
                    .line_height(r(13.75))
                    .text_color(c(GRAY_600))
                    .child(small("Likeness lens scale"))
                    .child(LENS_HELP)
                    .child(small("Similar colors").pt(r(4.)))
                    .child(COLORS_HELP),
            )
            .child(
                div()
                    .flex()
                    .gap(r(8.))
                    .child(
                        button("cancel suggestions")
                            .border(r(1.))
                            .border_color(c(GRAY_700))
                            .text_color(c(GRAY_400))
                            .hover(|button| button.bg(c(GRAY_800)))
                            .child("Cancel")
                            .press(close.clone()),
                    )
                    .child(
                        button("apply suggestions")
                            .bg(c(BLUE_600))
                            .border(r(1.))
                            .border_color(c(BLUE_600))
                            .text_color(gpui::white())
                            .hover(|button| button.bg(c(BLUE_500)).border_color(c(BLUE_500)))
                            .child("Apply")
                            .press(move |window, cx| {
                                store.update(cx, |store, cx| {
                                    store.set_likeness(
                                        Changes {
                                            max_results: Some(most),
                                            ..Default::default()
                                        },
                                        cx,
                                    )
                                });
                                close(window, cx);
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(r(10.))
                    .line_height(r(13.75))
                    .text_color(c(GRAY_600))
                    .pt(r(4.))
                    .border_t(r(1.))
                    .border_color(c(GRAY_800))
                    .child(match others {
                        Some(n) => format!(
                            "Trash excluded from matches. About {n} indexed peer image{} on the last fetch.",
                            if n == 1 { "" } else { "s" }
                        ),
                        None => "Trash excluded from matches.".into(),
                    }),
            )
    }

    fn way_back(
        &self,
        image: &Image,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let store = self.store.clone();
        let picture = thumbnail(image, window, cx);
        hot("way back", window, cx, |button, t| {
            button
                .relative()
                .size(r(SIZE))
                .flex_none()
                .rounded(r(6.))
                .overflow_hidden()
                .border(r(1.))
                .border_color(mix(c(GRAY_700), ca(BLUE_700, 0.7), t))
                .bg(ca(GRAY_800, 0.7))
                .children(picture.map(|picture| picture.opacity(0.45 + 0.1 * t)))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(r(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(black(0.35 - 0.1 * t))
                        .child(
                            gpui::svg()
                                .path("arrow_back.svg")
                                .size(r(32.))
                                .text_color(white(0.9)),
                        ),
                )
        })
        .title(format!("Back to {}", name(image)))
        .press(move |_, cx| store.update(cx, |store, cx| store.go_back(cx)))
    }

    fn one(
        &self,
        (image, likeness): &(Arc<Image>, f64),
        floor: Option<f64>,
        marked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let percent = likeness_percent(*likeness, floor);
        let means = if floor.is_none() {
            "Library-scale caption-embedding likeness"
        } else {
            "Headroom above your lens baseline (0% at cutoff, 100% at perfect match)"
        };
        let name = name(image);
        let help = if marked {
            format!("{name} · {percent}% — {means}")
        } else {
            format!(
                "{name} · Likeness {percent}% ({means}) — ordering follows the active filter, not left-to-right."
            )
        };
        let picture = thumbnail(image, window, cx);
        let store = self.store.clone();
        let id = image.id.clone();
        let key = gpui::SharedString::from(format!("alike {id}"));
        let place =
            window.use_keyed_state((gpui::ElementId::from(key.clone()), "place"), cx, |_, _| {
                None
            });
        let measured = place.clone();
        hot(key, window, cx, |button, t| {
            button
                .relative()
                .size(r(SIZE))
                .flex_none()
                .rounded(r(6.))
                .overflow_hidden()
                .border(r(1.))
                .border_color(mix(c(GRAY_800), c(GRAY_600), t))
                .bg(c(GRAY_800))
                .children(picture)
                .child(
                    canvas(
                        move |bounds, _, cx| measured.update(cx, |place, _| *place = Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                .when(marked, |button| {
                    button.child(
                        div()
                            .absolute()
                            .bottom(r(4.))
                            .right(r(4.))
                            .px(r(4.))
                            .rounded(r(4.))
                            .bg(black(0.6))
                            .text_size(r(10.))
                            .line_height(r(10.))
                            .text_color(c(GRAY_300))
                            .child(format!("{percent}%")),
                    )
                })
        })
        .title(help)
        .press(move |_, cx| {
            let from = *place.read(cx);
            store.update(cx, |store, cx| store.follow(id.clone(), from, cx));
        })
        .into_any_element()
    }
}

impl Render for Strip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let (finding, indexed, none) = (store.alike.finding, store.alike.indexed, store.alike.none);
        let floor = store.likeness.floor.map(Likeness::min_cosine);
        let marked = !store.by_color;
        let most = store.likeness.max_results;
        let back = store.trail.last().cloned();
        let matches: Vec<_> = store
            .alike
            .matches
            .iter()
            .filter(|(image, likeness)| {
                Some(&image.id) != store.open.as_ref() && likeness_percent(*likeness, floor) > 0
            })
            .cloned()
            .collect();
        let waiting = finding && matches.is_empty();
        let doing = waiting.then_some(match indexed {
            None => "Checking index…",
            Some(false) => "Indexing this image, then comparing…",
            Some(true) => "Comparing across your library…",
        });

        let choosing = self.choosing;
        let gear = hot("suggestions", window, cx, |gear, t| {
            let color = mix(c(GRAY_500), c(GRAY_200), t);
            gear.relative()
                .top(r(1.))
                .flex_none()
                .p(r(2.))
                .rounded(r(4.))
                .bg(if choosing.is_some() {
                    ca(GRAY_800, 0.9)
                } else {
                    mix(ca(GRAY_800, 0.), c(GRAY_800), t)
                })
                .child(icon("settings_thin", 13.).text_color(color))
        })
        .press({
            let here = cx.weak_entity();
            move |_, cx| {
                here.update(cx, |this, cx| {
                    this.choosing = if this.choosing.is_some() {
                        None
                    } else {
                        Some(most)
                    };
                    cx.notify();
                })
                .ok();
            }
        });
        // 1.6.0 put this inside the strip, which cut off all but its slider.
        let settings = choosing.map(|most| {
            deferred(
                div()
                    .absolute()
                    .left_0()
                    .bottom_full()
                    .mb(r(16.))
                    .part(part::OPEN)
                    .child(div().part(1).child(self.settings(most, window, cx))),
            )
            .with_priority(20)
        });
        let head = div()
            .relative()
            .children(settings)
            .flex()
            .items_center()
            .justify_between()
            .gap(r(16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(r(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(r(6.))
                            .child(
                                div()
                                    .xs()
                                    .flex_none()
                                    .text_color(c(GRAY_500))
                                    .child("Similar Images"),
                            )
                            // A line of text's worth, with the menu at the foot of it.
                            .child(div().flex_none().pt(r(4.)).child(self.lens(cx)))
                            .child(gear),
                    )
                    .children(doing.map(|text| {
                        pulsing(tiny().text_color(ca(BLUE_400, 0.9)).child(text), "finding")
                    })),
            )
            .child(div().part(2).flex_none().child(self.colors(window, cx)));

        let rail = back.map(|image| {
            div()
                .flex()
                .flex_none()
                .gap(r(8.))
                .child(self.way_back(&image, window, cx))
        });
        let row = div().part(2).flex().items_start().gap(r(8.));
        let row = if finding || !matches.is_empty() {
            let line = rail
                .is_some()
                .then(|| div().w(r(1.)).h(r(SIZE)).flex_none().bg(c(GRAY_800)));
            let several: Vec<AnyElement> = if waiting {
                (0..8)
                    .map(|n| {
                        pulsing(
                            div()
                                .size(r(SIZE))
                                .flex_none()
                                .rounded(r(6.))
                                .bg(ca(GRAY_800, 0.9))
                                .border(r(1.))
                                .border_color(c(GRAY_800)),
                            ("waiting", n as usize),
                        )
                        .into_any_element()
                    })
                    .collect()
            } else {
                matches
                    .iter()
                    .map(|found| self.one(found, floor, marked, window, cx))
                    .collect()
            };
            let of = self.of.clone().unwrap_or_default();
            let of = gpui::SharedString::from(format!("matches {of}"));
            let along = window.use_keyed_state(of.clone(), cx, |_, _| ScrollHandle::new());
            let along = along.read(cx).clone();
            row.children(rail).children(line).child(
                div()
                    .id(of)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap(r(8.))
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&along)
                    .reveals(&along, |_| ())
                    .children(several),
            )
        } else {
            row.children(rail).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(r(12.))
                    .line_height(r(19.5))
                    .text_color(c(GRAY_600))
                    .child(explain(none)),
            )
        };
        div().flex().flex_col().gap(r(8.)).child(head).child(row)
    }
}
