//! The change log sync is built on, exactly as 1.6.0 keeps it.
//!
//! `sync_rows` has an entry per synced row: which version of it this library has, which computer
//! made that version, and `seq`, the order this library came to have it in. Triggers keep it
//! current, so nothing that writes to the library needs to know about sync. They stay quiet while
//! sync itself writes (`sync_state.applying = 1`), so a peer's row keeps the version it came with.
//!
//! Versions are milliseconds since 1970, but at least one more than the row's last, so an edit made
//! where the clock runs behind still wins. Tags go by name, not id: a "poster" tag made on two
//! computers is one tag. Embeddings can't have triggers; [`mark_image_changed`] covers them.

use rusqlite::{Connection, OptionalExtension, named_params, params};

/// Change this with any trigger below: they're made again when it differs from the library's.
const TRIGGERS_VERSION: &str = "1";

/// Where this computer keeps the files isn't here, nor is `updated_at`, which only changes
/// alongside something that is.
pub const IMAGE_COLUMNS: [&str; 27] = [
    "filename",
    "title",
    "notes",
    "alt_text",
    "source_url",
    "rating",
    "width",
    "height",
    "file_size",
    "file_type",
    "hash",
    "is_trashed",
    "trashed_at",
    "folder_id",
    "created_at",
    "imported_at",
    "file_created_at",
    "file_modified_at",
    "duration_ms",
    "captions_version",
    "phash",
    "indexed_chromatic",
    "indexed_hue_bucket",
    "indexed_hue_strength",
    "indexed_hue_degrees",
    "indexed_hue_bucket_2",
    "indexed_hue_strength_2",
];

pub const FOLDER_COLUMNS: [&str; 5] = ["name", "parent_id", "sort_order", "color", "created_at"];

/// "This row changed here": a new version, this computer as its origin, the next `seq`.
pub fn log_change_sql(table: &str, key: &str, deleted: bool) -> String {
    let deleted = u8::from(deleted);
    format!(
        "
    INSERT INTO sync_rows (tbl, row_key, version, origin, seq, deleted)
    VALUES (
      '{table}', {key},
      MAX(
        CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER),
        COALESCE((SELECT version FROM sync_rows WHERE tbl = '{table}' AND row_key = {key}), 0) + 1
      ),
      (SELECT value FROM settings WHERE key = 'sync_device_id'),
      (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_rows),
      {deleted}
    )
    ON CONFLICT (tbl, row_key) DO UPDATE SET
      version = excluded.version, origin = excluded.origin, seq = excluded.seq, deleted = excluded.deleted;"
    )
}

fn triggers_sql() -> String {
    const QUIET: &str = "(SELECT applying FROM sync_state WHERE id = 1) = 0";
    const OLD_LINK: &str = "OLD.image_id || '|' || (SELECT name FROM tags WHERE id = OLD.tag_id)";
    const NEW_LINK: &str = "NEW.image_id || '|' || (SELECT name FROM tags WHERE id = NEW.tag_id)";
    let changed = |columns: &[&str]| {
        columns
            .iter()
            .map(|c| format!("OLD.{c} IS NOT NEW.{c}"))
            .collect::<Vec<_>>()
            .join(" OR ")
    };
    let (folder, image) = (changed(&FOLDER_COLUMNS), changed(&IMAGE_COLUMNS));
    let log = log_change_sql;

    let names = [
        "folders_insert",
        "folders_update",
        "folders_delete",
        "images_insert",
        "images_update",
        "images_delete",
        "colors_insert",
        "colors_delete",
        "links_insert",
        "links_update",
        "links_delete",
        "tags_delete",
    ];
    let mut sql: String = names
        .iter()
        .map(|n| format!("DROP TRIGGER IF EXISTS sync_{n};\n"))
        .collect();

    let mut trigger = |name: &str, on: &str, when: &str, does: String| {
        sql += &format!("\nCREATE TRIGGER sync_{name} {on}{when}\nBEGIN {does} END;\n");
    };
    let quiet = format!(" WHEN {QUIET}");
    trigger(
        "folders_insert",
        "AFTER INSERT ON folders",
        &quiet,
        log("folders", "NEW.id", false),
    );
    let when = format!("{quiet} AND ({folder})");
    trigger(
        "folders_update",
        "AFTER UPDATE ON folders",
        &when,
        log("folders", "NEW.id", false),
    );
    trigger(
        "folders_delete",
        "AFTER DELETE ON folders",
        &quiet,
        log("folders", "OLD.id", true),
    );

    trigger(
        "images_insert",
        "AFTER INSERT ON images",
        &quiet,
        log("images", "NEW.id", false),
    );
    let when = format!("{quiet} AND ({image})");
    trigger(
        "images_update",
        "AFTER UPDATE ON images",
        &when,
        log("images", "NEW.id", false),
    );
    trigger(
        "images_delete",
        "AFTER DELETE ON images",
        &quiet,
        log("images", "OLD.id", true),
    );

    // A palette travels with its picture, so changing one changes the picture.
    let there = |row: &str| {
        format!("\nWHEN {QUIET} AND EXISTS (SELECT 1 FROM images WHERE id = {row}.image_id)")
    };
    let does = log("images", "NEW.image_id", false);
    trigger(
        "colors_insert",
        "AFTER INSERT ON image_colors",
        &there("NEW"),
        does,
    );
    let does = log("images", "OLD.image_id", false);
    trigger(
        "colors_delete",
        "AFTER DELETE ON image_colors",
        &there("OLD"),
        does,
    );

    // A link deleted because its tag was fires once the tag is gone and can't be named;
    // `sync_tags_delete` has already logged it.
    let there = |row: &str| {
        format!("\nWHEN {QUIET} AND EXISTS (SELECT 1 FROM tags WHERE id = {row}.tag_id)")
    };
    let link = |key, deleted| log("image_tags", key, deleted);
    trigger(
        "links_insert",
        "AFTER INSERT ON image_tags",
        &there("NEW"),
        link(NEW_LINK, false),
    );
    let when = there("NEW")
        + "\n  AND (OLD.is_auto IS NOT NEW.is_auto OR OLD.confidence IS NOT NEW.confidence)";
    trigger(
        "links_update",
        "AFTER UPDATE ON image_tags",
        &when,
        link(NEW_LINK, false),
    );
    trigger(
        "links_delete",
        "AFTER DELETE ON image_tags",
        &there("OLD"),
        link(OLD_LINK, true),
    );

    sql += &format!(
        "
CREATE TRIGGER sync_tags_delete BEFORE DELETE ON tags WHEN {QUIET}
BEGIN
  INSERT INTO sync_rows (tbl, row_key, version, origin, seq, deleted)
  SELECT
    'image_tags', it.image_id || '|' || OLD.name,
    MAX(
      CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER),
      COALESCE((SELECT version FROM sync_rows WHERE tbl = 'image_tags' AND row_key = it.image_id || '|' || OLD.name), 0) + 1
    ),
    (SELECT value FROM settings WHERE key = 'sync_device_id'),
    (SELECT COALESCE(MAX(seq), 0) FROM sync_rows) + ROW_NUMBER() OVER (),
    1
  FROM image_tags it WHERE it.tag_id = OLD.id
  ON CONFLICT (tbl, row_key) DO UPDATE SET
    version = excluded.version, origin = excluded.origin, seq = excluded.seq, deleted = excluded.deleted;
END;
"
    );
    sql
}

/// Makes the change log and its triggers, and logs every row older than them.
pub fn install(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(include_str!("tables.sql"))?;
    // Only ever set inside a transaction, so a crash can't leave it on, but be certain.
    db.execute("UPDATE sync_state SET applying = 0 WHERE id = 1", [])?;
    for key in ["sync_device_id", "sync_epoch"] {
        db.execute(
            "INSERT OR IGNORE INTO settings (key, value) VALUES (?, lower(hex(randomblob(16))))",
            [key],
        )?;
    }

    let once = |key: &str, value: &str, sql: &str| -> rusqlite::Result<()> {
        if setting(db, key)?.as_deref() == Some(value) {
            return Ok(());
        }
        let work = db.unchecked_transaction()?;
        work.execute_batch(sql)?;
        set_setting(&work, key, value)?;
        work.commit()
    };
    once("sync_triggers_version", TRIGGERS_VERSION, &triggers_sql())?;
    once("sync_backfilled", "1", include_str!("backfill.sql"))
}

pub(crate) fn setting(db: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    db.query_row("SELECT value FROM settings WHERE key = ?", [key], |row| {
        row.get(0)
    })
    .optional()
    .map(Option::flatten)
}

pub(crate) fn set_setting(db: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
        params![key, value],
    )?;
    Ok(())
}

/// Gives the library a new device id and log when it turns up on a different computer, copied by
/// Migration Assistant say. Two computers with one id would each ignore the other.
pub fn claim_device(db: &Connection, machine: &str) -> rusqlite::Result<()> {
    if machine.is_empty() {
        return Ok(());
    }
    if setting(db, "sync_machine_id")?.is_some_and(|known| !known.is_empty() && known != machine) {
        db.execute(
            "UPDATE settings SET value = lower(hex(randomblob(16))) \
             WHERE key IN ('sync_device_id', 'sync_epoch')",
            [],
        )?;
    }
    set_setting(db, "sync_machine_id", machine)
}

pub fn device_id(db: &Connection) -> rusqlite::Result<String> {
    Ok(setting(db, "sync_device_id")?.unwrap_or_default())
}

pub fn epoch(db: &Connection) -> rusqlite::Result<String> {
    Ok(setting(db, "sync_epoch")?.unwrap_or_default())
}

/// Logs that a picture changed in a way no trigger sees: its caption's embedding.
pub fn mark_image_changed(db: &Connection, image: &str) -> rusqlite::Result<()> {
    let listening = db
        .query_row("SELECT applying FROM sync_state WHERE id = 1", [], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
        == Some(0);
    if listening
        && db
            .prepare_cached("SELECT 1 FROM images WHERE id = ?")?
            .exists([image])?
    {
        db.prepare_cached(&log_change_sql("images", ":id", false))?
            .execute(named_params! { ":id": image })?;
    }
    Ok(())
}
