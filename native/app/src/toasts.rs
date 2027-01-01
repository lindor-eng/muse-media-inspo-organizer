//! What appears at the bottom of the grid: how the AI is getting on, and what a sync brought in.
//! 1.6.0's `EmbeddingProgress.tsx` and `SyncToast.tsx`.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, BoxShadow, ContentMask, Context, Corners, Entity, Hsla, Pixels, Point, Size,
    Subscription, Task, Window, canvas, div, prelude::*, px, relative,
};
use muse_core::sync::engine::SyncSummary;
use muse_core::{Event, Work};

use crate::parts::grouped;
use crate::store::Store;
use crate::theme::*;

const TAGGING: [&str; 5] = [
    "Analyzing your items...",
    "Generating descriptions & tags...",
    "Teaching AI about your collection...",
    "Looking at the details...",
    "Writing alt text...",
];
const PULSE: Duration = Duration::from_millis(600);

// MARK: - The AI's

pub struct AiToast {
    store: Entity<Store>,
    work: Work,
    tagging: bool,
    shown: bool,
    times: u64,
    since: Instant,
    /// When a picture last joined the queue, which it pulses for.
    pulsed: Instant,
    last_total: usize,
    hiding: Task<()>,
    size: Size<Pixels>,
    _watch: Subscription,
}

impl AiToast {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let _watch = cx.subscribe(&store, |this, _, event, cx| match event {
            Event::Tagging(work) => this.heard(work, true, cx),
            Event::Indexing(work) => this.heard(work, false, cx),
            _ => {}
        });
        Self {
            store,
            work: Work {
                done: 0,
                total: 0,
                status: String::new(),
            },
            tagging: true,
            shown: false,
            times: 0,
            since: Instant::now(),
            pulsed: Instant::now(),
            last_total: 0,
            hiding: Task::ready(()),
            size: Size::default(),
            _watch,
        }
    }

    fn show(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown != shown {
            self.shown = shown;
            self.times += 1;
            self.store.update(cx, |store, cx| {
                store.ai_toast = shown;
                cx.notify();
            });
        }
        cx.notify();
    }

    fn heard(&mut self, work: &Work, tagging: bool, cx: &mut Context<Self>) {
        self.hiding = Task::ready(());
        let now = Instant::now();
        if !self.shown {
            self.since = now;
        }
        if !self.shown || work.total > self.last_total {
            self.pulsed = now;
        }
        self.last_total = work.total;
        self.work = work.clone();
        if tagging {
            let doing = TAGGING[work.done % TAGGING.len()];
            self.work.status = if work.done < work.total {
                doing
            } else {
                "Auto-tagging complete"
            }
            .into();
        }
        self.tagging = tagging;
        self.show(true, cx);
        if work.done >= work.total && work.total > 0 {
            self.hiding = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(2500))
                    .await;
                this.update(cx, |this, cx| {
                    this.last_total = 0;
                    this.show(false, cx);
                })
                .ok();
            });
        }
    }
}

/// The colours that flow round the toast.
fn flowing(at: f32) -> Hsla {
    const STOPS: [(f32, u32); 6] = [
        (0., 0xfb923c),
        (0.18, 0xf43f5e),
        (0.36, 0xd946ef),
        (0.54, 0x8b5cf6),
        (0.72, 0x60a5fa),
        (1., 0xfb923c),
    ];
    let at = at.rem_euclid(1.);
    let next = STOPS
        .iter()
        .position(|(stop, _)| *stop > at)
        .unwrap_or(5)
        .max(1);
    let ((from, a), (to, b)) = (STOPS[next - 1], STOPS[next]);
    mix(srgb(a), srgb(b), (at - from) / (to - from))
}

/// A blurred box whose colour runs along it, drawn a slice at a time, as a blur has one colour.
fn halo(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    blur: Pixels,
    opacity: f32,
    flow: f32,
    window: &mut Window,
) {
    if opacity <= 0. {
        return;
    }
    let reach = blur * 3.;
    let scale = window.scale_factor();
    let slice = px((4. * scale).round() / scale);
    let mut x = px((f32::from(bounds.left() - reach) * scale).floor() / scale);
    let all = Bounds {
        origin: Point {
            x,
            y: bounds.top() - reach,
        },
        size: Size {
            width: slice,
            height: bounds.size.height + reach * 2.,
        },
    };
    while x < bounds.right() + reach {
        let along = ((x + slice / 2. - bounds.left()) / bounds.size.width).clamp(0., 1.);
        let color = flowing(along / 2. + flow).opacity(opacity);
        let mask = Bounds {
            origin: Point { x, ..all.origin },
            ..all
        };
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            let glow = BoxShadow {
                color,
                offset: Point::default(),
                blur_radius: blur,
                spread_radius: px(0.),
                inset: false,
            };
            window.paint_drop_shadows(bounds, Corners::all(radius), &[glow]);
        });
        x += slice;
    }
}

impl Render for AiToast {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown {
            return div();
        }
        // The halo never stops.
        window.request_animation_frame();
        let Work {
            done,
            total,
            ref status,
        } = self.work;
        let finished = done >= total && total > 0;
        let part = if total > 0 {
            (done as f32 / total as f32 * 100.).round() / 100.
        } else {
            0.
        };
        let part = ease_to(
            ("ai progress", self.times),
            part,
            Duration::from_millis(300),
            ease_out,
            window,
            cx,
        );
        let color = if self.tagging {
            (PURPLE_400, PURPLE_500)
        } else {
            (BLUE_400, BLUE_500)
        };
        let picture =
            icon(if self.tagging { "sparkles" } else { "brain" }, 14.).text_color(c(color.0));
        let picture = if finished {
            picture.into_any_element()
        } else {
            pulsing(picture, "ai at work").into_any_element()
        };
        let left = total.saturating_sub(done);

        // There and back, each way on its own curve.
        let pulse = self.pulsed.elapsed().as_secs_f32() / PULSE.as_secs_f32();
        let curve = bezier(0.4, 0., 0.4, 1.);
        let out = match pulse {
            ..0.5 => curve(pulse * 2.),
            0.5..1. => 1. - curve(pulse * 2. - 1.),
            _ => 0.,
        };
        let known = self.size.width > px(0.);
        let z = if known { 1. + 0.05 * out } else { 1. };
        let v = move |px: f32| r(px * z);
        let unit = f32::from(window.rem_size()) / 16.;
        let flow = (self.since.elapsed().as_secs_f32() / 2.4).fract();
        let here = cx.entity();
        let card = div()
            .bg(c(GRAY_800))
            .border(v(1.))
            .border_color(c(GRAY_700))
            .rounded(v(8.))
            .drop_xl()
            .px(v(20.))
            .py(v(12.))
            .min_w(v(300.))
            .max_w(v(360.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(v(8.))
                    .mb(v(8.))
                    .child(picture)
                    .child(
                        div()
                            .text_size(v(14.))
                            .line_height(v(20.))
                            .text_color(c(GRAY_200))
                            .child(status.clone()),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(v(6.))
                    .bg(c(GRAY_700))
                    .rounded_full()
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(c(color.1))
                            .w(relative(part)),
                    ),
            )
            .child(
                div()
                    .text_size(v(12.))
                    .line_height(v(16.))
                    .text_color(c(GRAY_500))
                    .mt(v(6.))
                    .child(if finished {
                        format!("{total} items processed")
                    } else {
                        format!("{left} item{} remaining", if left == 1 { "" } else { "s" })
                    }),
            );
        let still = z == 1.;
        let behind = canvas(
            move |bounds, _, cx| {
                if still {
                    here.update(cx, |this, _| this.size = bounds.size);
                }
            },
            move |bounds, _, window, _| {
                let bounds = bounds.dilate(px(5. * unit));
                halo(bounds, px(12. * unit), px(8. * unit), 0.7, flow, window);
                halo(
                    bounds,
                    px(12. * unit),
                    px((8. + 24. * out) * unit),
                    out,
                    flow,
                    window,
                );
            },
        );
        let size = self.size;
        let whole = div()
            .relative()
            .when(known, |whole| whole.w(size.width).h(size.height))
            .child(behind.absolute().top_0().left_0().size_full())
            .child(if known {
                card.absolute()
                    .left(size.width * ((1. - z) / 2.))
                    .top(size.height * ((1. - z) / 2.))
                    .w(size.width * z)
            } else {
                card
            });
        div().child(fade_in_y(("ai toast", self.times), whole))
    }
}

// MARK: - Sync's

struct Brought {
    names: Vec<String>,
    added: usize,
    removed: usize,
    changed: usize,
}

/// "412 added · 3 removed · 7 changed", leaving out what there was none of.
pub fn describe(added: usize, removed: usize, changed: usize) -> String {
    let parts = [(added, "added"), (removed, "removed"), (changed, "changed")];
    let parts = parts.iter().filter(|(count, _)| *count > 0);
    parts
        .map(|(count, what)| format!("{} {what}", grouped(*count as i64)))
        .collect::<Vec<_>>()
        .join(" · ")
}

pub struct SyncToast {
    store: Entity<Store>,
    waiting: Vec<SyncSummary>,
    shown: Option<Brought>,
    times: u64,
    hiding: Task<()>,
    _watch: Vec<Subscription>,
}

impl SyncToast {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let _watch = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |this, _, event, cx| {
                if let Event::Synced(summary) = event {
                    this.heard(summary.clone(), cx);
                }
            }),
        ];
        Self {
            store,
            waiting: vec![],
            shown: None,
            times: 0,
            hiding: Task::ready(()),
            _watch,
        }
    }

    /// Those that finish close together make one toast.
    fn heard(&mut self, summary: SyncSummary, cx: &mut Context<Self>) {
        self.waiting.push(summary);
        if self.waiting.len() > 1 {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            this.update(cx, |this, cx| this.show(cx)).ok();
        })
        .detach();
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let mut all = Brought {
            names: vec![],
            added: 0,
            removed: 0,
            changed: 0,
        };
        for one in self.waiting.drain(..) {
            if !all.names.contains(&one.name) {
                all.names.push(one.name);
            }
            all.added += one.added;
            all.removed += one.removed;
            all.changed += one.changed;
        }
        if all.added + all.removed + all.changed == 0 {
            return;
        }
        if self.shown.is_none() {
            self.times += 1;
        }
        self.shown = Some(all);
        self.hiding = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            this.update(cx, |this, cx| {
                this.shown = None;
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }
}

impl Render for SyncToast {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return div();
        };
        let title = match &shown.names[..] {
            [name] => format!("Synced with {name}"),
            names => format!("Synced with {} {}s", names.len(), muse_core::OTHER),
        };
        let what = describe(shown.added, shown.removed, shown.changed);
        let bottom = if self.store.read(cx).ai_toast {
            116.
        } else {
            24.
        };
        let bottom = ease_to(
            ("sync toast", self.times),
            bottom,
            Duration::from_millis(200),
            ease_in_out,
            window,
            cx,
        );
        let toast = div()
            .bg(c(GRAY_800))
            .border(r(1.))
            .border_color(c(GRAY_700))
            .rounded(r(8.))
            .drop_xl()
            .px(r(16.))
            .py(r(12.))
            .min_w(r(300.))
            .max_w(r(380.))
            .flex()
            .items_start()
            .gap(r(10.))
            .child(icon("check", 15.).mt(r(2.)).text_color(c(GREEN_400)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(r(2.))
                    .min_w_0()
                    .child(line(title).sm().text_color(c(GRAY_200)))
                    .child(div().xs().text_color(c(GRAY_400)).child(what)),
            );
        div()
            .absolute()
            .bottom(r(bottom))
            .w_full()
            .flex()
            .justify_center()
            .child(fade_in_y(("synced", self.times), toast))
    }
}
