//! Bringing pictures and videos into the library, each stored once under the hash of its contents.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use url::Url;

use crate::db::{folders, images};
use crate::pictures::{self, Source};
use crate::{media, scan, time, video};

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Added,
    /// It was in the Trash, and is back.
    Restored,
    /// It's in the library already.
    Duplicate,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    /// Empty if it failed.
    pub id: String,
    pub filename: String,
    /// Where its thumbnail went, for one that's new or back.
    pub thumbnail: Option<PathBuf>,
    pub outcome: Outcome,
}

impl Imported {
    fn failed(filename: &str, why: impl Into<String>) -> Self {
        Self {
            id: String::new(),
            filename: filename.into(),
            thumbnail: None,
            outcome: Outcome::Failed(why.into()),
        }
    }

    pub fn succeeded(&self) -> bool {
        matches!(self.outcome, Outcome::Added | Outcome::Restored)
    }
}

/// How an import is going, for the banner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    Scanning,
    Importing { done: usize, total: usize },
    Done(Totals),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub imported: usize,
    pub duplicates: usize,
    pub failed: usize,
    /// Boards made for dropped folders and zips.
    pub boards: usize,
    /// Dropped things with nothing in them to import.
    pub empty: usize,
}

fn count(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

impl std::fmt::Display for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let totals = match self {
            Self::Scanning => return f.write_str("Looking for media..."),
            Self::Importing { total: 0, .. } => return f.write_str("Importing..."),
            Self::Importing { done, total } => return write!(f, "Importing {done} of {total}..."),
            Self::Done(totals) => totals,
        };
        if totals.imported + totals.duplicates + totals.failed == 0 {
            return f.write_str(if totals.empty > 0 {
                "No media found to import"
            } else {
                "Nothing to import"
            });
        }
        if totals.imported > 0 {
            write!(f, "Imported {}", count(totals.imported, "item"))?;
            if totals.boards > 0 {
                write!(f, " into {}", count(totals.boards, "new folder"))?;
            }
        } else {
            f.write_str("No new items")?;
        }
        if totals.duplicates > 0 {
            write!(f, " · {} already in your library", totals.duplicates)?;
        }
        if totals.failed > 0 {
            write!(f, " · {} couldn't be read", count(totals.failed, "file"))?;
        }
        Ok(())
    }
}

pub struct Summary {
    pub results: Vec<Imported>,
    pub totals: Totals,
    /// Dropped `.muse` exports, for the import dialog.
    pub bundles: Vec<PathBuf>,
}

/// Brings things into one library.
pub struct Importer<'a> {
    pub db: &'a Connection,
    /// The library's folder.
    pub library: &'a Path,
}

enum Bytes<'a> {
    Here(&'a [u8]),
    In(&'a Path),
}

struct New<'a> {
    bytes: Bytes<'a>,
    /// What it's called, which needn't be a name a file could have.
    filename: &'a str,
    /// In lower case, with its dot.
    extension: &'a str,
    board: Option<&'a str>,
    created: Option<String>,
    modified: Option<String>,
}

#[derive(Default)]
struct Described {
    width: Option<i64>,
    height: Option<i64>,
    duration_ms: Option<i64>,
}

impl Importer<'_> {
    /// Files, folders and zips, with folders and zips becoming boards on `board`.
    pub fn files(
        &self,
        sources: &[PathBuf],
        board: Option<&str>,
        mut progress: impl FnMut(Progress),
    ) -> Result<Summary> {
        progress(Progress::Scanning);
        let scan = scan::scan(sources);
        let mut boards = Boards::new(self.db, board)?;
        let total = scan.files.len();
        progress(Progress::Importing { done: 0, total });

        let mut results = Vec::with_capacity(total);
        for found in &scan.files {
            let imported = match boards.for_folders(&found.folders) {
                Ok(target) => self.file(&found.path, target.as_deref()),
                Err(e) => Imported::failed(&found.path.to_string_lossy(), e.to_string()),
            };
            results.push(imported);
            progress(Progress::Importing {
                done: results.len(),
                total,
            });
        }
        boards.remove_empty()?;

        let failed = |r: &&Imported| matches!(r.outcome, Outcome::Failed(_));
        let totals = Totals {
            imported: results.iter().filter(|r| r.succeeded()).count(),
            duplicates: results
                .iter()
                .filter(|r| r.outcome == Outcome::Duplicate)
                .count(),
            failed: results.iter().filter(failed).count(),
            boards: boards.made.len(),
            empty: scan.empty.len(),
        };
        Ok(Summary {
            results,
            totals,
            bundles: scan.bundles,
        })
    }

    pub fn file(&self, path: &Path, board: Option<&str>) -> Imported {
        let text = path.to_string_lossy();
        let filename = media::base(&text);
        let extension = media::extension(filename);
        if !media::is_supported(&extension) {
            return Imported::failed(filename, "Unsupported file type");
        }
        let stored = fs::metadata(path).map_err(Into::into).and_then(|about| {
            self.store(New {
                bytes: Bytes::In(path),
                filename,
                extension: &extension,
                board,
                created: about.created().ok().map(time::iso),
                modified: about.modified().ok().map(time::iso),
            })
        });
        stored.unwrap_or_else(|e| Imported::failed(filename, format!("Error: {e:#}")))
    }

    /// Something pasted, or sent by the browser extension.
    pub fn bytes(&self, bytes: &[u8], filename: &str, board: Option<&str>) -> Result<Imported> {
        let named = media::extension(filename);
        let extension = if media::is_supported(&named) {
            &named
        } else {
            ".png"
        };
        let filename = if named.is_empty() {
            format!("{filename}{extension}")
        } else {
            filename.to_owned()
        };
        self.store(New {
            bytes: Bytes::Here(bytes),
            filename: &filename,
            extension,
            board,
            created: None,
            modified: None,
        })
    }

    /// An `http`, `https` or `data` address.
    pub fn address(&self, address: &str, board: Option<&str>) -> Imported {
        let address = address.trim();
        let lower = address.get(..8).unwrap_or(address).to_lowercase();
        let result = if address.starts_with("data:") {
            self.data_address(address, board)
        } else if lower.starts_with("http://") || lower.starts_with("https://") {
            self.web_address(address, board)
        } else {
            return Imported::failed(address, "Unsupported URL scheme");
        };
        result.unwrap_or_else(|e| Imported::failed(address, format!("Error: {e:#}")))
    }

    fn data_address(&self, address: &str, board: Option<&str>) -> Result<Imported> {
        let invalid = || Ok(Imported::failed("image", "Invalid data URL"));
        let Some((kind, data)) = address["data:".len()..].split_once(',') else {
            return invalid();
        };
        let (kind, is_base64) = match kind.split_once(';') {
            None => (kind, false),
            Some((kind, rest)) if rest.eq_ignore_ascii_case("base64") => (kind, true),
            Some(_) => return invalid(),
        };
        if kind.is_empty() || data.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
            return invalid();
        }
        let bytes = if is_base64 {
            base64(data)
        } else {
            decode_percent(data)?.into_bytes()
        };
        let extension = media::extension_for_type(kind).unwrap_or(".png");
        self.store(New {
            bytes: Bytes::Here(&bytes),
            filename: &format!("clipboard{extension}"),
            extension,
            board,
            created: None,
            modified: None,
        })
    }

    fn web_address(&self, address: &str, board: Option<&str>) -> Result<Imported> {
        let url = Url::parse(address)?;
        let (bytes, content_type) = match fetch(&url)? {
            Fetched::Bytes(bytes, content_type) => (bytes, content_type),
            Fetched::Refused(status) => {
                return Ok(Imported::failed(address, format!("Fetch failed: {status}")));
            }
        };
        let named = media::extension(url.path());
        let extension = if media::is_supported(&named) {
            &named
        } else if let Some(told) = content_type.as_deref().and_then(media::extension_for_type) {
            told
        } else {
            return Ok(Imported::failed(address, "Unrecognized image type"));
        };
        self.store(New {
            bytes: Bytes::Here(&bytes),
            filename: &name_in(&url, extension),
            extension,
            board,
            created: None,
            modified: None,
        })
    }

    fn store(&self, new: New) -> Result<Imported> {
        let (hash, size) = match new.bytes {
            Bytes::Here(bytes) => (hex(&Sha256::digest(bytes)), bytes.len() as u64),
            Bytes::In(path) => hash_file(path)?,
        };
        if let Some(existing) = images::with_hash(self.db, &hash)? {
            let mut found = Imported {
                id: existing.id,
                filename: new.filename.into(),
                thumbnail: None,
                outcome: Outcome::Duplicate,
            };
            // Adding something that's in the Trash can only mean wanting it back.
            if existing.is_trashed {
                images::restore(self.db, &found.id)?;
                if let Some(board) = new.board {
                    let folder_id = Some(Some(board.to_owned()));
                    images::update(
                        self.db,
                        &found.id,
                        images::Changes {
                            folder_id,
                            ..Default::default()
                        },
                    )?;
                }
                found.thumbnail = existing.thumbnail_path.map(Into::into);
                found.outcome = Outcome::Restored;
            }
            return Ok(found);
        }

        let original = self
            .library
            .join("originals")
            .join(format!("{hash}{}", new.extension));
        let thumbnail = self.library.join("thumbnails").join(format!("{hash}.webp"));
        if !original.exists() {
            match new.bytes {
                Bytes::Here(bytes) => fs::write(&original, bytes)?,
                Bytes::In(path) => fs::copy(path, &original).map(|_| ())?,
            }
        }

        let file_type = &new.extension[1..];
        let described = if media::is_video(file_type) {
            describe_video(&original, &thumbnail)
        } else {
            Ok(describe_picture(&original, &thumbnail))
        };
        let described = match described {
            Ok(described) => described,
            Err(e) => {
                // Without a poster there'd be nothing to show for it.
                let _ = fs::remove_file(&original);
                let _ = fs::remove_file(&thumbnail);
                return Ok(Imported::failed(
                    new.filename,
                    format!("Could not read video: {e}"),
                ));
            }
        };

        let title = media::stem(new.filename);
        let path = |path: &Path| path.to_string_lossy().into_owned();
        let image = images::create(
            self.db,
            &images::NewImage {
                filename: new.filename.into(),
                original_path: path(&original),
                thumbnail_path: thumbnail.exists().then(|| path(&thumbnail)),
                title: if title.is_empty() {
                    new.filename
                } else {
                    title
                }
                .into(),
                width: described.width,
                height: described.height,
                file_size: Some(size as i64),
                file_type: Some(file_type.into()),
                hash: Some(hash),
                folder_id: new.board.map(Into::into),
                file_created_at: new.created,
                file_modified_at: new.modified,
                duration_ms: described.duration_ms,
            },
        )?;
        Ok(Imported {
            id: image.id,
            filename: new.filename.into(),
            thumbnail: Some(thumbnail),
            outcome: Outcome::Added,
        })
    }
}

/// Muse shows the original of a picture it can't make a thumbnail of.
fn describe_picture(original: &Path, thumbnail: &Path) -> Described {
    let source = Source::File(original);
    if let Err(e) = pictures::save_thumbnail(source, thumbnail) {
        log::info!("no thumbnail: {e}");
        let _ = fs::remove_file(thumbnail);
    }
    match pictures::dimensions(source) {
        Ok((width, height)) => Described {
            width: Some(width.into()),
            height: Some(height.into()),
            duration_ms: None,
        },
        Err(_) => Described::default(),
    }
}

fn describe_video(original: &Path, thumbnail: &Path) -> Result<Described> {
    if !video::is_available() {
        bail!("video decoder unavailable — run `npm run fetch:ffmpeg`");
    }
    let duration_ms = video::duration(original);
    let poster = video::poster(original, duration_ms)?;
    pictures::save_thumbnail(Source::Bytes(&poster.png), thumbnail)?;
    let side = |n: i32| (n > 0).then_some(i64::from(n));
    Ok(Described {
        width: side(poster.width),
        height: side(poster.height),
        duration_ms,
    })
}

/// The boards that stand for folders something was dropped in, made as they're needed.
struct Boards<'a> {
    db: &'a Connection,
    top: Option<String>,
    known: HashMap<(Option<String>, String), String>,
    /// Those made this time, each after the one it's in.
    made: Vec<String>,
}

impl<'a> Boards<'a> {
    fn new(db: &'a Connection, top: Option<&str>) -> Result<Self> {
        let known = folders::all(db)?
            .into_iter()
            .map(|f| ((f.parent_id, f.name.trim().to_lowercase()), f.id))
            .collect();
        Ok(Self {
            db,
            top: top.map(Into::into),
            known,
            made: Vec::new(),
        })
    }

    fn for_folders(&mut self, path: &[String]) -> Result<Option<String>> {
        let mut board = self.top.clone();
        for name in path {
            let name = Some(name.trim())
                .filter(|n| !n.is_empty())
                .unwrap_or("Untitled");
            let key = (board.clone(), name.to_lowercase());
            let id = match self.known.get(&key) {
                Some(id) => id.clone(),
                None => {
                    let id = folders::create(self.db, name, board.as_deref())?.id;
                    self.known.insert(key, id.clone());
                    self.made.push(id.clone());
                    id
                }
            };
            board = Some(id);
        }
        Ok(board)
    }

    /// Everything meant for a new board may have been in the library already.
    fn remove_empty(&mut self) -> Result<()> {
        for id in self.made.clone().into_iter().rev() {
            let used: bool = self.db.query_row(
                "SELECT EXISTS (SELECT 1 FROM images WHERE folder_id = ?1)
                     OR EXISTS (SELECT 1 FROM folders WHERE parent_id = ?1)",
                [&id],
                |row| row.get(0),
            )?;
            if !used {
                folders::delete(self.db, &id)?;
                self.made.retain(|made| *made != id);
            }
        }
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, b| {
        let _ = write!(text, "{b:02x}");
        text
    })
}

/// A piece at a time: a screen recording can be hundreds of megabytes.
fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut file = File::open(path)?;
    let (mut hash, mut size) = (Sha256::new(), 0);
    let mut piece = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut piece)?;
        if read == 0 {
            return Ok((hex(&hash.finalize()), size));
        }
        hash.update(&piece[..read]);
        size += read as u64;
    }
}

enum Fetched {
    Bytes(Vec<u8>, Option<String>),
    Refused(u16),
}

fn fetch(url: &Url) -> Result<Fetched> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(20)
        .user_agent(concat!("Muse/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(300)))
        .build()
        .into();
    let mut response = agent.get(url.as_str()).call().context("fetch failed")?;
    let status = response.status();
    if !status.is_success() {
        return Ok(Fetched::Refused(status.as_u16()));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = response
        .body_mut()
        .with_config()
        .limit(u64::MAX)
        .read_to_vec()?;
    Ok(Fetched::Bytes(bytes, content_type))
}

/// The last part of an address, given an extension if it hasn't one.
fn name_in(url: &Url, extension: &str) -> String {
    let Ok(last) = decode_percent(media::base(url.path())) else {
        return format!("image{extension}");
    };
    let has_extension = last
        .rsplit_once('.')
        .is_some_and(|(_, e)| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()));
    match last.as_str() {
        "" => format!("image{extension}"),
        _ if has_extension => last,
        _ => format!("{last}{extension}"),
    }
}

/// Strictly, as JavaScript's `decodeURIComponent` does.
fn decode_percent(text: &str) -> Result<String> {
    let bytes = text.as_bytes();
    let whole = |i: usize| {
        bytes
            .get(i + 1..i + 3)
            .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
    };
    if bytes
        .iter()
        .enumerate()
        .any(|(i, b)| *b == b'%' && !whole(i))
    {
        bail!("URI malformed");
    }
    let decoded = percent_encoding::percent_decode(bytes).decode_utf8();
    Ok(decoded.map_err(|_| anyhow!("URI malformed"))?.into_owned())
}

/// Takes either alphabet and skips anything in neither, as Node does.
pub fn base64(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        held = held << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((held >> bits) as u8);
        }
    }
    bytes
}
