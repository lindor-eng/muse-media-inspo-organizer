//! Reading this library's changes, and taking in another's.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde_json::{Map, Value, json};

use super::protocol::{Page, Reference, Row, Table, is_file_name};
use super::schema::{FOLDER_COLUMNS, IMAGE_COLUMNS, epoch};
use crate::{base64, db};

/// Of what's in this library now: `tbl`, `row_key`, `version`, `origin`, `seq`, `deleted`.
struct Entry {
    row: Row,
    seq: i64,
}

fn entry(row: &rusqlite::Row) -> rusqlite::Result<Entry> {
    let tbl = match row.get_ref("tbl")?.as_str()? {
        "folders" => Table::Folders,
        "images" => Table::Images,
        _ => Table::ImageTags,
    };
    Ok(Entry {
        row: Row {
            tbl,
            key: row.get("row_key")?,
            version: row.get("version")?,
            origin: row.get("origin")?,
            deleted: row.get("deleted")?,
            data: None,
        },
        seq: row.get("seq")?,
    })
}

// MARK: - Reading

/// The newest change.
pub fn latest(db: &Connection) -> rusqlite::Result<i64> {
    db.prepare_cached("SELECT COALESCE(MAX(seq), 0) FROM sync_rows")?
        .query_row([], |row| row.get(0))
}

/// What has changed here since `since`, each as it is now.
pub fn read(db: &Connection, since: i64, limit: usize) -> Result<Page> {
    // All from one moment.
    let db = db.unchecked_transaction()?;
    let mut entries: Vec<Entry> = db
        .prepare_cached("SELECT * FROM sync_rows WHERE seq > ? ORDER BY seq LIMIT ?")?
        .query_map(params![since, limit as i64 + 1], entry)?
        .collect::<Result<_, _>>()?;
    let more = entries.len() > limit;
    entries.truncate(limit);
    let next = entries.last().map_or(since, |e| e.seq);
    let rows = entries
        .into_iter()
        .map(|e| with_data(&db, e.row))
        .collect::<Result<_>>()?;
    Ok(Page {
        epoch: epoch(&db)?,
        rows,
        next,
        latest: latest(&db)?,
        more,
    })
}

/// These rows as they are now, for one that's missing something a change refers to.
pub fn read_rows(db: &Connection, wanted: &[Reference]) -> Result<Vec<Row>> {
    let mut find = db.prepare_cached("SELECT * FROM sync_rows WHERE tbl = ? AND row_key = ?")?;
    let mut rows = Vec::new();
    for Reference { tbl, key } in wanted {
        if let Some(found) = find.query_row([tbl.name(), key], entry).optional()? {
            rows.push(with_data(db, found.row)?);
        }
    }
    Ok(rows)
}

/// The originals behind every picture changed since `since`: whoever's about to fetch them counts
/// those it hasn't got.
pub fn pending(db: &Connection, since: i64) -> Result<Vec<String>> {
    let paths: Vec<String> = db
        .prepare_cached(
            "SELECT i.original_path FROM sync_rows s JOIN images i ON i.id = s.row_key
             WHERE s.tbl = 'images' AND s.deleted = 0 AND s.seq > ?",
        )?
        .query_map([since], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut seen = HashSet::new();
    Ok(paths
        .iter()
        .map(|path| file_name(path))
        .filter(|name| seen.insert(name.clone()))
        .collect())
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn with_data(db: &Connection, mut row: Row) -> Result<Row> {
    if !row.deleted {
        row.data = data(db, &row)?;
        // It can be gone without having been logged: something another computer deleted took it
        // along, and that one logged it.
        row.deleted = row.data.is_none();
    }
    Ok(row)
}

/// As JavaScript writes it, which doesn't tell 1.0 from 1.
fn json_of(value: ValueRef) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => n.into(),
        ValueRef::Real(n) if n.fract() == 0.0 && n.abs() < 9e15 => (n as i64).into(),
        ValueRef::Real(n) => n.into(),
        ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
        ValueRef::Blob(bytes) => base64::encode(bytes).into(),
    }
}

fn data(db: &Connection, row: &Row) -> Result<Option<Value>> {
    let columns = |statement: &str, key: &[&str]| -> rusqlite::Result<Option<Map<String, Value>>> {
        let mut statement = db.prepare_cached(statement)?;
        let names: Vec<String> = statement.column_names().map(Into::into).collect();
        statement
            .query_row(params_from_iter(key), |row| {
                let columns = names.iter().enumerate();
                columns
                    .map(|(n, name)| Ok((name.clone(), json_of(row.get_ref(n)?))))
                    .collect()
            })
            .optional()
    };
    let key = row.key.as_str();
    match row.tbl {
        Table::Folders => {
            let statement = format!(
                "SELECT id, {}, updated_at FROM folders WHERE id = ?",
                FOLDER_COLUMNS.join(", ")
            );
            Ok(columns(&statement, &[key])?.map(Value::Object))
        }
        Table::Images => {
            let statement = format!(
                "SELECT id, updated_at, {}, original_path, thumbnail_path FROM images WHERE id = ?",
                IMAGE_COLUMNS.join(", ")
            );
            let Some(mut data) = columns(&statement, &[key])? else {
                return Ok(None);
            };
            if data["rating"].is_null() {
                data["rating"] = 0.into();
            }
            // Where they are is this computer's business; what they're called isn't.
            for (path, name) in [
                ("original_path", "original"),
                ("thumbnail_path", "thumbnail"),
            ] {
                let path = data.shift_remove(path);
                let path = path.as_ref().and_then(Value::as_str).unwrap_or_default();
                let file = Some(file_name(path)).filter(|name| !name.is_empty());
                data.insert(name.into(), file.into());
            }
            let colors: Vec<Value> = db
                .prepare_cached(
                    "SELECT hex_color, percentage, sort_order FROM image_colors \
                     WHERE image_id = ? ORDER BY sort_order",
                )?
                .query_map([key], |row| {
                    Ok(json!({
                        "hex_color": json_of(row.get_ref(0)?),
                        "percentage": json_of(row.get_ref(1)?),
                        "sort_order": json_of(row.get_ref(2)?),
                    }))
                })?
                .collect::<Result<_, _>>()?;
            data.insert("colors".into(), colors.into());
            let embedding = db
                .prepare_cached("SELECT embedding FROM image_embeddings WHERE image_id = ?")?
                .query_row([key], |row| Ok(json_of(row.get_ref(0)?)))
                .optional()?;
            data.insert("embedding".into(), embedding.unwrap_or_default());
            Ok(Some(data.into()))
        }
        Table::ImageTags => {
            let (image, tag) = link(key);
            let found = columns(
                "SELECT it.image_id, t.name AS tag, t.color AS tag_color, it.is_auto, it.confidence \
                 FROM image_tags it JOIN tags t ON t.id = it.tag_id \
                 WHERE it.image_id = ? AND t.name = ?",
                &[image, tag],
            )?;
            Ok(found.map(Value::Object))
        }
    }
}

/// The picture and the tag's name, from a tagging's key.
fn link(key: &str) -> (&str, &str) {
    key.split_once('|').unwrap_or((key, ""))
}

// MARK: - Deciding

/// The later version wins; of the same version, the one from the computer with the larger id.
fn is_newer(db: &Connection, row: &Row) -> rusqlite::Result<bool> {
    let known = db
        .prepare_cached("SELECT version, origin FROM sync_rows WHERE tbl = ? AND row_key = ?")?
        .query_row([row.tbl.name(), &row.key], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .optional()?;
    Ok(known.is_none_or(|(version, origin)| (row.version, &row.origin) > (version, &origin)))
}

/// Those newer than what this library has.
pub fn wanted(db: &Connection, rows: Vec<Row>) -> Result<Vec<Row>> {
    let mut wanted = Vec::new();
    for row in rows {
        if is_newer(db, &row)? {
            wanted.push(row);
        }
    }
    Ok(wanted)
}

/// What these refer to that this library has never had and that isn't among them: a board's parent,
/// a picture's board, a tagging's picture. It can come later in the log than what refers to it, as
/// when a board is renamed after being filled, so it's asked for by name.
pub fn missing(db: &Connection, rows: &[Row]) -> Result<Vec<Reference>> {
    let here: HashSet<(Table, &str)> = rows
        .iter()
        .filter(|r| !r.deleted)
        .map(|r| (r.tbl, r.key.as_str()))
        .collect();
    // One that was deleted here needn't come back.
    let mut known = db.prepare_cached("SELECT 1 FROM sync_rows WHERE tbl = ? AND row_key = ?")?;
    let mut missing = Vec::new();
    let mut seen = HashSet::new();
    for row in rows.iter().filter(|r| !r.deleted) {
        let (tbl, column) = match row.tbl {
            Table::Folders => (Table::Folders, "parent_id"),
            Table::Images => (Table::Folders, "folder_id"),
            Table::ImageTags => (Table::Images, "image_id"),
        };
        let Some(key) = row.text(column).filter(|key| !key.is_empty()) else {
            continue;
        };
        if !here.contains(&(tbl, key))
            && !known.exists([tbl.name(), key])?
            && seen.insert((tbl, key))
        {
            missing.push(Reference {
                tbl,
                key: key.into(),
            });
        }
    }
    Ok(missing)
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Kind {
    Original,
    Thumbnail,
}

impl Kind {
    /// The folder they're in, which is also what they're asked for by.
    pub fn folder(self) -> &'static str {
        match self {
            Self::Original => "originals",
            Self::Thumbnail => "thumbnails",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Needed {
    pub kind: Kind,
    pub name: String,
    /// Of what should be in it, where that's known.
    pub hash: Option<String>,
}

/// The files these need that aren't in this library.
pub fn missing_files(library: &Path, rows: &[Row]) -> Vec<Needed> {
    let mut needed = Vec::new();
    let mut seen = HashSet::new();
    for row in rows.iter().filter(|r| r.is_picture()) {
        for (kind, column) in [(Kind::Original, "original"), (Kind::Thumbnail, "thumbnail")] {
            let Some(name) = row.text(column).filter(|name| is_file_name(name)) else {
                continue;
            };
            if library.join(kind.folder()).join(name).exists() || !seen.insert((kind, name)) {
                continue;
            }
            needed.push(Needed {
                kind,
                name: name.into(),
                hash: row
                    .text("hash")
                    .filter(|_| kind == Kind::Original)
                    .map(Into::into),
            });
        }
    }
    needed
}

// MARK: - Applying

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Applied {
    pub applied: usize,
    /// For the toast: pictures and videos that weren't here before,
    pub added: usize,
    /// ones that went to the Trash or for good,
    pub removed: usize,
    /// and pictures, videos and boards someone edited. What Muse works out by itself, such as
    /// colours and the AI's tags, isn't news.
    pub changed: usize,
}

/// Parents before children, and things before what refers to them. Then what's deleted, the other
/// way around.
fn in_order(rows: Vec<Row>) -> Vec<Row> {
    let (mut dead, mut live): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| r.deleted);
    live.sort_by_key(|r| r.tbl);
    dead.sort_by_key(|r| std::cmp::Reverse(r.tbl));
    let boards = live.partition_point(|r| r.tbl == Table::Folders);
    let rest = live.split_off(boards);

    let mut sorted = Vec::with_capacity(live.len());
    let mut waiting: HashSet<String> = live.iter().map(|r| r.key.clone()).collect();
    while !live.is_empty() {
        let before = live.len();
        let mut left = Vec::new();
        for row in live {
            if row
                .text("parent_id")
                .is_some_and(|parent| waiting.contains(parent))
            {
                left.push(row);
            } else {
                waiting.remove(&row.key);
                sorted.push(row);
            }
        }
        live = left;
        if live.len() == before {
            // They contain each other. Which can't be so is decided as they're applied.
            sorted.append(&mut live);
        }
    }
    sorted.extend(rest);
    sorted.extend(dead);
    sorted
}

fn exists(db: &Connection, sql: &str, key: &[&str]) -> rusqlite::Result<bool> {
    db.prepare_cached(sql)?.exists(params_from_iter(key))
}

fn has_board(db: &Connection, id: &str) -> rusqlite::Result<bool> {
    exists(db, "SELECT 1 FROM folders WHERE id = ?", &[id])
}

fn has_picture(db: &Connection, id: &str) -> rusqlite::Result<bool> {
    exists(db, "SELECT 1 FROM images WHERE id = ?", &[id])
}

/// Whether `id` in `parent` would be inside itself.
fn contains_itself(db: &Connection, id: &str, parent: &str) -> rusqlite::Result<bool> {
    let mut find = db.prepare_cached("SELECT parent_id FROM folders WHERE id = ?")?;
    let mut at = Some(parent.to_owned());
    for _ in 0..1000 {
        match at {
            Some(board) if board == id => return Ok(true),
            Some(board) => {
                at = find
                    .query_row([board], |row| row.get(0))
                    .optional()?
                    .flatten()
            }
            None => break,
        }
    }
    Ok(false)
}

fn tag_id(db: &Connection, name: &str) -> rusqlite::Result<Option<String>> {
    db.prepare_cached("SELECT id FROM tags WHERE name = ?")?
        .query_row([name], |row| row.get(0))
        .optional()
}

fn make_tag(db: &Connection, name: &str, color: Option<&str>) -> rusqlite::Result<String> {
    if let Some(id) = tag_id(db, name)? {
        return Ok(id);
    }
    let id = db::new_id();
    db.prepare_cached("INSERT INTO tags (id, name, color) VALUES (?, ?, ?)")?
        .execute(params![id, name, color])?;
    Ok(id)
}

fn delete_picture(db: &Connection, id: &str) -> rusqlite::Result<()> {
    // As when the Trash is emptied: the row goes, and its files stay.
    db.prepare_cached("DELETE FROM images WHERE id = ?")?
        .execute([id])?;
    db.prepare_cached("DELETE FROM image_embeddings WHERE image_id = ?")?
        .execute([id])?;
    Ok(())
}

fn sql_of(value: Option<&Value>) -> Sql {
    match value {
        Some(Value::Bool(b)) => Sql::Integer((*b).into()),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Sql::Integer)
            .or(n.as_f64().map(Sql::Real))
            .unwrap_or(Sql::Null),
        Some(Value::String(text)) => Sql::Text(text.clone()),
        _ => Sql::Null,
    }
}

/// Takes in another library's rows, all or none. Those that aren't newer than what's here are left.
/// The files they name have to be here already.
///
/// The other's changes are written quietly and keep the version they came with. What this library
/// then does about them is its own change, and is logged. That's when a picture comes that's
/// here under another id, both having imported the file before they were paired: the one with
/// the smaller id is kept everywhere, and gets the other's tags and board.
pub fn apply(db: &Connection, library: &Path, rows: Vec<Row>) -> Result<Applied> {
    let mut news = News::default();
    let mut twins = Vec::new();
    let work = db::write(db)?;
    let applying = |on: i64| work.execute("UPDATE sync_state SET applying = ? WHERE id = 1", [on]);
    applying(1)?;
    for row in in_order(rows) {
        if !is_newer(&work, &row)? {
            continue;
        }
        let taken = match row.tbl {
            Table::Folders => apply_board(&work, &row, &mut news)?,
            Table::Images => apply_picture(&work, library, &row, &mut news, &mut twins)?,
            Table::ImageTags => apply_tagging(&work, &row, &mut news)?,
        };
        if taken {
            work.prepare_cached(
                "INSERT INTO sync_rows (tbl, row_key, version, origin, seq, deleted)
                 VALUES (?, ?, ?, ?, (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_rows), ?)
                 ON CONFLICT (tbl, row_key) DO UPDATE SET version = excluded.version,
                   origin = excluded.origin, seq = excluded.seq, deleted = excluded.deleted",
            )?
            .execute(params![
                row.tbl.name(),
                row.key,
                row.version,
                row.origin,
                row.deleted
            ])?;
            news.counts.applied += 1;
        }
    }
    applying(0)?;
    for (keep, drop) in twins {
        merge(&work, &keep, &drop)?;
    }
    work.commit()?;
    let edited = news.edited.difference(&news.added).count();
    news.counts.changed += edited;
    Ok(news.counts)
}

#[derive(Default)]
struct News {
    counts: Applied,
    added: HashSet<String>,
    edited: HashSet<String>,
}

fn apply_board(db: &Connection, row: &Row, news: &mut News) -> Result<bool> {
    // A new board isn't worth a mention; one that's renamed, moved or gone is.
    if has_board(db, &row.key)? {
        news.counts.changed += 1;
    }
    if row.deleted {
        db.prepare_cached("DELETE FROM folders WHERE id = ?")?
            .execute([&row.key])?;
        return Ok(true);
    }
    let Some(data) = &row.data else {
        return Ok(false);
    };
    let mut parent = row.text("parent_id").filter(|p| !p.is_empty());
    if let Some(id) = parent
        && (!has_board(db, id)? || contains_itself(db, &row.key, id)?)
    {
        parent = None;
    }
    let mut columns: HashMap<&str, Sql> = FOLDER_COLUMNS
        .iter()
        .chain(&["updated_at"])
        .map(|name| (*name, sql_of(data.get(*name))))
        .collect();
    columns.insert("parent_id", parent.map(str::to_owned).into());
    columns.insert("id", row.key.clone().into());
    upsert(db, "folders", &FOLDER_COLUMNS, &["updated_at"], &columns)?;
    Ok(true)
}

/// `columns` has something for `id`, and for everything in `names` and `more`.
fn upsert(
    db: &Connection,
    table: &str,
    names: &[&str],
    more: &[&str],
    columns: &HashMap<&str, Sql>,
) -> rusqlite::Result<()> {
    let names: Vec<&str> = names.iter().chain(more).copied().collect();
    let set: Vec<String> = names
        .iter()
        .map(|n| format!("{n} = excluded.{n}"))
        .collect();
    let statement = format!(
        "INSERT INTO {table} (id, {}) VALUES (?{}) ON CONFLICT (id) DO UPDATE SET {}",
        names.join(", "),
        ", ?".repeat(names.len()),
        set.join(", ")
    );
    let values = ["id"].iter().chain(&names).map(|name| &columns[name]);
    db.prepare_cached(&statement)?
        .execute(params_from_iter(values))?;
    Ok(())
}

/// What someone can have edited, as it was before.
struct Before {
    title: Option<String>,
    notes: Option<String>,
    source_url: Option<String>,
    rating: Option<f64>,
    folder_id: Option<String>,
    is_trashed: bool,
    captions_version: Option<f64>,
}

fn before(db: &Connection, id: &str) -> rusqlite::Result<Option<Before>> {
    db.prepare_cached(
        "SELECT title, notes, source_url, rating, folder_id, is_trashed, captions_version \
         FROM images WHERE id = ?",
    )?
    .query_row([id], |row| {
        Ok(Before {
            title: row.get(0)?,
            notes: row.get(1)?,
            source_url: row.get(2)?,
            rating: row.get(3)?,
            folder_id: row.get(4)?,
            is_trashed: row.get(5)?,
            captions_version: row.get(6)?,
        })
    })
    .optional()
}

fn apply_picture(
    db: &Connection,
    library: &Path,
    row: &Row,
    news: &mut News,
    twins: &mut Vec<(String, String)>,
) -> Result<bool> {
    let id = row.key.as_str();
    let before = before(db, id)?;
    if row.deleted {
        if before.is_some_and(|b| !b.is_trashed) {
            news.counts.removed += 1;
        }
        delete_picture(db, id)?;
        return Ok(true);
    }
    let (Some(data), Some(original)) = (&row.data, row.text("original")) else {
        return Ok(false);
    };
    let hash = row.text("hash").filter(|hash| !hash.is_empty());
    let twin: Option<String> = match hash {
        Some(hash) if before.is_none() => db
            .prepare_cached("SELECT id FROM images WHERE hash = ? AND id != ?")?
            .query_row([hash, id], |row| row.get(0))
            .optional()?,
        _ => None,
    };
    if twin.as_deref().is_some_and(|twin| twin < id) {
        // The one here is the one everybody keeps.
        return Ok(false);
    }

    let is_trashed = row.number("is_trashed").unwrap_or(0.0) != 0.0;
    match before {
        None => {
            db.prepare_cached("INSERT OR IGNORE INTO sync_received (image_id) VALUES (?)")?
                .execute([id])?;
            if !is_trashed {
                news.counts.added += 1;
                news.added.insert(id.into());
            }
        }
        Some(before) if !before.is_trashed && is_trashed => news.counts.removed += 1,
        Some(before) => {
            let edited = before.title.as_deref() != row.text("title")
                || before.source_url.as_deref() != row.text("source_url")
                || before.rating.unwrap_or(0.0) != row.number("rating").unwrap_or(0.0)
                || before.folder_id.as_deref() != row.text("folder_id")
                || (before.is_trashed && !is_trashed)
                // The AI's notes come with a new version of its captions, and a person's don't.
                || (before.notes.as_deref() != row.text("notes")
                    && before.captions_version == row.number("captions_version"));
            if edited {
                news.edited.insert(id.into());
            }
        }
    }

    let mut columns: HashMap<&str, Sql> = IMAGE_COLUMNS
        .iter()
        .chain(&["updated_at"])
        .map(|name| (*name, sql_of(data.get(*name))))
        .collect();
    columns.insert("id", id.to_owned().into());
    if columns["rating"] == Sql::Null {
        columns.insert("rating", 0.into());
    }
    let board = match row.text("folder_id").filter(|board| !board.is_empty()) {
        Some(board) if has_board(db, board)? => Some(board.to_owned()),
        _ => None,
    };
    columns.insert("folder_id", board.into());
    let phash = row.text("phash").filter(|p| !p.is_empty());
    columns.insert("phash", phash.map(base64::decode).into());
    let path = |folder: &str, name: &str| {
        library
            .join(folder)
            .join(name)
            .to_string_lossy()
            .into_owned()
    };
    columns.insert("original_path", path("originals", original).into());
    let thumbnail = row.text("thumbnail").filter(|name| !name.is_empty());
    let thumbnail = thumbnail.map(|name| path("thumbnails", name));
    columns.insert("thumbnail_path", thumbnail.into());
    let more = ["updated_at", "original_path", "thumbnail_path"];
    upsert(db, "images", &IMAGE_COLUMNS, &more, &columns)?;

    db.prepare_cached("DELETE FROM image_colors WHERE image_id = ?")?
        .execute([id])?;
    for color in data["colors"].as_array().into_iter().flatten() {
        db.prepare_cached(
            "INSERT INTO image_colors (id, image_id, hex_color, percentage, sort_order) \
             VALUES (?, ?, ?, ?, ?)",
        )?
        .execute(params![
            db::new_id(),
            id,
            sql_of(color.get("hex_color")),
            sql_of(color.get("percentage")),
            sql_of(color.get("sort_order")),
        ])?;
    }
    db.prepare_cached("DELETE FROM image_embeddings WHERE image_id = ?")?
        .execute([id])?;
    if let Some(embedding) = row.text("embedding").filter(|e| !e.is_empty()) {
        db.prepare_cached("INSERT INTO image_embeddings (image_id, embedding) VALUES (?, ?)")?
            .execute(params![id, base64::decode(embedding)])?;
    }
    if let Some(twin) = twin {
        twins.push((id.into(), twin));
    }
    Ok(true)
}

fn apply_tagging(db: &Connection, row: &Row, news: &mut News) -> Result<bool> {
    let (image, tag) = link(&row.key);
    let has_picture = has_picture(db, image)?;
    let by_hand = if row.deleted {
        exists(
            db,
            "SELECT 1 FROM image_tags it JOIN tags t ON t.id = it.tag_id \
             WHERE it.image_id = ? AND t.name = ? AND it.is_auto = 0",
            &[image, tag],
        )?
    } else {
        row.number("is_auto") == Some(0.0)
    };
    if by_hand && has_picture {
        news.edited.insert(image.into());
    }
    if row.deleted {
        if let Some(id) = tag_id(db, tag)? {
            db.prepare_cached("DELETE FROM image_tags WHERE image_id = ? AND tag_id = ?")?
                .execute([image, &id])?;
            if !exists(db, "SELECT 1 FROM image_tags WHERE tag_id = ?", &[&id])? {
                db.prepare_cached("DELETE FROM tags WHERE id = ?")?
                    .execute([&id])?;
            }
        }
        return Ok(true);
    }
    let Some(data) = &row.data else {
        return Ok(false);
    };
    if !has_picture {
        // It isn't here, and isn't coming.
        return Ok(false);
    }
    let id = make_tag(db, tag, row.text("tag_color"))?;
    db.prepare_cached(
        "INSERT INTO image_tags (image_id, tag_id, is_auto, confidence) VALUES (?, ?, ?, ?)
         ON CONFLICT (image_id, tag_id) DO UPDATE SET is_auto = excluded.is_auto, \
           confidence = excluded.confidence",
    )?
    .execute(params![
        image,
        id,
        sql_of(data.get("is_auto")),
        sql_of(data.get("confidence"))
    ])?;
    Ok(true)
}

/// Makes one of two of the same picture.
fn merge(db: &Connection, keep: &str, drop: &str) -> rusqlite::Result<()> {
    if !has_picture(db, keep)? || !has_picture(db, drop)? {
        return Ok(());
    }
    db.execute(
        "INSERT OR IGNORE INTO image_tags (image_id, tag_id, is_auto, confidence)
         SELECT ?, tag_id, is_auto, confidence FROM image_tags WHERE image_id = ?",
        [keep, drop],
    )?;
    db.execute(
        "UPDATE images SET folder_id = (SELECT folder_id FROM images WHERE id = ?1),
           updated_at = datetime('now')
         WHERE id = ?2 AND folder_id IS NULL
           AND (SELECT folder_id FROM images WHERE id = ?1) IS NOT NULL",
        [drop, keep],
    )?;
    delete_picture(db, drop)
}
