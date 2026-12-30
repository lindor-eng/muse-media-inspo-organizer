//! Sync's own settings, in `sync.json`. They aren't in the library, which is what gets exported: the
//! group's key must never travel that way, and in here it's sealed.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Config {
    pub enabled: bool,
    /// Empty is the computer's own.
    pub name: String,
    pub group: Option<Group>,
    /// By device id, as are the cursors.
    pub peers: BTreeMap<String, Known>,
    pub cursors: BTreeMap<String, Cursor>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub sealed_key: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Known {
    pub name: String,
    /// Milliseconds since 1970.
    pub last_synced_at: Option<i64>,
}

/// How far through that computer's changes this library has got.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Cursor {
    pub epoch: String,
    pub seq: i64,
}

impl Config {
    /// What can't be read is left out, rather than all of it being lost.
    pub fn load(file: &Path) -> Self {
        let saved: Value = fs::read(file)
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        fn each<T: serde::de::DeserializeOwned>(from: &Value) -> BTreeMap<String, T> {
            let entries = from.as_object().into_iter().flatten();
            entries
                .filter_map(|(id, v)| Some((id.clone(), T::deserialize(v).ok()?)))
                .collect()
        }
        Self {
            enabled: saved["enabled"] == true,
            name: saved["name"].as_str().unwrap_or_default().into(),
            group: Group::deserialize(&saved["group"]).ok(),
            peers: each(&saved["peers"]),
            cursors: each(&saved["cursors"]),
        }
    }

    /// Whole or not at all, and only for this person to read.
    pub fn save(&self, file: &Path) -> Result<()> {
        let partial = file.with_extension(format!("json.{}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(&partial)?
            .write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        fs::rename(&partial, file)?;
        Ok(())
    }
}
