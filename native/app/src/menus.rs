//! The menu bar, and what its items do to the window in front.

use gpui::{Action, App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, Window, actions};

use crate::choices::ZOOM_STEP;
use crate::grid::choose_files;
use crate::platform::{Smart, is_smart};
use crate::shell::Shell;
use crate::{input, platform};

actions!(
    muse,
    [
        About,
        Settings,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        ImportFiles,
        /// Only on Windows, which has separate panels for files and folders.
        ImportFolders,
        ExportLibrary,
        ImportLibrary,
        InstallExtension,
        UpdateModel,
        CheckForUpdates,
        ActualSize,
        ZoomIn,
        ZoomOut,
        FullScreen,
        Minimize,
        Zoom,
        BringAllToFront,
        ShowSubstitutions,
        StopSpeaking,
    ]
);

/// Does something to the window in front, if there is one.
fn in_front<A: Action>(cx: &mut App, act: fn(&mut Shell, &mut Window, &mut gpui::Context<Shell>)) {
    cx.on_action(move |_: &A, cx| {
        // The window may be the one passing this on, and can't be reached until it has.
        cx.defer(move |cx| {
            let Some(window) = cx.active_window().or_else(crate::hidden_window(cx)) else {
                return;
            };
            let Some(window) = window.downcast::<Shell>() else {
                return;
            };
            if let Err(e) = window.update(cx, act) {
                log::warn!("a menu item found no window: {e}");
            }
        });
    });
}

fn zoom(shell: &mut Shell, by: Option<f32>, cx: &mut gpui::Context<Shell>) {
    shell.store.update(cx, |store, cx| {
        store.set_choices(
            |choices| choices.zoom = by.map_or(0., |by| choices.zoom + by),
            cx,
        )
    });
}

pub fn setup(cx: &mut App) {
    #[cfg(not(windows))]
    cx.bind_keys([
        KeyBinding::new("cmd-,", Settings, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-o", ImportFiles, None),
        KeyBinding::new("cmd-0", ActualSize, None),
        // The first is the one the menu shows.
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("ctrl-cmd-f", FullScreen, None),
        KeyBinding::new("cmd-m", Minimize, None),
        // Outside a text field these are for the window itself.
        KeyBinding::new("cmd-c", input::Copy, None),
        KeyBinding::new("cmd-v", input::Paste, None),
    ]);
    #[cfg(windows)]
    cx.bind_keys([
        KeyBinding::new("ctrl-,", Settings, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-o", ImportFiles, None),
        KeyBinding::new("ctrl-shift-o", ImportFolders, None),
        KeyBinding::new("ctrl-0", ActualSize, None),
        // The first is the one the menu shows.
        KeyBinding::new("ctrl-+", ZoomIn, None),
        KeyBinding::new("ctrl-=", ZoomIn, None),
        KeyBinding::new("ctrl--", ZoomOut, None),
        KeyBinding::new("f11", FullScreen, None),
        KeyBinding::new("ctrl-m", Minimize, None),
        // Outside a text field these are for the window itself.
        KeyBinding::new("ctrl-c", input::Copy, None),
        KeyBinding::new("ctrl-v", input::Paste, None),
    ]);
    input::bind(cx);

    cx.on_action(|_: &About, _| platform::show_about());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &BringAllToFront, _| platform::bring_all_to_front());
    cx.on_action(|_: &ShowSubstitutions, _| platform::show_substitutions());
    in_front::<Settings>(cx, |shell, _, cx| {
        shell
            .store
            .update(cx, |store, cx| store.open_settings(None, cx))
    });
    in_front::<ImportFiles>(cx, |shell, _, cx| choose_files(&shell.store, cx));
    #[cfg(windows)]
    in_front::<ImportFolders>(cx, |shell, _, cx| {
        crate::grid::import_chosen(&shell.store, platform::ask_for_folders(cx), cx)
    });
    in_front::<input::Paste>(cx, |shell, _, cx| shell.paste(cx));
    in_front::<ActualSize>(cx, |shell, _, cx| zoom(shell, None, cx));
    in_front::<ZoomIn>(cx, |shell, _, cx| zoom(shell, Some(ZOOM_STEP), cx));
    in_front::<ZoomOut>(cx, |shell, _, cx| zoom(shell, Some(-ZOOM_STEP), cx));
    in_front::<FullScreen>(cx, |_, window, _| window.toggle_fullscreen());
    in_front::<Minimize>(cx, |_, window, _| window.minimize_window());
    in_front::<Zoom>(cx, |_, window, _| window.zoom_window());
    in_front::<ExportLibrary>(cx, |shell, _, cx| {
        shell
            .bundles
            .update(cx, |bundles, cx| bundles.choose_export(cx))
    });
    in_front::<ImportLibrary>(cx, |shell, _, cx| {
        shell
            .bundles
            .update(cx, |bundles, cx| bundles.choose_import(cx))
    });
    in_front::<InstallExtension>(cx, |shell, window, cx| {
        let muse = shell.store.read(cx).muse.clone();
        crate::extension::offer(&muse, window, cx);
    });
    in_front::<UpdateModel>(cx, |shell, _, cx| {
        shell.models.update(cx, |models, cx| models.open(cx))
    });
    in_front::<CheckForUpdates>(cx, |shell, _, cx| {
        shell.updating.update(cx, |updating, cx| updating.check(cx))
    });

    show(cx);
}

/// Puts the menus up, with ticks by what's switched on.
pub fn show(cx: &mut App) {
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu::new(name).items(items);
    let line = MenuItem::separator;
    if cfg!(windows) {
        cx.set_menus([
            menu(
                "File",
                vec![
                    MenuItem::action("Import Files…", ImportFiles),
                    MenuItem::action("Import Folders…", ImportFolders),
                    line(),
                    MenuItem::action("Export Library…", ExportLibrary),
                    MenuItem::action("Import Library…", ImportLibrary),
                    line(),
                    MenuItem::action("Install Browser Extension…", InstallExtension),
                    line(),
                    MenuItem::action("Settings…", Settings),
                    line(),
                    MenuItem::action("Exit", Quit),
                ],
            ),
            menu(
                "Edit",
                vec![
                    MenuItem::action("Undo", input::Undo),
                    MenuItem::action("Redo", input::Redo),
                    line(),
                    MenuItem::action("Cut", input::Cut),
                    MenuItem::action("Copy", input::Copy),
                    MenuItem::action("Paste", input::Paste),
                    MenuItem::action("Paste and Match Style", input::PastePlain),
                    MenuItem::action("Delete", input::Delete),
                    line(),
                    MenuItem::action("Select All", input::SelectAll),
                ],
            ),
            menu(
                "View",
                vec![
                    MenuItem::action("Actual Size", ActualSize),
                    MenuItem::action("Zoom In", ZoomIn),
                    MenuItem::action("Zoom Out", ZoomOut),
                    line(),
                    MenuItem::action("Toggle Full Screen", FullScreen),
                ],
            ),
            menu(
                "Window",
                vec![
                    MenuItem::action("Minimize", Minimize),
                    MenuItem::action("Maximize", Zoom),
                ],
            ),
            menu(
                "Help",
                vec![
                    MenuItem::action("Update AI Model…", UpdateModel),
                    MenuItem::action("Check for Updates…", CheckForUpdates),
                    line(),
                    MenuItem::action("About Muse", About),
                ],
            ),
        ]);
        return;
    }
    cx.set_menus([
        menu(
            "Muse",
            vec![
                MenuItem::action("About Muse", About),
                line(),
                MenuItem::action("Settings…", Settings),
                line(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                line(),
                MenuItem::action("Hide Muse", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                line(),
                MenuItem::action("Quit Muse", Quit),
            ],
        ),
        menu(
            "File",
            vec![
                MenuItem::action("Import Files or Folders…", ImportFiles),
                line(),
                MenuItem::action("Export Library…", ExportLibrary),
                MenuItem::action("Import Library…", ImportLibrary),
                line(),
                MenuItem::action("Install Browser Extension…", InstallExtension),
                line(),
                MenuItem::action("Update AI Model…", UpdateModel),
                MenuItem::action("Check for Updates…", CheckForUpdates),
            ],
        ),
        menu(
            "Edit",
            vec![
                MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
                MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
                line(),
                MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
                MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
                MenuItem::action("Paste and Match Style", input::PastePlain),
                MenuItem::action("Delete", input::Delete),
                MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
                line(),
                MenuItem::submenu(menu(
                    "Substitutions",
                    vec![
                        MenuItem::action("Show Substitutions", ShowSubstitutions),
                        line(),
                        MenuItem::action("Smart Quotes", input::SmartQuotes)
                            .checked(is_smart(Smart::Quotes)),
                        MenuItem::action("Smart Dashes", input::SmartDashes)
                            .checked(is_smart(Smart::Dashes)),
                        MenuItem::action("Text Replacement", input::TextReplacement)
                            .checked(is_smart(Smart::Replacement)),
                    ],
                )),
                MenuItem::submenu(menu(
                    "Speech",
                    vec![
                        MenuItem::action("Start Speaking", input::StartSpeaking),
                        MenuItem::action("Stop Speaking", StopSpeaking),
                    ],
                )),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Actual Size", ActualSize),
                MenuItem::action("Zoom In", ZoomIn),
                MenuItem::action("Zoom Out", ZoomOut),
                line(),
                MenuItem::action("Toggle Full Screen", FullScreen),
            ],
        ),
        menu(
            "Window",
            vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
                line(),
                MenuItem::action("Bring All to Front", BringAllToFront),
            ],
        ),
    ]);
}
