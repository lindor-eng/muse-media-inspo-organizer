//! What a script can ask of the window and menu bar as AppKit has them.

use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyObject, Bool, Imp, Sel};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationDelegate as _, NSEventModifierFlags, NSMenu, NSWindow, NSWorkspace,
    NSWorkspaceDidWakeNotification,
};
use serde_json::{Value, json};

use crate::platform::view;

fn keys(key: &str, with: NSEventModifierFlags) -> String {
    let held: String = [
        (NSEventModifierFlags::Control, '⌃'),
        (NSEventModifierFlags::Option, '⌥'),
        (NSEventModifierFlags::Shift, '⇧'),
        (NSEventModifierFlags::Command, '⌘'),
    ]
    .iter()
    .filter_map(|(flag, sign)| with.contains(*flag).then_some(*sign))
    .collect();
    format!("{held}{}", key.to_uppercase())
}

fn items(menu: &NSMenu) -> Vec<Value> {
    menu.itemArray()
        .iter()
        .filter(|item| !item.isHidden())
        .map(|item| {
            let name = item.title().to_string();
            if item.isSeparatorItem() {
                return json!("-");
            }
            // AppKit fills in Services by itself.
            if let Some(inside) = item.submenu().filter(|_| name != "Services") {
                return json!([vec![json!(name)], items(&inside)].concat());
            }
            let key = item.keyEquivalent().to_string();
            if key.is_empty() {
                return json!(name);
            }
            json!(format!(
                "{name} {}",
                keys(&key, item.keyEquivalentModifierMask())
            ))
        })
        .collect()
}

pub fn about(window: &gpui::Window) -> Option<Value> {
    let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
    let window = view(window).window()?;
    let size = window.frame().size;
    let mut least = window.frame();
    least.size = window.contentMinSize();
    let least = window.frameRectForContentRect(least).size;
    Some(json!({
        "size": [size.width, size.height],
        "least": [least.width, least.height],
        "title": window.title().to_string(),
        "menus": items(&*app.mainMenu()?),
    }))
}

/// Tells this program alone what macOS tells every one after the computer has been asleep.
pub fn wake() {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: the name is AppKit's own, and nothing goes with it.
    unsafe { center.postNotificationName_object(NSWorkspaceDidWakeNotification, None) };
}

/// As the red button does.
pub fn close(window: &gpui::Window) {
    if let Some(window) = view(window).window() {
        window.performClose(None);
    }
}

/// As a click on the icon in the Dock does.
pub fn reopen() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    if let Some(delegate) = app.delegate() {
        delegate.applicationShouldHandleReopen_hasVisibleWindows(&app, false);
    }
}

extern "C-unwind" fn yes(_: &AnyObject, _: Sel) -> Bool {
    Bool::YES
}

/// Has the window think it's in front, as 1.6.0's does under test. Fields that close when they lose
/// the keyboard only hear of it in the window in front.
pub fn act_in_front(window: &gpui::Window) -> impl FnOnce() + use<> {
    let window = view(window).window();
    move || {
        if let Some(window) = window {
            tell(&window);
        }
    }
}

fn tell(window: &NSWindow) {
    let class = std::ptr::from_ref(window.class()).cast_mut();
    // SAFETY: it's what `isKeyWindow` is: no arguments, and a `BOOL` back. Adding it to GPUI's own
    // class leaves every other window alone, and does nothing the second time.
    unsafe {
        let does: extern "C-unwind" fn(&AnyObject, Sel) -> Bool = yes;
        let does = std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel) -> Bool, Imp>(does);
        class_addMethod(class, sel!(isKeyWindow), does, c"B@:".as_ptr());
        let _: () = msg_send![window, becomeKeyWindow];
    }
}
