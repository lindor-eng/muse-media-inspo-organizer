//! What's known of the open picture: 1.6.0's `DetailPanel.tsx`.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Entity, MouseButton, ScrollHandle, SharedString, Stateful,
    Subscription, Window, deferred, div, prelude::*,
};
use muse_core::db::images::{Changes, Image};
use muse_core::media;

use crate::input::{Input, Said};
use crate::parts::{Frame, Titled as _, boxed, scrollbar, scroller};
use crate::store::{Shown, Store};
use crate::tabbing::*;
use crate::theme::*;

pub const WIDTH: f32 = 288.;
const SLIDE: Duration = Duration::from_millis(350);

pub struct Details {
    store: Entity<Store>,
    title: Entity<Input>,
    alt: Entity<Input>,
    tag: Entity<Input>,
    /// Whose title or alt text is being changed.
    titling: Option<String>,
    alting: Option<String>,
    tagging: bool,
    out: bool,
    /// How far out it was when it last turned round, and when that was.
    turned: (f32, Option<Instant>),
    scroll: ScrollHandle,
    suggested: ScrollHandle,
    _watch: Vec<Subscription>,
}

/// As 1.6.0 says it.
fn file_size(bytes: Option<i64>) -> String {
    match bytes {
        None | Some(0) => "Unknown".into(),
        Some(b) if b < 1024 => format!("{b} B"),
        Some(b) if b < 1024 * 1024 => format!("{:.1} KB", b as f64 / 1024.),
        Some(b) => format!("{:.2} MB", b as f64 / (1024. * 1024.)),
    }
}

fn row(name: &'static str, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .justify_between()
        .text_color(c(GRAY_400))
        .child(name)
        .child(div().text_color(c(GRAY_300)).child(value.into()))
}

fn small_button(id: &'static str, picture: &'static str, size: f32) -> Stateful<Div> {
    div()
        .id(id)
        .group(id)
        .flex_none()
        .p(r(2.))
        .rounded(r(4.))
        .child(
            icon(picture, size)
                .text_color(c(GRAY_500))
                .group_hover(id, |icon| icon.text_color(c(GRAY_300))),
        )
}

fn wide_button(
    id: &'static str,
    picture: &'static str,
    label: &'static str,
    good: bool,
) -> Stateful<Div> {
    let (bg, color) = if good {
        (GREEN_900, GREEN_400)
    } else {
        (RED_900, RED_400)
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(r(8.))
        .px(r(12.))
        .py(r(6.))
        .xs()
        .w_full()
        .rounded(r(6.))
        .bg(ca(bg, 0.3))
        .hover(move |button| button.bg(ca(bg, 0.5)))
        .text_color(c(color))
        .child(icon(picture, 12.).text_color(c(color)))
        .child(label)
}

impl Details {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title = cx.new(|cx| Input::new("", window, cx));
        let alt = cx.new(|cx| Input::new("", window, cx).lines().enters());
        let tag = cx.new(|cx| Input::new("Add tag...", window, cx));
        let _watch = vec![
            cx.observe(&store, |this, _, cx| this.follow(cx)),
            cx.observe(&title, |_, _, cx| cx.notify()),
            cx.observe(&alt, |_, _, cx| cx.notify()),
            cx.observe(&tag, |_, _, cx| cx.notify()),
            cx.subscribe(&title, |this, _, said, cx| {
                if matches!(said, Said::Enter | Said::Left) {
                    this.save_title(cx);
                }
            }),
            cx.subscribe(&alt, |this, _, said, cx| {
                if matches!(said, Said::Enter | Said::Left) {
                    this.save_alt(cx);
                }
            }),
            cx.subscribe(&tag, |this, _, said, cx| match said {
                Said::Enter => this.add_tag(cx),
                Said::Escape | Said::Left => this.stop_tagging(cx),
                _ => {}
            }),
        ];
        Self {
            store,
            title,
            alt,
            tag,
            titling: None,
            alting: None,
            tagging: false,
            out: false,
            turned: (0., None),
            scroll: ScrollHandle::new(),
            suggested: ScrollHandle::new(),
            _watch,
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let out = store.open.is_some() && !store.closing;
        if out != self.out {
            self.turned = (self.part(), Some(Instant::now()));
            self.out = out;
            if !out {
                (self.titling, self.alting) = (None, None);
                self.stop_tagging(cx);
            }
        }
        cx.notify();
    }

    /// How far out it is, 0 to 1.
    pub fn part(&self) -> f32 {
        let to = if self.out { 1. } else { 0. };
        match self.turned {
            (from, Some(since)) if since.elapsed() < SLIDE => {
                let t = swift(since.elapsed().as_secs_f32() / SLIDE.as_secs_f32());
                from + (to - from) * t
            }
            _ => to,
        }
    }

    pub fn is_moving(&self) -> bool {
        self.turned.1.is_some_and(|since| since.elapsed() < SLIDE)
    }

    // MARK: - Changing things

    fn save_title(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.titling.take() else {
            return;
        };
        let title = self.title.read(cx).text().trim().to_string();
        self.save(
            id,
            |image| image.title != title,
            cx,
            |changes| {
                changes.title = Some(title.clone());
            },
        );
    }

    fn save_alt(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.alting.take() else { return };
        let alt = self.alt.read(cx).text().trim().to_string();
        self.save(
            id,
            |image| image.alt_text != alt,
            cx,
            |changes| {
                changes.alt_text = Some(alt.clone());
            },
        );
    }

    fn save(
        &self,
        id: String,
        differs: impl Fn(&Image) -> bool,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Changes),
    ) {
        self.store.update(cx, |store, cx| {
            if store.any_image(&id).is_none_or(|image| differs(image)) {
                let mut changes = Changes::default();
                change(&mut changes);
                store.describe(id, changes, cx);
            }
        });
        cx.notify();
    }

    fn stop_tagging(&mut self, cx: &mut Context<Self>) {
        self.tagging = false;
        self.tag.update(cx, |tag, cx| tag.set_text("", cx));
        cx.notify();
    }

    fn add_tag(&mut self, cx: &mut Context<Self>) {
        let name = self.tag.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.tag.update(cx, |tag, cx| tag.set_text("", cx));
        self.add(&name, cx);
    }

    fn add(&mut self, name: &str, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            let Some(shown) = &store.shown else { return };
            let has = |tag: &muse_core::db::tags::ImageTag| {
                tag.tag.name.to_lowercase() == name.to_lowercase()
            };
            if !shown.tags.iter().any(has) {
                let id = shown.image.id.clone();
                store.add_tag(vec![id], name, cx);
            }
        });
    }

    // MARK: - Drawing

    fn titled(&self, image: &Image, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.titling.is_some() {
            let field = Frame {
                bg: GRAY_800,
                border: GRAY_700,
                radius: 4.,
                pad: (8., 4.),
            };
            return boxed(&self.title, field, window, cx)
                .w_full()
                .sm()
                .into_any_element();
        }
        let title = if image.title.is_empty() {
            "Untitled".to_string()
        } else {
            image.title.clone()
        };
        line(title.clone())
            .id("title")
            .sm()
            .text_color(c(GRAY_200))
            .hover(|title| title.text_color(gpui::white()))
            .cursor_pointer()
            .title(title)
            .on_click(cx.listener(|this, _, window, cx| {
                let Some(shown) = this.store.read(cx).shown.clone() else {
                    return;
                };
                this.titling = Some(shown.image.id.clone());
                this.title.update(cx, |title, cx| {
                    title.set_text(&shown.image.title, cx);
                    title.focus(window, cx);
                });
                cx.notify();
            }))
            .into_any_element()
    }

    fn described(&self, image: &Image, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let text = if self.alting.is_some() {
            let field = Frame {
                bg: GRAY_800,
                border: GRAY_700,
                radius: 4.,
                pad: (8., 4.),
            };
            boxed(&self.alt, field, window, cx)
                .w_full()
                .h(r(16. * 2. + 8. + 2.))
                .mb(r(6.))
                .xs()
        } else {
            div()
                .xs()
                .italic()
                .text_color(c(GRAY_400))
                .child(if image.alt_text.is_empty() {
                    "No alt text".to_string()
                } else {
                    image.alt_text.clone()
                })
        };
        div()
            .px(r(16.))
            .pb(r(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(r(4.))
                    .child(div().xs().text_color(c(GRAY_500)).child("Alt text"))
                    .child(small_button("change alt", "pencil", 12.).press({
                        let here = cx.weak_entity();
                        move |window, cx| {
                            here.update(cx, |this, cx| {
                                let Some(shown) = this.store.read(cx).shown.clone() else {
                                    return;
                                };
                                this.alting = Some(shown.image.id.clone());
                                this.alt.update(cx, |alt, cx| {
                                    alt.set_text(&shown.image.alt_text, cx);
                                    alt.go_to_start(cx);
                                    alt.focus(window, cx);
                                });
                                cx.notify();
                            })
                            .ok();
                        }
                    })),
            )
            .child(text)
    }

    fn suggestions(
        &self,
        shown: &Shown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let typed = self.tag.read(cx).text().to_lowercase();
        if typed.is_empty() {
            return None;
        }
        let store = self.store.read(cx);
        let rows: Vec<_> = store
            .tags
            .iter()
            .filter(|tag| {
                tag.name.to_lowercase().contains(&typed)
                    && !shown.tags.iter().any(|has| has.tag.id == tag.id)
            })
            .take(8)
            .map(|tag| tag.name.clone())
            .collect();
        // More than fit, by what each takes and the room inside the edges.
        let overflows = rows.len() as f32 * 25.5 > 126.;
        let bar = scrollbar("suggested", &self.suggested, overflows, window, cx);
        let rows = rows.into_iter().enumerate().map(|(n, name)| {
            div()
                .id(("suggested", n))
                // 1.6.0's are buttons, which sit in lines of text a little taller than they are.
                .mt(r(1.5))
                .px(r(8.))
                .py(r(4.))
                .xs()
                .text_color(c(GRAY_300))
                .hover(|row| row.bg(c(GRAY_700)))
                .child(name.clone())
                // Before the field loses the keyboard, which would close this.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.add(&name, cx);
                        this.stop_tagging(cx);
                    }),
                )
        });
        Some(
            deferred(
                div()
                    .occlude()
                    .absolute()
                    .top_full()
                    .left_0()
                    .w_full()
                    .mt(r(4.))
                    .bg(c(GRAY_800))
                    .border(r(1.))
                    .border_color(c(GRAY_700))
                    .rounded(r(6.))
                    .drop_lg()
                    .child(
                        div()
                            .id("suggested tags")
                            .max_h(r(126.))
                            .overflow_y_scroll()
                            .track_scroll(&self.suggested)
                            .child(div().when(overflows, |list| list.mr(r(6.))).children(rows)),
                    )
                    .child(bar),
            )
            .with_priority(10)
            .into_any_element(),
        )
    }

    fn tags(&self, shown: &Shown, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let id = shown.image.id.clone();
        let chips = shown.tags.iter().enumerate().map(|(n, has)| {
            let (store, id, tag) = (self.store.clone(), id.clone(), has.tag.id.clone());
            let group = SharedString::from(format!("tag {n}"));
            div()
                .id(("tag", n))
                .group(group.clone())
                .flex()
                .items_center()
                .gap(r(4.))
                .px(r(8.))
                .py(r(2.))
                .xs()
                .bg(c(GRAY_800))
                .text_color(c(GRAY_300))
                .rounded_full()
                .border(r(1.))
                .border_color(c(GRAY_700))
                .child(has.tag.name.clone())
                .child(
                    div()
                        .id("remove")
                        .group("remove")
                        .hidden()
                        .group_hover(group, |x| x.block())
                        .child(
                            icon("x", 10.)
                                .text_color(c(GRAY_600))
                                .group_hover("remove", |x| x.text_color(c(RED_400))),
                        )
                        // Only there while it's pointed at.
                        .tap(move |_, cx| {
                            store.update(cx, |store, cx| {
                                store.remove_tag(id.clone(), tag.clone(), cx)
                            })
                        }),
                )
        });
        let field = Frame {
            bg: GRAY_800,
            border: GRAY_700,
            radius: 4.,
            pad: (8., 4.),
        };
        div()
            .px(r(16.))
            .pb(r(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(r(6.))
                    .child(div().xs().text_color(c(GRAY_500)).child("Tags"))
                    .child(small_button("add tag", "plus", 12.).press({
                        let here = cx.weak_entity();
                        move |window, cx| {
                            here.update(cx, |this, cx| {
                                this.tagging = true;
                                this.tag.update(cx, |tag, cx| tag.focus(window, cx));
                                cx.notify();
                            })
                            .ok();
                        }
                    })),
            )
            .child(div().flex().flex_wrap().gap(r(6.)).children(chips))
            .when(self.tagging, |tags| {
                tags.child(
                    div()
                        .mt(r(8.))
                        .relative()
                        .child(boxed(&self.tag, field, window, cx).w_full().xs())
                        .children(self.suggestions(shown, window, cx)),
                )
            })
    }

    fn facts(image: &Image) -> Div {
        let size = image
            .width
            .zip(image.height)
            .filter(|(w, h)| *w > 0 && *h > 0);
        div()
            .px(r(16.))
            .pb(r(12.))
            .child(
                div()
                    .xs()
                    .text_color(c(GRAY_500))
                    .mb(r(6.))
                    .child("Properties"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(r(4.))
                    .xs()
                    .children(size.map(|(w, h)| row("Dimensions", format!("{w} x {h}"))))
                    .children(media::duration_text(image.duration_ms).map(|t| row("Duration", t)))
                    .child(row("Size", file_size(image.file_size)))
                    .child(row(
                        "Type",
                        image.file_type.clone().unwrap_or_default().to_uppercase(),
                    ))
                    .child(row(
                        "Imported",
                        crate::platform::short_date(&image.imported_at),
                    )),
            )
    }

    fn actions(&self, image: &Image) -> Div {
        let act = |what: fn(&mut Store, Vec<String>, &mut Context<Store>)| {
            let (store, id) = (self.store.clone(), image.id.clone());
            move |_: &mut Window, cx: &mut App| {
                store.update(cx, |store, cx| what(store, vec![id.clone()], cx))
            }
        };
        let buttons = div()
            .part(2)
            .px(r(16.))
            .pb(r(16.))
            .flex()
            .flex_col()
            .gap(r(8.));
        if image.is_trashed {
            buttons
                .child(
                    wide_button("restore", "rotate_ccw", "Restore", true)
                        .press(act(Store::restore)),
                )
                .child(
                    wide_button("delete", "trash2", "Delete permanently", false)
                        .press(act(Store::delete)),
                )
        } else {
            buttons.child(
                wide_button("trash", "trash2", "Move to Trash", false).press(act(Store::trash)),
            )
        }
    }
}

impl Render for Details {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let part = self.part();
        if self.is_moving() {
            window.request_animation_frame();
        }
        let shown = self.store.read(cx).shown.clone();
        let Some(shown) = shown.filter(|_| part > 0.) else {
            return div();
        };
        let image = shown.image.clone();
        let close = self.store.clone();
        let colors = (!shown.colors.is_empty()).then(|| {
            div()
                .px(r(16.))
                .pb(r(12.))
                .flex()
                .items_center()
                .gap(r(6.))
                .children(shown.colors.iter().enumerate().map(|(n, color)| {
                    div()
                        .id(("color", n))
                        .size(r(20.))
                        .flex_none()
                        .rounded_full()
                        .border(r(1.))
                        .border_color(c(GRAY_700))
                        .bg(hex(&color.hex).unwrap_or(CLEAR))
                        .title(color.hex.clone())
                }))
        });
        let body = div()
            .pt(r(12.))
            .children(colors)
            .child(
                div()
                    .px(r(16.))
                    .pb(r(12.))
                    .child(self.titled(&image, window, cx)),
            )
            .child(self.described(&image, window, cx))
            .child(self.tags(&shown, window, cx))
            .child(Self::facts(&image))
            .child(self.actions(&image));
        let scroll = self.scroll.clone();
        // It takes up room as it comes, and travels the same way again, as 1.6.0's did.
        let place = div().part(part::DETAILS).flex_none().h_full();
        place.w(r(WIDTH * part)).child(
            div()
                .id("details panel")
                .starts(false)
                .absolute()
                .top_0()
                .right(r(-2. * WIDTH * (1. - part)))
                .h_full()
                .w(r(WIDTH))
                .flex()
                .flex_col()
                .overflow_hidden()
                .bg(c(GRAY_900))
                .border_l(r(1.))
                .border_color(c(GRAY_800))
                .child(
                    div()
                        .h(r(48.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(r(16.))
                        .border_b(r(1.))
                        .border_color(c(GRAY_800))
                        .child(
                            div()
                                .xs()
                                .medium()
                                .text_color(c(GRAY_400))
                                .child(spaced("DETAILS", 0.6)),
                        )
                        .child(
                            div()
                                .id("close details")
                                .group("close details")
                                .child(
                                    icon("x", 14.)
                                        .text_color(c(GRAY_500))
                                        .group_hover("close details", |x| {
                                            x.text_color(c(GRAY_300))
                                        }),
                                )
                                .press(move |_, cx| close.update(cx, |store, cx| store.close(cx))),
                        ),
                )
                .child(div().flex_1().min_h_0().child(scroller(
                    "details",
                    &scroll,
                    window,
                    cx,
                    |room| body.pr(room),
                ))),
        )
    }
}
