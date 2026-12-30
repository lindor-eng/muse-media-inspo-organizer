//! How someone likes the window, kept between launches. 1.6.0 kept these in its browser's storage.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const THUMB_MIN: f32 = 96.;
pub const THUMB_MAX: f32 = 360.;
pub const SIDEBAR_MIN: f32 = 180.;
pub const SIDEBAR_MAX: f32 = 480.;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Choices {
    pub thumb_height: f32,
    pub sidebar_width: f32,
    pub boards_collapsed: bool,
    pub tags_collapsed: bool,
    /// Steps of the View menu's zoom, each 1.2 times the last.
    pub zoom: f32,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            thumb_height: 192.,
            sidebar_width: 240.,
            boards_collapsed: false,
            tags_collapsed: false,
            zoom: 0.,
        }
    }
}

fn file(user_data: &Path) -> PathBuf {
    user_data.join("interface.json")
}

impl Choices {
    pub fn load(user_data: &Path) -> Self {
        let mut choices: Self = fs::read(file(user_data))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        choices.thumb_height = choices.thumb_height.round().clamp(THUMB_MIN, THUMB_MAX);
        choices.sidebar_width = choices
            .sidebar_width
            .round()
            .clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        choices
    }

    pub fn save(&self, user_data: &Path) {
        let written = serde_json::to_vec_pretty(self)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| Ok(fs::write(file(user_data), bytes)?));
        if let Err(e) = written {
            log::warn!("couldn't save how the window looks: {e}");
        }
    }

    pub fn scale(&self) -> f32 {
        1.2f32.powf(self.zoom)
    }
}
