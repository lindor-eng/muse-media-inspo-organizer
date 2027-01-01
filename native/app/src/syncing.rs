//! The double arrows by the username while syncing: 1.6.0's `SyncIndicator.tsx`.

use std::time::Duration;

use gpui::{
    AnyElement, Bounds, Context, Div, Entity, Pixels, Subscription, Task, Window, canvas, deferred,
    div, point, prelude::*, px, relative,
};
use muse_core::sync::engine::{PeerState, Status};

use crate::parts::grouped;
use crate::store::{Section, Store};
use crate::tabbing::*;
use crate::theme::*;

pub struct SyncIndicator {
    store: Entity<Store>,
    open: bool,
    closing: Task<()>,
    was_active: bool,
    /// Stays a moment after the last item lands, so quick syncs in a row don't make it blink.
    lingering: bool,
    letting_go: Task<()>,
    at: Bounds<Pixels>,
    _watch: Subscription,
}

fn small(text: impl IntoElement) -> Div {
    div().text_size(r(11.)).line_height(r(16.5)).child(text)
}

pub fn dot(tone: (u32, u32), text: impl IntoElement) -> Div {
    div()
        .xs()
        .flex()
        .items_center()
        .gap(r(6.))
        .text_color(c(tone.0))
        .child(div().size(r(7.)).rounded_full().flex_none().bg(c(tone.1)))
        .child(div().min_w_0().child(text))
}

pub const GOOD: (u32, u32) = (GREEN_300, GREEN_500);
pub const WARN: (u32, u32) = (AMBER_300, AMBER_400);
pub const OFF: (u32, u32) = (GRAY_400, GRAY_600);

fn peer_line(peer: &PeerState, window: &mut Window, cx: &mut gpui::App) -> Div {
    if peer.status == Status::Syncing
        && let Some(files) = peer.progress
        && files.total > 0
    {
        let (done, total) = (files.done as i64, files.total as i64);
        let left = total - done;
        let part = (done as f32 / total as f32 * 100.).round() / 100.;
        let id = gpui::SharedString::from(format!("progress {}", peer.device_id));
        let part = ease_to(
            id,
            part,
            Duration::from_millis(300),
            ease_in_out,
            window,
            cx,
        );
        return div()
            .flex()
            .flex_col()
            .gap(r(6.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(r(12.))
                    .child(
                        line(format!("From {}", peer.name))
                            .sm()
                            .medium()
                            .text_color(c(GRAY_100)),
                    )
                    .child(
                        div()
                            .xs()
                            .flex_none()
                            .text_color(c(BLUE_300))
                            .child(format!(
                                "{} {} left",
                                grouped(left),
                                if left == 1 { "file" } else { "files" }
                            )),
                    ),
            )
            .child(
                div()
                    .h(r(4.))
                    .rounded(r(4.))
                    .bg(c(GRAY_800))
                    .overflow_hidden()
                    .child(
                        div()
                            .h(r(4.))
                            .rounded_l(r(4.))
                            .bg(c(BLUE_500))
                            .w(relative(part)),
                    ),
            )
            .child(
                small(format!("{} of {} received", grouped(done), grouped(total)))
                    .text_color(c(GRAY_500)),
            );
    }
    let doing = |text: &'static str| div().xs().text_color(c(BLUE_300)).child(text);
    let status = if peer.status == Status::Syncing {
        doing("Receiving changes…")
    } else if peer.sending {
        doing("Sending…")
    } else if peer.status == Status::Error {
        dot(WARN, peer.error.clone().unwrap_or("Couldn't sync".into()))
    } else if peer.online {
        dot(GOOD, "Up to date")
    } else {
        dot(OFF, "Not on this network")
    };
    let sending = peer.sending && peer.status != Status::Syncing;
    let name = if sending {
        format!("To {}", peer.name)
    } else {
        peer.name.clone()
    };
    div()
        .flex()
        .items_baseline()
        .justify_between()
        .gap(r(12.))
        .child(line(name).sm().text_color(c(GRAY_200)))
        .child(
            div()
                .flex_none()
                .max_w(relative(0.6))
                .text_right()
                .child(status),
        )
}

impl SyncIndicator {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let _watch = cx.observe(&store, |this, _, cx| this.look(cx));
        let mut this = Self {
            store,
            open: false,
            closing: Task::ready(()),
            was_active: false,
            lingering: false,
            letting_go: Task::ready(()),
            at: Bounds::default(),
            _watch,
        };
        this.look(cx);
        this
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let peers = &self.store.read(cx).sync.peers;
        let active = peers
            .iter()
            .any(|peer| peer.status == Status::Syncing || peer.sending);
        if active {
            self.lingering = true;
            self.letting_go = Task::ready(());
        } else if self.was_active {
            self.letting_go = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                this.update(cx, |this, cx| {
                    this.lingering = false;
                    cx.notify();
                })
                .ok();
            });
        }
        self.was_active = active;
        cx.notify();
    }

    /// Moving from the arrows to the card doesn't close it in between.
    fn hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.closing = Task::ready(());
            self.open = true;
            cx.notify();
        } else {
            self.closing = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                this.update(cx, |this, cx| {
                    this.open = false;
                    cx.notify();
                })
                .ok();
            });
        }
    }

    fn settings(&mut self, cx: &mut Context<Self>) {
        self.store
            .update(cx, |store, cx| store.open_settings(Some(Section::Sync), cx));
    }

    fn card(&self, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let peers = self.store.read(cx).sync.peers.clone();
        let shown = peers
            .iter()
            .filter(|peer| peer.status != Status::Idle || peer.sending || peer.online);
        let lines: Vec<_> = shown
            .enumerate()
            .map(|(n, peer)| {
                let line = peer_line(peer, window, cx);
                line.when(n > 0, |line| {
                    line.pt(r(12.)).border_t(r(1.)).border_color(c(GRAY_800))
                })
            })
            .collect();
        let unit = f32::from(window.rem_size()) / 16.;
        let left = (self.at.center().x - px(150. * unit)).max(px(12. * unit));
        let link = hot("sync settings", window, cx, |link, _| {
            link.hover(|link| link.text_color(c(BLUE_300)))
                .text_color(c(BLUE_400))
                .child(small("Sync settings"))
        })
        .button()
        .on_click(cx.listener(|this, _, _, cx| this.settings(cx)));
        let card = div()
            .id("syncing")
            .occlude()
            .on_hover(cx.listener(|this, hovered, _, cx| this.hovered(*hovered, cx)))
            .w(r(300.))
            .rounded(r(8.))
            .border(r(1.))
            .border_color(c(GRAY_700))
            .bg(ca(GRAY_900, 0.95))
            .drop_xl()
            .px(r(16.))
            .py(r(14.))
            .flex()
            .flex_col()
            .gap(r(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(r(10.))
                            .line_height(r(15.))
                            .semibold()
                            .text_color(c(GRAY_500))
                            .child(spaced(if busy { "SYNCING" } else { "SYNC" }, 0.5)),
                    )
                    .child(link),
            )
            .child(div().flex().flex_col().gap(r(12.)).children(lines))
            .when(busy, |card| {
                let note = "Keep using Muse. New items appear as they arrive.";
                card.child(small(note).line_height(r(17.875)).text_color(c(GRAY_500)))
            });
        deferred(
            gpui::anchored()
                .position(point(left, self.at.bottom() + px(8. * unit)))
                .child(
                    div()
                        .part(part::SIDEBAR)
                        .child(div().part(-1).child(fade_in_y("sync card", card))),
                ),
        )
        .with_priority(99)
        .into_any_element()
    }
}

impl Render for SyncIndicator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sync = &self.store.read(cx).sync;
        let failing = sync.peers.iter().any(|peer| peer.status == Status::Error);
        let busy = self.lingering;
        if !sync.enabled || !(busy || failing) {
            self.open = false;
            return div();
        }
        let color = c(if busy { BLUE_400 } else { AMBER_400 });
        let arrows = icon("refresh_cw", 14.).text_color(color);
        let arrows = if busy {
            spinning(arrows, "syncing", 1.1).into_any_element()
        } else {
            arrows.into_any_element()
        };
        let here = cx.entity();
        let card = self.open.then(|| self.card(busy, window, cx));
        div()
            .part(-1)
            .child(
                div()
                    .id("sync")
                    .relative()
                    .p(r(2.))
                    .m(r(-2.))
                    .mr(r(10.))
                    .child(arrows)
                    .child(
                        canvas(
                            move |bounds, _, cx| here.update(cx, |this, _| this.at = bounds),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .on_hover(cx.listener(|this, hovered, _, cx| this.hovered(*hovered, cx)))
                    .button()
                    .on_click(cx.listener(|this, _, _, cx| this.settings(cx))),
            )
            .children(card)
    }
}
