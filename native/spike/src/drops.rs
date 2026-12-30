//! What a drag left behind, the same on both systems.

use std::{fmt, path::PathBuf};

#[derive(Debug, PartialEq)]
pub enum Dropped {
    Files(Vec<PathBuf>),
    Web {
        url: Option<String>,
        html: Option<String>,
    },
}

impl fmt::Display for Dropped {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Files(paths) => write!(f, "files {paths:?}"),
            Self::Web { url, html } => {
                let html = html.as_ref().map_or(0, |s| s.len());
                write!(f, "url {url:?} | html {html} chars")
            }
        }
    }
}
