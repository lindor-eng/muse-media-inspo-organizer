//! AppKit pieces GPUI doesn't have: taking pictures and links dragged from a browser, and dragging
//! ours out with a picture under the pointer.
//!
//! GPUI registers its window for file drags only. A transparent view on top registers for the types
//! a browser offers, and never takes the mouse. Finder's drags offer a URL as well, so they land
//! here too and never reach GPUI's own file handler: this view reads every drag, ours included.

use std::path::{Path, PathBuf};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{App, AppContext as _, Bounds, Entity, Pixels, Point, Size, Window, point, px, size};
use muse_core::drag;
use muse_core::extension::Browser;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    AnyThread as _, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSCursor, NSDragOperation, NSDraggingContext,
    NSDraggingDestination, NSDraggingInfo, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSEvent, NSFont, NSImage, NSMenu, NSMenuItem, NSPasteboard, NSPasteboardTypeFileURL,
    NSPasteboardTypeHTML, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
    NSPasteboardTypeURL, NSPasteboardWriting, NSRequestUserAttentionType, NSView, NSWindow,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_core_media::kCMVideoCodecType_VP9;
use objc2_foundation::{
    NSArray, NSBundle, NSCalendar, NSData, NSDate, NSDateComponents, NSDateFormatter, NSLocale,
    NSPoint, NSRange, NSRect, NSRunLoop, NSSize, NSString, NSStringCompareOptions, NSURL,
    NSUserDefaults,
};
use objc2_video_toolbox::VTRegisterSupplementalVideoDecoderIfAvailable;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::{Drag, Dropped, Web};
pub use crate::clip_mac::Clip;
pub use crate::panels_mac::*;
use crate::store::Store;
pub use crate::words_mac::*;

// MARK: - Drags over the window

fn read(board: &NSPasteboard) -> Dropped {
    // SAFETY: these are constants AppKit defines.
    let (file, url, html, plain) = unsafe {
        (
            NSPasteboardTypeFileURL,
            NSPasteboardTypeURL,
            NSPasteboardTypeHTML,
            NSPasteboardTypeString,
        )
    };
    let each = |kind| -> Vec<String> {
        let items = board.pasteboardItems();
        let items = items.iter().flat_map(|items| items.iter());
        items
            .filter_map(|item| item.stringForType(kind))
            .map(|text| text.to_string())
            .collect()
    };
    // One item per file. Finder may give a file-reference URL; `path` resolves it.
    let files: Vec<PathBuf> = each(file)
        .iter()
        .filter_map(|text| NSURL::URLWithString(&NSString::from_str(text))?.path())
        .map(|path| path.to_string().into())
        .collect();
    if !files.is_empty() {
        return Dropped::Files(files);
    }
    let text = |kind| board.stringForType(kind).map(|text| text.to_string());
    let mut addresses = each(url);
    if addresses.is_empty() {
        addresses.extend(text(url));
    }
    Dropped::Web(Web {
        addresses,
        html: text(html),
        text: text(plain),
    })
}

struct Catcher {
    say: UnboundedSender<Drag>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "MuseDropCatcher"]
    #[ivars = Catcher]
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
        fn entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.over(info)
        }

        #[unsafe(method(draggingUpdated:))]
        fn updated(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.over(info)
        }

        #[unsafe(method(draggingExited:))]
        fn exited(&self, _info: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            self.say(Drag::Left);
        }

        #[unsafe(method(performDragOperation:))]
        fn perform(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let what = read(&info.draggingPasteboard());
            self.say(Drag::Dropped { at: self.place(info), what });
            true
        }
    }
);

impl DropCatcher {
    fn say(&self, drag: Drag) {
        self.ivars().say.unbounded_send(drag).ok();
    }

    fn place(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> Point<Pixels> {
        let at = self.convertPoint_fromView(info.draggingLocation(), None);
        point(
            px(at.x as f32),
            px((self.bounds().size.height - at.y) as f32),
        )
    }

    fn over(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
        let types = info.draggingPasteboard().types();
        // SAFETY: these are constants AppKit defines.
        let worth = unsafe {
            [
                NSPasteboardTypeFileURL,
                NSPasteboardTypeURL,
                NSPasteboardTypeHTML,
            ]
        };
        let importable =
            types.is_some_and(|types| worth.iter().any(|kind| types.containsObject(kind)));
        self.say(Drag::Over {
            at: self.place(info),
            importable,
        });
        let offered = info.draggingSourceOperationMask();
        if offered.contains(NSDragOperation::Copy) {
            NSDragOperation::Copy
        } else {
            offered
        }
    }
}

/// GPUI's own view in a window.
pub(crate) fn view(window: &Window) -> Retained<NSView> {
    let handle = HasWindowHandle::window_handle(window).expect("a window handle");
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        unreachable!("macOS windows are AppKit windows")
    };
    // SAFETY: the handle holds a live NSView for as long as the window is borrowed.
    unsafe { Retained::retain(handle.ns_view.cast().as_ptr()) }.expect("a view")
}

/// Hears of every drag over the window.
pub fn catch_drags(window: &Window) -> UnboundedReceiver<Drag> {
    let (say, heard) = unbounded();
    let mtm = MainThreadMarker::new().expect("windows open on the main thread");
    let parent = view(window)
        .window()
        .and_then(|window| window.contentView())
        .expect("a view in a window");
    let this = DropCatcher::alloc(mtm).set_ivars(Catcher { say });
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
            NSPasteboardTypeString,
        ])
    };
    catcher.registerForDraggedTypes(&types);
    parent.addSubview(&catcher);
    heard
}

// MARK: - Drags out of it

struct Source {
    store: gpui::WeakEntity<Store>,
    cx: gpui::AsyncApp,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MuseDragSource"]
    #[ivars = Source]
    struct DragSource;

    unsafe impl NSObjectProtocol for DragSource {}

    unsafe impl NSDraggingSource for DragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn allowed(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Every
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _session: &NSDraggingSession, _at: NSPoint, _operation: NSDragOperation) {
            let Source { store, cx } = self.ivars();
            let store = store.clone();
            // After the drop itself, which needs to know what was being carried.
            cx.spawn(async move |cx| {
                store
                    .update(cx, |store, cx| store.dragged(Drag::Ended, cx))
                    .ok()
            })
            .detach();
        }
    }
);

fn begin(
    files: &[PathBuf],
    picture: &[u8],
    event: &NSEvent,
    view: &NSView,
    source: Source,
) -> Option<()> {
    let mtm = MainThreadMarker::new()?;
    let picture = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(picture))?;
    // Made for a Retina screen, whichever it's on.
    let pixels = picture.representations().iter().next()?;
    let (width, height) = (
        pixels.pixelsWide() as f64 / 2.,
        pixels.pixelsHigh() as f64 / 2.,
    );
    picture.setSize(NSSize::new(width, height));
    let at = view.convertPoint_fromView(event.locationInWindow(), None);
    let frame = NSRect::new(
        NSPoint::new(at.x - width / 2., at.y - height / 2.),
        NSSize::new(width, height),
    );
    let items: Vec<_> = files
        .iter()
        .map(|file| {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
            let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*url);
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), writer);
            // SAFETY: an NSImage is one of the things it takes.
            unsafe { item.setDraggingFrame_contents(frame, Some(&picture)) };
            item
        })
        .collect();
    let source = DragSource::alloc(mtm).set_ivars(source);
    // SAFETY: init is NSObject's designated initializer.
    let source: Retained<DragSource> = unsafe { msg_send![super(source), init] };
    // The session keeps the source until it's over.
    view.beginDraggingSessionWithItems_event_source(
        &NSArray::from_retained_slice(&items),
        event,
        ProtocolObject::from_ref(&*source),
    );
    Some(())
}

/// Turns the drag that's just begun on `first` into one of files, which anything can take.
pub fn drag_out(
    store: &Entity<Store>,
    first: String,
    ids: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let mtm = MainThreadMarker::new().expect("the window's thread");
    let event = NSApplication::sharedApplication(mtm).currentEvent();
    let view = view(window);
    let (images, muse) = store.update(cx, |store, _| {
        store.carrying = Some((first, ids.clone()));
        let images: Vec<_> = ids
            .iter()
            .filter_map(|id| store.any_image(id))
            .map(|image| (**image).clone())
            .collect();
        (images, store.muse.clone())
    });
    window.defer(cx, |window, cx| {
        cx.stop_active_drag(window);
    });
    if crate::driven() {
        return;
    }
    let store = store.downgrade();
    let ready = cx.background_spawn(async move {
        let files = muse.staging().copies(&images)?;
        let shown = images
            .iter()
            .find(|image| std::path::Path::new(&image.original_path).exists());
        Ok::<_, anyhow::Error>((files, shown.map(drag::picture)))
    });
    cx.spawn(async move |cx| {
        let begun = match (ready.await, event) {
            (Ok((files, Some(picture))), Some(event)) if !files.is_empty() => {
                // Letting go before the copies are ready means there's no drag.
                let held = NSEvent::pressedMouseButtons() & 1 == 1;
                held.then(|| {
                    begin(
                        &files,
                        &picture,
                        &event,
                        &view,
                        Source {
                            store: store.clone(),
                            cx: cx.clone(),
                        },
                    )
                })
                .flatten()
            }
            (Err(e), _) => {
                log::warn!("couldn't copy files to drag: {e:#}");
                None
            }
            _ => None,
        };
        if begun.is_none() {
            store
                .update(cx, |store, cx| store.dragged(Drag::Ended, cx))
                .ok();
        }
    })
    .detach();
}

// MARK: - Pop-up menus

thread_local! {
    /// What a script chooses from the next one.
    static CHOSEN: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(feature = "driver")]
pub fn will_choose(n: usize) {
    CHOSEN.set(Some(n));
}

/// The menu a browser's `<select>` opens, over the control with the current choice in its place.
/// `size` is the control's text size.
pub fn choose(
    names: Vec<String>,
    at: usize,
    over: Bounds<Pixels>,
    size: f32,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(usize, &mut App) + 'static,
) {
    if crate::driven() {
        if let Some(n) = CHOSEN.take() {
            then(n, cx);
        }
        return;
    }
    let view = view(window);
    let size = size * f32::from(window.rem_size()) / 16.;
    let cx = cx.to_async();
    // From the run loop itself: the menu runs one of its own until it closes, and the window has to
    // go on being drawn meanwhile.
    let show = std::cell::RefCell::new(Some(move || {
        let mtm = MainThreadMarker::new().expect("the window's thread");
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        // SAFETY: any font will do.
        unsafe { menu.setFont(Some(&NSFont::menuFontOfSize(f64::from(size)))) };
        menu.setMinimumWidth(f64::from(f32::from(over.size.width)));
        for (n, name) in names.iter().enumerate() {
            let item = NSMenuItem::new(mtm);
            item.setTitle(&NSString::from_str(name));
            item.setTag(n as isize);
            item.setState(if n == at { 1 } else { 0 });
            menu.addItem(&item);
        }
        let height = view.bounds().size.height;
        let place = NSPoint::new(
            f64::from(f32::from(over.left())),
            height - f64::from(f32::from(over.top())),
        );
        let current = menu.itemAtIndex(at as isize);
        if menu.popUpMenuPositioningItem_atLocation_inView(current.as_deref(), place, Some(&view))
            && let Some(item) = menu.highlightedItem()
        {
            let n = item.tag() as usize;
            if n != at {
                cx.update(|cx| then(n, cx));
            }
        }
    }));
    let block = block2::RcBlock::new(move || {
        if let Some(show) = show.borrow_mut().take() {
            show();
        }
    });
    // SAFETY: the block runs once, on this thread, which is the one it was made on.
    unsafe { NSRunLoop::currentRunLoop().performBlock(&block) };
}

// MARK: - Odds and ends

/// The language 1.6.0 came up in, of those Chromium speaks, whose dates and times it then used. The
/// computer's region has no say: in Canada that's American English.
fn language() -> Retained<NSLocale> {
    const SPOKEN: &str = "af am ar bg bn ca cs da de el en_GB en es_419 es et fa fi fil fr gu he hi \
        hr hu id it ja kn ko lt lv ml mr ms nb nl pl pt_BR pt_PT ro ru sk sl sr sv sw ta te th tr uk \
        ur vi zh_CN zh_TW";
    let spoken: Vec<_> = SPOKEN.split_whitespace().map(NSString::from_str).collect();
    let best = NSBundle::preferredLocalizationsFromArray(&NSArray::from_retained_slice(&spoken));
    let best = best.firstObject().map(|best| best.to_string());
    let best = best.filter(|best| best != "en").unwrap_or("en_US".into());
    NSLocale::localeWithLocaleIdentifier(&NSString::from_str(&best))
}

/// "12/30/2026", as that language has it, from how the library saves a time. 1.6.0 took those
/// for local times, so it's the day as written.
pub fn short_date(saved: &str) -> String {
    let mut parts = saved
        .get(..10)
        .unwrap_or_default()
        .split('-')
        .map(|part| part.parse::<isize>().ok());
    let (Some(Some(year)), Some(Some(month)), Some(Some(day))) =
        (parts.next(), parts.next(), parts.next())
    else {
        return "Invalid Date".into();
    };
    let wanted = NSDateComponents::new();
    wanted.setYear(year);
    wanted.setMonth(month);
    wanted.setDay(day);
    let Some(date) = NSCalendar::currentCalendar().dateFromComponents(&wanted) else {
        return "Invalid Date".into();
    };
    let format = NSDateFormatter::new();
    format.setLocale(Some(&language()));
    format.setLocalizedDateFormatFromTemplate(&NSString::from_str("yMd"));
    format.stringFromDate(&date).to_string()
}

/// `parts` of a time in milliseconds since 1970, put as that language has them.
fn written(at: i64, parts: &str) -> String {
    let format = NSDateFormatter::new();
    format.setLocale(Some(&language()));
    format.setLocalizedDateFormatFromTemplate(&NSString::from_str(parts));
    // Chromium has an ordinary space before AM and PM.
    let text = format.stringFromDate(&date(at)).to_string();
    text.replace('\u{202f}', " ")
}

fn date(at: i64) -> Retained<NSDate> {
    NSDate::dateWithTimeIntervalSince1970(at as f64 / 1000.)
}

pub fn day(at: i64) -> super::Day {
    let calendar = NSCalendar::currentCalendar();
    let days_ago = |days: f64| NSDate::dateWithTimeIntervalSinceNow(-days * 24. * 60. * 60.);
    if calendar.isDate_inSameDayAsDate(&date(at), &days_ago(0.)) {
        super::Day::Today
    } else if calendar.isDate_inSameDayAsDate(&date(at), &days_ago(1.)) {
        super::Day::Yesterday
    } else {
        super::Day::Other(written(at, "MMMd"))
    }
}

/// "5:05 PM".
pub fn time(at: i64) -> String {
    written(at, "jmm")
}

/// How that language sorts them.
pub fn in_order(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (NSString::from_str(a), NSString::from_str(b));
    let whole = NSRange::new(0, a.length());
    let how = NSStringCompareOptions::empty();
    // SAFETY: the range is all of `a`, and a locale is what's wanted for a locale.
    let order = unsafe { a.compare_options_range_locale(&b, how, whole, Some(&language())) };
    order.into()
}

/// Bounces the Dock icon until someone comes to Muse, if they aren't already there.
pub fn ask_for_attention() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm)
            .requestUserAttention(NSRequestUserAttentionType::CriticalRequest);
    }
}

/// Before anything is drawn: letters as thin as 1.6.0's, which asked for them without the
/// thickening macOS adds to light text. GPUI only asks this one setting of the app's.
pub fn prepare() {
    let settings = NSUserDefaults::standardUserDefaults();
    settings.setInteger_forKey(0, &NSString::from_str("AppleFontSmoothing"));
    // The Mac can play these, but only does if asked.
    // SAFETY: it takes a number and gives nothing back.
    unsafe { VTRegisterSupplementalVideoDecoderIfAvailable(kCMVideoCodecType_VP9) };
}

/// What the app this is running from is called, whatever its file has been renamed to.
pub fn app_name() -> Option<String> {
    let name = NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&NSString::from_str("CFBundleName"))?
        .downcast::<NSString>()
        .ok()?
        .to_string();
    // It becomes the name of a folder.
    Some(name).filter(|name| !name.is_empty() && !name.contains(['/', '.']))
}

/// The contents of a window `outside` big, in the middle of the screen.
pub fn place(outside: Size<Pixels>, cx: &App) -> Bounds<Pixels> {
    Bounds::centered(None, within(outside), cx)
}

/// How big a window's contents are when the whole window is `outside`.
pub fn within(outside: Size<Pixels>) -> Size<Pixels> {
    let mtm = MainThreadMarker::new().expect("the main thread");
    let frame = NSRect::new(
        NSPoint::ZERO,
        NSSize::new(
            f32::from(outside.width).into(),
            f32::from(outside.height).into(),
        ),
    );
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    let inside = NSWindow::contentRectForFrameRect_styleMask(frame, style, mtm).size;
    size(px(inside.width as f32), px(inside.height as f32))
}

/// What opens web pages, by the name its icon has in the Finder.
pub fn default_browser() -> Option<Browser> {
    let page = NSURL::URLWithString(&NSString::from_str("https://example.com"))?;
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&page)?;
    let path = PathBuf::from(app.path()?.to_string());
    Some(Browser {
        name: path.file_stem()?.to_string_lossy().into_owned(),
        path,
    })
}

/// Where the app of that name is, if it's installed.
pub fn find_browser(name: &str) -> Option<PathBuf> {
    let home = std::env::home_dir().map(|home| home.join("Applications"));
    [Some("/Applications".into()), home]
        .into_iter()
        .flatten()
        .map(|folder: PathBuf| folder.join(format!("{name}.app")))
        .find(|path| path.exists())
}

/// Has `app` open an address, whichever browser is the usual one.
pub fn open_with(app: &Path, address: &str) -> std::io::Result<()> {
    let status = std::process::Command::new("open")
        .arg("-a")
        .arg(app)
        .arg(address)
        .status()?;
    if status.success() {
        return Ok(());
    }
    Err(std::io::Error::other(format!("open: {status}")))
}

pub fn show_about() {
    let mtm = MainThreadMarker::new().expect("menus are on the main thread");
    NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanel(None);
}

pub fn bring_all_to_front() {
    let mtm = MainThreadMarker::new().expect("menus are on the main thread");
    NSApplication::sharedApplication(mtm).arrangeInFront(None);
}

/// Until it next moves.
pub fn hide_mouse() {
    NSCursor::setHiddenUntilMouseMoves(true);
}

#[cfg(test)]
mod tests {
    use super::*;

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
            .map(|path| NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap())));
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
        let Dropped::Files(read) = read(&board) else {
            panic!("read as a web drop")
        };
        let real = |path: &PathBuf| path.canonicalize().unwrap();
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
        let Dropped::Web(web) = read(&board) else {
            panic!("read as files")
        };
        assert_eq!(
            (web.addresses, web.html.as_deref()),
            (vec![url.to_string()], Some("<img>"))
        );
    }
}
