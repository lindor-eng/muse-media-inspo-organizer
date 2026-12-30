//! One running Muse: its library, and what goes on in it behind the window.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use rusqlite::Connection;

use crate::ai::ollama::Ollama;
use crate::ai::{embeddings, tagging};
use crate::db::{self, folders, images};
use crate::drag::Staging;
use crate::import::{Imported, Importer, Outcome, Progress, Summary, Totals};
use crate::preferences::PreferencesFile;
use crate::queue::{Lane, Queue};
use crate::{bundle, palette};

/// Something for the window to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Import(Progress),
    /// A `.muse` was dropped, which has its own dialog.
    Bundle(PathBuf),
    Tagging(Work),
    Indexing(Work),
    /// Something other than the window changed what's in the library.
    LibraryChanged,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    pub done: usize,
    pub total: usize,
    pub status: String,
}

/// Where events go, from whichever thread they happen on. It should only pass them on: calling back
/// into Muse from here can wait for ever.
pub type Events = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Clone)]
pub struct Muse(Arc<Inner>);

struct Inner {
    library: PathBuf,
    ollama: Ollama,
    preferences: Mutex<PreferencesFile>,
    queue: Queue,
    staging: Staging,
    events: Events,
}

impl Muse {
    /// Readies the library in `user_data`. Nothing goes on by itself until [`Muse::start`].
    pub fn open(user_data: &Path, ollama: Ollama, events: Events) -> Result<Self> {
        let library = db::library_dir(user_data);
        drop(db::open(&library)?);
        let queue = Queue::new(library.join("library.db"), ollama.clone(), events.clone());
        let preferences = Mutex::new(PreferencesFile::open(user_data));
        let staging = Staging::default();
        Ok(Self(Arc::new(Inner {
            library,
            ollama,
            preferences,
            queue,
            staging,
            events,
        })))
    }

    /// The library's folder.
    pub fn library(&self) -> &Path {
        &self.0.library
    }

    /// A connection for this thread.
    pub fn connect(&self) -> Result<Connection> {
        db::connect(&self.0.library.join("library.db"))
    }

    pub fn preferences(&self) -> MutexGuard<'_, PreferencesFile> {
        self.0
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn ollama(&self) -> &Ollama {
        &self.0.ollama
    }

    pub fn queue(&self) -> &Queue {
        &self.0.queue
    }

    pub fn staging(&self) -> &Staging {
        &self.0.staging
    }

    fn say(&self, event: Event) {
        (self.0.events)(event);
    }

    // MARK: - Importing

    /// Imports what was dropped or chosen, then has the AI describe it.
    pub fn import(&self, sources: &[PathBuf], board: Option<&str>) -> Result<Summary> {
        // Dragged out of Muse and let go over it again.
        let (ours, sources): (Vec<_>, Vec<_>) = sources
            .iter()
            .cloned()
            .partition(|path| self.0.staging.holds(path));
        if sources.is_empty() && !ours.is_empty() {
            let (results, bundles) = Default::default();
            return Ok(Summary {
                results,
                totals: Totals::default(),
                bundles,
            });
        }
        let db = self.connect()?;
        let importer = Importer {
            db: &db,
            library: &self.0.library,
        };
        let summary = importer.files(&sources, board, |p| self.say(Event::Import(p)))?;
        let only_bundles =
            !summary.bundles.is_empty() && summary.results.is_empty() && summary.totals.empty == 0;
        if !only_bundles {
            self.say(Event::Import(Progress::Done(summary.totals)));
        }
        if let Some(bundle) = summary.bundles.first() {
            self.say(Event::Bundle(bundle.clone()));
        }
        self.enrich(&db, &summary.results);
        Ok(summary)
    }

    pub fn import_address(&self, address: &str, board: Option<&str>) -> Result<Imported> {
        let db = self.connect()?;
        let importer = Importer {
            db: &db,
            library: &self.0.library,
        };
        let imported = importer.address(address, board);
        self.enrich(&db, std::slice::from_ref(&imported));
        Ok(imported)
    }

    pub fn import_bytes(
        &self,
        bytes: &[u8],
        filename: &str,
        board: Option<&str>,
    ) -> Result<Imported> {
        let db = self.connect()?;
        let importer = Importer {
            db: &db,
            library: &self.0.library,
        };
        let imported = importer.bytes(bytes, filename, board)?;
        self.enrich(&db, std::slice::from_ref(&imported));
        Ok(imported)
    }

    /// Something from the browser extension. The window didn't ask for it, so is told.
    pub fn import_captured(&self, bytes: &[u8], filename: &str) -> Result<Imported> {
        let db = self.connect()?;
        let wanted = self.preferences().get().capture_folder_id.clone();
        let board = match wanted {
            Some(id) => folders::get(&db, &id)?.map(|board| board.id),
            None => None,
        };
        let importer = Importer {
            db: &db,
            library: &self.0.library,
        };
        let imported = importer.bytes(bytes, filename, board.as_deref())?;
        self.say(Event::Import(Progress::Done(Totals {
            imported: imported.succeeded().into(),
            duplicates: (imported.outcome == Outcome::Duplicate).into(),
            failed: matches!(imported.outcome, Outcome::Failed(_)).into(),
            ..Default::default()
        })));
        if imported.succeeded() {
            self.say(Event::LibraryChanged);
        }
        self.enrich(&db, std::slice::from_ref(&imported));
        Ok(imported)
    }

    /// Palettes now, and the rest when the AI gets to it. What came back from the Trash has it all.
    fn enrich(&self, db: &Connection, results: &[Imported]) {
        let new: Vec<_> = results
            .iter()
            .filter(|r| r.outcome == Outcome::Added)
            .collect();
        for imported in &new {
            if let Some(thumbnail) = &imported.thumbnail
                && let Err(e) = palette::store(db, &imported.id, thumbnail)
            {
                log::warn!("couldn't store the colours of {}: {e}", imported.id);
            }
        }
        if self.preferences().get().describe_imports {
            let ids: Vec<_> = new.iter().map(|imported| imported.id.clone()).collect();
            self.0.queue.add(&ids, Lane::User, false);
        }
    }

    // MARK: - Describing again

    /// Has the AI describe these afresh. The receiver hears when it has.
    pub fn reanalyze(&self, ids: &[String]) -> Receiver<()> {
        self.0.queue.redo(ids)
    }

    /// Everything not in the Trash. Gives how many that is.
    pub fn reanalyze_all(&self) -> Result<usize> {
        let ids: Vec<String> = self
            .connect()?
            .prepare("SELECT id FROM images WHERE is_trashed = 0")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        self.0.queue.add(&ids, Lane::User, true);
        Ok(ids.len())
    }

    // MARK: - By itself

    /// Clears up after last time, and sets going what Muse does by itself.
    pub fn start(&self) {
        self.0.staging.clear();
        bundle::clear_leftovers();
        // Spread out, so none competes with the window appearing.
        self.later(5, None, Self::fill_in_palettes);
        self.later(8, None, Self::upgrade_index);
        self.later(15, Some(6 * 60 * 60), |muse| muse.sweep_trash().map(drop));
    }

    /// To be called once Ollama is up.
    pub fn engine_ready(&self) {
        self.later(10, None, |muse| muse.upgrade_captions().map(drop));
    }

    fn later(&self, seconds: u64, every: Option<u64>, job: fn(&Self) -> Result<()>) {
        let muse: Weak<Inner> = Arc::downgrade(&self.0);
        thread::spawn(move || {
            let mut wait = Some(seconds);
            while let Some(seconds) = wait {
                thread::sleep(Duration::from_secs(seconds));
                let Some(inner) = muse.upgrade() else { return };
                if let Err(e) = job(&Self(inner)) {
                    log::warn!("something Muse does by itself failed: {e:#}");
                }
                wait = every;
            }
        });
    }

    /// For pictures from before Muse kept palettes, or whose couldn't be made.
    pub fn fill_in_palettes(&self) -> Result<()> {
        let db = self.connect()?;
        for (id, thumbnail) in images::without_palettes(&db)? {
            if let Err(e) = palette::store(&db, &id, Path::new(&thumbnail)) {
                log::warn!("couldn't store the colours of {id}: {e}");
            }
        }
        Ok(())
    }

    pub fn upgrade_index(&self) -> Result<()> {
        embeddings::upgrade(&self.connect()?, &self.0.ollama, |done, total| {
            let status = if done >= total {
                "Search index upgraded".into()
            } else {
                format!("Upgrading search index {done} of {total}...")
            };
            self.say(Event::Indexing(Work {
                done,
                total,
                status,
            }));
        })?;
        Ok(())
    }

    /// Describes again what an older model or prompt did. If Muse quits first, it carries on next
    /// time.
    pub fn upgrade_captions(&self) -> Result<usize> {
        let old = tagging::outdated(&self.connect()?)?;
        Ok(self.0.queue.add(&old, Lane::Background, true))
    }

    /// Deletes what's been in the Trash longer than Settings allow.
    pub fn sweep_trash(&self) -> Result<usize> {
        let days = self.preferences().get().empty_trash_after_days;
        if days == 0 {
            return Ok(0);
        }
        let deleted = images::delete_trashed_for(&self.connect()?, days)?;
        if deleted > 0 {
            log::info!("deleted {deleted} from the Trash after {days} days");
            self.say(Event::LibraryChanged);
        }
        Ok(deleted)
    }
}
