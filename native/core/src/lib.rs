//! Muse without its window.

pub mod ai;
pub mod base64;
pub mod bundle;
pub mod capture;
pub mod color_index;
pub mod db;
pub mod drag;
pub mod extension;
pub mod http;
pub mod import;
pub mod media;
mod muse;
pub mod palette;
pub mod phash;
pub mod pictures;
pub mod preferences;
pub mod queue;
pub mod release_notes;
pub mod scan;
pub mod sync;
mod time;
pub mod updates;
pub mod video;
mod vips;

pub use muse::{AiStatus, Event, Events, LibraryInfo, Muse, Setup, Work};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub use rusqlite::Connection;
