//! What there is to import in whatever was dropped: files, folders and zips, folders and zips
//! inside those included.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tempfile::TempDir;

use crate::media;

/// Anything deeper is ignored.
const MAX_DEPTH: usize = 24;

pub struct Found {
    pub path: PathBuf,
    /// The folders it was in, outermost first, starting with what was dropped. Empty for a file
    /// dropped by itself.
    pub folders: Vec<String>,
}

#[derive(Default)]
pub struct Scan {
    pub files: Vec<Found>,
    /// Dropped `.muse` exports, which have their own way in.
    pub bundles: Vec<PathBuf>,
    /// What had nothing to import in it.
    pub empty: Vec<PathBuf>,
    /// Where zips were unpacked. Gone when this is.
    unpacked: Vec<TempDir>,
}

/// What macOS puts beside people's files.
fn is_junk(name: &str) -> bool {
    name.starts_with('.') || name == "__MACOSX"
}

pub fn scan(sources: &[PathBuf]) -> Scan {
    let mut scan = Scan::default();
    for source in sources {
        let before = scan.files.len();
        let path = source.to_string_lossy();
        let extension = media::extension(&path);
        let Ok(about) = fs::metadata(source) else {
            log::warn!("couldn't look at something dropped");
            scan.empty.push(source.clone());
            continue;
        };
        if extension == ".muse" && about.is_file() {
            scan.bundles.push(source.clone());
            continue;
        }
        if about.is_dir() {
            scan.folder(source, &[media::base(&path).to_owned()], 0);
        } else if extension == ".zip" {
            scan.zip(source, &[media::stem(&path).to_owned()], 0);
        } else if media::is_supported(&extension) {
            scan.files.push(Found {
                path: source.clone(),
                folders: Vec::new(),
            });
        }
        if scan.files.len() == before {
            scan.empty.push(source.clone());
        }
    }
    scan
}

/// What's in a folder that isn't junk, by name.
fn entries(dir: &Path) -> io::Result<Vec<(String, fs::FileType)>> {
    let mut all = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_junk(&name) {
            all.push((name, entry.file_type()?));
        }
    }
    all.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(all)
}

impl Scan {
    fn folder(&mut self, dir: &Path, folders: &[String], depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let entries = match entries(dir) {
            Ok(entries) => entries,
            Err(e) => return log::warn!("couldn't read a folder: {e}"),
        };
        for (name, kind) in entries {
            let path = dir.join(&name);
            let within = |name: &str| [folders, &[name.to_owned()]].concat();
            // A link is neither, so one that loops goes nowhere.
            if kind.is_dir() {
                self.folder(&path, &within(&name), depth + 1);
            } else if kind.is_file() {
                let extension = media::extension(&name);
                if extension == ".zip" {
                    self.zip(&path, &within(media::stem(&name)), depth + 1);
                } else if media::is_supported(&extension) {
                    self.files.push(Found {
                        path,
                        folders: folders.to_vec(),
                    });
                }
            }
        }
    }

    fn zip(&mut self, zip: &Path, folders: &[String], depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let dir = match tempfile::Builder::new().prefix("muse-drop-").tempdir() {
            Ok(dir) => dir,
            Err(e) => return log::warn!("couldn't make a folder to unpack a zip in: {e}"),
        };
        let root = dir.path().to_owned();
        self.unpacked.push(dir);
        if let Err(e) = unpack(zip, &root) {
            return log::warn!("couldn't unpack a zip: {e:#}");
        }
        // Most zips hold one folder with everything in it. The zip's own name stands for it.
        let root = match entries(&root).as_deref() {
            Ok([(only, kind)]) if kind.is_dir() => root.join(only),
            _ => root,
        };
        self.folder(&root, folders, depth + 1);
    }
}

/// Unpacks all of a zip or fails, and never writes outside `root`.
fn unpack(zip: &Path, root: &Path) -> Result<()> {
    let root = root.canonicalize()?;
    let mut zip = zip::ZipArchive::new(io::BufReader::new(File::open(zip)?))?;
    for n in 0..zip.len() {
        let mut entry = zip.by_index(n)?;
        let name = entry.name()?.replace('\\', "/");
        let drive =
            name.as_bytes().get(1) == Some(&b':') && name.as_bytes()[0].is_ascii_alphabetic();
        if name.starts_with('/') || drive || name.split('/').any(|part| part == "..") {
            bail!("it has a path that leads out of it");
        }
        if name.starts_with("__MACOSX/") {
            continue;
        }

        let to = root.join(&name);
        if entry.is_dir() || name.ends_with('/') {
            fs::create_dir_all(&to)?;
            stays_in(&to, &root)?;
            continue;
        }
        let parent = to.parent().context("it has a file with no name")?;
        fs::create_dir_all(parent)?;
        stays_in(parent, &root)?;
        if fs::symlink_metadata(&to).is_ok_and(|m| m.is_symlink()) {
            bail!("it has a file in place of a link");
        }
        if entry.is_symlink() {
            link(io::read_to_string(&mut entry)?, &to)?;
        } else if let Err(e) = io::copy(&mut entry, &mut File::create(&to)?) {
            // 1.6.0 doesn't look at checksums, so nor does this: the file came out whole.
            if !e.to_string().to_lowercase().contains("checksum") {
                return Err(e.into());
            }
        }
    }
    Ok(())
}

fn stays_in(dir: &Path, root: &Path) -> Result<()> {
    if !dir.canonicalize()?.starts_with(root) {
        bail!("it has a link that leads out of it");
    }
    Ok(())
}

/// Links are made but never followed: a zip holding one beside a folder isn't just the folder.
#[cfg(unix)]
fn link(target: String, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}
#[cfg(not(unix))]
fn link(_: String, _: &Path) -> io::Result<()> {
    Ok(())
}
