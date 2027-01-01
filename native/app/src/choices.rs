//! How someone likes the window, kept between launches. 1.6.0 kept these in its browser's storage.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::before;

pub const THUMB_MIN: f32 = 96.;
pub const THUMB_MAX: f32 = 360.;
pub const SIDEBAR_MIN: f32 = 180.;
pub const SIDEBAR_MAX: f32 = 480.;
/// How far the View menu zooms, either way, and by how much at a time.
pub const ZOOM_MOST: f32 = 10.;
pub const ZOOM_STEP: f32 = 0.5;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Choices {
    pub thumb_height: f32,
    pub sidebar_width: f32,
    pub boards_collapsed: bool,
    pub tags_collapsed: bool,
    /// Each one is 1.2 times larger than the last, as browsers have it.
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
        let saved = fs::read(file(user_data));
        let first = saved.is_err();
        let saved = saved
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let before = || first.then(|| before::choices(user_data)).flatten();
        let mut choices: Self = saved.or_else(before).unwrap_or_default();
        choices.settle();
        if first {
            // So what 1.6.0 is left looking like after this is its own business.
            choices.save(user_data);
        }
        choices
    }

    /// Brings everything within what the window allows.
    pub fn settle(&mut self) {
        self.thumb_height = self.thumb_height.round().clamp(THUMB_MIN, THUMB_MAX);
        self.sidebar_width = self.sidebar_width.round().clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.zoom = self.zoom.clamp(-ZOOM_MOST, ZOOM_MOST);
    }

    pub fn save(&self, user_data: &Path) {
        let written = serde_json::to_vec_pretty(self)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| Ok(fs::write(file(user_data), bytes)?));
        if let Err(e) = written {
            log::warn!("couldn't save how the window looks: {e}");
        }
    }

    /// How much larger than usual everything is.
    pub fn scale(&self) -> f32 {
        1.2f32.powf(self.zoom)
    }
}
