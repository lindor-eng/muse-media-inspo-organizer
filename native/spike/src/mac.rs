//! AppKit pieces GPUI doesn't have: taking pictures and links dragged from a browser.
//!
//! GPUI registers its window for file drags only. A transparent view on top registers for the
//! types a browser offers, and never takes the mouse. Finder's drags offer a URL as well, so they
//! land here too and never reach GPUI's own file handler: this view reads every drop.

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
    NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeHTML, NSPasteboardTypePNG,
    NSPasteboardTypeTIFF, NSPasteboardTypeURL, NSView,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSURL};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::PathBuf;

/// What a drag left on the pasteboard.
#[derive(Debug, PartialEq)]
enum Dropped {
    Files(Vec<PathBuf>),
    Web {
        url: Option<String>,
        html: Option<String>,
    },
}

fn read_drop(board: &NSPasteboard) -> Dropped {
    // SAFETY: these are constants AppKit defines.
    let (file, url, html) = unsafe {
        (
            NSPasteboardTypeFileURL,
            NSPasteboardTypeURL,
            NSPasteboardTypeHTML,
        )
    };
    // One item per file. Finder may give a file-reference URL; `path` resolves it.
    let files: Vec<PathBuf> = board
        .pasteboardItems()
        .iter()
        .flat_map(|items| items.iter())
        .filter_map(|item| item.stringForType(file))
        .filter_map(|text| NSURL::URLWithString(&text)?.path())
        .map(|path| path.to_string().into())
        .collect();
    if !files.is_empty() {
        return Dropped::Files(files);
    }
    let text = |kind| board.stringForType(kind).map(|s| s.to_string());
    Dropped::Web {
        url: text(url),
        html: text(html),
    }
}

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
            println!("drag entered");
            NSDragOperation::Copy
        }

        #[unsafe(method(performDragOperation:))]
        fn perform(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let text = match read_drop(&info.draggingPasteboard()) {
                Dropped::Files(paths) => format!("files {paths:?}"),
                Dropped::Web { url, html } => {
                    format!("url {url:?} | html {} chars", html.map_or(0, |s| s.len()))
                }
            };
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
            NSPasteboardTypeFileURL,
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

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSString;

    #[test]
    fn reads_every_dragged_file() {
        let folder = std::env::temp_dir().join(format!("muse drop {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let paths = ["one photo.png", "deux été #2.jpg"].map(|name| folder.join(name));
        for path in &paths {
            std::fs::write(path, "x").unwrap();
        }
        let urls = paths
            .each_ref()
            .map(|p| NSURL::fileURLWithPath(&NSString::from_str(p.to_str().unwrap())));
        // The second goes on as the file-reference URL Finder can use.
        let reference = urls[1].fileReferenceURL().unwrap();
        assert!(
            reference
                .absoluteString()
                .unwrap()
                .to_string()
                .contains("/.file/id=")
        );

        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        let objects = [&*urls[0], &*reference].map(ProtocolObject::from_ref);
        assert!(board.writeObjects(&NSArray::from_slice(&objects)));
        let Dropped::Files(read) = read_drop(&board) else {
            panic!("read as a web drop")
        };
        let real = |p: &PathBuf| p.canonicalize().unwrap();
        assert_eq!(
            read.iter().map(real).collect::<Vec<_>>(),
            paths.iter().map(real).collect::<Vec<_>>()
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn reads_a_browser_picture() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        let url = "https://example.com/a.avif";
        // SAFETY: constants AppKit defines.
        unsafe {
            board.setString_forType(&NSString::from_str(url), NSPasteboardTypeURL);
            board.setString_forType(&NSString::from_str("<img>"), NSPasteboardTypeHTML);
        }
        assert_eq!(
            read_drop(&board),
            Dropped::Web {
                url: Some(url.into()),
                html: Some("<img>".into())
            }
        );
    }
}
