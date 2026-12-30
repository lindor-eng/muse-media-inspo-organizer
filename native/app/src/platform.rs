//! What the window needs from the computer it's on.

use std::path::PathBuf;

use gpui::{Pixels, Point};

#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod system;
#[cfg(not(target_os = "macos"))]
#[path = "elsewhere.rs"]
mod system;

pub use system::*;

/// What was let go of over the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Dropped {
    Files(Vec<PathBuf>),
    Web(Web),
}

/// What a browser puts with something dragged from a page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Web {
    pub addresses: Vec<String>,
    pub html: Option<String>,
    pub text: Option<String>,
}

/// A drag over the window, whoever's it is.
#[derive(Clone, Debug, PartialEq)]
pub enum Drag {
    /// `importable` is whether it looks like more than words.
    Over {
        at: Point<Pixels>,
        importable: bool,
    },
    Left,
    Dropped {
        at: Point<Pixels>,
        what: Dropped,
    },
    /// One that began here is over, wherever it went.
    Ended,
}

/// When something was, as said in a sentence.
#[derive(Clone, Debug, PartialEq)]
pub enum Day {
    Today,
    Yesterday,
    /// "Mar 13".
    Other(String),
}

/// What macOS can do to words as they're typed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Smart {
    Quotes,
    Dashes,
    Replacement,
}

/// What could go in place of some of the words typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Substitute {
    /// In UTF-16.
    pub range: std::ops::Range<usize>,
    pub with: String,
    /// Whether it's to be shown first, and can be refused.
    pub offered: bool,
}

pub fn is_address(text: &str) -> bool {
    let starts = |with: &str| {
        text.get(..with.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(with))
    };
    starts("http://") || starts("https://") || text.starts_with("data:")
}

impl Web {
    /// The pictures' addresses: those given as such, then any in the page's own text.
    pub fn pictures(&self) -> Vec<String> {
        let trimmed = self
            .addresses
            .iter()
            .map(|address| address.trim().to_string());
        let mut found: Vec<_> = trimmed
            .filter(|address| !address.is_empty() && !address.starts_with('#'))
            .collect();
        if found.is_empty() {
            found = self.html.as_deref().map(image_sources).unwrap_or_default();
        }
        if found.is_empty() {
            found.extend(self.text.as_deref().map(|text| text.trim().to_string()));
        }
        found.retain(|address| is_address(address));
        found
    }
}

/// Every `<img … src="…">`.
fn image_sources(html: &str) -> Vec<String> {
    // Lowered byte for byte, so places in one are places in the other.
    let lower = html.to_ascii_lowercase();
    let mut found = vec![];
    let mut at = 0;
    while let Some(start) = lower[at..].find("<img").map(|n| at + n + 4) {
        let end = lower[start..].find('>').map_or(lower.len(), |n| start + n);
        at = start;
        // The last in the tag, as 1.6.0 took.
        let sources = ["src=\"", "src='"]
            .map(|key| lower[start..end].rfind(key).map(|n| start + n + key.len()));
        let Some(from) = sources.into_iter().flatten().max() else {
            continue;
        };
        if let Some(length) = html[from..].find(['"', '\'']).filter(|length| *length > 0) {
            found.push(html[from..from + length].to_string());
            at = from + length;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web(addresses: &[&str], html: &str, text: &str) -> Vec<String> {
        let some = |text: &str| (!text.is_empty()).then(|| text.to_string());
        Web {
            addresses: addresses.iter().map(|a| a.to_string()).collect(),
            html: some(html),
            text: some(text),
        }
        .pictures()
    }

    #[test]
    fn finds_what_a_browser_dragged() {
        assert_eq!(
            web(
                &["# a note", " https://a.b/c.png "],
                "<img src='https://x'>",
                ""
            ),
            ["https://a.b/c.png"]
        );
        assert_eq!(
            web(
                &[],
                "<p><IMG alt=\"é\" src=\"https://x/é.jpg\"><img src='data:image/png;base64,AA'>",
                ""
            ),
            ["https://x/é.jpg", "data:image/png;base64,AA"]
        );
        assert_eq!(web(&[], "", " HTTPS://x/y "), ["HTTPS://x/y"]);
        assert!(web(&["file:///etc/hosts"], "", "words").is_empty());
        assert!(web(&[], "<img src=\"/relative.png\">", "").is_empty());
    }
}
