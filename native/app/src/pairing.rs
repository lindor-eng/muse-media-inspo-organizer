//! Pairing, on both computers: 1.6.0's `PairingPrompts.tsx`. Over whatever else is open, as someone
//! may be waiting at the other one.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, FontFeatures, Stateful, Subscription, Window, div,
    prelude::*,
};
use muse_core::sync::engine::{Asked, Asking, IncomingPair, OutgoingPair, SyncEngine, SyncState};

use crate::dialogs::backdrop;
use crate::store::Store;
use crate::theme::*;

pub fn is_asked(state: &SyncState) -> bool {
    let asked = state.incoming_pair.as_ref();
    asked.is_some_and(|asked| asked.phase == Asked::Ask)
}

pub struct Pairing {
    store: Entity<Store>,
    _watch: Subscription,
}

/// "482913" as "482 913", easier to read aloud and compare.
fn in_halves(code: &str) -> String {
    let (a, b) = code.split_at_checked(3).unwrap_or((code, ""));
    format!("{a} {b}")
}

fn title(text: String) -> Div {
    div()
        .text_size(r(17.))
        .line_height(r(25.5))
        .semibold()
        .text_color(c(GRAY_100))
        .child(text)
}

fn says(text: String) -> Div {
    div()
        .sm()
        .line_height(r(22.75))
        .text_color(c(GRAY_400))
        .child(text)
}

fn small(text: &'static str) -> Div {
    div().xs().line_height(r(19.5)).child(text)
}

fn shows(code: &str) -> Div {
    div()
        .text_size(r(40.))
        .line_height(r(60.))
        .semibold()
        .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
        .text_color(c(GRAY_50))
        .flex()
        .justify_center()
        .py(r(12.))
        .bg(ca(GRAY_950, 0.5))
        .border(r(1.))
        .border_color(c(GRAY_800))
        .rounded(r(8.))
        .child(spaced(&in_halves(code), 4.8))
}

fn waiting(text: String) -> Div {
    let turning = icon("loader2", 14.).text_color(c(GRAY_400));
    div()
        .sm()
        .flex()
        .items_center()
        .gap(r(8.))
        .text_color(c(GRAY_400))
        .child(spinning(turning, "waiting", 1.))
        .child(text)
}

impl Pairing {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let _watch = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, _watch }
    }

    /// A button that asks something of sync, which can take a moment to answer.
    fn button(
        &self,
        label: &'static str,
        main: bool,
        window: &mut Window,
        cx: &mut App,
        ask: impl Fn(&SyncEngine) + Clone + Send + 'static,
    ) -> Stateful<Div> {
        let muse = self.store.read(cx).muse.clone();
        hot(label, window, cx, |button, t| {
            let button = button.px(r(16.)).py(r(8.)).sm().rounded(r(6.));
            if main {
                button
                    .medium()
                    .text_color(gpui::white())
                    .bg(mix(c(BLUE_600), c(BLUE_500), t))
            } else {
                button
                    .text_color(c(GRAY_200))
                    .bg(mix(c(GRAY_800), c(GRAY_700), t))
                    .border(r(1.))
                    .border_color(c(GRAY_700))
            }
            .child(label)
        })
        .press(move |_, cx| {
            let (muse, ask) = (muse.clone(), ask.clone());
            cx.background_spawn(async move {
                if let Some(sync) = muse.sync() {
                    ask(sync);
                }
            })
            .detach();
        })
    }

    fn asked(&self, asked: &IncomingPair, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let IncomingPair {
            session,
            name,
            code,
            phase,
        } = asked;
        let mut parts = vec![title(format!("{name} wants to sync with this library"))];
        if *phase == Asked::Waiting {
            parts.push(shows(code));
            parts.push(waiting(format!("Waiting for Codes Match on {name}…")));
            return parts.into_iter().map(Div::into_any_element).collect();
        }
        let answer = |allow: bool| {
            let session = session.clone();
            move |sync: &SyncEngine| sync.respond_to_pair(&session, allow)
        };
        let no = self.button("Don't Allow", false, window, cx, answer(false));
        let yes = self.button("Allow", true, window, cx, answer(true));
        parts.extend([
            says(format!("Only allow it if {name} shows the same code.")),
            shows(code),
            small(
                "The two libraries are merged, and changes either Mac makes show up on the other \
                 while both are on this Wi-Fi.",
            )
            .text_color(c(GRAY_400)),
            div().flex().justify_end().gap(r(10.)).child(no).child(yes),
        ]);
        parts.into_iter().map(Div::into_any_element).collect()
    }

    fn asking(&self, asking: &OutgoingPair, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let OutgoingPair {
            name,
            phase,
            code,
            error,
            ..
        } = asking;
        let mut parts = vec![title(match phase {
            Asking::Failed => format!("Couldn't pair with {name}"),
            Asking::Done => format!("Paired with {name}"),
            _ => format!("Pair with {name}"),
        })];
        if let Asking::Confirm | Asking::Waiting = phase {
            parts.extend([
                says(format!(
                    "Check that {name} is showing this code, then click Codes Match here and Allow \
                     there."
                )),
                shows(code.as_deref().unwrap_or_default()),
                small(if cfg!(windows) {
                    "The two libraries are merged: everything on either computer ends up on both."
                } else {
                    "The two libraries are merged: everything on either Mac ends up on both."
                })
                .text_color(ca(AMBER_300, 0.9)),
            ]);
        }
        match phase {
            Asking::Connecting => parts.push(waiting("Connecting…".into())),
            Asking::Confirm => {}
            Asking::Waiting => parts.push(waiting(format!("Waiting for Allow on {name}…"))),
            Asking::Done => parts.push(
                div()
                    .sm()
                    .flex()
                    .items_center()
                    .gap(r(8.))
                    .text_color(c(GREEN_300))
                    .child(icon("check", 15.).text_color(c(GREEN_300)))
                    .child("Syncing now."),
            ),
            Asking::Failed => parts.push(says(
                error.clone().unwrap_or("Something went wrong.".into()),
            )),
        }
        let over = matches!(phase, Asking::Done | Asking::Failed);
        let label = if over { "OK" } else { "Cancel" };
        let no = self.button(label, false, window, cx, SyncEngine::cancel_pair);
        let yes = (*phase == Asking::Confirm)
            .then(|| self.button("Codes Match", true, window, cx, SyncEngine::confirm_pair));
        parts.push(
            div()
                .flex()
                .justify_end()
                .gap(r(10.))
                .child(no)
                .children(yes),
        );
        parts.into_iter().map(Div::into_any_element).collect()
    }
}

impl Render for Pairing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sync = &self.store.read(cx).sync;
        let (asked, asking) = (sync.incoming_pair.clone(), sync.outgoing_pair.clone());
        let parts = match (asked, asking) {
            (Some(asked), _) => self.asked(&asked, window, cx),
            (None, Some(asking)) => self.asking(&asking, window, cx),
            (None, None) => return div().absolute(),
        };
        let sheet = div()
            .w(r(460.))
            .max_w(window.viewport_size().width * 0.92)
            .bg(c(GRAY_900))
            .border(r(1.))
            .border_color(c(GRAY_700))
            .rounded(r(12.))
            .drop_2xl()
            .p(r(28.))
            .flex()
            .flex_col()
            .gap(r(16.))
            .children(parts);
        let gone = None::<fn(&mut Window, &mut App)>;
        div()
            .absolute()
            .child(backdrop("pairing", black(0.55), 90, gone, sheet, window))
    }
}
