//! This computer's own settings, in `preferences.json` beside the library rather than in it: they
//! don't sync, and aren't in a `.muse` export.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::Serialize;
use serde_json::{Map, Value};

/// Days in the Trash before something is deleted for good; 0 is never.
pub const TRASH_DAYS: [u32; 4] = [0, 7, 30, 90];

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    /// Milliseconds since 1970.
    pub at: i64,
    pub up_to_date: bool,
    pub latest_version: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    pub check_updates_on_launch: bool,
    /// One of [`TRASH_DAYS`].
    pub empty_trash_after_days: u32,
    /// Have the AI describe new imports.
    pub describe_imports: bool,
    /// Listen for the browser extension,
    pub accept_captures: bool,
    /// and put what it sends on this board.
    pub capture_folder_id: Option<String>,
    pub last_update_check: Option<UpdateCheck>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            check_updates_on_launch: true,
            empty_trash_after_days: 0,
            describe_imports: true,
            accept_captures: true,
            capture_folder_id: None,
            last_update_check: None,
        }
    }
}

impl Preferences {
    /// Anything missing or not what it should be gets its default.
    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        let Ok(Value::Object(saved)) = serde_json::from_str(text) else {
            return prefs;
        };
        let on = |key: &str, default| saved.get(key).and_then(Value::as_bool).unwrap_or(default);
        prefs.check_updates_on_launch = on("checkUpdatesOnLaunch", true);
        prefs.describe_imports = on("describeImports", true);
        prefs.accept_captures = on("acceptCaptures", true);
        let days = saved.get("emptyTrashAfterDays").and_then(Value::as_f64);
        prefs.empty_trash_after_days = TRASH_DAYS
            .into_iter()
            .find(|&d| days == Some(f64::from(d)))
            .unwrap_or(0);
        prefs.capture_folder_id = text_in(&saved, "captureFolderId");
        prefs.last_update_check = saved
            .get("lastUpdateCheck")
            .and_then(Value::as_object)
            .and_then(|check| {
                Some(UpdateCheck {
                    at: check.get("at")?.as_f64()? as i64,
                    up_to_date: check
                        .get("upToDate")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    latest_version: text_in(check, "latestVersion"),
                    error: text_in(check, "error"),
                })
            });
        prefs
    }
}

fn text_in(from: &Map<String, Value>, key: &str) -> Option<String> {
    from.get(key).and_then(Value::as_str).map(str::to_owned)
}

pub struct PreferencesFile {
    path: PathBuf,
    now: Preferences,
}

impl PreferencesFile {
    pub fn open(user_data: &Path) -> Self {
        let path = user_data.join("preferences.json");
        let now = std::fs::read_to_string(&path)
            .map(|t| Preferences::parse(&t))
            .unwrap_or_default();
        Self { path, now }
    }

    pub fn get(&self) -> &Preferences {
        &self.now
    }

    /// The change holds until Muse quits even if it can't be saved.
    pub fn change(&mut self, change: impl FnOnce(&mut Preferences)) -> &Preferences {
        change(&mut self.now);
        if !TRASH_DAYS.contains(&self.now.empty_trash_after_days) {
            self.now.empty_trash_after_days = 0;
        }
        if let Err(e) = self.save() {
            log::warn!("couldn't save preferences: {e}");
        }
        &self.now
    }

    fn save(&self) -> Result<()> {
        let partial = self.path.with_extension("json.tmp");
        std::fs::write(&partial, serde_json::to_string_pretty(&self.now)?)?;
        std::fs::rename(&partial, &self.path)?;
        Ok(())
    }
}
