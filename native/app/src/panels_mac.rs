//! The open and save panels, which GPUI's own have no titles or kinds of file for.

use std::cell::Cell;
use std::path::PathBuf;

use block2::RcBlock;
use futures::channel::oneshot;
use gpui::App;
use objc2::rc::Retained;
use objc2::{ClassType as _, msg_send};
use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel, NSSavePanel};
use objc2_foundation::{NSArray, NSString, NSURL};
use objc2_uniform_type_identifiers::UTType;

fn only(panel: &NSSavePanel, endings: &[&str]) {
    let kinds: Vec<_> = endings
        .iter()
        .filter_map(|ending| UTType::typeWithFilenameExtension(&NSString::from_str(ending)))
        .collect();
    panel.setAllowedContentTypes(&NSArray::from_retained_slice(&kinds));
}

/// Shows a panel, and says what was chosen, which is nothing if it was closed.
fn ask<T: 'static>(
    panel: Retained<NSSavePanel>,
    chosen: impl Fn() -> T + 'static,
) -> oneshot::Receiver<T> {
    let (say, heard) = oneshot::channel();
    let say = Cell::new(Some(say));
    let done = RcBlock::new(move |answer: NSModalResponse| {
        if answer == NSModalResponseOK
            && let Some(say) = say.take()
        {
            say.send(chosen()).ok();
        }
        // Whoever's waiting hears there'll be nothing.
        say.take();
    });
    panel.beginWithCompletionHandler(&done);
    heard
}

fn path(url: Option<Retained<NSURL>>) -> Option<PathBuf> {
    Some(url?.path()?.to_string().into())
}

/// One of nobody, for when macOS makes no panel.
fn nothing<T>() -> oneshot::Receiver<T> {
    oneshot::channel().1
}

fn open(folders: bool, title: Option<&str>, endings: &[&str]) -> oneshot::Receiver<Vec<PathBuf>> {
    // SAFETY: only the window's thread has an `App`, and it can be nothing, whatever AppKit says.
    let panel: Option<Retained<NSOpenPanel>> =
        unsafe { msg_send![NSOpenPanel::class(), openPanel] };
    let Some(panel) = panel else {
        return nothing();
    };
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(folders);
    panel.setAllowsMultipleSelection(folders);
    panel.setCanCreateDirectories(false);
    panel.setTitle(title.map(NSString::from_str).as_deref());
    only(&panel, endings);
    let same = panel.clone();
    ask(Retained::into_super(panel), move || {
        let urls = same.URLs();
        urls.iter().filter_map(|url| path(Some(url))).collect()
    })
}

/// Files, folders and zips to import.
pub fn ask_for_files(_: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    let endings = [
        "jpg", "jpeg", "png", "gif", "webp", "svg", "tiff", "tif", "bmp", "mp4", "mov", "m4v",
        "zip",
    ];
    open(true, None, &endings)
}

pub fn ask_for_library(_: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    open(false, Some("Import Muse Library"), &["muse"])
}

pub fn ask_where_to_export(name: &str, _: &App) -> oneshot::Receiver<PathBuf> {
    // SAFETY: as above.
    let panel: Option<Retained<NSSavePanel>> =
        unsafe { msg_send![NSSavePanel::class(), savePanel] };
    let Some(panel) = panel else {
        return nothing();
    };
    panel.setTitle(Some(&NSString::from_str("Export Muse Library")));
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setCanSelectHiddenExtension(true);
    only(&panel, &["muse"]);
    let same = panel.clone();
    ask(panel, move || path(same.URL()).unwrap_or_default())
}
