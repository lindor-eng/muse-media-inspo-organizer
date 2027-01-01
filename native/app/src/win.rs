//! Win32 pieces GPUI doesn't have: drops from a browser, dragging files out, and pop-up menus.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::os::windows::ffi::OsStringExt as _;
use std::path::PathBuf;

use anyhow::Context as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{App, AppContext as _, Bounds, Entity, Pixels, Point, Window, point, px};
use muse_core::drag;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, POINTL, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, ClientToScreen, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, HBITMAP, ScreenToClient,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, DVASPECT_CONTENT, FORMATETC,
    IDataObject, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget,
    IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, CLSID_DragDropHelper, DragQueryFileW, HDROP, IDragSourceHelper,
    IDropTargetHelper, SHCreateShellItemArrayFromIDLists, SHDRAGIMAGE, SHDoDragDrop,
    SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetSystemMetrics, KillTimer, MF_CHECKED, MF_STRING,
    SM_CYMENU, SetForegroundWindow, SetTimer, TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenuEx,
};
use windows::core::{HSTRING, PCWSTR, Ref, Result, implement, w};

use super::{Drag, Dropped, Web};
pub use crate::clip_win::Clip;
pub use crate::odds_win::*;
use crate::store::Store;
pub use crate::words_win::*;

pub(crate) fn hwnd(window: &Window) -> HWND {
    let handle = HasWindowHandle::window_handle(window).expect("a window handle");
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        unreachable!("Windows windows are Win32 windows")
    };
    HWND(handle.hwnd.get() as *mut c_void)
}

/// Pixels to a point.
fn scale(window: HWND) -> f32 {
    // SAFETY: only reads; 0 if the window has gone.
    (unsafe { GetDpiForWindow(window) }.max(96)) as f32 / 96.
}

thread_local! {
    static JOBS: RefCell<VecDeque<Box<dyn FnOnce()>>> = const { RefCell::new(VecDeque::new()) };
}

/// Does `job` from the message loop itself. Menus, messages and drags run a loop of their own until
/// they're over, which would hold up everything else in the window if one began in the middle of it.
pub(crate) fn outside(job: impl FnOnce() + 'static) {
    unsafe extern "system" fn run(_: HWND, _: u32, timer: usize, _: u32) {
        // SAFETY: the timer that called this.
        unsafe { KillTimer(None, timer).ok() };
        let job = JOBS.with_borrow_mut(VecDeque::pop_front);
        if let Some(job) = job {
            job();
        }
    }
    JOBS.with_borrow_mut(|jobs| jobs.push_back(Box::new(job)));
    // SAFETY: a timer on this thread, whose callback stops it.
    unsafe { SetTimer(None, 0, 0, Some(run)) };
}

// MARK: - Drags over the window

fn format(kind: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: kind,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn named_format(name: PCWSTR) -> FORMATETC {
    // SAFETY: a null-terminated name.
    format(unsafe { RegisterClipboardFormatW(name) } as u16)
}

/// Runs `read` on one of the formats a drag carries, if it carries it.
fn with_format<T>(
    data: &IDataObject,
    format: &FORMATETC,
    read: impl FnOnce(&STGMEDIUM) -> T,
) -> Option<T> {
    // SAFETY: only global memory was asked for; it is released after the read.
    unsafe {
        let mut medium = data.GetData(format).ok()?;
        let value = (medium.tymed == TYMED_HGLOBAL.0 as u32).then(|| read(&medium));
        ReleaseStgMedium(&mut medium);
        value
    }
}

fn bytes(data: &IDataObject, format: &FORMATETC) -> Option<Vec<u8>> {
    with_format(data, format, |medium| {
        // SAFETY: the block is locked, and GlobalSize is how much of it there is.
        unsafe {
            let block = medium.u.hGlobal;
            let start = GlobalLock(block).cast::<u8>();
            if start.is_null() {
                return vec![];
            }
            let copy = std::slice::from_raw_parts(start, GlobalSize(block)).to_vec();
            GlobalUnlock(block).ok();
            copy
        }
    })
}

/// Text in UTF-16, up to its terminator.
fn wide_text(data: &IDataObject, format: &FORMATETC) -> Option<String> {
    let units: Vec<u16> = bytes(data, format)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .take_while(|unit| *unit != 0)
        .collect();
    (!units.is_empty()).then(|| String::from_utf16_lossy(&units))
}

/// The dragged part of Windows' "HTML Format": a header giving byte offsets, then the page.
fn html_fragment(text: &[u8]) -> Option<String> {
    let header = String::from_utf8_lossy(&text[..text.len().min(512)]);
    let offset = |name: &str| -> Option<usize> {
        let rest = &header[header.find(name)? + name.len()..];
        let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
        digits.parse().ok()
    };
    let fragment = text.get(offset("StartFragment:")?..offset("EndFragment:")?)?;
    Some(String::from_utf8_lossy(fragment).into_owned())
}

fn read(data: &IDataObject) -> Dropped {
    let files = with_format(data, &format(CF_HDROP.0), |medium| {
        // SAFETY: CF_HDROP's memory is an HDROP.
        unsafe {
            let drop = HDROP(medium.u.hGlobal.0);
            (0..DragQueryFileW(drop, u32::MAX, None))
                .map(|ix| {
                    let mut name = vec![0; DragQueryFileW(drop, ix, None) as usize + 1];
                    let length = DragQueryFileW(drop, ix, Some(&mut name)) as usize;
                    PathBuf::from(std::ffi::OsString::from_wide(&name[..length]))
                })
                .collect::<Vec<_>>()
        }
    });
    if let Some(files) = files.filter(|files| !files.is_empty()) {
        return Dropped::Files(files);
    }
    let address = wide_text(data, &named_format(w!("UniformResourceLocatorW"))).or_else(|| {
        // Firefox: the address, a line break, then the title.
        let both = wide_text(data, &named_format(w!("text/x-moz-url")))?;
        both.lines().next().map(str::to_owned)
    });
    Dropped::Web(Web {
        addresses: address.into_iter().collect(),
        html: bytes(data, &named_format(w!("HTML Format"))).and_then(|text| html_fragment(&text)),
        text: wide_text(data, &format(CF_UNICODETEXT)),
    })
}

const CF_UNICODETEXT: u16 = 13;

#[implement(IDropTarget)]
struct DropTarget {
    window: HWND,
    say: UnboundedSender<Drag>,
    importable: Cell<bool>,
    /// Draws what's being dragged while it's over the window.
    helper: Option<IDropTargetHelper>,
}

impl DropTarget {
    fn new(window: HWND, say: UnboundedSender<Drag>) -> Self {
        Self {
            window,
            say,
            importable: false.into(),
            // SAFETY: OLE is running on this thread, or there would be no drags.
            helper: unsafe {
                CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok()
            },
        }
    }

    fn say(&self, drag: Drag) {
        self.say.unbounded_send(drag).ok();
    }

    fn place(&self, at: &POINTL) -> Point<Pixels> {
        let mut at = POINT { x: at.x, y: at.y };
        // SAFETY: a place for the answer.
        unsafe { ScreenToClient(self.window, &mut at).ok().ok() };
        let scale = scale(self.window);
        point(px(at.x as f32 / scale), px(at.y as f32 / scale))
    }

    fn over(&self, at: &POINTL) {
        self.say(Drag::Over {
            at: self.place(at),
            importable: self.importable.get(),
        });
    }
}

/// Copy if the source allows it. Some browsers allow only a link.
fn effect(allowed: DROPEFFECT) -> DROPEFFECT {
    [DROPEFFECT_COPY, DROPEFFECT_LINK]
        .into_iter()
        .find(|effect| allowed.contains(*effect))
        .unwrap_or(DROPEFFECT_NONE)
}

// SAFETY, for everything below: OLE passes a valid pointer to what the source allows, and reads the
// answer from it. The helper is given what OLE gave.
impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        allowed: *mut DROPEFFECT,
    ) -> Result<()> {
        let data = data.ok()?;
        self.importable.set(
            [
                format(CF_HDROP.0),
                named_format(w!("UniformResourceLocatorW")),
                named_format(w!("text/x-moz-url")),
                named_format(w!("HTML Format")),
            ]
            .iter()
            .any(|format| unsafe { data.QueryGetData(format) }.is_ok()),
        );
        unsafe {
            *allowed = effect(*allowed);
            if let Some(helper) = &self.helper {
                let at = POINT { x: at.x, y: at.y };
                helper.DragEnter(self.window, data, &at, *allowed).ok();
            }
        }
        self.over(at);
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        allowed: *mut DROPEFFECT,
    ) -> Result<()> {
        unsafe {
            *allowed = effect(*allowed);
            if let Some(helper) = &self.helper {
                helper.DragOver(&POINT { x: at.x, y: at.y }, *allowed).ok();
            }
        }
        self.over(at);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(helper) = &self.helper {
            unsafe { helper.DragLeave().ok() };
        }
        self.say(Drag::Left);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        allowed: *mut DROPEFFECT,
    ) -> Result<()> {
        let data = data.ok()?;
        unsafe {
            *allowed = effect(*allowed);
            if let Some(helper) = &self.helper {
                let at = POINT { x: at.x, y: at.y };
                helper.Drop(data, &at, *allowed).ok();
            }
        }
        self.say(Drag::Dropped {
            at: self.place(at),
            what: read(data),
        });
        Ok(())
    }
}

/// Hears of every drag over the window. It can have one drop target, and GPUI's reads files only.
pub fn catch_drags(window: &Window) -> UnboundedReceiver<Drag> {
    let window = hwnd(window);
    opened(window);
    let (say, heard) = unbounded();
    let target: IDropTarget = DropTarget::new(window, say).into();
    // SAFETY: a live window on its own thread. GPUI revokes the target when the window closes.
    let took = unsafe {
        RevokeDragDrop(window).ok();
        RegisterDragDrop(window, &target)
    };
    if let Err(e) = took {
        log::error!("nothing can be dropped on the window: {e}");
    }
    heard
}

// MARK: - Drags out of it

/// What Explorer would put on a drag of `paths`.
fn files_data(paths: &[PathBuf]) -> Result<IDataObject> {
    let mut items: Vec<*const ITEMIDLIST> = vec![];
    // SAFETY: the shell allocates each item; all are freed once it has made the array.
    unsafe {
        let parsed = paths.iter().try_for_each(|path| {
            let mut item = std::ptr::null_mut();
            SHParseDisplayName(&HSTRING::from(path.as_os_str()), None, &mut item, 0, None)?;
            items.push(item);
            Ok(())
        });
        let data = parsed
            .and_then(|()| SHCreateShellItemArrayFromIDLists(&items))
            .and_then(|array| array.BindToHandler(None, &BHID_DataObject));
        for item in items {
            CoTaskMemFree(Some(item.cast()));
        }
        data
    }
}

/// A picture as Windows wants one for the pointer. Whoever it's given to frees it.
fn bitmap(png: &[u8]) -> anyhow::Result<(HBITMAP, SIZE)> {
    let picture = image::load_from_memory(png)?.into_rgba8();
    let size = SIZE {
        cx: picture.width() as i32,
        cy: picture.height() as i32,
    };
    let about = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size.cx,
            // From the top down.
            biHeight: -size.cy,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut place = std::ptr::null_mut();
    // SAFETY: Windows makes room for just as many pixels as the picture has.
    unsafe {
        let bitmap = CreateDIBSection(None, &about, DIB_RGB_COLORS, &mut place, None, 0)?;
        anyhow::ensure!(!place.is_null(), "no room for the picture");
        let to = std::slice::from_raw_parts_mut(place.cast::<u8>(), picture.len());
        for (to, from) in to.as_chunks_mut::<4>().0.iter_mut().zip(picture.pixels()) {
            let [r, g, b, a] = from.0;
            let over = |c: u8| (u16::from(c) * u16::from(a) / 255) as u8;
            *to = [over(b), over(g), over(r), a];
        }
        Ok((bitmap, size))
    }
}

/// Puts `png` under the pointer. A drag goes ahead without if it can't be.
fn show_picture(data: &IDataObject, png: &[u8]) -> anyhow::Result<()> {
    let (bitmap, size) = bitmap(png)?;
    let picture = SHDRAGIMAGE {
        sizeDragImage: size,
        ptOffset: POINT {
            x: size.cx / 2,
            y: size.cy / 2,
        },
        hbmpDragImage: bitmap,
        // No colour stands for see-through.
        crColorKey: COLORREF(u32::MAX),
    };
    // SAFETY: the helper takes the bitmap over, unless it says it didn't.
    unsafe {
        let helper: IDragSourceHelper =
            CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)?;
        helper
            .InitializeFromBitmap(&picture, data)
            .inspect_err(|_| _ = DeleteObject(bitmap.into()))?;
    }
    Ok(())
}

/// Returns once it's been let go of somewhere.
fn carry(window: HWND, files: &[PathBuf], picture: &[u8]) -> anyhow::Result<()> {
    // SAFETY: a live window on this thread.
    unsafe {
        // Letting go before the copies are ready means there's no drag.
        if GetKeyState(VK_LBUTTON.0 as i32) >= 0 {
            return Ok(());
        }
        let data = files_data(files).context("couldn't describe the files")?;
        if let Err(e) = show_picture(&data, picture) {
            log::warn!("dragging without a picture: {e:#}");
        }
        SHDoDragDrop(Some(window), &data, None, DROPEFFECT_COPY)?;
    }
    Ok(())
}

/// Turns the drag that's just begun on `first` into one of files, which anything can take.
pub fn drag_out(
    store: &Entity<Store>,
    first: String,
    ids: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let native = hwnd(window);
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
        match ready.await {
            Ok((files, Some(picture))) if !files.is_empty() => {
                let (say, over) = futures::channel::oneshot::channel();
                outside(move || {
                    say.send(carry(native, &files, &picture)).ok();
                });
                if let Ok(Err(e)) = over.await {
                    log::warn!("couldn't drag files: {e:#}");
                }
            }
            Ok(_) => {}
            Err(e) => log::warn!("couldn't copy files to drag: {e:#}"),
        }
        // After the drop itself, which needs to know what was being carried.
        store
            .update(cx, |store, cx| store.dragged(Drag::Ended, cx))
            .ok();
    })
    .detach();
}

// MARK: - Pop-up menus

thread_local! {
    /// What a script chooses from the next one.
    static CHOSEN: Cell<Option<usize>> = const { Cell::new(None) };
}

#[cfg(feature = "driver")]
pub fn will_choose(n: usize) {
    CHOSEN.set(Some(n));
}

/// A `&` would underline what follows it.
pub(crate) fn for_menu(name: &str) -> HSTRING {
    HSTRING::from(name.replace('&', "&&"))
}

/// The system's menu, over the control with the current choice about in its place.
pub fn choose(
    names: Vec<String>,
    at: usize,
    over: Bounds<Pixels>,
    _: f32,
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
    let (native, scale) = (hwnd(window), window.scale_factor());
    let cx = cx.to_async();
    outside(move || {
        // SAFETY: a menu of our own, gone again before this returns.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (n, name) in names.iter().enumerate() {
                let how = if n == at {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                AppendMenuW(menu, how, n + 1, &for_menu(name)).ok();
            }
            let mut place = POINT {
                x: (f32::from(over.left()) * scale) as i32,
                y: (f32::from(over.top()) * scale) as i32,
            };
            _ = ClientToScreen(native, &mut place);
            place.y -= at as i32 * GetSystemMetrics(SM_CYMENU);
            // Otherwise it stays when something else is clicked.
            _ = SetForegroundWindow(native);
            let how = (TPM_RETURNCMD | TPM_NONOTIFY).0;
            let chosen = TrackPopupMenuEx(menu, how, place.x, place.y, native, None);
            DestroyMenu(menu).ok();
            chosen.0 as usize
        };
        if let Some(n) = chosen.checked_sub(1).filter(|n| *n != at) {
            cx.update(|cx| then(n, cx));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        System::{
            Com::STGMEDIUM_0,
            Memory::{GMEM_MOVEABLE, GlobalAlloc},
            Ole::{OleInitialize, OleUninitialize},
        },
        UI::Shell::SHCreateDataObject,
    };

    /// OLE for one test's thread.
    struct Ole;
    impl Ole {
        fn start() -> Self {
            unsafe { OleInitialize(None).unwrap() };
            Self
        }
    }
    impl Drop for Ole {
        fn drop(&mut self) {
            unsafe { OleUninitialize() };
        }
    }

    fn put(data: &IDataObject, format: FORMATETC, content: &[u8]) {
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, content.len()).unwrap();
            let start = GlobalLock(block).cast::<u8>();
            start.copy_from_nonoverlapping(content.as_ptr(), content.len());
            GlobalUnlock(block).ok();
            let medium = STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: block },
                pUnkForRelease: Default::default(),
            };
            data.SetData(&format, &medium, true).unwrap();
        }
    }

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn drop_on_target(data: &IDataObject, allowed: DROPEFFECT) -> (DROPEFFECT, Option<Dropped>) {
        let (say, mut heard) = unbounded();
        let target: IDropTarget = DropTarget::new(HWND::default(), say).into();
        let (mut effect, at) = (allowed, POINTL::default());
        unsafe {
            target
                .DragEnter(data, MODIFIERKEYS_FLAGS(0), at, &mut effect)
                .unwrap();
            let shown = effect;
            effect = allowed;
            target
                .Drop(data, MODIFIERKEYS_FLAGS(0), at, &mut effect)
                .unwrap();
            assert_eq!(shown, effect);
        }
        let Ok(Drag::Over {
            importable: true, ..
        }) = heard.try_recv()
        else {
            panic!("it can't be imported")
        };
        let dropped = match heard.try_recv() {
            Ok(Drag::Dropped { what, .. }) => Some(what),
            _ => None,
        };
        (effect, dropped)
    }

    /// What dragging out offers is what a drop reads: both halves, through the shell.
    #[test]
    fn dragged_files_read_back() {
        let _ole = Ole::start();
        let folder = std::env::temp_dir().join(format!("muse drop {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let folder = std::path::absolute(&folder).unwrap();
        let paths = ["one photo.png", "deux été #2.jpg"].map(|name| folder.join(name));
        for path in &paths {
            std::fs::write(path, "x").unwrap();
        }
        let (effect, dropped) = drop_on_target(&files_data(&paths).unwrap(), DROPEFFECT_COPY);
        assert_eq!(effect, DROPEFFECT_COPY);
        let Some(Dropped::Files(read)) = dropped else {
            panic!("read {dropped:?}")
        };
        let real = |p: &PathBuf| p.canonicalize().unwrap();
        assert_eq!(
            read.iter().map(real).collect::<Vec<_>>(),
            paths.iter().map(real).collect::<Vec<_>>()
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let _ole = Ole::start();
        assert!(files_data(&["C:\\no such folder\\a.png".into()]).is_err());
    }

    #[test]
    fn reads_a_browser_picture() {
        let _ole = Ole::start();
        let data: IDataObject = unsafe { SHCreateDataObject(None, None, None).unwrap() };
        let url = "https://example.com/été.avif";
        let before = "Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000199\r\nStartFragment:XXXXXXXXXX\r\nEndFragment:YYYYYYYYYY\r\n<html><body><!--StartFragment-->";
        let fragment = "<img src=\"été.avif\">";
        let html = format!("{before}{fragment}<!--EndFragment--></body></html>")
            .replace("XXXXXXXXXX", &format!("{:010}", before.len()))
            .replace(
                "YYYYYYYYYY",
                &format!("{:010}", before.len() + fragment.len()),
            );
        put(
            &data,
            named_format(w!("UniformResourceLocatorW")),
            &wide(url),
        );
        put(&data, named_format(w!("HTML Format")), html.as_bytes());
        // A source that allows only a link, as some browsers do.
        assert_eq!(
            drop_on_target(&data, DROPEFFECT_LINK),
            (
                DROPEFFECT_LINK,
                Some(Dropped::Web(Web {
                    addresses: vec![url.into()],
                    html: Some(fragment.into()),
                    text: None,
                }))
            )
        );
    }

    #[test]
    fn reads_a_firefox_link() {
        let _ole = Ole::start();
        let data: IDataObject = unsafe { SHCreateDataObject(None, None, None).unwrap() };
        put(
            &data,
            named_format(w!("text/x-moz-url")),
            &wide("https://example.com/a.png\nA picture"),
        );
        let (_, dropped) = drop_on_target(&data, DROPEFFECT_COPY);
        assert_eq!(
            dropped,
            Some(Dropped::Web(Web {
                addresses: vec!["https://example.com/a.png".into()],
                ..Default::default()
            }))
        );
    }

    #[test]
    fn a_picture_for_the_pointer() {
        let _ole = Ole::start();
        let mut png = vec![];
        image::RgbaImage::from_pixel(30, 20, image::Rgba([200, 100, 0, 128]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let data: IDataObject = unsafe { SHCreateDataObject(None, None, None).unwrap() };
        show_picture(&data, &png).unwrap();
        assert!(show_picture(&data, b"not a picture").is_err());
    }

    #[test]
    fn a_menu_shows_names_as_they_are() {
        assert_eq!(for_menu("Black & White").to_string(), "Black && White");
    }
}
