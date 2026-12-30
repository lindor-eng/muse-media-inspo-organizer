//! AppKit pieces GPUI doesn't have: taking pictures and links dragged from a browser.
//!
//! GPUI registers its window for file drags only. A transparent view on top registers for the
//! types a browser offers; it never takes the mouse, and file drags still reach the window.

use crate::grid::Grid;
use futures::{StreamExt as _, channel::mpsc};
use gpui::{Context, WeakEntity, Window};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSDragOperation, NSDraggingDestination, NSDraggingInfo,
    NSPasteboardTypeHTML, NSPasteboardTypePNG, NSPasteboardTypeTIFF, NSPasteboardTypeURL, NSView,
};
use objc2_foundation::{NSArray, NSPoint, NSRect};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub struct CatcherState {
    drops: mpsc::UnboundedSender<String>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "MuseDropCatcher"]
    #[ivars = CatcherState]
    struct DropCatcher;

    impl DropCatcher {
        /// Clicks and scrolls go to GPUI's view beneath.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }

    unsafe impl NSObjectProtocol for DropCatcher {}

    unsafe impl NSDraggingDestination for DropCatcher {
        #[unsafe(method(draggingEntered:))]
        fn entered(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            println!("browser drag entered");
            NSDragOperation::Copy
        }

        #[unsafe(method(performDragOperation:))]
        fn perform(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let board = info.draggingPasteboard();
            let types: Vec<String> = board
                .types()
                .map(|t| t.iter().map(|t| t.to_string()).collect())
                .unwrap_or_default();
            // SAFETY: these are constants AppKit defines.
            let (url, html) = unsafe {
                (board.stringForType(NSPasteboardTypeURL), board.stringForType(NSPasteboardTypeHTML))
            };
            let text = format!(
                "url {:?} | html {} chars | types {types:?}",
                url.map(|s| s.to_string()),
                html.map_or(0, |s| s.length()),
            );
            self.ivars().drops.unbounded_send(text).is_ok()
        }
    }
);

/// The content view of a GPUI window.
pub fn content_view(window: &Window) -> Retained<NSView> {
    let handle = HasWindowHandle::window_handle(window).expect("a window handle");
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        unreachable!("macOS windows are AppKit windows")
    };
    // SAFETY: the handle holds a live NSView for as long as the window is borrowed.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    view.window()
        .and_then(|w| w.contentView())
        .expect("a view in a window")
}

pub fn accept_browser_drops(window: &Window, grid: WeakEntity<Grid>, cx: &mut Context<Grid>) {
    let mtm = MainThreadMarker::new().expect("windows open on the main thread");
    let parent = content_view(window);
    let (drops, mut received) = mpsc::unbounded();
    let this = DropCatcher::alloc(mtm).set_ivars(CatcherState { drops });
    let frame: NSRect = parent.bounds();
    // SAFETY: initWithFrame: is NSView's designated initializer.
    let catcher: Retained<DropCatcher> = unsafe { msg_send![super(this), initWithFrame: frame] };
    catcher.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    // SAFETY: constants AppKit defines.
    let types = unsafe {
        NSArray::from_slice(&[
            NSPasteboardTypeURL,
            NSPasteboardTypeHTML,
            NSPasteboardTypePNG,
            NSPasteboardTypeTIFF,
        ])
    };
    catcher.registerForDraggedTypes(&types);
    parent.addSubview(&catcher);

    cx.spawn(async move |_, cx| {
        while let Some(text) = received.next().await {
            grid.update(cx, |grid, cx| grid.dropped(text, cx)).ok();
        }
    })
    .detach();
}
