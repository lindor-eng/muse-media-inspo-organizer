//! One running Muse: its library, and what goes on in it behind the window.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::Connection;

use crate::ai::engine::{Engine, Failure};
use crate::ai::fetch::Source;
use crate::ai::ollama::{EMBED_MODEL, Ollama, Pull, VISION_MODEL};
use crate::ai::{embeddings, tagging};
use crate::db::{self, folders, images};
use crate::drag::Staging;
use crate::http::Server;
use crate::import::{Imported, Importer, Outcome, Progress, Summary, Totals};
use crate::preferences::{Preferences, PreferencesFile, UpdateCheck};
use crate::queue::{Lane, Queue};
use crate::sync::computer;
use crate::sync::discovery::{Bonjour, Discover};
use crate::sync::engine::{Notice, Options, SyncEngine, SyncState, SyncSummary};
use crate::sync::schema::claim_device;
use crate::sync::sealer::{Sealer, Unsealed};
use crate::sync::timers::{Timer, Timers};
use crate::updates::{self, Update};
use crate::{bundle, capture, extension, palette, time};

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
    /// There's a newer Muse. Only said after the check at launch.
    Update(Update),
    /// For Settings, whenever something in it changes.
    Sync(Box<SyncState>),
    /// What a paired computer sent.
    Synced(SyncSummary),
}

/// While a lot is coming from another computer, how often the window hears of it.
const REFRESH_EVERY: Duration = Duration::from_secs(3);

/// Where this Muse keeps things and what it talks to.
#[derive(Clone, Debug)]
pub struct Setup {
    pub user_data: PathBuf,
    /// Holds what comes with Muse: the folders `ollama` and `browser-extension`.
    pub resources: PathBuf,
    /// An installed Muse, rather than one being developed.
    pub packaged: bool,
    /// What the app is called, which its item in the keychain is named after.
    pub name: String,
    pub ollama: String,
    pub releases: String,
    pub capture_port: u16,
    /// The only address to sync at. `None` is every network.
    pub sync_at: Option<IpAddr>,
}

impl Setup {
    pub fn new(user_data: PathBuf, resources: PathBuf, packaged: bool) -> Self {
        Self {
            user_data,
            resources,
            packaged,
            name: "Muse".into(),
            ollama: "http://127.0.0.1:11434".into(),
            releases: updates::RELEASES.into(),
            capture_port: capture::PORT,
            sync_at: None,
        }
    }
}

/// For Settings.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryInfo {
    /// Not in the Trash.
    pub items: i64,
    pub trashed: i64,
    pub bytes: u64,
}

/// For Settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AiStatus {
    pub running: bool,
    pub has_vision_model: bool,
    pub has_embed_model: bool,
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
    setup: Setup,
    library: PathBuf,
    ollama: Ollama,
    engine: Engine,
    captures: Mutex<Option<Server>>,
    preferences: Mutex<PreferencesFile>,
    queue: Queue,
    staging: Staging,
    /// Empty until it's ready, soon after the start.
    sync: OnceLock<SyncEngine>,
    events: Events,
}

impl Muse {
    /// Readies the library. Nothing goes on by itself until [`Muse::start`].
    pub fn open(setup: Setup, events: Events) -> Result<Self> {
        let library = db::library_dir(&setup.user_data);
        drop(db::open(&library)?);
        let ollama = Ollama::new(&setup.ollama);
        let models = setup.user_data.join("ollama-models");
        let engine = if cfg!(windows) {
            let dir = setup.user_data.join("ollama");
            Engine::new(ollama.clone(), dir, models, true).fetched(Source::pinned())
        } else {
            let dir = setup.resources.join("ollama");
            Engine::new(ollama.clone(), dir, models, setup.packaged)
        };
        let queue = Queue::new(library.join("library.db"), ollama.clone(), events.clone());
        let preferences = Mutex::new(PreferencesFile::open(&setup.user_data));
        Ok(Self(Arc::new(Inner {
            setup,
            library,
            ollama,
            engine,
            captures: Mutex::default(),
            preferences,
            queue,
            staging: Staging::default(),
            sync: OnceLock::new(),
            events,
        })))
    }

    /// The library's folder.
    pub fn library(&self) -> &Path {
        &self.0.library
    }

    /// An installed Muse, rather than one being developed.
    pub fn is_packaged(&self) -> bool {
        self.0.setup.packaged
    }

    /// A connection for this thread.
    pub fn connect(&self) -> Result<Connection> {
        db::connect(&self.0.library.join("library.db"))
    }

    fn preferences_file(&self) -> MutexGuard<'_, PreferencesFile> {
        self.0
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn preferences(&self) -> Preferences {
        self.preferences_file().get().clone()
    }

    /// Changes them and does what follows from it.
    pub fn change_preferences(&self, change: impl FnOnce(&mut Preferences)) -> Preferences {
        let (before, after) = {
            let mut file = self.preferences_file();
            let before = file.get().clone();
            (before, file.change(change).clone())
        };
        if after.accept_captures != before.accept_captures {
            self.listen_for_captures(after.accept_captures);
        }
        if after.empty_trash_after_days != before.empty_trash_after_days {
            // Deleting files can take a while.
            self.later(0, None, |muse| muse.sweep_trash().map(drop));
        }
        after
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
        let wanted = self.preferences().capture_folder_id;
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
        if self.preferences().describe_imports {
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

    // MARK: - The AI's engine

    /// Has Ollama running, or says why it can't be. Asking again after a failure
    /// tries again.
    pub fn start_engine(&self) -> Result<(), Failure> {
        self.0.engine.ensure()
    }

    /// How many bytes of Ollama there are to fetch before it can start. Only on Windows, where it
    /// doesn't come with Muse, and not when one of the user's own is running.
    pub fn engine_to_fetch(&self) -> Option<u64> {
        let size = self.0.engine.to_fetch()?;
        (!self.0.ollama.is_running()).then_some(size)
    }

    pub fn fetch_engine(&self, say: &mut dyn FnMut(Pull)) -> Result<()> {
        self.0.engine.fetch(say)
    }

    pub fn ai_status(&self) -> AiStatus {
        let ollama = &self.0.ollama;
        let running = ollama.is_running();
        AiStatus {
            running,
            has_vision_model: running && ollama.has_model(VISION_MODEL),
            has_embed_model: running && ollama.has_model(EMBED_MODEL),
        }
    }

    // MARK: - The browser extension

    fn captures(&self) -> MutexGuard<'_, Option<Server>> {
        self.0
            .captures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_listening_for_captures(&self) -> bool {
        self.captures().is_some()
    }

    fn listen_for_captures(&self, listen: bool) {
        let mut captures = self.captures();
        if !listen {
            *captures = None;
        } else if captures.is_none() {
            let muse = Arc::downgrade(&self.0);
            let Setup {
                resources,
                capture_port,
                ..
            } = &self.0.setup;
            let server = capture::start(
                *capture_port,
                extension::id(resources),
                move |bytes, name| {
                    let inner = muse.upgrade().context("Muse is quitting")?;
                    Self(inner).import_captured(bytes, name)
                },
            );
            match server {
                Ok(server) => *captures = Some(server),
                // Another Muse has the port, most likely. Only the extension goes without.
                Err(e) => log::warn!("couldn't listen for the browser extension: {e}"),
            }
        }
    }

    /// Copies the extension to where browsers can load it, and gives that.
    pub fn install_extension(&self) -> PathBuf {
        let Setup {
            user_data,
            resources,
            ..
        } = &self.0.setup;
        // At worst it's the one from before.
        if let Err(e) = extension::install(resources, user_data) {
            log::warn!("couldn't copy the browser extension: {e}");
        }
        extension::installed(user_data)
    }

    // MARK: - Sync

    /// `None` for a moment as Muse starts.
    pub fn sync(&self) -> Option<&SyncEngine> {
        self.0.sync.get()
    }

    fn start_sync(&self) -> Result<()> {
        if let Some(machine) = computer::id() {
            claim_device(&self.connect()?, &machine)?;
        }
        let host = self.0.setup.sync_at;
        let discover: Discover = Box::new(move |seen| Ok(Box::new(Bonjour::start(seen, host)?)));
        let engine = SyncEngine::open(Options {
            user_data: self.0.setup.user_data.clone(),
            sealer: sealer(&self.0.setup),
            name: computer::name(),
            discover,
            host,
            notice: pass_on(self.0.events.clone()),
        })?;
        self.0.sync.get_or_init(|| engine).start();
        Ok(())
    }

    // MARK: - New versions

    /// Looks for a newer Muse. What's found is remembered for Settings.
    pub fn check_for_update(&self) -> Result<Option<Update>> {
        let found = updates::check(&self.0.setup.releases, crate::VERSION);
        let check = UpdateCheck {
            at: time::millis(std::time::SystemTime::now()),
            up_to_date: matches!(found, Ok(None)),
            latest_version: found.iter().flatten().next().map(|u| u.version.clone()),
            error: found.as_ref().err().map(ToString::to_string),
        };
        self.preferences_file()
            .change(|p| p.last_update_check = Some(check));
        found
    }

    // MARK: - For Settings

    /// Measures every file, so it can take a moment.
    pub fn library_info(&self) -> Result<LibraryInfo> {
        let (items, trashed) = self.connect()?.query_row(
            "SELECT COUNT(*), COALESCE(SUM(is_trashed), 0) FROM images",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )?;
        Ok(LibraryInfo {
            items: items - trashed,
            trashed,
            bytes: bytes_in(&self.0.library),
        })
    }

    // MARK: - By itself

    /// Clears up after last time, and sets going what Muse does by itself.
    pub fn start(&self) {
        self.0.staging.clear();
        bundle::clear_leftovers();
        self.listen_for_captures(self.preferences().accept_captures);
        self.later(0, None, |muse| {
            muse.install_extension();
            Ok(())
        });
        self.later(0, None, Self::start_sync);
        self.later(0, None, |muse| {
            match muse.start_engine() {
                Ok(()) => muse.later(10, None, |muse| muse.upgrade_captions().map(drop)),
                // Settings and the AI's own dialog say so.
                Err(failure) => log::warn!("the AI isn't available: {failure:?}"),
            }
            Ok(())
        });
        // Spread out, so none competes with the window appearing.
        self.later(5, None, Self::fill_in_palettes);
        self.later(8, None, Self::upgrade_index);
        self.later(15, Some(6 * 60 * 60), |muse| muse.sweep_trash().map(drop));
        if self.0.setup.packaged && self.preferences().check_updates_on_launch {
            self.later(12, None, |muse| {
                // Someone who asks for a check is told what went wrong; this one is quiet.
                if let Some(update) = muse.check_for_update()? {
                    muse.say(Event::Update(update));
                }
                Ok(())
            });
        }
    }

    /// To be called as Muse quits.
    pub fn stop(&self) {
        self.listen_for_captures(false);
        if let Some(sync) = self.sync() {
            sync.stop();
        }
        self.0.engine.stop();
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
        let days = self.preferences().empty_trash_after_days;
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

fn sealer(setup: &Setup) -> Box<dyn Sealer> {
    #[cfg(target_os = "macos")]
    if setup.packaged {
        return Box::new(crate::sync::sealer::Keychain(setup.name.clone()));
    }
    #[cfg(windows)]
    if setup.packaged {
        return Box::new(crate::sync::sealer::Account);
    }
    let _ = setup;
    Box::new(Unsealed)
}

/// What sync says, as events. A long sync changes the library over and over, so the window only
/// hears of that now and then, and once at the end.
fn pass_on(events: Events) -> Box<dyn Fn(Notice) + Send + Sync> {
    let timers = Timers::default();
    let due = Arc::<Mutex<Option<Timer>>>::default();
    Box::new(move |notice| match notice {
        Notice::State(state) => events(Event::Sync(state)),
        Notice::LibraryChanged => {
            let mut set = due.lock().unwrap_or_else(PoisonError::into_inner);
            if set.is_none() {
                let (due, events) = (due.clone(), events.clone());
                *set = Some(timers.after(REFRESH_EVERY, move |timer| {
                    let mut set = due.lock().unwrap_or_else(PoisonError::into_inner);
                    if set.take_if(|t| *t == timer).is_some() {
                        events(Event::LibraryChanged);
                    }
                }));
            }
        }
        Notice::Synced(summary) => {
            if let Some(timer) = due.lock().unwrap_or_else(PoisonError::into_inner).take() {
                timers.cancel(timer);
            }
            events(Event::LibraryChanged);
            events(Event::Synced(summary));
        }
    })
}

fn bytes_in(dir: &Path) -> u64 {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.metadata() {
            Ok(about) if about.is_dir() => bytes_in(&entry.path()),
            Ok(about) if about.is_file() => about.len(),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_sync_is_mentioned_now_and_then() {
        let (say, said) = std::sync::mpsc::channel();
        let notice = pass_on(Arc::new(move |event| say.send(event).unwrap()));
        let summary = SyncSummary {
            device_id: "a".into(),
            name: "Studio".into(),
            added: 1,
            removed: 0,
            changed: 0,
        };
        notice(Notice::LibraryChanged);
        notice(Notice::LibraryChanged);
        assert!(said.try_recv().is_err());
        notice(Notice::Synced(summary.clone()));
        let heard: Vec<_> = said.try_iter().collect();
        assert_eq!(heard, [Event::LibraryChanged, Event::Synced(summary)]);
        notice(Notice::LibraryChanged);
        notice(Notice::LibraryChanged);
        let soon = REFRESH_EVERY + Duration::from_secs(1);
        assert_eq!(said.recv_timeout(soon), Ok(Event::LibraryChanged));
        assert!(said.recv_timeout(Duration::from_millis(200)).is_err());
    }
}
