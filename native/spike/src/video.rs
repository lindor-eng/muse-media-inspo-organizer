//! A clip played by AVPlayer inside a GPUI window, with GPUI's own controls drawn over it:
//! autoplay, loop, muted to start, scrubbing, sound.

use gpui::{Context, MouseButton, NativeView, Window, div, prelude::*, px, relative, rgb, rgba};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSView;
use objc2_av_foundation::{AVPlayer, AVPlayerActionAtItemEnd, AVPlayerLayer};
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_foundation::{NSString, NSURL};
use std::{path::PathBuf, ptr::NonNull, time::Instant};

pub struct Player {
    player: Retained<AVPlayer>,
    layer: Retained<AVPlayerLayer>,
    view: NativeView,
    started: Instant,
    /// With MUSE_SPIKE_BENCH set, runs through the checks and quits.
    checks: Option<usize>,
}

fn seconds(t: CMTime) -> f64 {
    // SAFETY: a plain conversion.
    unsafe { t.seconds() }
}

impl Player {
    pub fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mtm = MainThreadMarker::new().expect("main thread");
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        // SAFETY: AVFoundation calls on the main thread with live objects; the view handed to
        // GPUI is new and has no superview.
        let (player, layer, view) = unsafe {
            let player = AVPlayer::playerWithURL(&url, mtm);
            player.setMuted(true);
            player.setActionAtItemEnd(AVPlayerActionAtItemEnd::None);
            let layer = AVPlayerLayer::playerLayerWithPlayer(Some(&player));
            let host = NSView::new(mtm);
            host.setLayer(Some(&layer));
            host.setWantsLayer(true);
            let ptr = NonNull::from(&*host).cast();
            let view = NativeView::new(ptr, window, cx).expect("macOS shows native views");
            player.play();
            (player, layer, view)
        };
        Self {
            player,
            layer,
            view,
            started: Instant::now(),
            checks: std::env::var_os("MUSE_SPIKE_BENCH").map(|_| 0),
        }
    }

    fn position(&self) -> f64 {
        // SAFETY: main thread, live player.
        seconds(unsafe { self.player.currentTime() })
    }

    fn duration(&self) -> f64 {
        // SAFETY: main thread, live player.
        let d = unsafe { self.player.currentItem().map(|i| seconds(i.duration())) }.unwrap_or(0.);
        if d.is_finite() { d } else { 0. }
    }

    fn seek(&self, to: f64) {
        // SAFETY: main thread; zero tolerance asks for the exact frame.
        unsafe {
            let t = CMTime::with_seconds(to, 600);
            self.player
                .seekToTime_toleranceBefore_toleranceAfter(t, kCMTimeZero, kCMTimeZero);
        }
    }

    fn playing(&self) -> bool {
        // SAFETY: main thread, live player.
        unsafe { self.player.rate() > 0. }
    }

    fn run_checks(&mut self, cx: &mut Context<Self>) {
        let Some(step) = self.checks else { return };
        let (t, at, of) = (
            self.started.elapsed().as_secs_f32(),
            self.position(),
            self.duration(),
        );
        // SAFETY: main thread, live objects.
        let ready = unsafe { self.layer.isReadyForDisplay() };
        match step {
            0 if t > 2. => {
                println!(
                    "after 2 s: showing {ready}, playing {}, at {at:.2} of {of:.2}",
                    self.playing()
                );
                self.seek(of * 0.5);
                // SAFETY: as above.
                unsafe { self.player.setMuted(false) };
            }
            1 if t > 2.5 => {
                // SAFETY: as above.
                let muted = unsafe { self.player.isMuted() };
                println!(
                    "half a second after seeking to {:.2}: at {at:.2}, muted {muted}",
                    of * 0.5
                );
                self.seek(of - 0.3);
            }
            2 if t > 4. => {
                println!(
                    "past the end: at {at:.2}, playing {} (looped if near the start)",
                    self.playing()
                );
                cx.quit();
            }
            _ => return,
        }
        self.checks = Some(step + 1);
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (at, of) = (self.position(), self.duration());
        if of > 0. && at >= of - 0.02 {
            self.seek(0.);
        }
        self.run_checks(cx);
        window.request_animation_frame();
        // SAFETY: main thread, live player.
        let muted = unsafe { self.player.isMuted() };
        let width = f32::from(window.viewport_size().width) - 48.;
        div()
            .size_full()
            .bg(rgb(0x030712))
            .relative()
            .child(self.view.clone())
            .child(
                div()
                    .absolute()
                    .left(px(24.))
                    .right(px(24.))
                    .bottom(px(24.))
                    .p_2()
                    .rounded_lg()
                    .bg(rgba(0x000000b3))
                    .text_color(rgb(0xffffff))
                    .text_sm()
                    .occlude()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id("scrub")
                            .h(px(8.))
                            .w_full()
                            .rounded_full()
                            .bg(rgba(0xffffff40))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(0xffffff))
                                    .w(relative(if of > 0. { (at / of) as f32 } else { 0. })),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &gpui::MouseDownEvent, _, _| {
                                    this.seek(
                                        ((f32::from(e.position.x) - 32.) / (width - 16.))
                                            .clamp(0., 1.)
                                            as f64
                                            * of,
                                    );
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_4()
                            .child(
                                div()
                                    .id("play")
                                    .child(if self.playing() { "Pause" } else { "Play" })
                                    .on_click(cx.listener(|this, _, _, _| {
                                        // SAFETY: main thread, live player.
                                        unsafe {
                                            if this.playing() {
                                                this.player.pause()
                                            } else {
                                                this.player.play()
                                            }
                                        }
                                    })),
                            )
                            .child(
                                div()
                                    .id("mute")
                                    .child(if muted { "Unmute" } else { "Mute" })
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        // SAFETY: main thread, live player.
                                        unsafe { this.player.setMuted(!muted) }
                                    })),
                            )
                            .child(format!("{at:.1} / {of:.1}")),
                    ),
            )
    }
}
