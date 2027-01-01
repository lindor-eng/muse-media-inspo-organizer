//! The menu bar. GPUI keeps the menus but draws no bar for them on Windows, so this is Windows'
//! own, which brings the Alt key, the arrow keys and screen readers with it, painted to go with
//! the window. Our copy of GPUI for Windows leaves it somewhere to be drawn.

use std::cell::{Cell, RefCell};

use gpui::{Action, App, AsyncApp, Keystroke, OwnedMenu, OwnedMenuItem, Window};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateFontIndirectW, CreateSolidBrush, DT_CENTER, DT_HIDEPREFIX, DT_SINGLELINE,
    DT_VCENTER, DeleteObject, DrawTextW, FillRect, GetWindowDC, HDC, OffsetRect, ReleaseDC,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, ODS_HOTLIGHT, ODS_INACTIVE, ODS_NOACCEL, ODS_SELECTED,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_F10, VK_MENU};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateMenu, CreatePopupMenu, EnableMenuItem, GCLP_HBRBACKGROUND, GWL_STYLE,
    GetClientRect, GetMenu, GetMenuBarInfo, GetMenuItemCount, GetMenuItemID, GetMenuStringW,
    GetWindowLongPtrW, GetWindowRect, HMENU, MENUBARINFO, MF_BYCOMMAND, MF_BYPOSITION, MF_CHECKED,
    MF_ENABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, NONCLIENTMETRICSW, OBJID_MENU,
    PostMessageW, SC_KEYMENU, SPI_GETHIGHCONTRAST, SPI_GETNONCLIENTMETRICS,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetClassLongPtrW, SetMenu, SystemParametersInfoW,
    WM_COMMAND, WM_INITMENUPOPUP, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_NCACTIVATE,
    WM_NCDESTROY, WM_NCPAINT, WM_RBUTTONDOWN, WM_SETTINGCHANGE, WM_STYLECHANGED, WM_SYSCOMMAND,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WS_CAPTION,
};
use windows::core::{BOOL, HSTRING, PCWSTR, Result};

use crate::palette::{GRAY_300, GRAY_500, GRAY_800, GRAY_950};
use crate::platform::{for_menu, hwnd, outside};

struct Bar {
    menu: HMENU,
    /// What each item does; an item's number is one more than its place here.
    actions: Vec<Box<dyn Action>>,
    cx: AsyncApp,
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
    /// Alt or F10 is down and nothing else has happened since, so letting go goes to the bar.
    static ALONE: Cell<bool> = const { Cell::new(false) };
}

/// "Ctrl+Shift+O".
fn written(keys: &Keystroke) -> String {
    let held = keys.modifiers;
    let mut all: Vec<String> = [
        (held.control, "Ctrl"),
        (held.alt, "Alt"),
        (held.shift, "Shift"),
        (held.platform, "Win"),
    ]
    .into_iter()
    .filter(|(held, _)| *held)
    .map(|(_, name)| name.into())
    .collect();
    all.push(match keys.key.as_str() {
        "delete" => "Del".into(),
        "escape" => "Esc".into(),
        key => {
            let mut letters = key.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    });
    all.join("+")
}

fn shortcut(action: &dyn Action, cx: &App) -> Option<String> {
    let all = cx.key_bindings();
    let all = all.borrow();
    let first = all.bindings_for_action(action).next()?;
    let [keys] = first.keystrokes() else {
        return None;
    };
    Some(written(keys.inner()))
}

fn fill(
    menu: HMENU,
    items: Vec<OwnedMenuItem>,
    actions: &mut Vec<Box<dyn Action>>,
    cx: &App,
) -> Result<()> {
    for item in items {
        // SAFETY: menus of our own, which take the ones put in them over.
        unsafe {
            match item {
                OwnedMenuItem::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?,
                OwnedMenuItem::Submenu(OwnedMenu { name, items, .. }) => {
                    let inside = CreatePopupMenu()?;
                    fill(inside, items, actions, cx)?;
                    AppendMenuW(menu, MF_POPUP, inside.0 as usize, &for_menu(&name))?;
                }
                OwnedMenuItem::Action {
                    name,
                    action,
                    checked,
                    ..
                } => {
                    let mut name = for_menu(&name).to_string();
                    if let Some(keys) = shortcut(&*action, cx) {
                        name = format!("{name}\t{keys}");
                    }
                    actions.push(action);
                    let how = if checked { MF_CHECKED } else { MF_STRING };
                    AppendMenuW(menu, how, actions.len(), &HSTRING::from(name))?;
                }
                OwnedMenuItem::SystemMenu(_) => {}
            }
        }
    }
    Ok(())
}

fn build(menus: Vec<OwnedMenu>, cx: &App) -> Result<(HMENU, Vec<Box<dyn Action>>)> {
    let mut actions = vec![];
    // SAFETY: as above.
    let bar = unsafe { CreateMenu()? };
    for OwnedMenu { name, items, .. } in menus {
        unsafe {
            let menu = CreatePopupMenu()?;
            fill(menu, items, &mut actions, cx)?;
            // Alt and its first letter open it.
            let name = HSTRING::from(format!("&{name}"));
            AppendMenuW(bar, MF_POPUP, menu.0 as usize, &name)?;
        }
    }
    Ok((bar, actions))
}

/// Puts the menus in the window, once it's done opening.
pub fn add(window: &Window, cx: &mut App) {
    let window = hwnd(window);
    let (menu, actions) = match build(cx.get_menus().unwrap_or_default(), cx) {
        Ok(built) => built,
        Err(e) => {
            log::error!("no menus: {e}");
            return;
        }
    };
    BAR.set(Some(Bar {
        menu,
        actions,
        cx: cx.to_async(),
    }));
    outside(move || {
        // SAFETY: a live window on its own thread. Windows is done with `heard` at WM_NCDESTROY.
        unsafe {
            if !SetWindowSubclass(window, Some(heard), 1, 0).as_bool() {
                log::error!("the menus can't be heard");
                return;
            }
        }
        // What shows at the edges for a moment as the window grows.
        // SAFETY: the brush is the window class's from here on.
        unsafe {
            let brush = CreateSolidBrush(colour(GRAY_950));
            SetClassLongPtrW(window, GCLP_HBRBACKGROUND, brush.0 as isize);
        }
        darken(window);
        arrange(window);
    });
}

/// The window is always dark, whatever Windows is, so its title bar is too.
fn darken(window: HWND) {
    let dark = BOOL::from(true);
    // SAFETY: points at a BOOL, and says how big one is.
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<BOOL>() as u32,
        )
        .ok()
    };
}

/// There's no bar when the window fills the screen, as in a browser.
fn arrange(window: HWND) {
    let Some(menu) = BAR.with_borrow(|bar| bar.as_ref().map(|bar| bar.menu)) else {
        return;
    };
    // SAFETY: a window and a menu of ours.
    unsafe {
        let framed = GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        let wanted = framed.then_some(menu);
        if GetMenu(window) != wanted.unwrap_or_default()
            && let Err(e) = SetMenu(window, wanted)
        {
            log::error!("couldn't put the menus in the window: {e}");
        }
    }
}

fn perform(number: usize) {
    let chosen = BAR.with_borrow(|bar| {
        let bar = bar.as_ref()?;
        let action = bar.actions.get(number.checked_sub(1)?)?;
        Some((action.boxed_clone(), bar.cx.clone()))
    });
    if let Some((action, cx)) = chosen {
        outside(move || cx.update(|cx| cx.dispatch_action(&*action)));
    }
}

/// Greys out what can't be done just now, such as Cut with no text field in use.
fn refresh(menu: HMENU) {
    let Some(cx) = BAR.with_borrow(|bar| bar.as_ref().map(|bar| bar.cx.clone())) else {
        return;
    };
    // SAFETY: a menu that's about to show.
    let numbers = unsafe { (0..GetMenuItemCount(Some(menu))).map(|n| GetMenuItemID(menu, n)) };
    for number in numbers {
        let action = BAR.with_borrow(|bar| {
            let actions = &bar.as_ref()?.actions;
            let action = actions.get((number as usize).checked_sub(1)?)?;
            Some(action.boxed_clone())
        });
        let Some(action) = action else { continue };
        let can = cx.update(|cx| cx.is_action_available(&*action));
        let how = if can { MF_ENABLED } else { MF_GRAYED };
        // SAFETY: as above.
        unsafe { _ = EnableMenuItem(menu, number, MF_BYCOMMAND | how) };
    }
}

// MARK: - Painting

// What Windows asks a window with a menu bar to paint, since Windows Vista. They're in no header,
// but are how Notepad++ and others have dark bars too. Left alone, the bar is the usual light one.
const WM_UAHDRAWMENU: u32 = 0x91;
const WM_UAHDRAWMENUITEM: u32 = 0x92;

#[repr(C)]
struct BarPaint {
    menu: HMENU,
    to: HDC,
    flags: u32,
}

#[repr(C)]
struct ItemPaint {
    item: DRAWITEMSTRUCT,
    bar: BarPaint,
    place: i32,
}

const fn colour(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16)
}

fn paint(to: HDC, place: &RECT, rgb: u32) {
    // SAFETY: a brush of our own, gone again before this returns.
    unsafe {
        let brush = CreateSolidBrush(colour(rgb));
        FillRect(to, place, brush);
        _ = DeleteObject(brush.into());
    }
}

/// Someone who has asked Windows for more contrast gets the colours they chose.
fn contrasting() -> bool {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: a place for the answer, which says how big it is.
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&raw mut contrast).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
    }
}

/// From the corner of the window, as painting it has things.
fn bar_in(window: HWND) -> Option<RECT> {
    let mut about = MENUBARINFO {
        cbSize: size_of::<MENUBARINFO>() as u32,
        ..Default::default()
    };
    let mut whole = RECT::default();
    // SAFETY: places for the answers.
    unsafe {
        GetMenuBarInfo(window, OBJID_MENU, 0, &mut about).ok()?;
        GetWindowRect(window, &mut whole).ok()?;
        _ = OffsetRect(&mut about.rcBar, -whole.left, -whole.top);
    }
    Some(about.rcBar)
}

fn paint_bar(window: HWND, to: HDC) {
    if let Some(bar) = bar_in(window) {
        paint(to, &bar, GRAY_950);
    }
}

fn paint_item(window: HWND, asked: &ItemPaint) {
    let (to, state) = (asked.bar.to, asked.item.itemState.0);
    let mut place = asked.item.rcItem;
    let is = |flag: u32| state & flag != 0;
    let lit = is(ODS_HOTLIGHT.0) || is(ODS_SELECTED.0);
    paint(to, &place, if lit { GRAY_800 } else { GRAY_950 });
    let mut name = [0; 64];
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: a font of our own, put away again; the rest is there until each call returns.
    unsafe {
        let length = GetMenuStringW(
            asked.bar.menu,
            asked.place as u32,
            Some(&mut name),
            MF_BYPOSITION,
        );
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some((&raw mut metrics).cast()),
            0,
            GetDpiForWindow(window),
        )
        .ok();
        let font = CreateFontIndirectW(&metrics.lfMenuFont);
        let before = SelectObject(to, font.into());
        SetBkMode(to, TRANSPARENT);
        let text = if is(ODS_INACTIVE.0) {
            GRAY_500
        } else {
            GRAY_300
        };
        SetTextColor(to, colour(text));
        let mut how = DT_CENTER | DT_SINGLELINE | DT_VCENTER;
        if is(ODS_NOACCEL.0) {
            how |= DT_HIDEPREFIX;
        }
        DrawTextW(to, &mut name[..length.max(0) as usize], &mut place, how);
        SelectObject(to, before);
        _ = DeleteObject(font.into());
    }
}

/// Windows leaves a light line under the bar, outside what it asks to have painted.
fn paint_line(window: HWND) {
    let (mut inside, mut whole, mut corner) = (RECT::default(), RECT::default(), POINT::default());
    // SAFETY: places for the answers, and a context that's given back.
    unsafe {
        if GetMenu(window).is_invalid()
            || GetClientRect(window, &mut inside).is_err()
            || GetWindowRect(window, &mut whole).is_err()
            || !ClientToScreen(window, &mut corner).as_bool()
        {
            return;
        }
        let (left, top) = (corner.x - whole.left, corner.y - whole.top);
        let line = RECT {
            left,
            top: top - 1,
            right: left + inside.right,
            bottom: top,
        };
        let to = GetWindowDC(Some(window));
        paint(to, &line, GRAY_950);
        ReleaseDC(Some(window), to);
    }
}

// MARK: - What the window hears

/// Before GPUI does.
unsafe extern "system" fn heard(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: passes on just what came.
    let pass_on = || unsafe { DefSubclassProc(window, message, w, l) };
    let to_bar = || matches!(VIRTUAL_KEY(w.0 as u16), VK_MENU | VK_F10);
    match message {
        // From a menu, not a control.
        WM_COMMAND if l.0 == 0 && w.0 >> 16 == 0 => {
            perform(w.0 & 0xffff);
            LRESULT(0)
        }
        // Not the window's own menu, in its title bar.
        WM_INITMENUPOPUP if l.0 >> 16 == 0 => {
            refresh(HMENU(w.0 as *mut _));
            LRESULT(0)
        }
        // GPUI keeps the letting go to itself, so Windows would never know to go to the bar.
        WM_SYSKEYDOWN if to_bar() => {
            let held = l.0 & 1 << 30 != 0;
            ALONE.set(ALONE.get() || !held);
            LRESULT(0)
        }
        WM_SYSKEYUP | WM_KEYUP if to_bar() => {
            let done = pass_on();
            if ALONE.take() {
                // SAFETY: only leaves a message for later.
                unsafe {
                    PostMessageW(
                        Some(window),
                        WM_SYSCOMMAND,
                        WPARAM(SC_KEYMENU as usize),
                        LPARAM(0),
                    )
                    .ok()
                };
            }
            done
        }
        WM_SYSKEYDOWN | WM_SYSKEYUP | WM_KEYDOWN | WM_KEYUP | WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            ALONE.set(false);
            pass_on()
        }
        WM_UAHDRAWMENU if !contrasting() => {
            // SAFETY: what this message comes with.
            paint_bar(window, unsafe { (*(l.0 as *const BarPaint)).to });
            LRESULT(0)
        }
        WM_UAHDRAWMENUITEM if !contrasting() => {
            // SAFETY: as above.
            paint_item(window, unsafe { &*(l.0 as *const ItemPaint) });
            LRESULT(0)
        }
        WM_NCPAINT | WM_NCACTIVATE => {
            if message == WM_NCACTIVATE {
                ALONE.set(false);
            }
            let done = pass_on();
            if !contrasting() {
                paint_line(window);
            }
            done
        }
        WM_STYLECHANGED => {
            outside(move || arrange(window));
            pass_on()
        }
        // GPUI sets the title bar to go with Windows.
        WM_SETTINGCHANGE => {
            let done = pass_on();
            darken(window);
            done
        }
        WM_NCDESTROY => {
            BAR.set(None);
            // SAFETY: what `add` put there.
            unsafe { _ = RemoveWindowSubclass(window, Some(heard), id) };
            pass_on()
        }
        _ => pass_on(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_shortcuts() {
        for (keys, text) in [
            ("ctrl-shift-o", "Ctrl+Shift+O"),
            ("ctrl-,", "Ctrl+,"),
            ("ctrl-+", "Ctrl++"),
            ("ctrl--", "Ctrl+-"),
            ("f11", "F11"),
            ("delete", "Del"),
        ] {
            assert_eq!(written(&Keystroke::parse(keys).unwrap()), text);
        }
    }

    #[test]
    fn colours_are_the_other_way_around() {
        assert_eq!(colour(0x040711).0, 0x110704);
    }
}
