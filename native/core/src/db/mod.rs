//! The library: a folder with `library.db`, `originals` and `thumbnails`. 1.6.0 and 2.0 can take
//! turns with the same one.

pub mod folders;
pub mod images;
mod schema;
pub mod similarity;
pub mod tags;

use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, backup::Backup, ffi};

use crate::sync::schema::{set_setting, setting};

/// Set once 2.0 has opened a library, and so has backed it up.
const OPENED: &str = "native_opened";
/// The library as it was before 2.0 first opened it.
pub const BACKUP: &str = "library-before-2.0.db";

pub fn library_dir(user_data: &Path) -> PathBuf {
    user_data.join("library")
}

/// Opens the library in `dir`, making or updating it as needed. One 2.0 hasn't seen before is
/// copied to [`BACKUP`] first, and isn't touched if that fails.
pub fn open(dir: &Path) -> Result<Connection> {
    for folder in ["originals", "thumbnails"] {
        std::fs::create_dir_all(dir.join(folder)).context("couldn't make the library folder")?;
    }
    let file = dir.join("library.db");
    let existed = file.metadata().is_ok_and(|m| m.len() > 0);

    let db = connect(&file)?;
    if existed && !has_opened(&db)? {
        back_up(&db, &dir.join(BACKUP)).context("couldn't back up the library")?;
    }
    schema::migrate(&db)?;
    if !has_opened(&db)? {
        set_setting(&db, OPENED, "1")?;
    }
    Ok(db)
}

/// Another connection to a library [`open`] has already readied. Each thread has its own, so the
/// window never waits for work going on behind it.
pub fn connect(file: &Path) -> Result<Connection> {
    with_vectors();
    let db = Connection::open(file).with_context(|| format!("couldn't open {}", file.display()))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    db.pragma_update(None, "foreign_keys", "ON")?;
    db.set_prepared_statement_cache_capacity(64);
    Ok(db)
}

/// A library only to be read, such as one in a `.muse`.
pub(crate) fn connect_to_read(file: &Path) -> Result<Connection> {
    with_vectors();
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Ok(Connection::open_with_flags(file, flags)?)
}

/// Has every connection made after this come with sqlite-vec.
fn with_vectors() {
    static VECTORS: Once = Once::new();
    VECTORS.call_once(|| {
        // SAFETY: sqlite-vec's entry point has the signature SQLite calls extensions with; the
        // crate declares it without one.
        unsafe {
            type Entry = unsafe extern "C" fn(
                *mut ffi::sqlite3,
                *mut *mut std::ffi::c_char,
                *const ffi::sqlite3_api_routines,
            ) -> std::ffi::c_int;
            let entry = sqlite_vec::sqlite3_vec_init as *const ();
            ffi::sqlite3_auto_extension(Some(std::mem::transmute::<*const (), Entry>(entry)));
        }
    });
}

fn has_opened(db: &Connection) -> rusqlite::Result<bool> {
    Ok(db.table_exists(None, "settings")? && setting(db, OPENED)?.is_some())
}

fn back_up(db: &Connection, to: &Path) -> Result<()> {
    let partial = to.with_extension("partial");
    if partial.exists() {
        std::fs::remove_file(&partial)?;
    }
    snapshot(db, &partial)?;
    std::fs::rename(&partial, to)?;
    Ok(())
}

/// Copies the whole database as it is now to a file that isn't there yet. Page for page, since
/// `VACUUM INTO` can renumber the rows sqlite-vec finds its vectors by.
pub(crate) fn snapshot(db: &Connection, to: &Path) -> Result<()> {
    let mut copy = Connection::open(to)?;
    Backup::new(db, &mut copy)?.run_to_completion(1000, Duration::ZERO, None)?;
    // So it's one file, and can be read from where nothing can be written.
    copy.pragma_update(None, "journal_mode", "DELETE")?;
    copy.close().map_err(|(_, e)| e)?;
    Ok(())
}

/// A transaction to write in. It waits its turn from the start: one that starts by reading and then
/// writes fails outright if another connection wrote in between.
pub(crate) fn write(db: &Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(db, TransactionBehavior::Immediate)
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_is_backed_up_once_and_only_if_it_was_there() {
        let dir = tempfile::tempdir().unwrap();
        let backup = dir.path().join(BACKUP);
        drop(open(dir.path()).unwrap());
        drop(open(dir.path()).unwrap());
        assert!(
            !backup.exists(),
            "a library 2.0 made has no 1.6.0 to go back to"
        );

        // As 1.6.0 left it.
        let old = connect(&dir.path().join("library.db")).unwrap();
        old.execute("DELETE FROM settings WHERE key = ?", [OPENED])
            .unwrap();
        old.execute("INSERT INTO folders (id, name) VALUES ('f', 'Posters')", [])
            .unwrap();
        drop(old);
        drop(open(dir.path()).unwrap());
        let count = |file: &Path| -> i64 {
            let db = Connection::open(file).unwrap();
            db.query_row(
                "SELECT count(*) FROM folders WHERE name = 'Posters'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(count(&backup), 1);

        std::fs::remove_file(&backup).unwrap();
        drop(open(dir.path()).unwrap());
        assert!(!backup.exists(), "backed up a second time");
        assert_eq!(count(&dir.path().join("library.db")), 1);
    }

    #[test]
    fn opens_as_1_6_0_does() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path()).unwrap();
        let pragma = |name| {
            db.pragma_query_value(None, name, |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(pragma("foreign_keys"), 1);
        assert_eq!(pragma("busy_timeout"), 5000);
        assert_eq!(pragma("synchronous"), 1);
        let mode: String = db
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let version: String = db
            .query_row("SELECT vec_version()", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, "v0.1.9");
    }
}
