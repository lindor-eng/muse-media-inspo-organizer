//! Win32 pieces GPUI doesn't have: drops from a browser, and dragging files out.

use crate::{drops::Dropped, grid::Grid};
use futures::{
    StreamExt as _,
    channel::{mpsc, oneshot},
};
use gpui::{App, Context, WeakEntity, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, ffi::c_void, os::windows::ffi::OsStringExt as _, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{HWND, POINTL},
        System::{
            Com::{
                CoTaskMemFree, DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL,
            },
            DataExchange::RegisterClipboardFormatW,
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{
                CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
                IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
            },
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::{
            Input::KeyboardAndMouse::{GetKeyState, VK_LBUTTON},
            Shell::{
                BHID_DataObject, Common::ITEMIDLIST, DragQueryFileW, HDROP,
                SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName,
            },
            WindowsAndMessaging::{KillTimer, SetTimer},
        },
    },
    core::{HSTRING, PCWSTR, Ref, Result, implement, w},
};

fn hwnd(window: &Window) -> HWND {
    let handle = HasWindowHandle::window_handle(window).expect("a window handle");
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        unreachable!("Windows windows are Win32 windows")
    };
    HWND(handle.hwnd.get() as *mut c_void)
}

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

fn read_drop(data: &IDataObject) -> Dropped {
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
    let url = wide_text(data, &named_format(w!("UniformResourceLocatorW"))).or_else(|| {
        // Firefox: the address, a line break, then the title.
        let both = wide_text(data, &named_format(w!("text/x-moz-url")))?;
        both.lines().next().map(str::to_owned)
    });
    let html = bytes(data, &named_format(w!("HTML Format"))).and_then(|text| html_fragment(&text));
    Dropped::Web { url, html }
}

#[implement(IDropTarget)]
struct DropTarget {
    drops: mpsc::UnboundedSender<Dropped>,
    accepts: std::cell::Cell<bool>,
}

impl DropTarget {
    fn new(drops: mpsc::UnboundedSender<Dropped>) -> Self {
        Self {
            drops,
            accepts: false.into(),
        }
    }

    /// Copy if the source allows it. Some browsers allow only a link.
    fn effect(&self, allowed: DROPEFFECT) -> DROPEFFECT {
        [DROPEFFECT_COPY, DROPEFFECT_LINK]
            .into_iter()
            .find(|effect| self.accepts.get() && allowed.contains(*effect))
            .unwrap_or(DROPEFFECT_NONE)
    }
}

// SAFETY, for each `effect`: OLE passes a valid pointer to what the source allows, and reads the
// answer from it.
impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let data = data.ok()?;
        self.accepts.set(
            [
                format(CF_HDROP.0),
                named_format(w!("UniformResourceLocatorW")),
                named_format(w!("text/x-moz-url")),
                named_format(w!("HTML Format")),
            ]
            .iter()
            .any(|format| unsafe { data.QueryGetData(format) }.is_ok()),
        );
        println!("drag entered, accepted {}", self.accepts.get());
        unsafe { *effect = self.effect(*effect) };
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        unsafe { *effect = self.effect(*effect) };
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        unsafe { *effect = self.effect(*effect) };
        self.drops.unbounded_send(read_drop(data.ok()?)).ok();
        Ok(())
    }
}

/// Takes over the window's drops. A window has one drop target, and GPUI's reads files only.
pub fn accept_drops(window: &Window, grid: WeakEntity<Grid>, cx: &mut Context<Grid>) {
    let window = hwnd(window);
    let (drops, mut received) = mpsc::unbounded();
    let target: IDropTarget = DropTarget::new(drops).into();
    // SAFETY: a live window on its own thread. GPUI revokes the target when the window closes.
    unsafe {
        RevokeDragDrop(window).expect("GPUI registers a drop target");
        RegisterDragDrop(window, &target).expect("the window takes a drop target");
    }
    cx.spawn(async move |_, cx| {
        while let Some(what) = received.next().await {
            grid.update(cx, |grid, cx| grid.dropped(what, cx)).ok();
        }
    })
    .detach();
}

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

type Drag = (HWND, Vec<PathBuf>, oneshot::Sender<Result<DROPEFFECT>>);

thread_local! {
    static NEXT_DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
}

unsafe extern "system" fn run_drag(_: HWND, _: u32, timer: usize, _: u32) {
    // SAFETY: the timer that called this.
    unsafe { KillTimer(None, timer).ok() };
    let Some((window, paths, done)) = NEXT_DRAG.take() else {
        return;
    };
    // SAFETY: a live window on this thread.
    let result = unsafe {
        // A quick flick can let go before the drag starts; there is nothing to drag then.
        if GetKeyState(VK_LBUTTON.0 as i32) >= 0 {
            Ok(DROPEFFECT_NONE)
        } else {
            files_data(&paths)
                .and_then(|data| SHDoDragDrop(Some(window), &data, None, DROPEFFECT_COPY))
        }
    };
    done.send(result).ok();
}

/// Turns GPUI's drag of a tile into a system drag of its file. Called as GPUI's drag begins.
pub fn drag_out(path: PathBuf, window: &mut Window, cx: &mut App) {
    let handle = Window::window_handle(window);
    let native = hwnd(window);
    cx.spawn(async move |cx| {
        // Windows draws the drag from here on.
        handle
            .update(cx, |_, window, cx| cx.stop_active_drag(window))
            .ok();
        println!("dragging {}", path.display());
        let (done, finished) = oneshot::channel();
        NEXT_DRAG.set(Some((native, vec![path], done)));
        // Windows runs its own message loop until the drop. Started from this task, that loop
        // would hold up every other GPUI task; a timer's callback runs outside them all.
        // SAFETY: a timer on this thread, whose callback stops it.
        unsafe { SetTimer(None, 0, 0, Some(run_drag)) };
        if let Ok(result) = finished.await {
            println!("drag ended: {result:?}");
        }
    })
    .detach();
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
        let (drops, mut received) = mpsc::unbounded();
        let target: IDropTarget = DropTarget::new(drops).into();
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
        (effect, received.try_recv().ok())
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
                Some(Dropped::Web {
                    url: Some(url.into()),
                    html: Some(fragment.into())
                })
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
            Some(Dropped::Web {
                url: Some("https://example.com/a.png".into()),
                html: None
            })
        );
    }
}
