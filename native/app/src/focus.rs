//! The open picture: 1.6.0's `ImageFocus.tsx`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Entity, MouseButton, ObjectFit, Pixels, Point,
    RenderImage, ScrollEvent, Subscription, Task, Window, anchored, deferred, div, img, point,
    prelude::*, px, size,
};
use muse_core::db::images::Image;
use muse_core::media;

use crate::details;
use crate::grid::picture_of;
use crate::moving::{self, Moving};
use crate::parts::{self, slider, while_held};
use crate::pictures::{Picture, Pictures, Wanted};
use crate::platform::Clip;
use crate::similar::Strip;
use crate::store::{Carried, Store};
use crate::tabbing::*;
use crate::theme::*;
use crate::video::Player;

const TRAVEL: Duration = Duration::from_millis(350);
const FADE: Duration = Duration::from_millis(200);
const HEADER: f32 = 48.;
const FOOTER: f32 = 138.;
const PAD: f32 = 16.;
const MOST: f32 = 5.;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Shut,
    Opening(Instant),
    Open,
    Closing(Instant),
}

pub struct Focus {
    store: Entity<Store>,
    strip: Entity<Strip>,
    phase: Phase,
    /// When it opened, for what slides and fades in around the picture.
    since: Instant,
    zoom: f32,
    pan: Point<f32>,
    /// Where the mouse and the picture were when a pan began.
    panning: Option<(Point<Pixels>, Point<f32>)>,
    /// The picture as last drawn, while a sharper one is made.
    last: Option<(String, Arc<RenderImage>)>,
    copied: Task<()>,
    just_copied: bool,
    /// Only of a kind that can move, and it may turn out to be a still.
    moving: Option<(String, Entity<Moving>, Subscription)>,
    player: Option<(String, Entity<Player>)>,
    /// The video that was playing on its card, until its player is made.
    carried: Option<(String, Clip)>,
    _watch: Subscription,
}

fn progress(since: Instant, length: Duration) -> f32 {
    (since.elapsed().as_secs_f32() / length.as_secs_f32()).min(1.)
}

fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    let mid = |a: Pixels, b: Pixels| a + (b - a) * t;
    Bounds {
        origin: point(
            mid(from.origin.x, to.origin.x),
            mid(from.origin.y, to.origin.y),
        ),
        size: size(
            mid(from.size.width, to.size.width),
            mid(from.size.height, to.size.height),
        ),
    }
}

impl Focus {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            strip: cx.new(|cx| Strip::new(store.clone(), window, cx)),
            _watch: cx.observe(&store, |this, _, cx| this.follow(cx)),
            store,
            phase: Phase::Shut,
            since: Instant::now(),
            zoom: 1.,
            pan: Point::default(),
            panning: None,
            last: None,
            copied: Task::ready(()),
            just_copied: false,
            moving: None,
            player: None,
            carried: None,
        }
    }

    /// Opens and shuts as the store says.
    fn follow(&mut self, cx: &mut Context<Self>) {
        match self.store.update(cx, |store, _| store.carried.take()) {
            Some((id, Carried::Picture(moving))) => {
                let watch = cx.observe(&moving, |_, _, cx| cx.notify());
                self.moving = Some((id, moving, watch));
            }
            Some((id, Carried::Video(clip))) => self.carried = Some((id, clip)),
            None => {}
        }
        let store = self.store.read(cx);
        match (self.phase, store.open.is_some()) {
            (Phase::Shut, true) => {
                self.since = Instant::now();
                self.phase = if store.opened_from.is_some() {
                    Phase::Opening(self.since)
                } else {
                    Phase::Open
                };
                self.stop_zooming();
            }
            (Phase::Closing(_), true) if !store.closing => self.phase = Phase::Open,
            (_, false) => {
                self.phase = Phase::Shut;
                self.last = None;
                self.carried = None;
                self.just_copied = false;
            }
            _ => {}
        }
        cx.notify();
    }

    /// Leaves a full-screen video for the window. Whether there was one.
    pub fn leave_full(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let player = self.player.as_ref().map(|(_, player)| player.clone());
        player.is_some_and(|player| player.update(cx, |player, cx| player.leave_full(window, cx)))
    }

    /// ← → for a video whose time was dragged last.
    pub fn nudge(&mut self, by: isize, window: &Window, cx: &mut Context<Self>) -> bool {
        let player = self.player.as_ref().map(|(_, player)| player.clone());
        player.is_some_and(|player| player.update(cx, |player, cx| player.nudge(by, window, cx)))
    }

    /// The video, starting it if it's not this one that's playing.
    fn play(
        &mut self,
        image: &Image,
        still: Option<Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Player> {
        if self.player.as_ref().is_none_or(|(id, _)| *id != image.id) {
            self.stop_playing(window, cx);
            let path = std::path::PathBuf::from(&image.original_path);
            let carried = self.carried.take().filter(|(id, _)| *id == image.id);
            let clip = carried.map(|(_, clip)| clip);
            let player = cx.new(|cx| Player::new(&path, clip, window, cx));
            self.player = Some((image.id.clone(), player));
        }
        let (_, player) = self.player.as_ref().expect("just made");
        player.update(cx, |player, _| player.set_still(still));
        player.clone()
    }

    fn stop_playing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_full(window, cx);
        self.player = None;
    }

    /// The frame to show now, starting an animation that isn't playing yet.
    fn frame(
        &mut self,
        image: &Image,
        within: (u32, u32),
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        if let Some((id, moving, _)) = &self.moving
            && *id == image.id
        {
            let moving = moving.read(cx);
            // One from its card is only as sharp as it was there, and plays for ever.
            moving.change(within, false);
            return moving.frame.clone();
        }
        self.moving = None;
        let kind = image.file_type.clone().unwrap_or_default().to_lowercase();
        if !moving::may_move(&kind) {
            return None;
        }
        let path = image.original_path.clone().into();
        let moving = Moving::new(path, kind, within, false, cx);
        let watch = cx.observe(&moving, |_, _, cx| cx.notify());
        self.moving = Some((image.id.clone(), moving, watch));
        None
    }

    fn stop_zooming(&mut self) {
        (self.zoom, self.pan, self.panning) = (1., Point::default(), None);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Shut {
            return;
        }
        self.stop_zooming();
        let back = self.store.read(cx).opened_from.is_some();
        if self.phase == Phase::Open && back {
            self.phase = Phase::Closing(Instant::now());
            self.store.update(cx, |store, cx| store.start_closing(cx));
        } else {
            self.store.update(cx, |store, cx| store.close(cx));
        }
        cx.notify();
    }

    /// Left and right.
    pub fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Shut | Phase::Closing(_)) {
            return;
        }
        let before = self.store.read(cx).open.clone();
        self.store.update(cx, |store, cx| store.step(by, cx));
        if self.store.read(cx).open != before {
            self.stop_zooming();
            self.phase = Phase::Open;
        }
    }

    /// The original at its full size, for pasting elsewhere. A video copies nothing.
    pub fn copy(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let Some(shown) = store.shown.as_ref().filter(|_| store.open.is_some()) else {
            return;
        };
        let image = shown.image.clone();
        if is_video(&image) {
            return;
        }
        let png = cx.background_spawn(async move {
            use muse_core::pictures::{Source, png};
            let original = std::path::Path::new(&image.original_path);
            match crate::pictures::bitmap(original)? {
                Some(png) => Ok(png),
                None => png(Source::File(original), Default::default()),
            }
        });
        self.copied = cx.spawn(async move |this, cx| {
            let png = match png.await {
                Ok(png) => png,
                Err(e) => {
                    log::warn!("couldn't copy the picture: {e:#}");
                    return;
                }
            };
            this.update(cx, |this, cx| {
                // A script mustn't replace what someone has copied.
                if !crate::driven() {
                    let png = gpui::Image::from_bytes(gpui::ImageFormat::Png, png);
                    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&png));
                }
                this.just_copied = true;
                cx.notify();
            })
            .ok();
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| {
                this.just_copied = false;
                cx.notify();
            })
            .ok();
        });
    }

    fn zoom_to(&mut self, zoom: f32, target: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.zoom = zoom.clamp(1., MOST);
        self.pan = self.kept_in(self.pan, target);
        cx.notify();
    }

    /// As far as a pan can go without showing past the picture's edge.
    fn kept_in(&self, pan: Point<f32>, target: Bounds<Pixels>) -> Point<f32> {
        let most = |length: Pixels| f32::from(length) * (self.zoom - 1.) / 2.;
        let (x, y) = (most(target.size.width), most(target.size.height));
        point(pan.x.clamp(-x, x), pan.y.clamp(-y, y))
    }

    /// The best there is of the picture now. Asks for one sharp enough for how large it's drawn.
    fn picture(
        &mut self,
        image: &Image,
        drawn: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let thumbnail = Wanted::all(picture_of(image));
        let wanted = if is_video(image) {
            thumbnail.clone()
        } else {
            // Twice as sharp each time, not again for every step of the slider.
            let times = if self.zoom <= 1. {
                1.
            } else if self.zoom <= 2. {
                2.
            } else {
                MOST
            };
            let dots = |length: Pixels| {
                (f32::from(length) * window.scale_factor() * times)
                    .ceil()
                    .min(8192.) as u32
            };
            Wanted {
                path: image.original_path.clone().into(),
                within: Some((dots(drawn.width), dots(drawn.height))),
            }
        };
        if let Picture::Ready(picture) = Pictures::get(&wanted, window, cx) {
            self.last = Some((image.id.clone(), picture.clone()));
            return Some(picture);
        }
        if let Some((id, picture)) = &self.last
            && *id == image.id
        {
            return Some(picture.clone());
        }
        match Pictures::get(&thumbnail, window, cx) {
            Picture::Ready(picture) => Some(picture),
            _ => None,
        }
    }

    fn header(
        &self,
        image: &Image,
        target: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let here = cx.weak_entity();
        let back = {
            let here = here.clone();
            hot("back", window, cx, |button, t| {
                let color = mix(c(GRAY_400), c(GRAY_200), t);
                button
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(r(6.))
                    .sm()
                    .text_color(color)
                    .child(icon("arrow_left", 14.).text_color(color))
                    .child("Back")
            })
            .press(move |_, cx| {
                here.update(cx, |this, cx| this.close(cx)).ok();
            })
        };
        let title = if image.title.is_empty() {
            &image.filename
        } else {
            &image.title
        };
        let range = parts::Range {
            min: 1.,
            max: MOST,
            step: 0.1,
            line: 4.,
        };
        let zoom = (!is_video(image)).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(r(8.))
                .child(icon("zoom_out", 14.).text_color(c(GRAY_500)))
                .child(
                    slider("zoom", range, self.zoom, window, cx, move |zoom, _, cx| {
                        here.update(cx, |this, cx| this.zoom_to(zoom, target, cx))
                            .ok();
                    })
                    .w(r(96.)),
                )
                .child(icon("zoom_in", 14.).text_color(c(GRAY_500)))
                .child(
                    div()
                        .xs()
                        .w(r(40.))
                        .text_right()
                        .text_color(c(GRAY_500))
                        .child(format!("{}%", (self.zoom * 100.).round())),
                )
        });
        div()
            .h(r(HEADER))
            .flex_none()
            .flex()
            .items_center()
            .gap(r(12.))
            .px(r(16.))
            .border_b(r(1.))
            .border_color(c(GRAY_800))
            .opacity(ease_in_out(progress(
                self.since,
                Duration::from_millis(300),
            )))
            .child(back)
            .child(line(title.clone()).sm().text_color(c(GRAY_300)))
            .child(div().flex_1())
            .children(zoom)
    }
}

pub fn is_video(image: &Image) -> bool {
    media::is_video(image.file_type.as_deref().unwrap_or_default())
}

impl Render for Focus {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let Some(shown) = store.shown.clone().filter(|_| self.phase != Phase::Shut) else {
            self.stop_playing(window, cx);
            self.moving = None;
            return div().absolute();
        };
        let (from, choices) = (store.opened_from, store.choices.clone());
        let image = shown.image;
        let unit = f32::from(window.rem_size()) / 16.;
        let at = |v: f32| px(v * unit);

        match self.phase {
            Phase::Opening(since) if since.elapsed() >= TRAVEL => self.phase = Phase::Open,
            Phase::Closing(since) if since.elapsed() >= TRAVEL => {
                let store = self.store.clone();
                cx.defer(move |cx| store.update(cx, |store, cx| store.close(cx)));
            }
            _ => {}
        }
        if self.since.elapsed() < TRAVEL || !matches!(self.phase, Phase::Open) {
            window.request_animation_frame();
        }

        // Where it goes once the details are out, which it's measured for from the start.
        let whole = window.viewport_size();
        let left = at(choices.sidebar_width);
        let room = Bounds {
            origin: point(left, at(HEADER)),
            size: size(
                whole.width - left - at(details::WIDTH),
                whole.height - at(HEADER + FOOTER),
            ),
        };
        let inside = size(
            room.size.width - at(PAD * 2.),
            room.size.height - at(PAD * 2.),
        );
        let shape = match (image.width, image.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as f32, h as f32)),
            // An SVG that doesn't say.
            _ => self.last.as_ref().map(|(_, picture)| {
                let size = picture.size(0);
                (size.width.0 as f32, size.height.0 as f32)
            }),
        };
        let fitted = shape.map_or(inside, |(w, h)| {
            let scale = (f32::from(inside.width) / w).min(f32::from(inside.height) / h);
            size(px(w * scale), px(h * scale))
        });
        let target = Bounds {
            origin: point(
                room.origin.x + (room.size.width - fitted.width) / 2.,
                room.origin.y + (inside.height - fitted.height) / 2. + at(PAD),
            ),
            size: fitted,
        };

        let closing = matches!(self.phase, Phase::Closing(_));
        let zoomed = self.zoom > 1.;
        // Changes of zoom glide; a drag follows the mouse.
        let glide = if self.panning.is_some() {
            Duration::ZERO
        } else {
            Duration::from_millis(150)
        };
        let mut eased = |id, value| ease_to(id, value, glide, css_ease_out, window, cx);
        let zoom = eased("zooming", self.zoom);
        let pan = point(
            eased("pan across", self.pan.x),
            eased("pan down", self.pan.y),
        );
        let (place, opacity) = match (self.phase, from) {
            (Phase::Opening(since), Some(from)) => {
                let t = swift(progress(since, TRAVEL));
                (between(from, target, t), 0.9 + 0.1 * t)
            }
            (Phase::Closing(since), Some(from)) => {
                let t = swift(progress(since, TRAVEL));
                (between(target, from, t), 1. - t)
            }
            _ => {
                let wide = target.size.map(|length| length * zoom);
                let middle = target.center() + point(px(pan.x), px(pan.y));
                let origin = middle - point(wide.width / 2., wide.height / 2.);
                (Bounds { origin, size: wide }, 1.)
            }
        };
        let mut picture = self.picture(&image, target.size, window, cx);
        let dots = |length: Pixels| (f32::from(length) * window.scale_factor()).ceil() as u32;
        let within = (dots(target.size.width), dots(target.size.height));
        if let Some(frame) = self.frame(&image, within, cx) {
            picture = Some(frame);
        }
        // 1.6.0 rounds the box, and only knows to fit that to the picture if its size was saved.
        let sized = image.width.unwrap_or(0) > 0 && image.height.unwrap_or(0) > 0;
        let radius = at(if sized { 8. } else { 0. }) * (place.size.width / target.size.width);

        let resting = self.phase == Phase::Open;
        // One from its card plays on as it grows.
        let playing_on = matches!(self.phase, Phase::Opening(_))
            && (self.carried.iter().map(|(id, _)| id))
                .chain(self.player.iter().map(|(id, _)| id))
                .any(|id| *id == image.id);
        let playing = if (resting || playing_on) && is_video(&image) {
            Some(self.play(&image, picture.clone(), window, cx))
        } else {
            self.stop_playing(window, cx);
            None
        };
        let full = playing
            .clone()
            .filter(|player| player.read(cx).full())
            .map(|player| {
                deferred(
                    anchored().position(Point::default()).child(
                        div()
                            .part(part::OPEN)
                            .w(whole.width)
                            .h(whole.height)
                            .bg(gpui::black())
                            .occlude()
                            .child(player),
                    ),
                )
                .with_priority(100)
            });
        let id = image.id.clone();
        let held = self.store.clone();
        let canvas_origin = if resting {
            room.origin
        } else {
            point(left, px(0.))
        };
        let drawn = picture.map(|picture| {
            div()
                .id("picture")
                .absolute()
                .left(place.origin.x - canvas_origin.x)
                .top(place.origin.y - canvas_origin.y)
                .w(place.size.width)
                .h(place.size.height)
                .opacity(opacity)
                .child(match &playing {
                    Some(_) if full.is_some() => gpui::Empty.into_any_element(),
                    Some(player) => player.clone().into_any_element(),
                    None => img(picture)
                        .size_full()
                        .rounded(radius)
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                })
                .when(playing_on, |picture| {
                    // The second click of two isn't for the video.
                    picture.child(div().absolute().top_0().left_0().size_full().occlude())
                })
                .when(resting && !zoomed && !is_video(&image), |picture| {
                    picture.on_drag((), move |_, _, window, cx| {
                        crate::platform::drag_out(&held, id.clone(), vec![id.clone()], window, cx);
                        cx.new(|_| gpui::Empty)
                    })
                })
        });
        let (resting_picture, moving_picture) = if resting {
            (drawn, None)
        } else {
            (None, drawn)
        };

        let here = cx.weak_entity();
        let canvas = div()
            .id("focus canvas")
            .flex_1()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .when(zoomed, |canvas| {
                canvas.cursor(if self.panning.is_some() {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                })
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    if this.zoom > 1. {
                        this.panning = Some((event.position, this.pan));
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                let video = this.store.read(cx).shown.as_ref();
                if video.is_some_and(|shown| is_video(&shown.image)) {
                    return;
                }
                let by = f32::from(event.delta.pixel_delta(px(40.)).y);
                this.zoom_to(this.zoom + by * 0.005, target, cx);
            }))
            .children(resting_picture)
            .when_some(self.panning, |canvas, (start, was)| {
                let gone = here.clone();
                canvas.child(while_held(
                    move |at, _, cx| {
                        here.update(cx, |this, cx| {
                            let by = at - start;
                            let pan = point(was.x + f32::from(by.x), was.y + f32::from(by.y));
                            this.pan = this.kept_in(pan, target);
                            cx.notify();
                        })
                        .ok();
                    },
                    move |_, cx| {
                        gone.update(cx, |this, cx| {
                            this.panning = None;
                            cx.notify();
                        })
                        .ok();
                    },
                ))
            });

        let slid = if closing {
            match self.phase {
                Phase::Closing(since) => 1. - swift(progress(since, TRAVEL)),
                _ => 0.,
            }
        } else {
            swift(progress(self.since, TRAVEL))
        };
        let footer = div()
            .flex_none()
            .h(r(FOOTER))
            .relative()
            .top(r(FOOTER * (1. - slid)))
            .opacity(slid)
            .border_t(r(1.))
            .border_color(c(GRAY_800))
            .bg(c(GRAY_950))
            .px(r(16.))
            .py(r(8.))
            .overflow_hidden()
            .when(!closing, |footer| footer.child(self.strip.clone()));

        let fade = match self.phase {
            Phase::Closing(since) => 1. - ease_in_out(progress(since, FADE)),
            _ => 1.,
        };
        let header: Option<AnyElement> =
            (!closing).then(|| self.header(&image, target, window, cx).into_any_element());
        let main = div()
            .id("open")
            .starts(false)
            .size_full()
            .flex()
            .flex_col()
            .opacity(fade)
            .when(!closing, |main| main.bg(c(GRAY_950)).occlude())
            .children(header)
            .child(canvas)
            .child(footer)
            .children(moving_picture)
            .children(full)
            .when(self.just_copied, |main| {
                main.child(
                    div()
                        .absolute()
                        .bottom(r(24.))
                        .left_0()
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(fade_in_y(
                            "copied",
                            div()
                                .px(r(16.))
                                .py(r(8.))
                                .bg(c(GRAY_800))
                                .border(r(1.))
                                .border_color(c(GRAY_700))
                                .rounded(r(8.))
                                .drop_xl()
                                .sm()
                                .text_color(c(GRAY_200))
                                .child("Copied to clipboard"),
                        )),
                )
            });
        div().part(part::OPEN).absolute().size_full().child(main)
    }
}
