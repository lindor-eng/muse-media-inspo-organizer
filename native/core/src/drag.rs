//! Dragging out to Finder and other apps. The library's own files are never what's dragged: they're
//! named by hash, and Finder moves what's dropped on the same disk. Copies with proper names are, and
//! on APFS those take no time or space.

use std::collections::HashSet;
use std::fs::{self, File, FileTimes};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Result;

use crate::db::images::Image;
use crate::pictures::{self, Fit, Resize, Source, Steps};
use crate::{media, time};

/// Finder can go on copying long after the drop.
const KEEP: Duration = Duration::from_secs(60 * 60);
/// The dragged picture's longest side in points; it's twice that in pixels.
pub const PICTURE_POINTS: i32 = 128;
/// Of a name, before its extension.
const LONGEST_NAME: usize = 200;

/// Where the copies are.
pub struct Staging {
    root: PathBuf,
}

impl Default for Staging {
    fn default() -> Self {
        Self {
            root: std::env::temp_dir().join("Muse Drag"),
        }
    }
}

impl Staging {
    /// Deletes every copy. For launch, when nothing can still be reading one.
    pub fn clear(&self) {
        if let Err(e) = fs::remove_dir_all(&self.root)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("couldn't clear dragged copies: {e}");
        }
    }

    /// Whether a dropped file is one of ours, coming back.
    pub fn holds(&self, path: &Path) -> bool {
        let inside = |path: &Path, root: &Path| path != root && path.starts_with(root);
        // The same folder can be written two ways: `/var` is a link to `/private/var`.
        let real = |path: &Path| path.canonicalize();
        inside(&plain(path), &self.root)
            || real(path).is_ok_and(|path| real(&self.root).is_ok_and(|root| inside(&path, &root)))
    }

    /// Copies ready to drag, leaving out any that can't be copied.
    pub fn copies(&self, images: &[Image]) -> Result<Vec<PathBuf>> {
        self.prune();
        let dir = self.root.join(crate::db::new_id());
        fs::create_dir_all(&dir)?;
        let mut taken = HashSet::new();
        let mut copies = Vec::new();
        for image in images
            .iter()
            .filter(|image| Path::new(&image.original_path).exists())
        {
            let to = dir.join(unique(&name(image), &mut taken));
            if let Err(e) = fs::copy(&image.original_path, &to) {
                log::warn!("couldn't copy {} to drag: {e}", image.id);
                continue;
            }
            // A copy has the date Muse stored the file, which is no use to anyone.
            let modified = image.file_modified_at.as_deref().and_then(time::from_iso);
            let modified = modified.unwrap_or_else(SystemTime::now);
            let times = FileTimes::new()
                .set_modified(modified)
                .set_accessed(modified);
            let file = File::options().append(true).open(&to);
            if let Err(e) = file.and_then(|file| file.set_times(times)) {
                log::info!("couldn't date a dragged copy: {e}");
            }
            copies.push(to);
        }
        Ok(copies)
    }

    fn prune(&self) {
        for entry in fs::read_dir(&self.root).into_iter().flatten().flatten() {
            let age = entry
                .metadata()
                .and_then(|m| m.modified())
                .map(|at| at.elapsed());
            if matches!(age, Ok(Ok(age)) if age > KEEP) {
                // If it's still being read, the next launch clears it.
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Without any `..`.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            plain.pop();
        } else {
            plain.push(part);
        }
    }
    plain
}

/// What follows the pointer, as a PNG: the thumbnail, the picture itself, or a grey square.
pub fn picture(image: &Image) -> Vec<u8> {
    let is_video = media::is_video(image.file_type.as_deref().unwrap_or_default());
    let original = (!is_video).then_some(&image.original_path);
    let size = PICTURE_POINTS * 2;
    let resize = Some(Resize {
        width: size,
        height: size,
        fit: Fit::Inside,
        only_shrink: true,
    });
    image
        .thumbnail_path
        .as_ref()
        .into_iter()
        .chain(original)
        .filter(|path| !path.is_empty())
        .find_map(|path| {
            pictures::png(
                Source::File(Path::new(path)),
                Steps {
                    resize,
                    ..Default::default()
                },
            )
            .ok()
        })
        .unwrap_or_else(|| include_bytes!("drag-square.png").to_vec())
}

/// The name shown in Muse, with the extension of what's really stored: a picture saved from the web
/// can be called `photo.avif` and be a PNG, and apps go by the extension.
fn name(image: &Image) -> String {
    let stored = media::extension(&image.original_path);
    let shown = if image.filename.is_empty() {
        "Muse"
    } else {
        &image.filename
    };
    let mut safe = String::new();
    let mut replacing = false;
    for c in media::base(shown).chars() {
        // Finder shows `:` as `/`.
        let unsafe_here = matches!(c, '/' | '\\' | ':' | '\0'..='\x1f');
        if !unsafe_here {
            safe.push(c);
        } else if !replacing {
            safe.push('_');
        }
        replacing = unsafe_here;
    }
    let safe = safe.trim_start_matches('.');

    let named = media::extension(safe);
    let bare = named.strip_prefix('.').unwrap_or_default();
    let looks_real =
        (2..=5).contains(&bare.len()) && bare.bytes().all(|b| b.is_ascii_alphanumeric());
    let stem = if named == stored || looks_real {
        &safe[..safe.len() - named.len()]
    } else {
        safe
    };
    let mut units = 0;
    let stem: String = stem
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= LONGEST_NAME
        })
        .collect();
    format!("{}{stored}", if stem.is_empty() { "Muse" } else { &stem })
}

/// `photo.jpg`, then `photo 2.jpg`, as Finder does.
fn unique(name: &str, taken: &mut HashSet<String>) -> String {
    let extension = media::extension(name);
    let stem = &name[..name.len() - extension.len()];
    let mut free = name.to_owned();
    let mut n = 2;
    while !taken.insert(free.to_lowercase()) {
        free = format!("{stem} {n}{extension}");
        n += 1;
    }
    free
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn copies_go_after_an_hour() {
        let dir = tempfile::tempdir().unwrap();
        let staging = Staging {
            root: dir.path().join("Muse Drag"),
        };
        let first = staging.copies(&[]).map(|_| ()).and_then(|()| {
            let entry = fs::read_dir(&staging.root)?.next().expect("a drag");
            Ok(entry?.path())
        });
        let first = first.unwrap();
        staging.copies(&[]).unwrap();
        assert!(first.exists(), "still being copied from, perhaps");

        let times = FileTimes::new().set_modified(SystemTime::now() - KEEP - KEEP);
        File::open(&first).unwrap().set_times(times).unwrap();
        staging.copies(&[]).unwrap();
        assert!(!first.exists());
        staging.clear();
        assert!(!staging.root.exists());
        staging.clear();
    }
}
