use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tag {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub created_at: String,
    /// Pictures with it, those in the Trash included. Only [`all`] counts them.
    pub image_count: Option<i64>,
}

/// A tag as one picture has it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ImageTag {
    #[serde(flatten)]
    pub tag: Tag,
    /// The AI added it.
    pub is_auto: bool,
    pub confidence: Option<f64>,
}

fn read(row: &Row) -> rusqlite::Result<Tag> {
    Ok(Tag {
        id: row.get("id")?,
        name: row.get("name")?,
        color: row.get("color")?,
        created_at: row
            .get::<_, Option<String>>("created_at")?
            .unwrap_or_default(),
        image_count: None,
    })
}

/// Every tag on a picture, by name. Tags on none are deleted on the way.
pub fn all(db: &Connection) -> rusqlite::Result<Vec<Tag>> {
    let (used, unused): (Vec<_>, Vec<_>) = db
        .prepare_cached(
            "SELECT t.*, COUNT(it.image_id) as image_count
             FROM tags t
             LEFT JOIN image_tags it ON it.tag_id = t.id
             LEFT JOIN images i ON i.id = it.image_id AND i.is_trashed = 0
             GROUP BY t.id
             ORDER BY t.name",
        )?
        .query_map([], |row| {
            Ok(Tag {
                image_count: row.get("image_count")?,
                ..read(row)?
            })
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .partition(|tag| tag.image_count > Some(0));
    for tag in unused {
        delete(db, &tag.id)?;
    }
    Ok(used)
}

pub fn get(db: &Connection, id: &str) -> rusqlite::Result<Option<Tag>> {
    db.prepare_cached("SELECT * FROM tags WHERE id = ?")?
        .query_row([id], read)
        .optional()
}

/// The tag called exactly `name`, made if there isn't one.
pub fn create(db: &Connection, name: &str, color: Option<&str>) -> rusqlite::Result<Tag> {
    let existing = db
        .prepare_cached("SELECT * FROM tags WHERE name = ?")?
        .query_row([name], read)
        .optional()?;
    if let Some(tag) = existing {
        return Ok(tag);
    }
    let id = super::new_id();
    db.prepare_cached("INSERT INTO tags (id, name, color) VALUES (?, ?, ?)")?
        .execute(params![id, name, color])?;
    get(db, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

pub fn delete(db: &Connection, id: &str) -> rusqlite::Result<()> {
    db.prepare_cached("DELETE FROM tags WHERE id = ?")?
        .execute([id])?;
    Ok(())
}

/// `is_auto` is for one the AI chose, with how sure it was.
pub fn add_to_image(
    db: &Connection,
    image: &str,
    tag: &str,
    is_auto: bool,
    confidence: Option<f64>,
) -> rusqlite::Result<()> {
    db.prepare_cached(
        "INSERT OR IGNORE INTO image_tags (image_id, tag_id, is_auto, confidence) VALUES (?, ?, ?, ?)",
    )?
    .execute(params![image, tag, is_auto, confidence])?;
    Ok(())
}

/// Deletes the tag too if that was the last picture with it.
pub fn remove_from_image(db: &Connection, image: &str, tag: &str) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM image_tags WHERE image_id = ? AND tag_id = ?",
        [image, tag],
    )?;
    if !db
        .prepare_cached("SELECT 1 FROM image_tags WHERE tag_id = ?")?
        .exists([tag])?
    {
        delete(db, tag)?;
    }
    Ok(())
}

pub fn for_image(db: &Connection, image: &str) -> rusqlite::Result<Vec<ImageTag>> {
    db.prepare_cached(
        "SELECT t.*, it.is_auto, it.confidence
         FROM tags t
         JOIN image_tags it ON it.tag_id = t.id
         WHERE it.image_id = ?
         ORDER BY t.name",
    )?
    .query_map([image], |row| {
        Ok(ImageTag {
            tag: read(row)?,
            is_auto: row.get::<_, Option<bool>>("is_auto")?.unwrap_or(false),
            confidence: row.get("confidence")?,
        })
    })?
    .collect()
}
