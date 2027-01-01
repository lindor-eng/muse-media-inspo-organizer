//! Boards, which the database calls folders.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub sort_order: i64,
    pub color: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// Pictures in it that aren't in the Trash. Only [`all`] counts them.
    pub image_count: Option<i64>,
}

/// What to change; `None` leaves a field as it is.
#[derive(Clone, Debug, Default)]
pub struct Changes {
    pub name: Option<String>,
    pub parent_id: Option<Option<String>>,
    pub sort_order: Option<i64>,
    pub color: Option<Option<String>>,
}

fn read(row: &Row) -> rusqlite::Result<Folder> {
    Ok(Folder {
        id: row.get("id")?,
        name: row.get("name")?,
        parent_id: row.get("parent_id")?,
        sort_order: row.get::<_, Option<i64>>("sort_order")?.unwrap_or(0),
        color: row.get("color")?,
        created_at: row
            .get::<_, Option<String>>("created_at")?
            .unwrap_or_default(),
        updated_at: row
            .get::<_, Option<String>>("updated_at")?
            .unwrap_or_default(),
        image_count: None,
    })
}

pub fn all(db: &Connection) -> rusqlite::Result<Vec<Folder>> {
    db.prepare_cached(
        "SELECT f.*, COUNT(i.id) as image_count
         FROM folders f
         LEFT JOIN images i ON i.folder_id = f.id AND i.is_trashed = 0
         GROUP BY f.id
         ORDER BY f.sort_order",
    )?
    .query_map([], |row| {
        Ok(Folder {
            image_count: row.get("image_count")?,
            ..read(row)?
        })
    })?
    .collect()
}

pub fn get(db: &Connection, id: &str) -> rusqlite::Result<Option<Folder>> {
    db.prepare_cached("SELECT * FROM folders WHERE id = ?")?
        .query_row([id], read)
        .optional()
}

/// Adds a board after the others beside it.
pub fn create(db: &Connection, name: &str, parent_id: Option<&str>) -> rusqlite::Result<Folder> {
    let id = super::new_id();
    let next: i64 = db.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 as next FROM folders WHERE parent_id IS ?",
        [parent_id],
        |row| row.get(0),
    )?;
    db.execute(
        "INSERT INTO folders (id, name, parent_id, sort_order, color) VALUES (?, ?, ?, ?, NULL)",
        params![id, name, parent_id, next],
    )?;
    get(db, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

pub fn update(db: &Connection, id: &str, changes: Changes) -> rusqlite::Result<Folder> {
    let was = get(db, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    db.execute(
        "UPDATE folders SET name = ?, parent_id = ?, sort_order = ?, color = ?, updated_at = datetime('now')
         WHERE id = ?",
        params![
            changes.name.unwrap_or(was.name),
            changes.parent_id.unwrap_or(was.parent_id),
            changes.sort_order.unwrap_or(was.sort_order),
            changes.color.unwrap_or(was.color),
            id,
        ],
    )?;
    get(db, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

/// Its boards go too. Pictures in them stay in the library, on no board.
pub fn delete(db: &Connection, id: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM folders WHERE id = ?", [id])?;
    Ok(())
}
