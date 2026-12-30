//! Icons, built into the program.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub struct Assets;

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let found = ICONS.binary_search_by_key(&path, |(name, _)| name);
        Ok(found.ok().map(|n| Cow::Borrowed(ICONS[n].1)))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(name, _)| (*name).into()).collect())
    }
}
