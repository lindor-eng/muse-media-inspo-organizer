//! Muse without its window.

pub mod ai;
pub mod bundle;
pub mod color_index;
pub mod db;
pub mod drag;
pub mod import;
pub mod media;
mod muse;
pub mod palette;
pub mod phash;
pub mod pictures;
pub mod preferences;
pub mod queue;
pub mod scan;
pub mod sync;
mod time;
pub mod video;
mod vips;

pub use muse::{Event, Events, Muse, Work};
