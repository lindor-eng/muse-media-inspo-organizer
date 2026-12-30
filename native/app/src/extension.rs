//! File › Install Browser Extension…, which Settings has too.

use gpui::{App, ClipboardItem, PromptLevel, Window, prelude::*};
use muse_core::Muse;
use muse_core::extension::{self, EXTENSIONS_PAGE};

use crate::platform;

/// Says what to do, then puts the folder on the clipboard and opens the browser's page for it.
pub fn offer(muse: &Muse, window: &mut Window, cx: &mut App) {
    let muse = muse.clone();
    let found = cx.background_spawn(async move {
        let folder = muse.install_extension();
        let mut places = vec!["/Applications".into()];
        places.extend(std::env::home_dir().map(|home| home.join("Applications")));
        (
            folder,
            extension::browser(platform::default_browser(), &places),
        )
    });
    window
        .spawn(cx, async move |cx| {
            let (folder, browser) = found.await;
            let does = match &browser {
                Some(browser) => format!("Open {}", browser.name),
                None => "Copy Folder Path".into(),
            };
            let about = extension::instructions(browser.as_ref(), &folder);
            let answer = cx.prompt(
                PromptLevel::Info,
                "Add Send to Muse to your browser",
                Some(&about),
                &[does.as_str(), "Cancel"],
            );
            if answer.await != Ok(0) {
                return;
            }
            let path = folder.to_string_lossy().into_owned();
            cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(path)))
                .ok();
            let Some(browser) = browser else { return };
            let app = browser.path.clone();
            let opened =
                cx.background_spawn(async move { platform::open_with(&app, EXTENSIONS_PAGE) });
            if let Err(e) = opened.await {
                log::warn!("couldn't open the extensions page: {e}");
                let about = format!(
                    "Open {EXTENSIONS_PAGE} in {} yourself. The folder path is already on your \
                     clipboard.",
                    browser.name
                );
                cx.prompt(
                    PromptLevel::Critical,
                    "Could not open your browser",
                    Some(&about),
                    &["OK"],
                )
                .await
                .ok();
            }
        })
        .detach();
}
