//! Odds and ends of Windows': dates as people write them, the browser, messages and the taskbar.

use std::cell::Cell;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use futures::channel::oneshot;
use gpui::{App, Bounds, Pixels, Size, point, px, size};
use muse_core::extension::{BROWSERS, Browser};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, FILETIME, GetLastError, HANDLE, HWND, RECT, SYSTEMTIME, WAIT_OBJECT_0,
};
use windows::Win32::Globalization::{
    COMPARE_STRING_FLAGS, CompareStringEx, DATE_SHORTDATE, ENUM_DATE_FORMATS_FLAGS,
    GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, GetUserPreferredUILanguages,
    LOCALE_NOUSEROVERRIDE, LOCALE_SMONTHDAY, MUI_LANGUAGE_NAME, TIME_FORMAT_FLAGS, TIME_NOSECONDS,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, INFINITE, SetEvent, WaitForSingleObject,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem};
use windows::Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, FLASHW_ALL, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx,
    IsIconic, MB_ICONINFORMATION, MB_OK, MessageBoxW, SPI_GETWORKAREA, SW_RESTORE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetCursor, SetForegroundWindow, ShowWindow,
    SystemParametersInfoW, USER_DEFAULT_SCREEN_DPI, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, PCSTR, PCWSTR, PWSTR, w};

use crate::platform::Day;
use crate::platform::outside;

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

/// There's only ever one, which what follows is about.
pub(crate) fn opened(window: HWND) {
    WINDOW.set(window);
}

// MARK: - As people write things

/// Text Windows writes, after saying how much room it needs.
fn told(write: impl Fn(Option<&mut [u16]>) -> i32) -> Option<String> {
    let mut text = vec![0; usize::try_from(write(None)).ok()?];
    let length = usize::try_from(write(Some(&mut text))).ok()?;
    let text = text.get(..length)?.split(|unit| *unit == 0).next()?;
    (!text.is_empty()).then(|| String::from_utf16_lossy(text))
}

/// The language Windows is in, whose dates and times 1.6.0 would have used.
pub(crate) fn language() -> HSTRING {
    let (mut count, mut length) = (0, 0);
    // SAFETY: asks for the length first, then gives that much room.
    let names = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut length)
            .ok()
            .and_then(|()| {
                let mut names = vec![0; length as usize];
                let to = Some(PWSTR(names.as_mut_ptr()));
                GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, to, &mut length)
                    .ok()
                    .map(|()| names)
            })
    };
    let first = names.unwrap_or_default();
    let first = first.split(|unit| *unit == 0).next().unwrap_or_default();
    match String::from_utf16_lossy(first).as_str() {
        "" => "en-US".into(),
        name => name.into(),
    }
}

fn written_date(day: &SYSTEMTIME, pattern: Option<&HSTRING>) -> Option<String> {
    let language = language();
    let (flags, pattern) = match pattern {
        Some(pattern) => (0, PCWSTR(pattern.as_ptr())),
        None => (DATE_SHORTDATE.0 | LOCALE_NOUSEROVERRIDE, PCWSTR::null()),
    };
    // SAFETY: everything pointed to is there until it returns.
    told(|to| unsafe {
        GetDateFormatEx(
            &language,
            ENUM_DATE_FORMATS_FLAGS(flags),
            Some(day),
            pattern,
            to,
            PCWSTR::null(),
        )
    })
}

/// "12/30/2026", as that language has it, from how the library saves a time. 1.6.0 took those
/// for local times, so it's the day as written.
pub fn short_date(saved: &str) -> String {
    let parts: Vec<Option<u16>> = saved
        .get(..10)
        .unwrap_or_default()
        .split('-')
        .map(|part| part.parse().ok())
        .collect();
    let [Some(year), Some(month), Some(day)] = parts[..] else {
        return "Invalid Date".into();
    };
    let day = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        ..Default::default()
    };
    written_date(&day, None).unwrap_or_else(|| "Invalid Date".into())
}

/// Here, from hundreds of nanoseconds since 1601.
fn local(at: u64) -> Option<SYSTEMTIME> {
    let at = FILETIME {
        dwLowDateTime: at as u32,
        dwHighDateTime: (at >> 32) as u32,
    };
    let (mut there, mut here) = Default::default();
    // SAFETY: places for the answers.
    unsafe {
        FileTimeToSystemTime(&at, &mut there).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &there, &mut here).ok()?;
    }
    Some(here)
}

/// From milliseconds since 1970.
fn since_1601(at: i64) -> u64 {
    (at.max(0) as u64 + 11_644_473_600_000) * 10_000
}

pub fn day(at: i64) -> Day {
    const A_DAY: u64 = 24 * 60 * 60 * 10_000_000;
    // SAFETY: only reads the clock.
    let now = unsafe { GetSystemTimeAsFileTime() };
    let now = u64::from(now.dwHighDateTime) << 32 | u64::from(now.dwLowDateTime);
    let date = |at| local(at).map(|at| (at.wYear, at.wMonth, at.wDay));
    let that = date(since_1601(at));
    if that == date(now) {
        return Day::Today;
    }
    if that == date(now.saturating_sub(A_DAY)) {
        return Day::Yesterday;
    }
    let language = language();
    // "MMMM d", or the other way around; the short name of the month is wanted.
    // SAFETY: everything pointed to is there until it returns.
    let pattern = told(|to| unsafe {
        GetLocaleInfoEx(&language, LOCALE_SMONTHDAY | LOCALE_NOUSEROVERRIDE, to)
    });
    let pattern = pattern.unwrap_or("MMM d".into()).replace("MMMM", "MMM");
    let written = local(since_1601(at)).and_then(|at| written_date(&at, Some(&pattern.into())));
    Day::Other(written.unwrap_or_default())
}

/// "5:05 PM".
pub fn time(at: i64) -> String {
    let (language, Some(at)) = (language(), local(since_1601(at))) else {
        return String::new();
    };
    let how = TIME_FORMAT_FLAGS(TIME_NOSECONDS.0 | LOCALE_NOUSEROVERRIDE);
    // SAFETY: everything pointed to is there until it returns.
    told(|to| unsafe { GetTimeFormatEx(&language, how, Some(&at), PCWSTR::null(), to) })
        .unwrap_or_default()
        .replace('\u{202f}', " ")
}

/// How that language sorts them.
pub fn in_order(a: &str, b: &str) -> Ordering {
    let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
    // SAFETY: everything pointed to is there until it returns.
    let order = unsafe {
        CompareStringEx(
            &language(),
            COMPARE_STRING_FLAGS(0),
            &units(a),
            &units(b),
            None,
            None,
            None,
        )
    };
    // 0 if it couldn't; otherwise 2 means they're the same.
    match order.0 {
        0 => a.to_lowercase().cmp(&b.to_lowercase()),
        order => order.cmp(&2),
    }
}

// MARK: - The app and its window

/// Before anything is drawn: menus are dark, as the window always is, and GPUI has a window Windows
/// can paint a menu bar on. Its usual kind shows only what GPUI draws, and the desktop through the
/// rest.
pub fn prepare() {
    // SAFETY: Windows lets this be done at any time.
    unsafe { std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "true") };
    // SAFETY: this has been what number 135 does since Windows 10 1903, and it takes one number.
    unsafe {
        let Ok(theme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        else {
            return;
        };
        if let Some(prefer) = GetProcAddress(theme, PCSTR(135 as *const u8)) {
            const FORCE_DARK: i32 = 2;
            let prefer: extern "system" fn(i32) -> i32 = std::mem::transmute(prefer);
            prefer(FORCE_DARK);
        }
    }
}

/// Hears each time Muse is opened while it's already running, as Windows would otherwise start
/// another. `None` if this is that other one: the first has been told to come forward. The installer
/// waits for the same name to go (`package/muse.iss`).
pub fn only_one() -> Option<UnboundedReceiver<()>> {
    let (say, told) = unbounded();
    // SAFETY: names for everything to share, which Windows lets go of when Muse ends.
    unsafe {
        let running = CreateMutexW(None, false, w!("MuseIsRunning"));
        let first = GetLastError() != ERROR_ALREADY_EXISTS;
        let Ok(opened) = CreateEventW(None, false, false, w!("MuseWasOpened")) else {
            return Some(told);
        };
        if !first {
            // The one someone is using may bring another forward, and that's this one.
            AllowSetForegroundWindow(ASFW_ANY).ok();
            SetEvent(opened).ok();
            return None;
        }
        // Kept for as long as Muse runs.
        std::mem::forget(running);
        let opened = opened.0 as usize;
        std::thread::spawn(move || {
            while WaitForSingleObject(HANDLE(opened as *mut _), INFINITE) == WAIT_OBJECT_0 {
                if say.unbounded_send(()).is_err() {
                    break;
                }
            }
        });
    }
    Some(told)
}

pub fn come_forward() {
    let window = WINDOW.get();
    // SAFETY: a window that has gone is refused.
    unsafe {
        if IsIconic(window).as_bool() {
            _ = ShowWindow(window, SW_RESTORE);
        }
        _ = SetForegroundWindow(window);
    }
}

pub fn app_name() -> Option<String> {
    Some("Muse".into())
}

/// How big a window's contents are when the whole window is `outside`. The menu bar is one of them,
/// as it's GPUI that works out the frame, before there is one.
pub fn within(outside: Size<Pixels>) -> Size<Pixels> {
    let mut frame = RECT::default();
    // SAFETY: a place for the answer, in GPUI's points: what 96 to the inch has for pixels.
    unsafe {
        AdjustWindowRectExForDpi(
            &mut frame,
            WS_OVERLAPPEDWINDOW,
            false,
            WINDOW_EX_STYLE(0),
            USER_DEFAULT_SCREEN_DPI,
        )
        .ok()
    };
    size(
        outside.width - px((frame.right - frame.left) as f32),
        outside.height - px((frame.bottom - frame.top) as f32),
    )
}

/// The contents of a window `outside` big, in the middle of the main screen. One that's too big for
/// the screen is as big as fits, or its title bar would be off the top.
pub fn place(outside: Size<Pixels>, _: &App) -> Bounds<Pixels> {
    let mut room = RECT::default();
    // SAFETY: a place for the answer. It leaves the taskbar out.
    let scale = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut room).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok();
        GetDpiForSystem() as f32 / USER_DEFAULT_SCREEN_DPI as f32
    };
    let points = |pixels: i32| px(pixels as f32 / scale);
    fitted(
        outside,
        Bounds::from_corners(
            point(points(room.left), points(room.top)),
            point(points(room.right), points(room.bottom)),
        ),
    )
}

fn fitted(outside: Size<Pixels>, room: Bounds<Pixels>) -> Bounds<Pixels> {
    let inside = within(outside.min(&room.size));
    // GPUI puts half of the frame's height above the contents and half below.
    Bounds::centered_at(room.center(), inside)
}

pub fn show_about() {
    let window = WINDOW.get();
    outside(move || {
        let about = HSTRING::from(format!("Muse\nVersion {}", env!("CARGO_PKG_VERSION")));
        // SAFETY: the text is there until it returns.
        unsafe {
            MessageBoxW(
                Some(window),
                &about,
                w!("About Muse"),
                MB_OK | MB_ICONINFORMATION,
            )
        };
    });
}

/// There's only one window.
pub fn bring_all_to_front() {}

/// Flashes the taskbar button until someone comes to Muse, if they aren't already there.
pub fn ask_for_attention() {
    let how = FLASHWINFO {
        cbSize: size_of::<FLASHWINFO>() as u32,
        hwnd: WINDOW.get(),
        dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
        ..Default::default()
    };
    // SAFETY: a description of ours; a window that has gone is refused.
    unsafe { _ = FlashWindowEx(&how) };
}

/// Until it next moves, when Windows asks the window for one again.
pub fn hide_mouse() {
    // SAFETY: no cursor is allowed.
    unsafe { SetCursor(None) };
}

// MARK: - Browsers

/// What each of [`BROWSERS`] has for a program. Chrome and Chromium share a name.
const PROGRAMS: [&str; 6] = [
    "chrome.exe",
    "Arc.exe",
    "brave.exe",
    "msedge.exe",
    "vivaldi.exe",
    "chromium.exe",
];

fn browser_name(program: &Path) -> String {
    let file = program.file_name().unwrap_or_default().to_string_lossy();
    let known = PROGRAMS.iter().position(|p| p.eq_ignore_ascii_case(&file));
    let chromium = program
        .components()
        .any(|part| part.as_os_str().eq_ignore_ascii_case("Chromium"));
    match known {
        Some(0) if chromium => "Chromium".into(),
        Some(n) => BROWSERS[n].into(),
        None => program
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    }
}

/// What opens web pages.
pub fn default_browser() -> Option<Browser> {
    let mut length = 0;
    let mut ask = |to: Option<PWSTR>| {
        // SAFETY: asks for the length first, then gives that much room.
        unsafe {
            AssocQueryStringW(
                ASSOCF_IS_PROTOCOL,
                ASSOCSTR_EXECUTABLE,
                w!("https"),
                w!("open"),
                to,
                &mut length,
            )
        }
        .is_ok()
        .then_some(length as usize)
    };
    let mut path = vec![0; ask(None)?];
    ask(Some(PWSTR(path.as_mut_ptr())))?;
    let path = path.split(|unit| *unit == 0).next()?;
    let path = PathBuf::from(String::from_utf16_lossy(path));
    Some(Browser {
        name: browser_name(&path),
        path,
    })
}

/// Where the browser of that name says it is, if it's installed.
pub fn find_browser(name: &str) -> Option<PathBuf> {
    let program = PROGRAMS[BROWSERS.iter().position(|b| *b == name)?];
    let key = HSTRING::from(format!(
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\{program}"
    ));
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .find_map(|root| {
            let mut path = vec![0u16; 1024];
            let mut length = (path.len() * 2) as u32;
            let to = Some(path.as_mut_ptr().cast());
            // SAFETY: says how much room there is.
            unsafe {
                RegGetValueW(
                    root,
                    &key,
                    PCWSTR::null(),
                    RRF_RT_REG_SZ,
                    None,
                    to,
                    Some(&mut length),
                )
            }
            .ok()
            .ok()?;
            let path = path.split(|unit| *unit == 0).next()?;
            let path = String::from_utf16_lossy(path);
            Some(PathBuf::from(path.trim_matches('"'))).filter(|path| path.exists())
        })
}

/// Has `app` open an address, whichever browser is the usual one.
pub fn open_with(app: &Path, address: &str) -> std::io::Result<()> {
    std::process::Command::new(app).arg(address).spawn()?;
    Ok(())
}

// MARK: - Choosing files

fn choose_files(folders: bool, several: bool, cx: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    let (say, heard) = oneshot::channel();
    let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: !folders,
        directories: folders,
        multiple: several,
        prompt: None,
    });
    cx.foreground_executor()
        .spawn(async move {
            match chosen.await {
                Ok(Ok(Some(files))) => _ = say.send(files),
                Ok(Err(e)) => log::warn!("couldn't ask for files: {e:#}"),
                _ => {}
            }
        })
        .detach();
    heard
}

/// Windows has one panel for files and another for folders.
pub fn ask_for_files(cx: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    choose_files(false, true, cx)
}

pub fn ask_for_folders(cx: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    choose_files(true, true, cx)
}

pub fn ask_for_library(cx: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    choose_files(false, false, cx)
}

pub fn ask_where_to_export(name: &str, cx: &App) -> oneshot::Receiver<PathBuf> {
    let (say, heard) = oneshot::channel();
    let home = std::env::home_dir().unwrap_or_default();
    let documents = home.join("Documents");
    let start = if documents.is_dir() { documents } else { home };
    let chosen = cx.prompt_for_new_path(&start, Some(name));
    cx.foreground_executor()
        .spawn(async move {
            match chosen.await {
                Ok(Ok(Some(to))) => _ = say.send(to),
                Ok(Err(e)) => log::warn!("couldn't ask where to export: {e:#}"),
                _ => {}
            }
        })
        .detach();
    heard
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noon on the 30th of December 2026, UTC, which is that day almost everywhere.
    const NOON: i64 = 1_798_632_000_000;

    #[test]
    fn dates_in_this_language() {
        // GitHub's machines are in American English.
        if language() != "en-US" {
            return;
        }
        assert_eq!(short_date("2026-12-30 10:00:00"), "12/30/2026");
        assert_eq!(short_date("2026-03-05"), "3/5/2026");
        assert_eq!(short_date("nonsense"), "Invalid Date");
        assert_eq!(short_date("2026-13-45"), "Invalid Date");
        assert_eq!(
            day(NOON - 400 * 24 * 60 * 60 * 1000),
            Day::Other("Nov 25".into())
        );
        let time = time(NOON);
        assert!(time.ends_with(" AM") || time.ends_with(" PM"), "{time}");
    }

    #[test]
    fn today_and_yesterday() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let now = now.as_millis() as i64;
        assert_eq!(day(now), Day::Today);
        assert_eq!(day(now - 24 * 60 * 60 * 1000), Day::Yesterday);
    }

    #[test]
    fn sorts_as_people_do() {
        let mut names = ["b", "É", "a", "e", "Z"];
        names.sort_by(|a, b| in_order(a, b));
        assert_eq!(names, ["a", "b", "e", "É", "Z"]);
    }

    #[test]
    fn names_browsers() {
        for (path, name) in [
            (
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                "Google Chrome",
            ),
            (
                r"C:\Users\a\AppData\Local\Chromium\Application\chrome.exe",
                "Chromium",
            ),
            (
                r"C:\Program Files (x86)\Microsoft\Edge\Application\MSEDGE.EXE",
                "Microsoft Edge",
            ),
            (r"C:\Program Files\Mozilla Firefox\firefox.exe", "firefox"),
        ] {
            assert_eq!(browser_name(Path::new(path)), name);
        }
    }

    #[test]
    fn a_window_fits_the_screen() {
        let small = Bounds::new(point(px(0.), px(40.)), size(px(1024.), px(720.)));
        let inside = fitted(size(px(1400.), px(900.)), small);
        assert_eq!(inside.size, within(small.size));
        assert_eq!(inside.center(), small.center());
        let big = Bounds::new(point(px(0.), px(0.)), size(px(2560.), px(1400.)));
        let whole = size(px(1400.), px(900.));
        assert_eq!(fitted(whole, big).size, within(whole));
    }

    #[test]
    fn the_frame_is_left_out() {
        let inside = within(size(px(1400.), px(900.)));
        assert!(
            inside.width < px(1400.) && inside.width > px(1370.),
            "{inside:?}"
        );
        assert!(
            inside.height < px(880.) && inside.height > px(840.),
            "{inside:?}"
        );
    }
}
