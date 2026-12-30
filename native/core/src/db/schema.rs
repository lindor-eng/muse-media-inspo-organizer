//! Tables, and what brings older libraries up to date. The order is 1.6.0's, so a library gets its
//! columns in the same places.

use rusqlite::{Connection, params};

/// nomic-embed-text's length; 512 was an earlier model's.
pub const DIMENSIONS: usize = 768;

const VECTORS: &str = "
CREATE VIRTUAL TABLE IF NOT EXISTS image_embeddings USING vec0(
    image_id TEXT PRIMARY KEY,
    embedding float[768]
);
";

pub fn migrate(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(include_str!("schema.sql"))?;
    drop_vectors_of_another_length(db)?;
    db.execute_batch(VECTORS)?;
    for (column, kind) in [
        ("indexed_chromatic", "INTEGER"),
        ("indexed_hue_bucket", "INTEGER"),
        ("indexed_hue_strength", "REAL"),
        ("indexed_hue_degrees", "REAL"),
        ("indexed_hue_bucket_2", "INTEGER"),
        ("indexed_hue_strength_2", "REAL"),
    ] {
        add_column(db, column, kind)?;
    }
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_images_dominant_hue ON images(indexed_hue_bucket)",
    )?;
    add_column(db, "phash", "BLOB")?;
    if let Err(e) = drop_orphaned_vectors(db) {
        log::warn!("couldn't clear out vectors whose pictures are gone: {e}");
    }
    add_column(db, "alt_text", "TEXT DEFAULT ''")?;
    // Which model and prompt described the picture; anything older is described again.
    add_column(db, "captions_version", "INTEGER DEFAULT 1")?;
    add_column(db, "duration_ms", "INTEGER")?;

    // Last, so its triggers see every column.
    crate::sync::schema::install(db)
}

fn add_column(db: &Connection, name: &str, kind: &str) -> rusqlite::Result<()> {
    if !db.column_exists(None, "images", name)? {
        db.execute_batch(&format!("ALTER TABLE images ADD COLUMN {name} {kind}"))?;
    }
    Ok(())
}

/// sqlite-vec doesn't say what length a table holds, so try one of ours.
fn drop_vectors_of_another_length(db: &Connection) -> rusqlite::Result<()> {
    if !db.table_exists(None, "image_embeddings")? {
        return Ok(());
    }
    let fits = || -> rusqlite::Result<()> {
        let probe = db.unchecked_transaction()?;
        let id = format!("__dim_probe__{}", crate::db::new_id());
        probe.execute(
            "INSERT INTO image_embeddings (image_id, embedding) VALUES (?, ?)",
            params![id, vec![0u8; DIMENSIONS * 4]],
        )?;
        probe.rollback()
    };
    match fits() {
        Ok(()) => Ok(()),
        // Another program is writing: that says nothing about the length.
        Err(e) if is_busy(&e) => Err(e),
        Err(_) => {
            log::info!("making the embeddings table again for {DIMENSIONS} numbers");
            db.execute_batch("DROP TABLE image_embeddings")
        }
    }
}

fn is_busy(error: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked, DiskFull, ReadOnly, SystemIoFailure};
    matches!(
        error.sqlite_error_code(),
        Some(DatabaseBusy | DatabaseLocked | DiskFull | ReadOnly | SystemIoFailure)
    )
}

/// Deleting a picture didn't always delete its vector. One at a time, as sqlite-vec can't be
/// relied on to delete by subquery.
fn drop_orphaned_vectors(db: &Connection) -> rusqlite::Result<()> {
    let orphans: Vec<String> = db
        .prepare(
            "SELECT e.image_id AS id FROM image_embeddings e
             LEFT JOIN images i ON i.id = e.image_id WHERE i.id IS NULL",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for id in &orphans {
        db.execute("DELETE FROM image_embeddings WHERE image_id = ?", [id])?;
    }
    Ok(())
}
