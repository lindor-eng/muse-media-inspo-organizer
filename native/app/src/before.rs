//! How 1.6.0 was left looking, read from its browser's storage.

use std::fs;
use std::path::Path;

use rusty_leveldb::{DB, Options};
use serde_json::Value;

use crate::choices::Choices;

/// Whichever page this was, wherever Muse was installed.
const PAGE: &str = "/renderer/main_window/index.html";

/// What 1.6.0 had saved, if it was ever used here.
pub fn choices(user_data: &Path) -> Option<Choices> {
    let stored = user_data.join("Local Storage/leveldb");
    let mut choices = Choices::default();
    if stored.is_dir() {
        match kept(&stored) {
            Ok(kept) => kept.put_in(&mut choices),
            Err(e) => log::warn!("couldn't read how 1.6.0 looked: {e:#}"),
        }
    } else if !user_data.join("Preferences").is_file() {
        return None;
    }
    choices.zoom = zoom(user_data).unwrap_or(0.);
    Some(choices)
}

#[derive(Default)]
struct Kept {
    thumb_height: Option<String>,
    sidebar_width: Option<String>,
    boards_collapsed: Option<String>,
    tags_collapsed: Option<String>,
}

impl Kept {
    fn put_in(self, choices: &mut Choices) {
        let number =
            |text: Option<String>| text?.trim().parse().ok().filter(|n: &f32| n.is_finite());
        let default = Choices::default();
        choices.thumb_height = number(self.thumb_height).unwrap_or(default.thumb_height);
        choices.sidebar_width = number(self.sidebar_width).unwrap_or(default.sidebar_width);
        choices.boards_collapsed = self.boards_collapsed.as_deref() == Some("1");
        choices.tags_collapsed = self.tags_collapsed.as_deref() == Some("1");
    }
}

/// Reads a copy, as opening it writes to it and 1.6.0 may be gone back to.
fn kept(stored: &Path) -> anyhow::Result<Kept> {
    let copy = tempfile::tempdir()?;
    for file in fs::read_dir(stored)? {
        let file = file?;
        // The lock is only a lock, and the logs are for people.
        let name = file.file_name();
        if file.file_type()?.is_file() && !["LOCK", "LOG", "LOG.old"].iter().any(|n| name == *n) {
            fs::copy(file.path(), copy.path().join(name))?;
        }
    }
    let options = Options {
        create_if_missing: false,
        ..Options::default()
    };
    let mut stored = DB::open(copy.path(), options)?;
    let mut read = |name: &str| {
        let key = [b"_file://\0\x01", format!("muse:{name}").as_bytes()].concat();
        text(&stored.get(&key)?)
    };
    let kept = Kept {
        thumb_height: read("gridThumbHeight"),
        sidebar_width: read("sidebarWidth"),
        boards_collapsed: read("foldersCollapsed"),
        tags_collapsed: read("tagsCollapsed"),
    };
    stored.close()?;
    Ok(kept)
}

/// A first byte of 1 is for Latin-1, which numbers always are, and 0 for UTF-16.
fn text(value: &[u8]) -> Option<String> {
    let (1, text) = value.split_first().map(|(kind, text)| (*kind, text))? else {
        return None;
    };
    Some(text.iter().map(|byte| *byte as char).collect())
}

fn zoom(user_data: &Path) -> Option<f32> {
    let preferences = fs::read(user_data.join("Preferences")).ok()?;
    let preferences: Value = serde_json::from_slice(&preferences).ok()?;
    let sessions = preferences["partition"]["per_host_zoom_levels"].as_object()?;
    let mut pages = sessions.values().filter_map(Value::as_object).flatten();
    let (_, level) = pages.find(|(page, _)| page.ends_with(PAGE))?;
    Some(level.as_f64()? as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(folder: &Path, pairs: &[(&str, &str)], crowded: bool) {
        let stored = folder.join("Local Storage/leveldb");
        fs::create_dir_all(&stored).unwrap();
        let mut db = DB::open(
            &stored,
            Options {
                compressor: 1,
                ..Options::default()
            },
        )
        .unwrap();
        for (name, value) in pairs {
            let key = [b"_file://\0\x01", name.as_bytes()].concat();
            db.put(&key, &[&[1], value.as_bytes()].concat()).unwrap();
        }
        if crowded {
            // Enough to have it moved from its log into tables.
            for n in 0..6000u32 {
                db.put(format!("zz{n}").as_bytes(), &n.to_le_bytes().repeat(256))
                    .unwrap();
            }
        }
        db.flush().unwrap();
        db.close().unwrap();
    }

    #[test]
    fn reads_what_the_browser_kept() {
        for crowded in [false, true] {
            let folder = tempfile::tempdir().unwrap();
            let pairs = [
                ("muse:gridThumbHeight", "250"),
                ("muse:sidebarWidth", "301"),
                ("muse:foldersCollapsed", "1"),
                ("muse:tagsCollapsed", "0"),
            ];
            saved(folder.path(), &pairs, crowded);
            let page =
                format!("file:///Applications/Muse.app/Contents/Resources/app.asar/.vite{PAGE}");
            let zoomed = serde_json::json!({
                "partition": { "per_host_zoom_levels": { "2601": { "file:///other.html": 3.0, page: -1.5 } } }
            });
            fs::write(folder.path().join("Preferences"), zoomed.to_string()).unwrap();
            let expected = Choices {
                thumb_height: 250.,
                sidebar_width: 301.,
                boards_collapsed: true,
                tags_collapsed: false,
                zoom: -1.5,
            };
            assert_eq!(choices(folder.path()), Some(expected));
        }
    }

    #[test]
    fn makes_do_without() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(choices(folder.path()), None);
        saved(folder.path(), &[("muse:sidebarWidth", "wide")], false);
        assert_eq!(choices(folder.path()), Some(Choices::default()));
        fs::write(
            folder.path().join("Local Storage/leveldb/CURRENT"),
            "nonsense\n",
        )
        .unwrap();
        assert_eq!(choices(folder.path()), Some(Choices::default()));
    }
}
