//! The open video, with controls like Chromium's: 1.6.0 left all of this to `<video controls>`.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, FocusHandle, KeyDownEvent, MouseButton, Pixels, Point,
    RenderImage, SharedString, Task, Window, canvas, div, img, linear_color_stop, linear_gradient,
    prelude::*, px, relative,
};

use crate::parts::while_held;
use crate::platform::Clip;
use crate::tabbing::*;
use crate::theme::*;

/// How long the controls stay once the mouse stops.
const STAY: Duration = Duration::from_millis(2500);
/// Across, for the round thing a line is dragged by.
const HANDLE: f32 = 12.;
/// Along each side of a button, and how high the line for the time is below them.
const BOX: f32 = 48.;
const BELOW: f32 = 23.5;
/// Behind a button.
const PILL: u32 = 0x212121b7;
const FADE: Duration = Duration::from_millis(200);
/// How dark it is behind the controls, by points from the bottom.
const SHADE: [(f32, f32); 12] = [
    (0., 1.),
    (13., 0.972),
    (19., 0.949),
    (25., 0.905),
    (31., 0.838),
    (37., 0.767),
    (43., 0.692),
    (55., 0.51),
    (67., 0.332),
    (79., 0.178),
    (91., 0.075),
    (109., 0.),
];

#[derive(Clone, Copy, PartialEq)]
enum Held {
    Time { playing: bool },
    Volume,
}

/// Covering the whole window.
struct Full {
    /// The window wasn't full screen before.
    ours: bool,
    /// It has got there, so if it no longer is, someone left.
    there: bool,
}

pub struct Player {
    clip: Option<Clip>,
    /// What's playing, when this computer couldn't play the original.
    #[allow(dead_code)]
    copy: Option<tempfile::TempPath>,
    _watching: Task<()>,
    opened: Instant,
    still: Option<Arc<RenderImage>>,
    playing: bool,
    muted: bool,
    volume: f32,
    /// Where the last seek went, until the clip says so itself.
    sought: Option<(f64, Instant)>,
    held: Option<Held>,
    tracks: [Bounds<Pixels>; 2],
    /// What the interface is scaled by.
    unit: f32,
    /// When the mouse last did something, while it's over the video.
    stirred: Option<Instant>,
    on_controls: bool,
    hide: Task<()>,
    full: Option<Full>,
    focus: FocusHandle,
    sound: FocusHandle,
    /// The sound's line and the time's.
    lines: [FocusHandle; 2],
    /// Tab came here, which keeps the controls until something's clicked.
    kept: bool,
    /// Has the keyboard after a control that's no longer there.
    nowhere: FocusHandle,
}

/// 0:07 of 1:15, or 00:07 of 12:30.
fn clock(seconds: f64, of: f64) -> String {
    let (at, of) = (seconds.max(0.) as u64, of as u64);
    let (h, m, s) = (at / 3600, at / 60 % 60, at % 60);
    match of {
        36000.. => format!("{h:02}:{m:02}:{s:02}"),
        3600.. => format!("{h}:{m:02}:{s:02}"),
        600.. => format!("{:02}:{s:02}", at / 60),
        _ => format!("{}:{s:02}", at / 60),
    }
}

/// The ring round one of the controls, cut off below, and this far above.
fn square(above: f32) -> gpui::Div {
    let ring = div().absolute().top(r(above)).bottom_0();
    let ring = ring.left(r(3.)).right(r(3.)).rounded(r(2.));
    div()
        .absolute()
        .top(r(-above))
        .bottom_0()
        .left(r(-3.))
        .right(r(-3.))
        .overflow_hidden()
        .child(focus_ring(ring))
}

impl Player {
    /// Goes on with `clip` if it's playing already.
    pub fn new(
        path: &Path,
        clip: Option<Clip>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let original = path.to_path_buf();
        let watching = cx.spawn_in(window, async move |this, cx| {
            // A picture nearly always comes at once. Sound without one means the Mac can't read it.
            let mut playable = Ok(None);
            for _ in 0..80 {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let state = this.read_with(cx, |this, _| match &this.clip {
                    Some(clip) if clip.showing() => Some(true),
                    Some(clip) if clip.failed() || clip.position() > 1.2 => Some(false),
                    Some(_) => None,
                    None => Some(true),
                });
                match state {
                    Ok(None) => {}
                    Ok(Some(false)) => {
                        playable = cx
                            .background_spawn(async move {
                                muse_core::video::playable_copy(&original).map(Some)
                            })
                            .await;
                        break;
                    }
                    _ => return,
                }
            }
            let copy = match playable {
                Ok(Some(copy)) => copy,
                Ok(None) => return,
                Err(e) => {
                    log::warn!("couldn't make a video playable: {e:#}");
                    return;
                }
            };
            this.update_in(cx, |this, window, cx| {
                match Clip::new(&copy, false, window, cx) {
                    Ok(clip) => {
                        clip.set_sound(this.volume, this.muted);
                        clip.set_playing(this.playing);
                        this.clip = Some(clip);
                        this.opened = Instant::now();
                        this.copy = Some(copy);
                    }
                    Err(e) => log::warn!("couldn't play the copy: {e:#}"),
                }
                cx.notify();
            })
            .ok();
        });
        let clip = match clip {
            Some(clip) => {
                clip.set_filling(false);
                Some(clip)
            }
            None => Clip::new(path, false, window, cx)
                .inspect_err(|e| log::warn!("couldn't play {}: {e:#}", path.display()))
                .ok(),
        };
        Self {
            playing: clip.is_some(),
            clip,
            copy: None,
            _watching: watching,
            opened: Instant::now(),
            still: None,
            muted: true,
            volume: 1.,
            sought: None,
            held: None,
            tracks: Default::default(),
            unit: 1.,
            stirred: None,
            on_controls: false,
            hide: Task::ready(()),
            full: None,
            focus: cx.focus_handle().tab_stop(true),
            sound: cx.focus_handle(),
            lines: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            kept: false,
            nowhere: cx.focus_handle(),
        }
    }

    /// Shown until the clip has a picture of its own.
    pub fn set_still(&mut self, still: Option<Arc<RenderImage>>) {
        self.still = still;
    }

    pub fn full(&self) -> bool {
        self.full.is_some()
    }

    fn working(&self) -> Option<&Clip> {
        self.clip.as_ref().filter(|clip| !clip.failed())
    }

    fn stir(&mut self, cx: &mut Context<Self>) {
        self.stirred = Some(Instant::now());
        self.hide = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STAY).await;
            this.update(cx, |this, cx| {
                if this.full.is_some() && this.playing && !this.on_controls {
                    crate::platform::hide_mouse();
                }
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        let Some(clip) = self.working() else { return };
        clip.set_playing(!self.playing);
        self.playing = !self.playing;
        self.stir(cx);
    }

    fn set_sound(&mut self, volume: f32, muted: bool, cx: &mut Context<Self>) {
        (self.volume, self.muted) = (volume.clamp(0., 1.), muted);
        if let Some(clip) = &self.clip {
            clip.set_sound(self.volume, self.muted);
        }
        self.stir(cx);
    }

    fn toggle_sound(&mut self, cx: &mut Context<Self>) {
        // Turned all the way down, there'd be nothing to hear.
        let volume = if self.muted && self.volume == 0. {
            1.
        } else {
            self.volume
        };
        self.set_sound(volume, !self.muted, cx);
    }

    pub fn toggle_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.full.is_some() {
            self.leave_full(window, cx);
            return;
        }
        let ours = !window.is_fullscreen();
        self.full = Some(Full { ours, there: false });
        // That would show a hidden one.
        if ours && !crate::driven() {
            window.toggle_fullscreen();
        }
        self.stir(cx);
    }

    /// Whether it was.
    pub fn leave_full(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(full) = self.full.take() else {
            return false;
        };
        if full.ours && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.stir(cx);
        true
    }

    fn position(&self) -> f64 {
        match (self.sought, &self.clip) {
            (Some((at, _)), _) => at,
            (_, Some(clip)) => clip.position(),
            _ => 0.,
        }
    }

    fn drag(&mut self, to: Point<Pixels>, held: Held, last: bool, cx: &mut Context<Self>) {
        let track = self.tracks[usize::from(held == Held::Volume)];
        if track.size.width <= px(0.) {
            return;
        }
        // The handle stays within its ends.
        let ends = px(HANDLE) * (self.unit / 2.);
        let part = (to.x - track.left() - ends) / (track.size.width - ends * 2.);
        let part = part.clamp(0., 1.);
        match held {
            Held::Volume => self.set_sound(part, false, cx),
            Held::Time { .. } => {
                let Some(clip) = self.working() else { return };
                let to = clip.length().unwrap_or(0.) * f64::from(part);
                // The very end is the start of the next time round.
                clip.seek(to.min((clip.length().unwrap_or(0.) - 0.05).max(0.)), !last);
                self.sought = Some((to, Instant::now()));
                self.stir(cx);
            }
        }
    }

    /// ← → for the line with the keyboard. Whether there is one.
    pub fn nudge(&mut self, by: isize, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.lines[0].is_focused(window) {
            self.set_sound(self.volume + by as f32 * 0.05, false, cx);
            return true;
        }
        if !self.lines[1].is_focused(window) {
            return false;
        }
        let at = self.position();
        if let Some(clip) = self.working() {
            let length = clip.length().unwrap_or(0.);
            // A hundredth of it, as sliders go.
            let to = (at + by as f64 * length / 100.).clamp(0., (length - 0.05).max(0.));
            clip.seek(to, false);
            self.sought = Some((to, Instant::now()));
            self.stir(cx);
        }
        true
    }

    fn grab(&mut self, at: Point<Pixels>, held: Held, cx: &mut Context<Self>) {
        self.held = Some(held);
        if let (Held::Time { .. }, Some(clip)) = (held, self.working()) {
            clip.set_playing(false);
        }
        self.drag(at, held, false, cx);
    }

    fn let_go(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(held) = self.held.take() else { return };
        if let Held::Time { playing } = held {
            if let Some(at) = at {
                self.drag(at, held, true, cx);
            }
            if let (true, Some(clip)) = (playing, &self.clip) {
                clip.set_playing(true);
            }
        }
        self.stir(cx);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            // A button is pressed by it instead.
            "space" if self.focus.is_focused(window) => self.toggle(cx),
            "up" if self.nudge(1, window, cx) => {}
            "down" if self.nudge(-1, window, cx) => {}
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The mouse reaches all of its square, of which a circle can be seen.
    fn button(
        &self,
        name: &'static str,
        picture: &str,
        circle: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        pressed: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Div {
        let state = window.use_keyed_state(name, cx, |_, cx| cx.focus_handle().tab_stop(true));
        let handle = state.read(cx).clone();
        let here = handle.is_focused(window);
        let button = div()
            .id(name)
            .group(name)
            .key_context("Button")
            .track_focus(&handle)
            .placed()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                pressed(this, window, cx);
            }))
            .child(
                div()
                    .size(r(36.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(circle, |round| {
                        round
                            .when(here, |round| round.bg(gpui::rgba(PILL)))
                            .group_hover(name, |round| round.bg(gpui::rgba(PILL)))
                    })
                    .child(icon(picture, 20.).text_color(gpui::white())),
            )
            .children((here && by_keys()).then(|| square(0.)));
        // The video would take the keyboard after it otherwise.
        div()
            .absolute()
            .size(r(BOX))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(button)
    }

    /// A line to drag along. It has a handle while the mouse is there.
    fn track(
        &self,
        name: &'static str,
        part: f32,
        held: Held,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let which = usize::from(held == Held::Volume);
        let over = window.use_keyed_state(name, cx, |_, _| false);
        let focused = self.lines[1 - which].is_focused(window);
        let ringed = focused && by_keys();
        let reached = *over.read(cx)
            || focused
            || self
                .held
                .is_some_and(|now| (now == Held::Volume) == (held == Held::Volume));
        let here = cx.entity();
        let rail = |color| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .rounded_full()
                .bg(color)
        };
        div()
            .id(name)
            .track_focus(&self.lines[1 - which])
            .placed()
            .absolute()
            .flex()
            .on_hover(move |hovered, _, cx| {
                over.update(cx, |over, cx| {
                    *over = *hovered;
                    cx.notify();
                })
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.lines[1 - which], cx);
                    this.grab(event.position, held, cx);
                }),
            )
            // Letting go here is not a click on the picture.
            .on_click(|_, _, cx| cx.stop_propagation())
            .children(ringed.then(|| square(if held == Held::Volume { 0. } else { 3. })))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(r(4.))
                    .when(ringed && held != Held::Volume, |track| {
                        // It goes over the handle as well, which sticks out of the top.
                        let handle = div().absolute().left(relative(part)).size(r(HANDLE));
                        let along = div()
                            .absolute()
                            .top(r(8.))
                            .left(r(16.))
                            .right(r(16. + HANDLE))
                            .child(focus_ring(handle.rounded(r(2.))));
                        track.child(
                            div()
                                .absolute()
                                .top(r(-12.))
                                .h(r(11.))
                                .left(r(-16.))
                                .right(r(-16.))
                                .overflow_hidden()
                                .child(along),
                        )
                    })
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                here.update(cx, |this, _| this.tracks[which] = bounds)
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(rail(gpui::white().opacity(0.3)).w_full())
                    .when(held != Held::Volume, |track| {
                        // All of it can be reached at once, coming from this computer.
                        track.child(rail(gpui::white().opacity(0.54)).w_full())
                    })
                    .child(
                        rail(if held == Held::Volume {
                            gpui::white().opacity(0.54)
                        } else {
                            gpui::white()
                        })
                        .w(relative(part)),
                    )
                    .when(reached, |track| {
                        let handle = div()
                            .absolute()
                            .left(relative(part))
                            .size(r(HANDLE))
                            .rounded_full()
                            .bg(gpui::white());
                        let along = div().absolute().top(r(-4.)).left_0().right(r(HANDLE));
                        track.child(along.child(handle))
                    }),
            )
    }

    fn controls(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let length = self.working().and_then(Clip::length).unwrap_or(0.);
        let at = self.position().min(length);
        let louder = window.use_keyed_state("over the volume", cx, |_, _| false);
        let heard = self.sound.contains_focused(window, cx);
        let sounding = *louder.read(cx) || self.held == Some(Held::Volume) || heard;
        let shade = SHADE.windows(2).map(|pair| {
            let [(low, darker), (high, lighter)] = [pair[0], pair[1]];
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(r(low))
                .h(r(high - low))
                .when(low == 0. && self.full.is_none(), |end| end.rounded_b(r(8.)))
                .bg(linear_gradient(
                    0.,
                    linear_color_stop(black(darker), 0.),
                    linear_color_stop(black(lighter), 1.),
                ))
        });
        let volume = if self.muted { 0. } else { self.volume };
        let sound = if volume == 0. {
            "video_muted"
        } else {
            "video_loud"
        };
        let part = if length > 0. {
            (at / length) as f32
        } else {
            0.
        };
        let over = |by: &'static str| SharedString::from(by);
        div()
            .id(over("controls"))
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(r(109.))
            .overflow_hidden()
            .children(shade)
            .child(
                div()
                    .id(over("panel"))
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(r(72.))
                    .on_hover(cx.listener(|this, over: &bool, _, cx| {
                        this.on_controls = *over;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(r(48.))
                            .bottom(r(39.5))
                            .font_family("Helvetica")
                            .text_size(r(14.))
                            .line_height(r(16.))
                            .text_color(gpui::white())
                            .child(format!("{} / {}", clock(at, length), clock(length, length))),
                    )
                    .child({
                        let picture = if self.playing {
                            "video_pause"
                        } else {
                            "video_play"
                        };
                        self.button("play", picture, true, window, cx, |this, _, cx| {
                            this.toggle(cx)
                        })
                        .left_0()
                        .bottom(r(BELOW))
                    })
                    .child(
                        div()
                            .id("sound")
                            .track_focus(&self.sound)
                            .absolute()
                            .right(r(BOX))
                            .bottom(r(BELOW))
                            .h(r(BOX))
                            .w(r(if sounding { 118. } else { BOX }))
                            .on_hover(move |over, _, cx| {
                                louder.update(cx, |louder, cx| {
                                    *louder = *over;
                                    cx.notify();
                                })
                            })
                            .when(sounding, |sound| {
                                sound.child(
                                    div()
                                        .absolute()
                                        .top(r(6.))
                                        .right(r(6.))
                                        .h(r(36.))
                                        .w(r(112.))
                                        .rounded_full()
                                        .bg(gpui::rgba(PILL)),
                                )
                            })
                            .child({
                                // There for Tab to come to even while it can't be seen.
                                let track = self.track("volume", volume, Held::Volume, window, cx);
                                let track = track.right(r(BOX)).top_0().h(r(BOX)).items_center();
                                if sounding {
                                    track.w(r(52.))
                                } else {
                                    track.w_0().opacity(0.)
                                }
                            })
                            .child(
                                self.button("mute", sound, false, window, cx, |this, _, cx| {
                                    this.toggle_sound(cx)
                                })
                                .right_0()
                                .top_0(),
                            ),
                    )
                    .child({
                        let picture = if self.full.is_some() {
                            "video_window"
                        } else {
                            "video_full"
                        };
                        self.button(
                            "full screen",
                            picture,
                            true,
                            window,
                            cx,
                            |this, window, cx| this.toggle_full(window, cx),
                        )
                        .right_0()
                        .bottom(r(BELOW))
                    })
                    .child({
                        let playing = self.playing;
                        self.track("time", part, Held::Time { playing }, window, cx)
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(r(BELOW))
                            .px(r(16.))
                    }),
            )
            .into_any_element()
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(full) = &mut self.full {
            full.there |= window.is_fullscreen();
            if full.there && !window.is_fullscreen() {
                self.full = None;
            }
        }
        if self
            .sought
            .is_some_and(|(_, when)| self.held.is_none() && when.elapsed().as_millis() > 250)
        {
            self.sought = None;
        }
        self.unit = f32::from(window.rem_size()) / 16.;
        let working = self.working().is_some();
        let showing = self.working().is_some_and(Clip::showing);
        let moved = self.stirred.is_some_and(|when| when.elapsed() < STAY);
        let keyed = self.kept && self.focus.contains_focused(window, cx);
        let wanted =
            !self.playing || !showing || moved || self.on_controls || self.held.is_some() || keyed;
        let seen = ease_to(
            "controls",
            if wanted { 1. } else { 0. },
            FADE,
            ease_in_out,
            window,
            cx,
        );
        // The time and its line move along, and the first picture takes a moment.
        let waiting = working && !showing && self.opened.elapsed().as_secs() < 20;
        if waiting || (seen > 0. && (self.playing || self.sought.is_some())) {
            window.request_animation_frame();
        }
        let full = self.full.is_some();
        if let Some(clip) = &self.clip {
            let behind = if full { gpui::black() } else { c(GRAY_950) };
            clip.set_behind(behind, cx);
        }
        let here = cx.weak_entity();
        let gone = here.clone();
        let last = std::rc::Rc::new(std::cell::Cell::new(None));
        let inside = self.focus.contains_focused(window, cx) && !self.focus.is_focused(window);
        if seen == 0. && inside && !self.nowhere.is_focused(window) {
            window.focus(&self.nowhere, cx);
        }
        let controls = (seen > 0.).then(|| self.controls(window, cx));
        div()
            .id("video")
            .track_focus(&self.focus)
            .placed()
            .on_action(cx.listener(|this, _: &Reveal, _, cx| {
                cx.propagate();
                this.kept = true;
                cx.notify();
            }))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.kept = false))
            .relative()
            .size_full()
            .child(div().track_focus(&self.nowhere))
            .on_key_down(cx.listener(|this, event, window, cx| this.key(event, window, cx)))
            .children(self.working().map(Clip::view))
            .child(
                div()
                    .id("over the video")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .when(!showing, |over| {
                        over.children(self.still.clone().map(|still| {
                            img(still)
                                .size_full()
                                .rounded(r(8.))
                                .object_fit(gpui::ObjectFit::Contain)
                        }))
                    })
                    .on_mouse_move(cx.listener(|this, _, _, cx| this.stir(cx)))
                    .on_hover(cx.listener(|this, over: &bool, window, cx| {
                        // GPUI says so of any key as well.
                        if !over && !window.last_input_was_keyboard() {
                            this.stirred = None;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            window.focus(&this.focus, cx);
                        }),
                    )
                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                        this.toggle(cx);
                        if event.click_count() == 2 {
                            this.toggle_full(window, cx);
                        }
                    }))
                    .children(controls.map(|controls| {
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .opacity(seen)
                            .child(controls)
                    }))
                    .when(self.held.is_some(), |over| {
                        let at = last.clone();
                        over.child(while_held(
                            move |position, _, cx| {
                                last.set(Some(position));
                                here.update(cx, |this, cx| {
                                    if let Some(held) = this.held {
                                        this.drag(position, held, false, cx);
                                    }
                                })
                                .ok();
                            },
                            move |_, cx| {
                                gone.update(cx, |this, cx| this.let_go(at.get(), cx)).ok();
                            },
                        ))
                    }),
            )
            .when(showing && !full, |video| {
                // The system's layer is square, and this is what's round it: just the corners show.
                video.child(
                    div()
                        .absolute()
                        .top(r(-8.))
                        .left(r(-8.))
                        .right(r(-8.))
                        .bottom(r(-8.))
                        .border(r(8.))
                        .rounded(r(16.))
                        .border_color(c(GRAY_950)),
                )
            })
            .when(by_keys() && self.focus.is_focused(window), |video| {
                video.child(
                    div()
                        .absolute()
                        .top(r(-1.))
                        .left(r(-1.))
                        .right(r(-1.))
                        .bottom(r(-1.))
                        .border(r(1.5))
                        .rounded(r(9.))
                        .border_color(srgb(0x99c8ff)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn times_are_as_long_as_the_whole() {
        assert_eq!(clock(7.9, 75.), "0:07");
        assert_eq!(clock(7., 750.), "00:07");
        assert_eq!(clock(67., 3700.), "0:01:07");
        assert_eq!(clock(3601., 36001.), "01:00:01");
    }
}
