//! Pictures and videos.

use rusqlite::types::{FromSql, FromSqlResult, Value, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde::Serialize;

use crate::color_index::ColorIndex;
use crate::palette::PaletteColor;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Image {
    pub id: String,
    pub filename: String,
    pub original_path: String,
    pub thumbnail_path: Option<String>,
    pub title: String,
    pub notes: String,
    pub alt_text: String,
    pub source_url: String,
    /// 1.6.0 shows this nowhere, but it syncs.
    pub rating: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub file_size: Option<i64>,
    /// The extension, without its dot.
    pub file_type: Option<String>,
    pub hash: Option<String>,
    pub is_trashed: bool,
    pub trashed_at: Option<String>,
    pub folder_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub imported_at: String,
    pub file_created_at: Option<String>,
    pub file_modified_at: Option<String>,
    /// Of a video, if it says.
    pub duration_ms: Option<i64>,
    pub indexed_chromatic: Option<i64>,
    pub indexed_hue_bucket: Option<i64>,
    pub indexed_hue_strength: Option<f64>,
    pub indexed_hue_degrees: Option<f64>,
    pub indexed_hue_bucket_2: Option<i64>,
    pub indexed_hue_strength_2: Option<f64>,
    pub phash: Option<Vec<u8>>,
    pub captions_version: Option<i64>,
}

/// JavaScript has one kind of number, so 1.6.0 can have left a fraction where a whole one goes.
struct Whole(i64);

impl FromSql for Whole {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value {
            ValueRef::Real(v) => Ok(Self(v.round() as i64)),
            other => i64::column_result(other).map(Self),
        }
    }
}

pub(crate) fn read(row: &Row) -> rusqlite::Result<Image> {
    let text =
        |name| Ok::<_, rusqlite::Error>(row.get::<_, Option<String>>(name)?.unwrap_or_default());
    let whole = |name| Ok::<_, rusqlite::Error>(row.get::<_, Option<Whole>>(name)?.map(|n| n.0));
    Ok(Image {
        id: row.get("id")?,
        filename: row.get("filename")?,
        original_path: row.get("original_path")?,
        thumbnail_path: row.get("thumbnail_path")?,
        title: text("title")?,
        notes: text("notes")?,
        alt_text: text("alt_text")?,
        source_url: text("source_url")?,
        rating: whole("rating")?.unwrap_or(0),
        width: whole("width")?,
        height: whole("height")?,
        file_size: whole("file_size")?,
        file_type: row.get("file_type")?,
        hash: row.get("hash")?,
        is_trashed: whole("is_trashed")?.is_some_and(|n| n != 0),
        trashed_at: row.get("trashed_at")?,
        folder_id: row.get("folder_id")?,
        created_at: text("created_at")?,
        updated_at: text("updated_at")?,
        imported_at: text("imported_at")?,
        file_created_at: row.get("file_created_at")?,
        file_modified_at: row.get("file_modified_at")?,
        duration_ms: whole("duration_ms")?,
        indexed_chromatic: whole("indexed_chromatic")?,
        indexed_hue_bucket: whole("indexed_hue_bucket")?,
        indexed_hue_strength: row.get("indexed_hue_strength")?,
        indexed_hue_degrees: row.get("indexed_hue_degrees")?,
        indexed_hue_bucket_2: whole("indexed_hue_bucket_2")?,
        indexed_hue_strength_2: row.get("indexed_hue_strength_2")?,
        phash: row.get("phash")?,
        captions_version: whole("captions_version")?,
    })
}

/// Which pictures to list. The default is all that aren't in the Trash.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub trashed: bool,
    /// `Some(None)` is those on no board.
    pub folder_id: Option<Option<String>>,
    pub file_type: Option<String>,
    /// Those with any of these.
    pub tag_ids: Vec<String>,
    pub untagged: bool,
}

/// Newest import first, and how many there are without the limit. `None` is no limit.
pub fn query(
    db: &Connection,
    filter: &Filter,
    limit: Option<u32>,
    offset: u32,
) -> rusqlite::Result<(Vec<Image>, i64)> {
    let mut clauses = vec!["i.is_trashed = ?".to_string()];
    let mut values = vec![Value::from(filter.trashed)];
    match &filter.folder_id {
        None => {}
        Some(None) => clauses.push("i.folder_id IS NULL".into()),
        Some(Some(id)) => {
            clauses.push("i.folder_id = ?".into());
            values.push(id.clone().into());
        }
    }
    if let Some(file_type) = filter.file_type.as_ref().filter(|t| !t.is_empty()) {
        clauses.push("i.file_type = ?".into());
        values.push(file_type.clone().into());
    }
    if !filter.tag_ids.is_empty() {
        let marks = vec!["?"; filter.tag_ids.len()].join(",");
        clauses.push(format!(
            "i.id IN (SELECT image_id FROM image_tags WHERE tag_id IN ({marks}))"
        ));
        values.extend(filter.tag_ids.iter().cloned().map(Value::from));
    }
    if filter.untagged {
        clauses.push("i.id NOT IN (SELECT image_id FROM image_tags)".into());
    }
    let clauses = clauses.join(" AND ");

    let total = db
        .prepare_cached(&format!(
            "SELECT COUNT(*) as total FROM images i WHERE {clauses}"
        ))?
        .query_row(params_from_iter(&values), |row| row.get(0))?;
    values.push(limit.map_or(-1, i64::from).into());
    values.push(i64::from(offset).into());
    let images = db
        .prepare_cached(&format!(
            "SELECT i.* FROM images i WHERE {clauses} ORDER BY i.imported_at DESC LIMIT ? OFFSET ?"
        ))?
        .query_map(params_from_iter(&values), read)?
        .collect::<Result<_, _>>()?;
    Ok((images, total))
}

pub fn get(db: &Connection, id: &str) -> rusqlite::Result<Option<Image>> {
    db.prepare_cached("SELECT * FROM images WHERE id = ?")?
        .query_row([id], read)
        .optional()
}

pub fn with_hash(db: &Connection, hash: &str) -> rusqlite::Result<Option<Image>> {
    db.prepare_cached("SELECT * FROM images WHERE hash = ?")?
        .query_row([hash], read)
        .optional()
}

#[derive(Clone, Debug, Default)]
pub struct NewImage {
    pub filename: String,
    pub original_path: String,
    pub thumbnail_path: Option<String>,
    pub title: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub file_size: Option<i64>,
    pub file_type: Option<String>,
    pub hash: Option<String>,
    pub folder_id: Option<String>,
    pub file_created_at: Option<String>,
    pub file_modified_at: Option<String>,
    pub duration_ms: Option<i64>,
}

pub fn create(db: &Connection, new: &NewImage) -> rusqlite::Result<Image> {
    let id = super::new_id();
    db.prepare_cached(
        "INSERT INTO images (id, filename, original_path, thumbnail_path, title, width, height, file_size, file_type, hash, folder_id, file_created_at, file_modified_at, duration_ms)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?
    .execute(params![
        id, new.filename, new.original_path, new.thumbnail_path, new.title, new.width, new.height,
        new.file_size, new.file_type, new.hash, new.folder_id, new.file_created_at,
        new.file_modified_at, new.duration_ms,
    ])?;
    get(db, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

/// What to change; `None` leaves a field as it is.
#[derive(Clone, Debug, Default)]
pub struct Changes {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub alt_text: Option<String>,
    pub source_url: Option<String>,
    pub folder_id: Option<Option<String>>,
}

pub fn update(db: &Connection, id: &str, changes: Changes) -> rusqlite::Result<Image> {
    let was = get(db, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    db.prepare_cached(
        "UPDATE images SET title = ?, notes = ?, alt_text = ?, source_url = ?, folder_id = ?, updated_at = datetime('now')
         WHERE id = ?",
    )?
    .execute(params![
        changes.title.unwrap_or(was.title),
        changes.notes.unwrap_or(was.notes),
        changes.alt_text.unwrap_or(was.alt_text),
        changes.source_url.unwrap_or(was.source_url),
        changes.folder_id.unwrap_or(was.folder_id),
        id,
    ])?;
    get(db, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

pub fn set_phash(db: &Connection, id: &str, phash: &[u8]) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE images SET phash = ?, updated_at = datetime('now') WHERE id = ?",
        params![phash, id],
    )?;
    Ok(())
}

pub fn set_captions_version(db: &Connection, id: &str, version: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE images SET captions_version = ? WHERE id = ?",
        params![version, id],
    )?;
    Ok(())
}

pub fn trash(db: &Connection, id: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE images SET is_trashed = 1, trashed_at = datetime('now') WHERE id = ?",
        [id],
    )?;
    Ok(())
}

pub fn restore(db: &Connection, id: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE images SET is_trashed = 0, trashed_at = NULL WHERE id = ?",
        [id],
    )?;
    Ok(())
}

/// Takes it out of the library for good. Its files stay where they are.
pub fn delete(db: &Connection, id: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM images WHERE id = ?", [id])?;
    // Nothing cascades to a sqlite-vec table, and a vector left behind would take up a place in
    // every search.
    if let Err(e) = db.execute("DELETE FROM image_embeddings WHERE image_id = ?", [id]) {
        log::warn!("couldn't delete the vector for {id}: {e}");
    }
    Ok(())
}

fn trashed(db: &Connection) -> rusqlite::Result<Vec<String>> {
    db.prepare("SELECT id FROM images WHERE is_trashed = 1")?
        .query_map([], |row| row.get(0))?
        .collect()
}

pub fn restore_all(db: &Connection) -> rusqlite::Result<usize> {
    let ids = trashed(db)?;
    ids.iter().try_for_each(|id| restore(db, id))?;
    Ok(ids.len())
}

pub fn empty_trash(db: &Connection) -> rusqlite::Result<usize> {
    let ids = trashed(db)?;
    ids.iter().try_for_each(|id| delete(db, id))?;
    Ok(ids.len())
}

/// Deletes what's been in the Trash for more than this many days.
pub fn delete_trashed_for(db: &Connection, days: u32) -> rusqlite::Result<usize> {
    let work = super::write(db)?;
    let ids: Vec<String> = work
        .prepare(
            "SELECT id FROM images WHERE is_trashed = 1 AND trashed_at IS NOT NULL
             AND trashed_at < datetime('now', ?)",
        )?
        .query_map([format!("-{days} days")], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    ids.iter().try_for_each(|id| delete(&work, id))?;
    work.commit()?;
    Ok(ids.len())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Counts {
    pub total: i64,
    pub uncategorized: i64,
    pub untagged: i64,
    pub trashed: i64,
}

pub fn counts(db: &Connection) -> rusqlite::Result<Counts> {
    let count = |clauses: &str| -> rusqlite::Result<i64> {
        db.prepare_cached(&format!(
            "SELECT COUNT(*) as total FROM images i WHERE {clauses}"
        ))?
        .query_row([], |row| row.get(0))
    };
    Ok(Counts {
        total: count("is_trashed = 0")?,
        uncategorized: count("is_trashed = 0 AND folder_id IS NULL")?,
        untagged: count("i.is_trashed = 0 AND i.id NOT IN (SELECT image_id FROM image_tags)")?,
        trashed: count("is_trashed = 1")?,
    })
}

/// The palette, most common first.
pub fn colors(db: &Connection, image: &str) -> rusqlite::Result<Vec<PaletteColor>> {
    db.prepare_cached("SELECT * FROM image_colors WHERE image_id = ? ORDER BY sort_order")?
        .query_map([image], |row| {
            Ok(PaletteColor {
                hex: row.get("hex_color")?,
                percentage: row.get::<_, Option<f64>>("percentage")?.unwrap_or(0.0),
            })
        })?
        .collect()
}

pub fn set_colors(db: &Connection, image: &str, colors: &[PaletteColor]) -> rusqlite::Result<()> {
    let work = crate::db::write(db)?;
    work.execute("DELETE FROM image_colors WHERE image_id = ?", [image])?;
    for (order, color) in colors.iter().enumerate() {
        work.prepare_cached(
            "INSERT INTO image_colors (id, image_id, hex_color, percentage, sort_order) VALUES (?, ?, ?, ?, ?)",
        )?
        .execute(params![super::new_id(), image, color.hex, color.percentage, order as i64])?;
    }
    work.commit()
}

pub fn set_color_index(db: &Connection, image: &str, index: &ColorIndex) -> rusqlite::Result<()> {
    db.prepare_cached(
        "UPDATE images SET
           indexed_chromatic = ?, indexed_hue_bucket = ?, indexed_hue_strength = ?,
           indexed_hue_degrees = ?, indexed_hue_bucket_2 = ?, indexed_hue_strength_2 = ?,
           updated_at = datetime('now')
         WHERE id = ?",
    )?
    .execute(params![
        index.chromatic,
        index.hue_bucket.map(|b| b as i64),
        index.hue_strength,
        index.hue_degrees,
        index.hue_bucket_2.map(|b| b as i64),
        index.hue_strength_2,
        image,
    ])?;
    Ok(())
}

/// Pictures that have a thumbnail but no palette, as `(id, thumbnail)`.
pub fn without_palettes(db: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    db.prepare(
        "SELECT i.id, i.thumbnail_path
         FROM images i
         LEFT JOIN image_colors c ON c.image_id = i.id
         WHERE i.is_trashed = 0
           AND i.thumbnail_path IS NOT NULL
           AND length(trim(i.thumbnail_path)) > 0
           AND c.image_id IS NULL
         GROUP BY i.id",
    )?
    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}
