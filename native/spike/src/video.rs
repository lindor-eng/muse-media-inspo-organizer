//! A clip playing inside a GPUI window, with GPUI's own controls drawn over it: autoplay, loop,
//! muted to start, scrubbing, sound. `Clip` is AVPlayer on macOS and Media Foundation on Windows.

use crate::clip::Clip;
use gpui::{Context, MouseButton, Window, div, prelude::*, px, relative, rgb, rgba};
use std::{path::PathBuf, time::Instant};

pub struct Player {
    clip: Clip,
    opened: Instant,
    /// When the first picture appeared.
    shown: Option<Instant>,
    /// With MUSE_SPIKE_BENCH set, runs through the checks and quits.
    checks: Option<usize>,
}

impl Player {
    pub fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            clip: Clip::new(&path, window, cx),
            opened: Instant::now(),
            shown: None,
            checks: std::env::var_os("MUSE_SPIKE_BENCH").map(|_| 0),
        }
    }

    fn run_checks(&mut self, cx: &mut Context<Self>) {
        let clip = &self.clip;
        if self.shown.is_none() && clip.showing() {
            println!(
                "first picture after {:.2} s",
                self.opened.elapsed().as_secs_f32()
            );
            self.shown = Some(Instant::now());
        }
        let Some(step) = self.checks else { return };
        let Some(shown) = self.shown else {
            if self.opened.elapsed().as_secs() > 20 {
                println!("no picture in 20 s: {}", clip.report());
                std::process::exit(1);
            }
            return;
        };
        let (t, at, of) = (
            shown.elapsed().as_secs_f32(),
            clip.position(),
            clip.duration(),
        );
        match step {
            0 if t > 2. => {
                println!(
                    "after 2 s: showing {}, playing {}, at {at:.2} of {of:.2}",
                    clip.showing(),
                    clip.playing()
                );
                clip.seek(of * 0.5);
                clip.set_muted(false);
            }
            1 if t > 2.5 => {
                println!(
                    "half a second after seeking to {:.2}: at {at:.2}, muted {}",
                    of * 0.5,
                    clip.muted()
                );
                clip.seek(of - 0.3);
            }
            2 if t > 4. => {
                println!(
                    "past the end: at {at:.2}, playing {} (looped if near the start)",
                    clip.playing()
                );
                cx.quit();
            }
            _ => return,
        }
        self.checks = Some(step + 1);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        println!("{}", self.clip.report());
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picture = self.clip.picture(window);
        self.run_checks(cx);
        window.request_animation_frame();
        let (at, of) = (self.clip.position(), self.clip.duration());
        let (playing, muted) = (self.clip.playing(), self.clip.muted());
        let width = f32::from(window.viewport_size().width) - 48.;
        div()
            .size_full()
            .bg(rgb(0x030712))
            .relative()
            .child(picture)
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
                                    this.clip.seek(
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
                                    .child(if playing { "Pause" } else { "Play" })
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        this.clip.set_playing(!playing)
                                    })),
                            )
                            .child(
                                div()
                                    .id("mute")
                                    .child(if muted { "Unmute" } else { "Mute" })
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        this.clip.set_muted(!muted)
                                    })),
                            )
                            .child(format!("{at:.1} / {of:.1}")),
                    ),
            )
    }
}
