//! `.muse` files: a whole library in a zip, to move or merge into another.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use rusqlite::types::Value;
use rusqlite::{Connection, params, params_from_iter};
use serde::Serialize;
use tempfile::TempDir;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::{db, time};

const DATABASE: &str = "library.db";
const FOLDERS: [&str; 2] = ["originals", "thumbnails"];
const EXPORTING: &str = "muse-export-";
const IMPORTING: &str = "muse-import-";

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Snapshot,
    Archive,
    Finalize,
    Extract,
    Inspect,
    Apply,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Step {
    pub phase: Phase,
    pub current: usize,
    pub total: usize,
}

const fn step(phase: Phase, current: usize, total: usize) -> Step {
    Step {
        phase,
        current,
        total,
    }
}

/// Deletes what an import or export left behind by quitting part way, in 1.6.0 too.
pub fn clear_leftovers() {
    clear_leftovers_in(&std::env::temp_dir());
}

fn clear_leftovers_in(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let ours = name.starts_with(EXPORTING) || name.starts_with(IMPORTING);
        let age = entry
            .metadata()
            .and_then(|m| m.modified())
            .map(|at| at.elapsed());
        if ours && matches!(age, Ok(Ok(age)) if age > Duration::from_secs(60 * 60)) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn scratch(prefix: &str) -> io::Result<TempDir> {
    tempfile::Builder::new().prefix(prefix).tempdir()
}

// MARK: - Export

/// The day in a new bundle's suggested name.
pub fn today() -> String {
    crate::time::iso(std::time::SystemTime::now())[..10].into()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Exported {
    pub originals: usize,
    pub thumbnails: usize,
    pub bytes: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: u32,
    exported_at: String,
    muse_version: &'static str,
    originals_count: usize,
    thumbnails_count: usize,
    image_count: i64,
}

/// Writes the whole library to `to`. What was there before stays until this is done.
pub fn export(
    db: &Connection,
    library: &Path,
    to: &Path,
    mut progress: impl FnMut(Step),
) -> Result<Exported> {
    let scratch = scratch(EXPORTING)?;
    let snapshot = scratch.path().join(DATABASE);
    progress(step(Phase::Snapshot, 0, 1));
    db::snapshot(db, &snapshot)?;
    progress(step(Phase::Snapshot, 1, 1));

    let mut files = Vec::new();
    let mut counts = [0, 0];
    for (folder, count) in FOLDERS.into_iter().zip(&mut counts) {
        for entry in fs::read_dir(library.join(folder))
            .into_iter()
            .flatten()
            .flatten()
        {
            if fs::metadata(entry.path()).is_ok_and(|m| m.is_file()) {
                let name = entry.file_name().to_string_lossy().into_owned();
                files.push((entry.path(), format!("{folder}/{name}")));
                *count += 1;
            }
        }
    }
    files.sort();
    files.insert(0, (snapshot, DATABASE.into()));
    let manifest = Manifest {
        version: 1,
        exported_at: time::iso(SystemTime::now()),
        muse_version: env!("CARGO_PKG_VERSION"),
        originals_count: counts[0],
        thumbnails_count: counts[1],
        image_count: db.query_row("SELECT COUNT(*) FROM images", [], |row| row.get(0))?,
    };

    let mut partial = to.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    let mut written = || -> Result<()> {
        let mut zip = ZipWriter::new(BufWriter::new(File::create(&partial)?));
        let total = files.len() + 1;
        for (n, (path, name)) in files.iter().enumerate() {
            add(&mut zip, path, name).with_context(|| format!("couldn't export {name}"))?;
            progress(step(Phase::Archive, n + 1, total));
        }
        zip.start_file("manifest.json", options("json"))?;
        serde_json::to_writer_pretty(&mut zip, &manifest)?;
        progress(step(Phase::Archive, total, total));
        progress(step(Phase::Finalize, 0, 1));
        zip.finish()?.flush()?;
        fs::rename(&partial, to)?;
        Ok(())
    };
    if let Err(e) = written() {
        let _ = fs::remove_file(&partial);
        return Err(e);
    }
    progress(step(Phase::Finalize, 1, 1));
    let [originals, thumbnails] = counts;
    Ok(Exported {
        originals,
        thumbnails,
        bytes: fs::metadata(to)?.len(),
    })
}

/// Pictures and videos are compressed already, and doing it again only takes time.
fn options(extension: &str) -> SimpleFileOptions {
    let options = SimpleFileOptions::default();
    match extension {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "mp4" | "mov" | "m4v" => {
            options.compression_method(CompressionMethod::Stored)
        }
        _ => options
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(1)),
    }
}

fn add(zip: &mut ZipWriter<BufWriter<File>>, path: &Path, name: &str) -> Result<()> {
    let mut file = match File::open(path) {
        // Deleted since it was listed.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        file => file?,
    };
    let extension = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    // Compressing can make a file a little larger, so allow for that before 4 GB.
    let large = file.metadata()?.len() > 4_000_000_000;
    zip.start_file(name, options(&extension).large_file(large))?;
    io::copy(&mut file, zip)?;
    Ok(())
}

// MARK: - Import

/// One side of a picture both libraries have.
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub title: String,
    pub board: Option<String>,
    pub tags: Vec<String>,
    pub is_trashed: bool,
    /// If there is one.
    pub thumbnail: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Duplicate {
    pub hash: String,
    pub filename: String,
    pub incoming: Side,
    pub local_id: String,
    pub local: Side,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Applied {
    pub added: usize,
    pub replaced: usize,
    pub kept: usize,
}

/// An opened `.muse`. Dropping it cancels the import.
pub struct Incoming {
    db: Connection,
    archive: ZipArchive<BufReader<File>>,
    /// Pictures in it.
    pub total: usize,
    pub new: usize,
    pub duplicates: Vec<Duplicate>,
    /// The database and thumbnails taken out of it so far. Last, so it's deleted once `db` is closed.
    scratch: TempDir,
}

/// The last part of a path from either kind of computer.
fn base(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// A picture's own columns that come across, besides `id`, `hash`, `imported_at` and its paths.
const COPIED: [&str; 21] = [
    "filename",
    "title",
    "notes",
    "alt_text",
    "source_url",
    "width",
    "height",
    "file_size",
    "file_type",
    "is_trashed",
    "trashed_at",
    "folder_id",
    "file_created_at",
    "file_modified_at",
    "duration_ms",
    "indexed_chromatic",
    "indexed_hue_bucket",
    "indexed_hue_strength",
    "indexed_hue_degrees",
    "indexed_hue_bucket_2",
    "indexed_hue_strength_2",
];
/// The hash of how it looks is the last of them, but older libraries can be without it.
const PHASH: &str = "phash";

struct Row {
    id: String,
    hash: Option<String>,
    imported_at: Value,
    original: String,
    thumbnail: Option<String>,
    /// As in [`COPIED`], then [`PHASH`].
    copied: Vec<Value>,
}

/// Columns an older version's library hasn't got come out empty.
fn rows(db: &Connection) -> rusqlite::Result<Vec<Row>> {
    let there: HashSet<String> = db
        .prepare("SELECT name FROM pragma_table_info('images')")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let copied: Vec<String> = COPIED
        .into_iter()
        .chain([PHASH])
        .map(|column| match (there.contains(column), column) {
            (true, "alt_text") => "COALESCE(alt_text, '')".into(),
            (true, _) => column.into(),
            (false, "alt_text") => "''".into(),
            (false, _) => "NULL".into(),
        })
        .collect();
    let columns = copied.join(", ");
    db.prepare(&format!(
        "SELECT id, hash, imported_at, original_path, thumbnail_path, {columns} FROM images"
    ))?
    .query_map([], |row| {
        Ok(Row {
            id: row.get(0)?,
            hash: row
                .get::<_, Option<String>>(1)?
                .filter(|hash| !hash.is_empty()),
            imported_at: row.get(2)?,
            original: base(&row.get::<_, String>(3)?).to_owned(),
            thumbnail: row
                .get::<_, Option<String>>(4)?
                .filter(|path| !path.is_empty())
                .map(|path| base(&path).to_owned()),
            copied: (0..=COPIED.len())
                .map(|n| row.get(5 + n))
                .collect::<Result<_, _>>()?,
        })
    })?
    .collect()
}

/// What the dialog shows of a picture, but for its thumbnail, with the path that's kept for that.
fn side(db: &Connection, id: &str) -> rusqlite::Result<(Side, String, Option<String>)> {
    let tags = db
        .prepare_cached(
            "SELECT t.name FROM tags t JOIN image_tags it ON it.tag_id = t.id
             WHERE it.image_id = ? ORDER BY t.name",
        )?
        .query_map([id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    db.prepare_cached(
        "SELECT i.title, i.is_trashed, f.name, i.filename, i.thumbnail_path
         FROM images i LEFT JOIN folders f ON f.id = i.folder_id WHERE i.id = ?",
    )?
    .query_row([id], |row| {
        let side = Side {
            title: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            is_trashed: row.get::<_, Option<i64>>(1)? == Some(1),
            board: row.get(2)?,
            tags,
            thumbnail: None,
        };
        Ok((side, row.get(3)?, row.get(4)?))
    })
}

fn local_with(db: &Connection, hash: Option<&str>) -> rusqlite::Result<Option<String>> {
    Ok(match hash {
        Some(hash) => db::images::with_hash(db, hash)?.map(|image| image.id),
        None => None,
    })
}

/// Opens a `.muse` and compares it with the library, changing nothing.
pub fn inspect(
    live: &Connection,
    bundle: &Path,
    mut progress: impl FnMut(Step),
) -> Result<Incoming> {
    progress(step(Phase::Extract, 0, 1));
    let scratch = scratch(IMPORTING)?;
    let mut archive = ZipArchive::new(BufReader::new(File::open(bundle)?))
        .context("This file may be corrupt or not a Muse export")?;
    let database = scratch.path().join(DATABASE);
    if !unpack(&mut archive, DATABASE, &database)? {
        bail!("Bundle is missing library.db — file may be corrupt or not a Muse export.");
    }
    progress(step(Phase::Extract, 1, 1));

    let db = db::connect_to_read(&database)?;
    let rows = rows(&db)?;
    let total = rows.len();
    progress(step(Phase::Inspect, 0, total));
    let mut duplicates = Vec::new();
    for (n, row) in rows.into_iter().enumerate() {
        if (n + 1) % 25 == 0 {
            progress(step(Phase::Inspect, n + 1, total));
        }
        let Some(local_id) = local_with(live, row.hash.as_deref())? else {
            continue;
        };
        let (mut local, _, thumbnail) = side(live, &local_id)?;
        local.thumbnail = thumbnail.map(PathBuf::from).filter(|path| path.is_file());
        let (mut incoming, filename, _) = side(&db, &row.id)?;
        if let Some(name) = &row.thumbnail {
            let to = scratch.path().join(format!("{}-{name}", duplicates.len()));
            if unpack(&mut archive, &format!("thumbnails/{name}"), &to)? {
                incoming.thumbnail = Some(to);
            }
        }
        let hash = row.hash.unwrap_or_default();
        duplicates.push(Duplicate {
            hash,
            filename,
            incoming,
            local_id,
            local,
        });
    }
    progress(step(Phase::Inspect, total, total));
    Ok(Incoming {
        db,
        archive,
        total,
        new: total - duplicates.len(),
        duplicates,
        scratch,
    })
}

/// False if it isn't in there.
fn unpack(archive: &mut ZipArchive<BufReader<File>>, name: &str, to: &Path) -> Result<bool> {
    let mut entry = match archive.by_name(name) {
        Err(ZipError::FileNotFound) => return Ok(false),
        entry => entry?,
    };
    let mut file = File::create(to)?;
    io::copy(&mut entry, &mut file)
        .with_context(|| format!("couldn't read {name} in the bundle"))?;
    Ok(true)
}

enum Action {
    /// Leave the one that's here.
    Keep,
    Add,
    /// In place of this one.
    Replace(String),
}

impl Incoming {
    /// Where the bundle's database and thumbnails are for now.
    pub fn scratch(&self) -> &Path {
        self.scratch.path()
    }

    /// Adds what's new, and replaces those duplicates whose hash is in `replace`. Files come first:
    /// if one can't be copied, the library stays as it was.
    pub fn apply(
        mut self,
        live: &Connection,
        library: &Path,
        replace: &HashSet<String>,
        mut progress: impl FnMut(Step),
    ) -> Result<Applied> {
        let rows = rows(&self.db)?;
        let total = rows.len();
        progress(step(Phase::Apply, 0, total));

        let mut applied = Applied::default();
        let mut plan = Vec::new();
        for row in rows {
            let chosen = row.hash.as_ref().is_some_and(|hash| replace.contains(hash));
            let action = match local_with(live, row.hash.as_deref())? {
                None => Action::Add,
                Some(id) if chosen => Action::Replace(id),
                Some(_) => {
                    plan.push((Action::Keep, row));
                    continue;
                }
            };
            if self
                .archive
                .index_for_name(&format!("originals/{}", row.original))
                .is_none()
            {
                bail!("Bundle is missing original file {}", row.original);
            }
            plan.push((action, row));
        }

        // Everything goes beside where it belongs first, so a file in use is never half written.
        let mut placed = Placed::default();
        for (_, row) in plan
            .iter()
            .filter(|(action, _)| !matches!(action, Action::Keep))
        {
            let thumbnail = row.thumbnail.as_ref().map(|name| (FOLDERS[1], name));
            for (folder, name) in [(FOLDERS[0], &row.original)].into_iter().chain(thumbnail) {
                let to = library.join(folder).join(name);
                let partial = library.join(folder).join(format!("{name}.new"));
                placed.partial.push((partial.clone(), to));
                unpack(&mut self.archive, &format!("{folder}/{name}"), &partial)?;
            }
        }
        // New pictures' files have to be there by the time their rows are.
        placed.settle()?;

        let work = db::write(live)?;
        // A board can be listed before the one it's on.
        work.pragma_update(None, "defer_foreign_keys", "ON")?;
        self.boards(&work)?;
        let tags = self.tags(&work)?;
        let path = |folder: &str, name: &str| {
            library
                .join(folder)
                .join(name)
                .to_string_lossy()
                .into_owned()
        };
        for (n, (action, row)) in plan.into_iter().enumerate() {
            if (n + 1) % 10 == 0 {
                progress(step(Phase::Apply, n + 1, total));
            }
            let mut values = row.copied;
            values.push(path(FOLDERS[0], &row.original).into());
            values.push(row.thumbnail.map(|name| path(FOLDERS[1], &name)).into());
            let id = match action {
                Action::Keep => {
                    applied.kept += 1;
                    continue;
                }
                Action::Add => {
                    values.extend([row.id.clone().into(), row.hash.into(), row.imported_at]);
                    add_image(&work, &values)?;
                    applied.added += 1;
                    row.id.clone()
                }
                Action::Replace(id) => {
                    values.push(id.clone().into());
                    replace_image(&work, &id, &values)?;
                    applied.replaced += 1;
                    id
                }
            };
            self.details(&work, &row.id, &id, &tags)?;
        }
        work.commit()?;
        progress(step(Phase::Finalize, 0, 1));
        progress(step(Phase::Finalize, 1, 1));
        Ok(applied)
    }

    fn boards(&self, live: &Connection) -> rusqlite::Result<()> {
        let mut all = self
            .db
            .prepare("SELECT id, name, parent_id, sort_order, color FROM folders")?;
        let mut rows = all.query([])?;
        while let Some(row) = rows.next()? {
            let board: Vec<Value> = (0..5).map(|n| row.get(n)).collect::<Result<_, _>>()?;
            live.prepare_cached(
                "INSERT OR IGNORE INTO folders (id, name, parent_id, sort_order, color)
                 VALUES (?, ?, ?, ?, ?)",
            )?
            .execute(params_from_iter(board))?;
        }
        Ok(())
    }

    /// Tags go by name. Gives what each is here.
    fn tags(&self, live: &Connection) -> rusqlite::Result<HashMap<String, String>> {
        let mut here = HashMap::new();
        let mut all = self.db.prepare("SELECT id, name, color FROM tags")?;
        let mut rows = all.query([])?;
        while let Some(row) = rows.next()? {
            let (id, name): (String, String) = (row.get(0)?, row.get(1)?);
            let mut named = live.prepare_cached("SELECT id FROM tags WHERE name = ?")?;
            let mut named = named.query([&name])?;
            let local = match named.next()? {
                Some(tag) => tag.get(0)?,
                None => {
                    live.prepare_cached("INSERT INTO tags (id, name, color) VALUES (?, ?, ?)")?
                        .execute(params![id, name, row.get::<_, Value>(2)?])?;
                    id.clone()
                }
            };
            here.insert(id, local);
        }
        Ok(here)
    }

    /// Colours, tags and the vector, from the picture `from` there to `to` here.
    fn details(
        &self,
        live: &Connection,
        from: &str,
        to: &str,
        tags: &HashMap<String, String>,
    ) -> rusqlite::Result<()> {
        let copy = |select: &str, insert: &str| -> rusqlite::Result<()> {
            let mut all = self.db.prepare_cached(select)?;
            let columns = all.column_count();
            let mut rows = all.query([from])?;
            while let Some(row) = rows.next()? {
                let mut values = vec![Value::from(to.to_owned())];
                for n in 0..columns {
                    values.push(row.get(n)?);
                }
                live.prepare_cached(insert)?
                    .execute(params_from_iter(values))?;
            }
            Ok(())
        };
        copy(
            "SELECT id, hex_color, percentage, sort_order FROM image_colors
             WHERE image_id = ? ORDER BY sort_order",
            "INSERT INTO image_colors (image_id, id, hex_color, percentage, sort_order)
             VALUES (?, ?, ?, ?, ?)",
        )?;
        let mut links = self.db.prepare_cached(
            "SELECT tag_id, is_auto, confidence FROM image_tags WHERE image_id = ?",
        )?;
        let mut links = links.query([from])?;
        while let Some(link) = links.next()? {
            let tag: String = link.get(0)?;
            let tag = tags.get(&tag).unwrap_or(&tag);
            live.prepare_cached(
                "INSERT OR IGNORE INTO image_tags (image_id, tag_id, is_auto, confidence)
                 VALUES (?, ?, ?, ?)",
            )?
            .execute(params![
                to,
                tag,
                link.get::<_, Value>(1)?,
                link.get::<_, Value>(2)?
            ])?;
        }
        copy(
            "SELECT embedding FROM image_embeddings WHERE image_id = ?",
            "INSERT INTO image_embeddings (image_id, embedding) VALUES (?, ?)",
        )
    }
}

/// Files on their way in. Any not settled are deleted.
#[derive(Default)]
struct Placed {
    /// Where each is, and where it goes.
    partial: Vec<(PathBuf, PathBuf)>,
}

impl Placed {
    fn settle(&mut self) -> io::Result<()> {
        for (from, to) in &self.partial {
            // A thumbnail can be missing from the bundle, and two pictures can share a file.
            match fs::rename(from, to) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                done => done?,
            }
        }
        self.partial.clear();
        Ok(())
    }
}

impl Drop for Placed {
    fn drop(&mut self) {
        for (partial, _) in &self.partial {
            let _ = fs::remove_file(partial);
        }
    }
}

/// `values` are as in [`COPIED`], then the phash and the two paths, then `id`, `hash` and
/// `imported_at`.
fn add_image(live: &Connection, values: &[Value]) -> rusqlite::Result<()> {
    let columns = COPIED.join(", ");
    let places = vec!["?"; values.len()].join(", ");
    live.prepare_cached(&format!(
        "INSERT INTO images
           ({columns}, {PHASH}, original_path, thumbnail_path, id, hash, imported_at)
         VALUES ({places})"
    ))?
    .execute(params_from_iter(values))?;
    Ok(())
}

/// `values` end with the `id`. What was known about the picture goes, to be put in afresh.
fn replace_image(live: &Connection, id: &str, values: &[Value]) -> rusqlite::Result<()> {
    let columns: Vec<_> = COPIED
        .iter()
        .map(|column| format!("{column} = ?"))
        .collect();
    live.prepare_cached(&format!(
        "UPDATE images SET {}, {PHASH} = ?, original_path = ?, thumbnail_path = ?,
           updated_at = datetime('now')
         WHERE id = ?",
        columns.join(", ")
    ))?
    .execute(params_from_iter(values))?;
    for table in ["image_colors", "image_tags", "image_embeddings"] {
        live.prepare_cached(&format!("DELETE FROM {table} WHERE image_id = ?"))?
            .execute([id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Windows can't open a folder to date it.
    #[cfg(unix)]
    #[test]
    fn only_old_leftovers_of_ours_are_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let old = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
        for (name, is_old) in [
            ("muse-import-a", true),
            ("muse-export-b", true),
            ("muse-import-new", false),
            ("someone-elses", true),
        ] {
            let folder = dir.path().join(name);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("library.db"), "x").unwrap();
            if is_old {
                let times = fs::FileTimes::new().set_modified(old);
                File::open(&folder).unwrap().set_times(times).unwrap();
            }
        }
        clear_leftovers_in(dir.path());
        let mut left: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["muse-import-new", "someone-elses"]);
    }

    #[test]
    fn paths_from_either_kind_of_computer() {
        assert_eq!(base("/Users/x/library/originals/ab.png"), "ab.png");
        assert_eq!(base(r"C:\Users\x\library\originals\ab.png"), "ab.png");
    }
}
