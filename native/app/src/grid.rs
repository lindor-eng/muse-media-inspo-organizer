//! The wall of pictures: 1.6.0's `ContentGrid.tsx` and `ImageCard.tsx`. Only rows on screen exist.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, HoverListenerMode, MouseButton,
    ObjectFit, Pixels, Point, ScrollHandle, SharedString, Subscription, Task, Window, canvas, div,
    img, prelude::*, px,
};
use muse_core::db::images::Image;
use muse_core::import::Progress;
use muse_core::media;

use crate::input::{Input, Said};
use crate::moving::{self, Moving};
use crate::parts::{self, Frame, Titled as _, boxed, choice, scrollbar, slider};
use crate::pictures::{Picture, Pictures, Wanted};
use crate::platform::Clip;
use crate::store::{Carried, Store, View};
use crate::tabbing::*;
use crate::theme::*;
use crate::toasts::SyncToast;

const GAP: f32 = 12.;
const PAD: f32 = 16.;
const BORDER: f32 = 2.;
/// Rows made ready beyond each edge of the window.
const AHEAD: usize = 4;
/// How long the mouse is over a card before it plays, so crossing the wall doesn't start them all.
const LINGER: Duration = Duration::from_millis(100);
/// A clip that has shown nothing by then isn't going to.
const PATIENCE: Duration = Duration::from_secs(20);

#[cfg(feature = "driver")]
thread_local! {
    /// Cards drawn, and those without their picture.
    pub static CARDS: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
}

/// The card under the mouse, if it's one that can move. 1.6.0 kept them all still.
struct Playing {
    id: String,
    how: How,
}

enum How {
    Soon(#[allow(dead_code)] Task<()>),
    Picture(Entity<Moving>, #[allow(dead_code)] Subscription),
    Video(Clip, Instant),
}

#[derive(Clone, Copy, PartialEq)]
enum Sub {
    Tags,
    Boards,
}

struct Menu {
    image: Arc<Image>,
    at: Point<Pixels>,
    sub: Option<Sub>,
}

/// Rows of cards, each with its left edge and width.
#[derive(Default)]
struct Rows {
    made_for: (Vec<*const Image>, f32, f32, usize),
    rows: Vec<Range<usize>>,
    cards: Vec<(f32, f32)>,
}

pub struct Grid {
    store: Entity<Store>,
    search: Entity<Input>,
    tag: Entity<Input>,
    menu: Option<Menu>,
    playing: Option<Playing>,
    /// ⌘ is down, so every card shows where to click to pick it.
    picking: bool,
    synced: Entity<SyncToast>,
    rows: Rows,
    /// Whether the scrollbar has some of the width.
    narrow: bool,
    /// Width over height of thumbnails that weren't as the library says.
    shapes: HashMap<String, f32>,
    scroll: ScrollHandle,
    menu_scroll: ScrollHandle,
    size: Bounds<Pixels>,
    /// The keyboard's here, which only Tab brings.
    keys: FocusHandle,
    _watch: Vec<Subscription>,
}

/// Where a card's picture comes from: its thumbnail, or itself if it has none.
pub fn picture_of(image: &Image) -> &str {
    image
        .thumbnail_path
        .as_deref()
        .filter(|path| !path.is_empty())
        .unwrap_or(&image.original_path)
}

/// Width over height, rounded as the thumbnail's size was.
pub fn shape(image: &Image) -> f32 {
    let (Some(width), Some(height)) = (image.width, image.height) else {
        return 1.;
    };
    if width <= 0 || height <= 0 {
        return 1.;
    }
    let (width, height) = (width as f32, height as f32);
    let shrink = (width.max(height) / 400.).max(1.);
    (width / shrink).round().max(1.) / (height / shrink).round().max(1.)
}

impl Grid {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| Input::new("Search images...", window, cx));
        let tag = cx.new(|cx| Input::new("Tag name...", window, cx));
        let synced = cx.new(|cx| SyncToast::new(store.clone(), cx));
        let _watch = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.observe(&tag, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, search, said, cx| {
                let text = search.read(cx).text().to_string();
                this.store.update(cx, |store, cx| match said {
                    Said::Changed => store.set_query(text, cx),
                    Said::Enter => store.search(cx),
                    _ => {}
                })
            }),
            cx.subscribe(&tag, |this, tag, said, cx| match said {
                Said::Enter => {
                    let name = tag.read(cx).text().to_string();
                    this.add_tag(&name, cx);
                }
                Said::Escape => {
                    if let Some(menu) = &mut this.menu {
                        menu.sub = None;
                    }
                    tag.update(cx, |tag, cx| tag.set_text("", cx));
                    cx.notify();
                }
                _ => {}
            }),
        ];
        Self {
            store,
            search,
            tag,
            menu: None,
            playing: None,
            picking: false,
            synced,
            rows: Rows::default(),
            narrow: false,
            shapes: HashMap::new(),
            scroll: ScrollHandle::new(),
            menu_scroll: ScrollHandle::new(),
            size: Bounds::default(),
            keys: cx.focus_handle().tab_stop(true),
            _watch,
        }
    }

    /// The card's own pictures if it's one of several picked, or just it.
    fn targets(&self, image: &Image, cx: &App) -> Vec<String> {
        let store = self.store.read(cx);
        if store.is_picked(&image.id) {
            store.picked.clone()
        } else {
            vec![image.id.clone()]
        }
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    fn act(
        &mut self,
        what: impl FnOnce(&mut Store, Vec<String>, &mut Context<Store>),
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.menu.take() else { return };
        let ids = self.targets(&menu.image, cx);
        self.store.update(cx, |store, cx| what(store, ids, cx));
        cx.notify();
    }

    fn add_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        if !name.trim().is_empty() {
            self.act(|store, ids, cx| store.add_tag(ids, name, cx), cx);
        }
    }

    // MARK: - Where cards go

    fn lay_out(&mut self, images: &[Arc<Image>], height: f32, room: f32, view: f32) {
        // A row more or less can change whether there's a scrollbar, which takes some of the width.
        let same = self.rows.made_for.1 == height
            && self.rows.made_for.2 == room
            && self.rows.made_for.3 == self.shapes.len()
            && self.rows.made_for.0.len() == images.len()
            && self
                .rows
                .made_for
                .0
                .iter()
                .zip(images)
                .all(|(was, is)| *was == Arc::as_ptr(is));
        if same {
            return;
        }
        // As the browser did, starting from whether there was one: some layouts hold either way.
        for narrow in if self.narrow {
            [true, false, true]
        } else {
            [false, true, true]
        } {
            self.narrow = narrow;
            self.flow(images, height, if narrow { room - 6. } else { room });
            let tall = self.rows.rows.len() as f32 * (height + GAP) - GAP + PAD * 2.;
            if narrow == (tall > view) {
                break;
            }
        }
        self.rows.made_for = (
            images.iter().map(Arc::as_ptr).collect(),
            height,
            room,
            self.shapes.len(),
        );
    }

    fn flow(&mut self, images: &[Arc<Image>], height: f32, width: f32) {
        let Rows { rows, cards, .. } = &mut self.rows;
        rows.clear();
        cards.clear();
        let (mut start, mut x) = (0, 0.);
        for (i, image) in images.iter().enumerate() {
            let shape = self
                .shapes
                .get(&image.id)
                .copied()
                .unwrap_or_else(|| shape(image));
            let wide = ((height - BORDER * 2.) * shape + BORDER * 2.).min(width);
            if i > start && x + wide > width + 0.01 {
                rows.push(start..i);
                (start, x) = (i, 0.);
            }
            cards.push((x, wide));
            x += wide + GAP;
        }
        if start < images.len() {
            rows.push(start..images.len());
        }
    }

    // MARK: - Playing

    fn hover(&mut self, image: &Arc<Image>, over: bool, window: &Window, cx: &mut Context<Self>) {
        let here = (self.playing.as_ref()).is_some_and(|playing| playing.id == image.id);
        if here == over {
            return;
        }
        let kind = image.file_type.as_deref().unwrap_or_default();
        let moves = media::is_video(kind) || moving::may_move(&kind.to_lowercase());
        self.playing = (over && moves).then(|| {
            let (id, image) = (image.id.clone(), image.clone());
            let soon = cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(LINGER).await;
                this.update_in(cx, |this, window, cx| this.play(&image, window, cx))
                    .ok();
            });
            Playing {
                id,
                how: How::Soon(soon),
            }
        });
        cx.notify();
    }

    fn play(&mut self, image: &Image, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.place_of(&image.id, window, cx) else {
            return;
        };
        let path = std::path::PathBuf::from(&image.original_path);
        let kind = image.file_type.clone().unwrap_or_default().to_lowercase();
        let how = if media::is_video(&kind) {
            match Clip::new(&path, true, window, cx) {
                Ok(clip) => {
                    clip.set_behind(c(GRAY_950), cx);
                    How::Video(clip, Instant::now())
                }
                Err(e) => {
                    log::warn!("couldn't play {}: {e:#}", path.display());
                    return;
                }
            }
        } else {
            let dots = |length: Pixels| (f32::from(length) * window.scale_factor()).ceil() as u32;
            let within = (dots(place.size.width), dots(place.size.height));
            let moving = Moving::new(path, kind, within, true, cx);
            let watch = cx.observe(&moving, |_, _, cx| cx.notify());
            How::Picture(moving, watch)
        };
        if let Some(playing) = &mut self.playing {
            playing.how = how;
        }
        cx.notify();
    }

    /// The video on this card, once it has a picture.
    fn clip(&self) -> Option<(&str, &Clip)> {
        match self.playing.as_ref()? {
            Playing {
                id,
                how: How::Video(clip, _),
            } if clip.showing() && !clip.failed() => Some((id, clip)),
            _ => None,
        }
    }

    /// Lets go of what's playing on this card, for the open view to go on with.
    fn carry(&mut self, id: &str) -> Option<Carried> {
        match self.playing.take()? {
            playing if playing.id != id => None,
            Playing {
                how: How::Video(clip, _),
                ..
            } => (clip.showing() && !clip.failed()).then_some(Carried::Video(clip)),
            Playing {
                how: How::Picture(moving, _),
                ..
            } => Some(Carried::Picture(moving)),
            _ => None,
        }
    }

    /// The video that's playing, which goes behind everything else in the window: the system draws
    /// it, and would have the mouse from whatever is behind it. The grid leaves a hole for it.
    pub fn behind(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let Playing {
            id,
            how: How::Video(clip, _),
        } = self.playing.as_ref()?
        else {
            return None;
        };
        let place = self.place_of(id, window, cx)?;
        let room = self.size;
        let at = |v: f32| px(v * f32::from(window.rem_size()) / 16.);
        let round = 8.;
        let layer = div()
            .absolute()
            .left(place.left() - room.left() + at(BORDER))
            .top(place.top() - room.top() + at(BORDER))
            .w(place.size.width - at(BORDER * 2.))
            .h(place.size.height - at(BORDER * 2.))
            .child(clip.view())
            .child(
                // It's square, and this is what's round it: just the corners show.
                div()
                    .absolute()
                    .top(r(-round))
                    .left(r(-round))
                    .right(r(-round))
                    .bottom(r(-round))
                    .occlude()
                    .border(r(round))
                    .rounded(r(8. - BORDER + round))
                    .border_color(c(GRAY_950)),
            );
        Some(
            div()
                .absolute()
                .top_0()
                .left(room.left())
                .w(room.size.width)
                .h_full()
                .bg(c(GRAY_950))
                .child(
                    div()
                        .absolute()
                        .top(room.top())
                        .left_0()
                        .w_full()
                        .h(room.size.height)
                        .overflow_hidden()
                        .child(layer),
                )
                .into_any_element(),
        )
    }

    // MARK: - Drawing

    fn card(
        &mut self,
        image: &Arc<Image>,
        (left, width): (f32, f32),
        top: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let store = self.store.read(cx);
        let picked = store.is_picked(&image.id);
        let marked = picked || store.open.as_ref() == Some(&image.id);
        let is_video = media::is_video(image.file_type.as_deref().unwrap_or_default());
        let wanted = Wanted::all(picture_of(image));
        let picture = match Pictures::get(&wanted, window, cx) {
            Picture::Ready(picture) => {
                let size = picture.size(0);
                let real = size.width.0 as f32 / size.height.0 as f32;
                let known = self
                    .shapes
                    .get(&image.id)
                    .copied()
                    .unwrap_or_else(|| shape(image));
                if (real - known).abs() > 0.001 {
                    self.shapes.insert(image.id.clone(), real);
                    cx.notify();
                }
                Some(picture)
            }
            _ => None,
        };
        let frame = match &self.playing {
            Some(Playing {
                id,
                how: How::Picture(moving, _),
            }) if *id == image.id => moving.read(cx).frame.clone(),
            _ => None,
        };
        let picture = frame.or(picture);
        let hole = self.clip().is_some_and(|(id, _)| id == image.id);
        #[cfg(feature = "driver")]
        CARDS.set({
            let (cards, blank) = CARDS.get();
            (cards + 1, blank + u32::from(picture.is_none()))
        });
        let inner = r(8. - BORDER);
        let menu_open = self
            .menu
            .as_ref()
            .is_some_and(|menu| menu.image.id == image.id);
        let badge = is_video.then(|| {
            div()
                .absolute()
                .bottom(r(6.))
                .right(r(6.))
                .flex()
                .items_center()
                .gap(r(4.))
                .rounded(r(4.))
                .bg(black(0.7))
                .px(r(6.))
                .py(r(2.))
                .text_size(r(10.))
                .line_height(r(10.))
                .medium()
                .text_color(gpui::white())
                .child(
                    gpui::svg()
                        .path("play.svg")
                        .w(r(7.))
                        .h(r(8.))
                        .text_color(gpui::white()),
                )
                .children(media::duration_text(image.duration_ms))
        });
        let (click, right, drag) = (image.clone(), image.clone(), image.clone());
        let hovered = image.clone();
        div()
            .id(SharedString::from(&image.id))
            .absolute()
            .left(r(left))
            .top(r(top))
            .w(r(width))
            .h(r(height))
            .rounded(r(8.))
            .border(r(BORDER))
            .cursor_pointer()
            .map(|card| {
                // Its menu is part of it, so being over that is being over it.
                if menu_open && !marked {
                    card.border_color(c(GRAY_700))
                } else if marked {
                    card.border_color(c(BLUE_500)).child(ring(
                        2.,
                        0.,
                        BORDER,
                        Some(8.),
                        ca(BLUE_500, 0.3),
                    ))
                } else {
                    card.border_color(CLEAR)
                        .hover(|card| card.border_color(c(GRAY_700)))
                }
            })
            .child(div().size_full().rounded(inner).when(!hole, |card| {
                card.bg(c(GRAY_800)).children(picture.map(|picture| {
                    img(picture)
                        .size_full()
                        .rounded(inner)
                        .object_fit(ObjectFit::Fill)
                }))
            }))
            .children(badge)
            // ⌘ and the like leave it playing.
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(move |this, over: &bool, window, cx| {
                this.hover(&hovered, *over, window, cx);
            }))
            .map(|card| {
                if picked {
                    card.child(
                        div()
                            .absolute()
                            .top(r(6.))
                            .left(r(6.))
                            .size(r(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(c(BLUE_500))
                            .child(ring(1.5, 0., 0., None, white(0.9)))
                            .child(ring(0.75, 1.5, 0., None, srgb(0x666666)))
                            .child(
                                gpui::svg()
                                    .path("tick.svg")
                                    .size(r(10.))
                                    .text_color(gpui::white()),
                            ),
                    )
                } else if self.picking {
                    card.child(
                        div()
                            .absolute()
                            .top(r(6.))
                            .left(r(6.))
                            .size(r(20.))
                            .rounded_full()
                            .border(r(1.5))
                            .border_color(white(0.95))
                            .bg(white(0.1))
                            .child(ring(0.75, 0., 1.5, None, srgb(0x666666))),
                    )
                } else {
                    card
                }
            })
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let keys = event.modifiers();
                    let from = this.place_of(&click.id, window, cx);
                    let picking = keys.platform || keys.control;
                    let carried = if picking { None } else { this.carry(&click.id) };
                    this.store.update(cx, |store, cx| {
                        if picking {
                            store.pick(&click.id, cx);
                        } else {
                            store.open(click.id.clone(), from, cx);
                            store.carried = carried.map(|carried| (click.id.clone(), carried));
                        }
                    });
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.store.update(cx, |store, cx| {
                        if !store.picked.is_empty() && !store.is_picked(&right.id) {
                            store.pick(&right.id, cx);
                        }
                    });
                    this.tag.update(cx, |tag, cx| tag.set_text("", cx));
                    this.menu = Some(Menu {
                        image: right.clone(),
                        at: event.position,
                        sub: None,
                    });
                    cx.notify();
                }),
            )
            .on_drag((), {
                let store = self.store.clone();
                move |_, _, window, cx| {
                    let held = store.read(cx);
                    let ids = if held.picked.len() > 1 && held.is_picked(&drag.id) {
                        held.picked.clone()
                    } else {
                        vec![drag.id.clone()]
                    };
                    crate::platform::drag_out(&store, drag.id.clone(), ids, window, cx);
                    cx.new(|_| gpui::Empty)
                }
            })
            .into_any_element()
    }

    /// Where a card is on screen, so the picture can open from it and close back to it.
    pub fn place_of(&self, id: &str, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        let images = &self.store.read(cx).images;
        let n = images.iter().position(|image| image.id == id)?;
        let row = self.rows.rows.iter().position(|row| row.contains(&n))?;
        let (left, width) = *self.rows.cards.get(n)?;
        let unit = f32::from(window.rem_size()) / 16.;
        let height = self.store.read(cx).choices.thumb_height;
        let at = |v: f32| px(v * unit);
        let bounds = self.scroll.bounds();
        let banner = self.banner_height(cx);
        Some(Bounds {
            origin: bounds.origin
                + self.scroll.offset()
                + gpui::point(
                    at(PAD + left),
                    at(PAD + banner + row as f32 * (height + GAP)),
                ),
            size: gpui::size(at(width), at(height)),
        })
    }

    fn banner_height(&self, cx: &App) -> f32 {
        // Its line, padding, edges and the space under it.
        if self.store.read(cx).import.is_some() {
            20. + 24. + 2. + 16.
        } else {
            0.
        }
    }

    fn banner(&self, progress: Progress) -> AnyElement {
        let picture = icon("import", 14.).text_color(c(BLUE_300));
        let picture = match progress {
            Progress::Done(_) => picture.into_any_element(),
            _ => pulsing(picture, "importing").into_any_element(),
        };
        div()
            .absolute()
            .top(r(PAD))
            .left(r(PAD))
            .right(r(PAD))
            .flex()
            .items_center()
            .gap(r(8.))
            .px(r(16.))
            .py(r(12.))
            .bg(ca(BLUE_900, 0.3))
            .border(r(1.))
            .border_color(c(BLUE_800))
            .rounded(r(8.))
            .sm()
            .text_color(c(BLUE_300))
            .child(picture)
            .child(progress.to_string())
            .into_any_element()
    }

    /// The slider, search field and Import button, which sit above everything at the top right.
    pub fn toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let store = self.store.read(cx);
        let (height, searching) = (store.choices.thumb_height, store.searching);
        let set = self.store.clone();
        let glass = if searching {
            spinning(
                icon("loader2", 14.).text_color(c(BLUE_400)),
                "searching",
                1.,
            )
            .into_any_element()
        } else {
            icon("search", 14.)
                .text_color(c(GRAY_500))
                .into_any_element()
        };
        let range = parts::Range {
            min: crate::choices::THUMB_MIN,
            max: crate::choices::THUMB_MAX,
            step: 4.,
            line: 4.,
        };
        let field = Frame {
            bg: GRAY_800,
            border: GRAY_700,
            radius: 6.,
            pad: (0., 6.),
        };
        div()
            .flex()
            .items_center()
            .gap(r(12.))
            .px(r(16.))
            .h(r(48.))
            .border_b(r(1.))
            .border_color(c(GRAY_800))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(r(8.))
                    .child(icon("grid3x3", 14.).text_color(c(GRAY_500)))
                    .child(
                        slider(
                            "thumbnail size",
                            range,
                            height,
                            window,
                            cx,
                            move |height, _, cx| {
                                set.update(cx, |store, cx| {
                                    store.set_choices(|choices| choices.thumb_height = height, cx)
                                })
                            },
                        )
                        .w(r(96.))
                        .title(format!("Thumbnail size: {height}px")),
                    )
                    .child(icon("grid2x2", 14.).text_color(c(GRAY_500))),
            )
            .child(
                div()
                    .relative()
                    .child(
                        boxed(&self.search, field, window, cx)
                            .w(r(192.))
                            .pl(r(32.))
                            .pr(r(12.))
                            .sm(),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(r(10.))
                            .top_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .child(glass),
                    ),
            )
            .child(
                hot("import", window, cx, |button, t| {
                    button
                        .flex()
                        .items_center()
                        .gap(r(6.))
                        .px(r(12.))
                        .py(r(6.))
                        .sm()
                        .bg(mix(c(BLUE_600), c(BLUE_500), t))
                        .text_color(gpui::white())
                        .rounded(r(6.))
                        .child(icon("plus", 14.).text_color(gpui::white()))
                        .child("Import")
                })
                .button()
                .on_click(cx.listener(|this, _, _, cx| choose_files(&this.store, cx))),
            )
    }

    fn open_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let here = cx.weak_entity();
        let image = &menu.image;
        let count = self.targets(image, cx).len();
        let act = |what: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let here = here.clone();
            move |window: &mut Window, cx: &mut App| {
                here.update(cx, |this, cx| what(this, window, cx)).ok();
            }
        };
        let sub = |which: Sub| {
            act(match which {
                Sub::Tags => |this, window, cx| {
                    let Some(menu) = &mut this.menu else { return };
                    menu.sub = if menu.sub == Some(Sub::Tags) {
                        None
                    } else {
                        Some(Sub::Tags)
                    };
                    if menu.sub.is_some() {
                        this.tag.update(cx, |tag, cx| tag.focus(window, cx));
                    }
                    cx.notify();
                },
                Sub::Boards => |this, _, cx| {
                    let Some(menu) = &mut this.menu else { return };
                    menu.sub = if menu.sub == Some(Sub::Boards) {
                        None
                    } else {
                        Some(Sub::Boards)
                    };
                    cx.notify();
                },
            })
        };
        let mut items = vec![];
        if count > 1 {
            items.push(
                div()
                    .px(r(12.))
                    .py(r(6.))
                    .xs()
                    .text_color(c(GRAY_500))
                    .border_b(r(1.))
                    .border_color(c(GRAY_700))
                    .child(format!("{count} images selected"))
                    .into_any_element(),
            );
        }
        items.push(choice(
            "add tag",
            Some("tag"),
            "Add Tag",
            GRAY_300,
            window,
            cx,
            sub(Sub::Tags),
        ));
        if menu.sub == Some(Sub::Tags) {
            items.push(self.tag_picker(window, cx));
        }
        items.push(choice(
            "move",
            Some("folder_open"),
            "Move to Folder",
            GRAY_300,
            window,
            cx,
            sub(Sub::Boards),
        ));
        if menu.sub == Some(Sub::Boards) {
            items.push(self.board_picker(image, window, cx));
        }
        if !image.is_trashed {
            let label = if count > 1 {
                format!("Re-analyze {count} images")
            } else {
                "Re-analyze".into()
            };
            items.push(choice(
                "again",
                Some("sparkles"),
                label,
                GRAY_300,
                window,
                cx,
                act(|this, _, cx| this.act(Store::reanalyze, cx)),
            ));
        }
        let mut last = vec![];
        if image.is_trashed {
            last.push(choice(
                "restore",
                Some("rotate_ccw"),
                "Restore",
                GREEN_400,
                window,
                cx,
                act(|this, _, cx| this.act(Store::restore, cx)),
            ));
            last.push(choice(
                "delete",
                Some("trash2"),
                "Delete permanently",
                RED_400,
                window,
                cx,
                act(|this, _, cx| this.act(Store::delete, cx)),
            ));
        } else {
            last.push(choice(
                "trash",
                Some("trash2"),
                "Move to Trash",
                RED_400,
                window,
                cx,
                act(|this, _, cx| this.act(Store::trash, cx)),
            ));
        }
        items.push(
            div()
                .border_t(r(1.))
                .border_color(c(GRAY_700))
                .mt(r(4.))
                .pt(r(4.))
                .children(last)
                .into_any_element(),
        );
        Some(parts::menu(
            menu.at,
            180.,
            part::GRID_MENU,
            items,
            act(|this, _, cx| this.close_menu(cx)),
        ))
    }

    fn tag_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let typed = self.tag.read(cx).text().to_string();
        let lower = typed.to_lowercase();
        let tags = &self.store.read(cx).tags;
        let exists = tags.iter().any(|tag| tag.name.to_lowercase() == lower);
        let found: Vec<_> = tags
            .iter()
            .filter(|tag| tag.name.to_lowercase().contains(&lower))
            .take(6)
            .map(|tag| tag.name.clone())
            .collect();
        let frame = Frame {
            bg: GRAY_900,
            border: GRAY_600,
            radius: 4.,
            pad: (8., 4.),
        };
        let line = |id: SharedString| {
            div()
                .id(id)
                .w_full()
                .px(r(8.))
                .py(r(4.))
                .xs()
                .rounded(r(4.))
                .hover(|row| row.bg(c(GRAY_700)))
        };
        div()
            .px(r(8.))
            .py(r(4.))
            .border_t(r(1.))
            .border_color(c(GRAY_700))
            .child(boxed(&self.tag, frame, window, cx).xs())
            .when(!typed.is_empty(), |picker| {
                // As in the details, more than fit.
                let overflows = found.len() as f32 * 25.5 > 96.;
                let bar = scrollbar("suggestions", &self.menu_scroll, overflows, window, cx);
                let suggestions = found.into_iter().map(|name| {
                    line(format!("suggestion {name}").into())
                        .mt(r(1.5))
                        .text_color(c(GRAY_300))
                        .child(name.clone())
                        .button()
                        .on_click(cx.listener(move |this, _, _, cx| this.add_tag(&name, cx)))
                });
                picker.child(
                    div()
                        .relative()
                        .mt(r(4.))
                        .child(
                            div()
                                .id("suggestions")
                                .max_h(r(96.))
                                .overflow_y_scroll()
                                .track_scroll(&self.menu_scroll)
                                .child(
                                    div()
                                        .when(overflows, |list| list.mr(r(6.)))
                                        .children(suggestions),
                                ),
                        )
                        .child(bar),
                )
            })
            .when(!typed.is_empty() && !exists, |picker| {
                let name = typed.clone();
                picker.child(
                    line("create".into())
                        .mt(r(4.))
                        .flex()
                        .items_center()
                        .gap(r(4.))
                        .text_color(c(BLUE_400))
                        .child(icon("plus", 10.).text_color(c(BLUE_400)))
                        .child(format!("Create \"{typed}\""))
                        .button()
                        .on_click(cx.listener(move |this, _, _, cx| this.add_tag(&name, cx))),
                )
            })
            .into_any_element()
    }

    fn board_picker(
        &self,
        image: &Image,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let boards = self.store.read(cx).boards.clone();
        let shell = div()
            .relative()
            .border_t(r(1.))
            .border_color(c(GRAY_700))
            .max_h(r(128.));
        if boards.is_empty() {
            return shell
                .px(r(8.))
                .py(r(4.))
                .child(
                    div()
                        .xs()
                        .text_color(c(GRAY_500))
                        .px(r(8.))
                        .py(r(4.))
                        .child("No folders created"),
                )
                .into_any_element();
        }
        let overflows = self.menu_scroll.max_offset().y > px(0.5);
        let rows = boards.into_iter().map(|board| {
            let current = image.folder_id.as_ref() == Some(&board.id);
            div()
                .id(SharedString::from(&board.id))
                .w_full()
                .px(r(8.))
                .py(r(4.))
                .xs()
                .rounded(r(4.))
                .flex()
                .items_center()
                .gap(r(6.))
                .map(|row| {
                    if current {
                        row.text_color(c(BLUE_400)).bg(ca(BLUE_900, 0.2))
                    } else {
                        row.text_color(c(GRAY_300)).hover(|row| row.bg(c(GRAY_700)))
                    }
                })
                .child(icon("folder_open", 10.).text_color(c(YELLOW_500)))
                .child(board.name)
                .button()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let board = board.id.clone();
                    this.act(|store, ids, cx| store.move_to(ids, board, cx), cx)
                }))
        });
        let rows: Vec<_> = rows.collect();
        shell
            .child(
                div()
                    .id("boards")
                    .max_h(r(127.))
                    .overflow_y_scroll()
                    .track_scroll(&self.menu_scroll)
                    .child(
                        div()
                            .px(r(8.))
                            .py(r(4.))
                            .when(overflows, |list| list.mr(r(6.)))
                            .children(rows),
                    ),
            )
            .child(scrollbar(
                "boards",
                &self.menu_scroll,
                overflows,
                window,
                cx,
            ))
            .into_any_element()
    }

    pub fn set_picking(&mut self, picking: bool, cx: &mut Context<Self>) {
        if self.picking != picking {
            self.picking = picking;
            cx.notify();
        }
    }

    /// Esc lets go of what's picked, whatever else it does.
    pub fn escape(&mut self, cx: &mut Context<Self>) {
        if !self.store.read(cx).picked.is_empty() {
            self.store.update(cx, |store, cx| store.clear_picked(cx));
        }
    }

    /// The room the pictures scroll in, which the toasts sit at the bottom of.
    pub fn canvas(&self) -> Bounds<Pixels> {
        self.size
    }
}

/// File › Import Files or Folders…, and the Import button.
pub fn choose_files(store: &Entity<Store>, cx: &mut App) {
    import_chosen(store, crate::platform::ask_for_files(cx), cx);
}

/// Imports what's chosen, if anything is.
pub fn import_chosen(
    store: &Entity<Store>,
    chosen: futures::channel::oneshot::Receiver<Vec<std::path::PathBuf>>,
    cx: &mut App,
) {
    let store = store.downgrade();
    cx.spawn(async move |cx| {
        if let Ok(files) = chosen.await
            && !files.is_empty()
        {
            store.update(cx, |store, cx| store.import(files, cx)).ok();
        }
    })
    .detach();
}

impl Render for Grid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let images = store.images.clone();
        let nothing_here = images.is_empty() && store.read;
        let height = store.choices.thumb_height;
        let title: SharedString = match &store.view {
            View::All => "All Images".into(),
            View::Untagged => "Untagged".into(),
            View::Trash => "Trash".into(),
            View::Tag(_) => "Images".into(),
            View::Board(id) => {
                let board = store.boards.iter().find(|board| board.id == *id);
                board.map_or("Folder".into(), |board| board.name.clone().into())
            }
        };
        let (total, picked, import) = (store.total, store.picked.len(), store.import);
        let unit = f32::from(window.rem_size()) / 16.;
        let banner = self.banner_height(cx);
        let size = self.size.size;
        let (wide, tall) = (f32::from(size.width) / unit, f32::from(size.height) / unit);
        self.lay_out(&images, height, wide - PAD * 2., tall - banner);

        let full = PAD * 2. + banner + (self.rows.rows.len() as f32 * (height + GAP) - GAP).max(0.);
        // Where it'll be once it's been held to what there now is.
        let most = (full - tall).max(0.);
        let scrolled = (-f32::from(self.scroll.offset().y) / unit).clamp(0., most);
        let row_at = |y: f32| ((y - PAD - banner) / (height + GAP)).max(0.) as usize;
        let count = self.rows.rows.len();
        let (first, last) = (
            row_at(scrolled).min(count),
            (row_at(scrolled + tall) + 1).min(count),
        );
        let on_screen: usize = self.rows.rows[first..last]
            .iter()
            .map(ExactSizeIterator::len)
            .sum();
        Pictures::make_room(on_screen * 4, cx);
        // One that's gone doesn't say the mouse has left it.
        let opened = self.store.read(cx).open.is_some();
        if let Some(playing) = &self.playing {
            let mut shown = self.rows.rows[first..last].iter().cloned().flatten();
            let gone = opened || !shown.any(|n| images[n].id == playing.id);
            match &playing.how {
                _ if gone => self.playing = None,
                How::Video(clip, since) if !clip.showing() => {
                    if clip.failed() || since.elapsed() > PATIENCE {
                        self.playing = None;
                    } else {
                        window.request_animation_frame();
                    }
                }
                _ => {}
            }
        }
        let hole = self.clip().is_some();
        let mut cards = vec![];
        for row in first..last {
            let top = PAD + banner + row as f32 * (height + GAP);
            for n in self.rows.rows[row].clone() {
                let (left, width) = self.rows.cards[n];
                cards.push(self.card(&images[n], (PAD + left, width), top, height, window, cx));
            }
        }
        // Below first, as that's the usual way to scroll.
        for row in (last..(last + AHEAD).min(count)).chain(first.saturating_sub(AHEAD)..first) {
            for n in self.rows.rows[row].clone() {
                Pictures::get(&Wanted::all(picture_of(&images[n])), window, cx);
            }
        }

        let overflows = self.narrow;
        let here = cx.entity();
        let bar = scrollbar("grid", &self.scroll, overflows, window, cx);
        let menu = self.open_menu(window, cx);
        let scrolls = overflows && menu.is_none();
        let ringed = self.keys.is_focused(window) && by_keys();
        let reached = {
            let (scroll, view) = (self.scroll.clone(), cx.entity_id());
            move |cx: &mut App| parts::reached("grid", &scroll, view, cx)
        };
        let all = div()
            .id("grid panel")
            .starts(true)
            .absolute()
            .size_full()
            .flex()
            .flex_col()
            .when(!hole, |panel| panel.bg(c(GRAY_950)))
            .child(
                div()
                    .h(r(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(r(12.))
                    .px(r(16.))
                    .border_b(r(1.))
                    .border_color(c(GRAY_800))
                    .child(
                        div()
                            .sm()
                            .medium()
                            .text_color(c(GRAY_200))
                            .whitespace_nowrap()
                            .child(title),
                    )
                    .child(
                        div()
                            .xs()
                            .text_color(c(GRAY_500))
                            .whitespace_nowrap()
                            .child(format!("{total} items")),
                    )
                    .when(picked > 0, |header| {
                        header.child(
                            div()
                                .xs()
                                .text_color(c(BLUE_400))
                                .bg(ca(BLUE_500, 0.1))
                                .px(r(8.))
                                .py(r(2.))
                                .rounded_full()
                                .whitespace_nowrap()
                                .child(format!("{picked} selected")),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .relative()
                    .min_h_0()
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                here.update(cx, |this, cx| {
                                    if this.size != bounds {
                                        this.size = bounds;
                                        cx.notify();
                                    }
                                })
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .id("grid")
                            .absolute()
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            // A browser lets the keys have what scrolls when nothing in it wants them.
                            .when(scrolls, |grid| {
                                let scroll = self.scroll.clone();
                                grid.track_focus(&self.keys)
                                    .placed()
                                    .reveals(&scroll, reached)
                            })
                            .child(
                                div()
                                    .id("canvas")
                                    .starts(true)
                                    .relative()
                                    .w_full()
                                    .h(r(if images.is_empty() { tall } else { full }))
                                    .children(import.map(|progress| self.banner(progress)))
                                    .children(cards)
                                    .when(nothing_here, |canvas| canvas.child(nothing())),
                            ),
                    )
                    .when(ringed, |room| {
                        let ring = focus_ring(div().absolute().size_full()).rounded(r(2.));
                        room.child(ring)
                    })
                    .child(bar)
                    .child(self.synced.clone()),
            )
            .children(menu);
        div().part(part::GRID).absolute().size_full().child(all)
    }
}

fn nothing() -> impl IntoElement {
    div()
        .absolute()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_color(c(GRAY_500))
        .child(
            gpui::svg()
                .path("empty.svg")
                .flex_none()
                .size(r(48.))
                .mb(r(16.))
                .opacity(0.5)
                .text_color(c(GRAY_500)),
        )
        .child(div().sm().child("No images here yet"))
        .child(
            div()
                .xs()
                .mt(r(4.))
                .child("Drag and drop images, folders, or zips — or click Import"),
        )
}
