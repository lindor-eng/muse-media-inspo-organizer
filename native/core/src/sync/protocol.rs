//! What two Muses say to each other: version 1, as in 1.6.0.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const VERSION: u32 = 1;

/// In the order they're applied: each can refer to the ones before it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Table {
    Folders,
    Images,
    ImageTags,
}

impl Table {
    pub fn name(self) -> &'static str {
        match self {
            Self::Folders => "folders",
            Self::Images => "images",
            Self::ImageTags => "image_tags",
        }
    }
}

/// A row as it now is, and which version that is.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Row {
    pub tbl: Table,
    pub key: String,
    pub version: i64,
    /// The computer that made this version.
    pub origin: String,
    pub deleted: bool,
    /// Its columns. A picture's come with its colours and embedding, and its files by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl Row {
    pub fn text(&self, column: &str) -> Option<&str> {
        self.data.as_ref()?.get(column)?.as_str()
    }

    pub fn number(&self, column: &str) -> Option<f64> {
        self.data.as_ref()?.get(column)?.as_f64()
    }

    /// Whether it's a picture that's still there.
    pub fn is_picture(&self) -> bool {
        self.tbl == Table::Images && !self.deleted && self.data.is_some()
    }
}

#[derive(Deserialize, Serialize)]
pub struct Page {
    /// Another when the sender's log starts over, which makes any place in it meaningless.
    pub epoch: String,
    pub rows: Vec<Row>,
    /// Ask for what comes after this next.
    pub next: i64,
    /// The newest the sender has.
    pub latest: i64,
    pub more: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct Reference {
    pub tbl: Table,
    pub key: String,
}

/// What each says about itself on the network.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Advertisement {
    pub id: String,
    pub name: String,
    /// Of its group; empty if it isn't in one.
    pub tag: String,
    pub v: String,
}

/// What the one asking to pair gets once both people agree.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub group_id: String,
    /// In base64.
    pub group_key: String,
    pub device: String,
    pub name: String,
    pub members: Vec<Member>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub device_id: String,
    pub name: String,
}

/// Files are named by the hash of what's in them. No other name is asked for or answered, so none
/// can lead out of the library.
pub fn is_file_name(name: &str) -> bool {
    let (hash, extension) = name
        .split_once('.')
        .map_or((name, None), |(h, e)| (h, Some(e)));
    super::crypto::is_hex(hash, 64)
        && extension.is_none_or(|e| {
            (1..=8).contains(&e.len())
                && e.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let hash = "0123456789abcdef".repeat(4);
        assert!(is_file_name(&hash) && is_file_name(&format!("{hash}.webp")));
        for bad in [
            "",
            ".png",
            "../library.db",
            &format!("{hash}."),
            &format!("{hash}.PNG"),
            &format!("{hash}.a.b"),
            &format!("{hash}/x"),
            &hash.to_uppercase(),
        ] {
            assert!(!is_file_name(bad), "{bad}");
        }
    }
}
