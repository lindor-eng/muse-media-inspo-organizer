//! The "Send to Muse" browser extension. Browsers don't install one from outside their stores, but
//! will load a folder, and can't look inside the app for it. So it's copied out at every launch,
//! which updates it along with Muse.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

const NAME: &str = "browser-extension";
/// Browsers that load extensions from a folder, and know `chrome://extensions`.
pub const BROWSERS: [&str; 6] = [
    "Google Chrome",
    "Arc",
    "Brave Browser",
    "Microsoft Edge",
    "Vivaldi",
    "Chromium",
];
pub const EXTENSIONS_PAGE: &str = "chrome://extensions";

/// Where the one people load is.
pub fn installed(user_data: &Path) -> PathBuf {
    user_data.join(NAME)
}

/// The first 128 bits of the hash of the key in its manifest, in the letters a to p. It's how the
/// capture server tells this extension from any other.
pub fn id(resources: &Path) -> Option<String> {
    let manifest = fs::read(resources.join(NAME).join("manifest.json"))
        .map_err(|e| log::warn!("couldn't read the extension's manifest: {e}"))
        .ok()?;
    let manifest: Value = serde_json::from_slice(&manifest).ok()?;
    let key = crate::base64::decode(manifest["key"].as_str()?);
    let letters = Sha256::digest(key)[..16]
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 15])
        .map(|half| char::from(b'a' + half))
        .collect();
    Some(letters)
}

/// Copies the one that came with this version over the installed one.
pub fn install(resources: &Path, user_data: &Path) -> io::Result<()> {
    copy(&resources.join(NAME), &installed(user_data))
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Browser {
    pub name: String,
    pub path: PathBuf,
}

/// The default browser if the extension works in it, otherwise the first that `find` has a place for.
pub fn browser(
    default: Option<Browser>,
    find: impl Fn(&str) -> Option<PathBuf>,
) -> Option<Browser> {
    default
        .filter(|b| BROWSERS.contains(&b.name.as_str()))
        .or_else(|| {
            BROWSERS.iter().find_map(|name| {
                Some(Browser {
                    name: (*name).into(),
                    path: find(name)?,
                })
            })
        })
}

/// What the dialog says under its title, "Add Send to Muse to your browser".
pub fn instructions(browser: Option<&Browser>, folder: &Path) -> String {
    let start = match browser {
        Some(browser) => format!("Muse will open {}'s Extensions page.", browser.name),
        None => "Muse couldn't find Chrome, Arc, Brave, Edge, or Vivaldi. In your browser, open chrome://extensions, then:".into(),
    };
    let choose = if cfg!(windows) {
        "2. Click Load unpacked, press Ctrl+L, paste, and press Enter. Then click Select Folder."
    } else {
        "2. Click Load unpacked, press ⌘⇧G, paste, and press Return. Then click Select."
    };
    format!(
        "{start}\n\n\
        1. Turn on Developer mode (top right of the Extensions page).\n\
        {choose}\n\
        3. Pin Send to Muse to your toolbar.\n\n\
        The folder path will be on your clipboard, ready to paste:\n\
        {}\n\n\
        Muse updates the extension when Muse updates. Restart your browser afterwards to load the new version.",
        folder.display()
    )
}
