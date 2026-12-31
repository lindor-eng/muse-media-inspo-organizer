//! What the window shows and what it asks of Muse: 1.6.0's `app-store.ts`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use gpui::{AppContext as _, Bounds, Context, Entity, EventEmitter, Pixels, Task};
use muse_core::Connection;
use muse_core::ai::embeddings;
use muse_core::ai::search::{self, NoneSimilar};
use muse_core::db::folders::{self, Folder};
use muse_core::db::images::{self, Counts, Filter, Image};
use muse_core::db::similarity::{self, SimilarityPrefs};
use muse_core::db::tags::{self, ImageTag, Tag};
use muse_core::import::Progress;
use muse_core::palette::PaletteColor;
use muse_core::sync::engine::SyncState;
use muse_core::{Event, Muse};

use crate::choices::Choices;
use crate::moving::Moving;
use crate::platform::{Clip, Drag, Dropped};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum View {
    #[default]
    All,
    Untagged,
    Trash,
    Board(String),
    Tag(String),
}

impl View {
    fn filter(&self) -> Filter {
        let all = Filter::default();
        match self {
            Self::All => all,
            Self::Untagged => Filter {
                untagged: true,
                ..all
            },
            Self::Trash => Filter {
                trashed: true,
                ..all
            },
            Self::Board(id) => Filter {
                folder_id: Some(Some(id.clone())),
                ..all
            },
            Self::Tag(id) => Filter {
                tag_ids: vec![id.clone()],
                ..all
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Section {
    #[default]
    General,
    Sync,
    Library,
    Ai,
    Extension,
    Shortcuts,
}

#[derive(Clone)]
pub struct Shown {
    pub image: Arc<Image>,
    pub colors: Vec<PaletteColor>,
    pub tags: Vec<ImageTag>,
}

/// The strip under the open picture.
#[derive(Default)]
pub struct Alike {
    pub matches: Vec<(Arc<Image>, f64)>,
    pub finding: bool,
    pub none: Option<NoneSimilar>,
    /// Whether the picture had been indexed already.
    pub indexed: Option<bool>,
    /// How many others could have been found.
    pub others: Option<usize>,
    asked: u64,
}

pub enum Carried {
    Picture(Entity<Moving>),
    Video(Clip),
}

pub struct Store {
    pub muse: Muse,
    user_data: PathBuf,
    pub choices: Choices,

    pub view: View,
    /// The picture that's open.
    pub open: Option<String>,
    /// Where on screen it opened from.
    pub opened_from: Option<Bounds<Pixels>>,
    pub closing: bool,
    /// What was playing on the card that was opened, for the open view to go on with.
    pub carried: Option<(String, Carried)>,
    /// What's known of the open picture, and for a while after it closes.
    pub shown: Option<Shown>,
    pub alike: Alike,
    /// Pictures come from, through the strip.
    pub trail: Vec<Arc<Image>>,
    pub likeness: SimilarityPrefs,
    /// The strip puts colours first.
    pub by_color: bool,
    /// Pictures picked with ⌘, in the order they were.
    pub picked: Vec<String>,

    pub boards: Vec<Folder>,
    pub images: Vec<Arc<Image>>,
    pub tags: Vec<Tag>,
    pub total: i64,
    pub counts: Counts,

    pub import: Option<Progress>,
    import_clears: Task<()>,
    pub query: String,
    pub searching: bool,
    /// Goes up with each request for pictures, so an older one's answer can't replace a newer's.
    asked: u64,

    /// Our own pictures being dragged: the one under the pointer, and all of them.
    pub carrying: Option<(String, Vec<String>)>,
    /// Something from elsewhere is over the window.
    pub incoming: bool,
    /// The board a carried picture would go to.
    pub over_board: Option<String>,

    pub sync: SyncState,
    pub settings: Option<Section>,
    pub last_section: Section,
    pub new_board: bool,
    pub ai_toast: bool,
    /// Whether the library has been read at all. Until then it only looks empty.
    pub read: bool,
}

/// What the parts of the window hear from Muse, besides the store itself changing.
impl EventEmitter<Event> for Store {}

/// Everything read again after a change.
struct Everything {
    boards: Vec<Folder>,
    images: Vec<Arc<Image>>,
    total: i64,
    tags: Vec<Tag>,
    counts: Counts,
}

fn read_images(db: &Connection, view: &View) -> Result<(Vec<Arc<Image>>, i64)> {
    let (images, total) = images::query(db, &view.filter(), None, 0)?;
    Ok((images.into_iter().map(Arc::new).collect(), total))
}

impl Store {
    pub fn new(muse: Muse, user_data: PathBuf, cx: &mut Context<Self>) -> Self {
        let muse_sync = muse.sync().map(|sync| sync.state()).unwrap_or_default();
        let mut store = Self {
            choices: Choices::load(&user_data),
            muse,
            user_data,
            view: View::All,
            open: None,
            opened_from: None,
            closing: false,
            carried: None,
            shown: None,
            alike: Alike::default(),
            trail: vec![],
            likeness: SimilarityPrefs::default(),
            by_color: false,
            picked: vec![],
            boards: vec![],
            images: vec![],
            tags: vec![],
            total: 0,
            counts: Counts::default(),
            import: None,
            import_clears: Task::ready(()),
            query: String::new(),
            searching: false,
            asked: 0,
            carrying: None,
            incoming: false,
            over_board: None,
            sync: muse_sync,
            settings: None,
            last_section: Section::default(),
            new_board: false,
            ai_toast: false,
            read: false,
        };
        store.refresh(cx);
        store.load_likeness(cx);
        store
    }

    /// Does something slow away from the window, then `then` with what came of it.
    pub fn work<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Muse) -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    ) {
        let muse = self.muse.clone();
        let job = cx.background_spawn(async move { job(&muse) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                then(this, result, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Changes the library, then shows it as it is.
    pub fn change(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Muse, &Connection) -> Result<()> + Send + 'static,
    ) {
        self.change_then(cx, job, |_, _| {});
    }

    pub fn change_then(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Muse, &Connection) -> Result<()> + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        self.work(
            cx,
            |muse| job(muse, &muse.connect()?),
            |this, result, cx| {
                if let Err(e) = result {
                    log::error!("couldn't change the library: {e:#}");
                }
                then(this, cx);
                this.refresh(cx);
            },
        );
    }

    // MARK: - Reading

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_shown(cx);
        self.asked += 1;
        let (asked, view) = (self.asked, self.view.clone());
        self.work(
            cx,
            move |muse| {
                let db = muse.connect()?;
                let (images, total) = read_images(&db, &view)?;
                Ok(Everything {
                    boards: folders::all(&db)?,
                    images,
                    total,
                    tags: tags::all(&db)?,
                    counts: images::counts(&db)?,
                })
            },
            move |this, all, _| match all {
                Ok(all) => {
                    this.read = true;
                    (this.boards, this.tags, this.counts) = (all.boards, all.tags, all.counts);
                    if this.asked == asked {
                        (this.images, this.total) = (all.images, all.total);
                    }
                }
                Err(e) => log::error!("couldn't read the library: {e:#}"),
            },
        );
    }

    pub fn load_images(&mut self, cx: &mut Context<Self>) {
        self.asked += 1;
        let (asked, view) = (self.asked, self.view.clone());
        self.work(
            cx,
            move |muse| read_images(&muse.connect()?, &view),
            move |this, found, _| match found {
                Ok(found) if this.asked == asked => (this.images, this.total) = found,
                Ok(_) => {}
                Err(e) => log::error!("couldn't read the library: {e:#}"),
            },
        );
    }

    pub fn load_tags(&mut self, cx: &mut Context<Self>) {
        self.work(
            cx,
            |muse| Ok(tags::all(&muse.connect()?)?),
            |this, tags, _| {
                if let Ok(tags) = tags {
                    this.tags = tags;
                }
            },
        );
    }

    /// The board being looked at, which dropped things go to.
    pub fn board(&self) -> Option<&str> {
        match &self.view {
            View::Board(id) => Some(id),
            _ => None,
        }
    }

    /// One that needn't be in the view that's open.
    pub fn any_image(&self, id: &str) -> Option<&Arc<Image>> {
        self.shown
            .iter()
            .map(|shown| &shown.image)
            .chain(&self.images)
            .chain(self.alike.matches.iter().map(|(image, _)| image))
            .chain(&self.trail)
            .find(|image| image.id == id)
    }

    // MARK: - Getting about

    pub fn show(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.leave(cx);
        self.load_images(cx);
        cx.notify();
    }

    pub fn open(&mut self, id: String, from: Option<Bounds<Pixels>>, cx: &mut Context<Self>) {
        self.trail.clear();
        self.turn_to(id, from, cx);
    }

    fn turn_to(&mut self, id: String, from: Option<Bounds<Pixels>>, cx: &mut Context<Self>) {
        let other = self.open.as_ref() != Some(&id);
        self.opened_from = from;
        self.closing = false;
        self.picked.clear();
        if other {
            if let Some(image) = self.any_image(&id).cloned() {
                match &mut self.shown {
                    Some(shown) => shown.image = image,
                    None => {
                        self.shown = Some(Shown {
                            image,
                            colors: vec![],
                            tags: vec![],
                        });
                    }
                }
            }
            self.open = Some(id);
            self.load_shown(cx);
            self.find_alike(cx);
        }
        cx.notify();
    }

    /// To one in the strip, with a way back.
    pub fn follow(&mut self, id: String, from: Option<Bounds<Pixels>>, cx: &mut Context<Self>) {
        if let Some(shown) = &self.shown {
            self.trail.push(shown.image.clone());
        }
        let from = from.or(self.opened_from);
        self.turn_to(id, from, cx);
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.open.is_some()
            && let Some(image) = self.trail.pop()
        {
            self.turn_to(image.id.clone(), None, cx);
        }
    }

    /// To the one before or after in the grid.
    pub fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let at = |id: &String| self.images.iter().position(|image| image.id == *id);
        let Some(at) = self.open.as_ref().and_then(at) else {
            return;
        };
        let next = at
            .checked_add_signed(by)
            .and_then(|next| self.images.get(next));
        if let Some(next) = next.map(|image| image.id.clone()) {
            self.open(next, self.opened_from, cx);
        }
    }

    /// The picture is on its way back to where it opened from; the details go at once.
    pub fn start_closing(&mut self, cx: &mut Context<Self>) {
        self.closing = true;
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.leave(cx);
        self.by_color = false;
        self.picked.clear();
        cx.notify();
    }

    /// Whatever is open isn't any more.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            self.opened_from = None;
            self.closing = false;
            self.trail.clear();
            self.find_alike(cx);
        }
    }

    /// Reads the open picture again.
    fn load_shown(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.open.clone() else { return };
        self.work(
            cx,
            {
                let id = id.clone();
                move |muse| {
                    let db = muse.connect()?;
                    images::get(&db, &id)?
                        .map(|image| {
                            Ok::<_, anyhow::Error>(Shown {
                                image: Arc::new(image),
                                colors: images::colors(&db, &id)?,
                                tags: tags::for_image(&db, &id)?,
                            })
                        })
                        .transpose()
                }
            },
            move |this, shown, _| {
                if this.open.as_ref() == Some(&id)
                    && let Ok(Some(shown)) = shown
                {
                    this.shown = Some(shown);
                }
            },
        );
    }

    // MARK: - Pictures alike

    pub fn find_alike(&mut self, cx: &mut Context<Self>) {
        let asked = self.alike.asked + 1;
        self.alike = Alike {
            asked,
            finding: self.open.is_some(),
            ..Default::default()
        };
        cx.notify();
        let Some(id) = self.open.clone() else { return };
        let by_color = self.by_color;
        self.work(
            cx,
            {
                let id = id.clone();
                move |muse| Ok(embeddings::exists(&muse.connect()?, &id)?)
            },
            move |this, indexed, cx| {
                if this.alike.asked != asked {
                    return;
                }
                this.alike.indexed = indexed.ok();
                this.work(
                    cx,
                    move |muse| search::similar(&muse.connect()?, muse.ollama(), &id, by_color),
                    move |this, found, _| {
                        if this.alike.asked != asked {
                            return;
                        }
                        this.alike.finding = false;
                        match found {
                            Ok(found) => {
                                this.alike.others = found.about.map(|about| about.others);
                                this.alike.none = found.none.filter(|_| found.matches.is_empty());
                                this.alike.matches = found
                                    .matches
                                    .into_iter()
                                    .map(|(image, likeness)| (Arc::new(image), likeness))
                                    .collect();
                            }
                            Err(e) => log::warn!("couldn't find similar pictures: {e:#}"),
                        }
                    },
                );
            },
        );
    }

    pub fn set_by_color(&mut self, by_color: bool, cx: &mut Context<Self>) {
        self.by_color = by_color;
        self.find_alike(cx);
    }

    pub fn set_likeness(&mut self, changes: similarity::Changes, cx: &mut Context<Self>) {
        let was = self.likeness;
        self.likeness = SimilarityPrefs {
            floor: changes.floor.unwrap_or(was.floor),
            max_results: changes.max_results.unwrap_or(was.max_results),
        };
        cx.notify();
        self.work(
            cx,
            move |muse| similarity::save(&muse.connect()?, changes),
            move |this, saved, cx| {
                this.likeness = saved.unwrap_or(was);
                this.find_alike(cx);
            },
        );
    }

    // MARK: - Picking

    pub fn is_picked(&self, id: &str) -> bool {
        self.picked.iter().any(|picked| picked == id)
    }

    pub fn pick(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.is_picked(id) {
            self.picked.retain(|picked| picked != id);
        } else {
            self.picked.push(id.into());
        }
        self.leave(cx);
        cx.notify();
    }

    pub fn clear_picked(&mut self, cx: &mut Context<Self>) {
        self.picked.clear();
        cx.notify();
    }

    pub fn open_settings(&mut self, section: Option<Section>, cx: &mut Context<Self>) {
        self.last_section = section.unwrap_or(self.last_section);
        self.settings = Some(self.last_section);
        cx.notify();
    }

    pub fn close_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.take().is_some() {
            cx.notify();
        }
    }

    /// As the library has them now.
    pub fn load_likeness(&mut self, cx: &mut Context<Self>) {
        self.work(
            cx,
            |muse| Ok(similarity::load(&muse.connect()?)?),
            |this, prefs, _| {
                if let Ok(prefs) = prefs {
                    this.likeness = prefs;
                }
            },
        );
    }

    // MARK: - Searching

    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        if self.query.trim().is_empty() {
            self.load_images(cx);
        }
        cx.notify();
    }

    pub fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.query.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.asked += 1;
        let asked = self.asked;
        self.searching = true;
        self.work(
            cx,
            move |muse| {
                let db = muse.connect()?;
                let mut found = vec![];
                for hit in search::by_text(&db, muse.ollama(), &query, 20, false)? {
                    found.extend(images::get(&db, &hit.id)?.filter(|image| !image.is_trashed));
                }
                Ok(found)
            },
            move |this, found, _| {
                this.searching = false;
                if this.asked == asked {
                    this.images = found
                        .unwrap_or_default()
                        .into_iter()
                        .map(Arc::new)
                        .collect();
                    this.total = this.images.len() as i64;
                }
            },
        );
        cx.notify();
    }

    // MARK: - How it looks

    pub fn set_choices(&mut self, change: impl FnOnce(&mut Choices), cx: &mut Context<Self>) {
        let before = self.choices.clone();
        change(&mut self.choices);
        self.choices.settle();
        if self.choices != before {
            self.choices.save(&self.user_data);
            cx.notify();
        }
    }

    // MARK: - Importing

    pub fn import(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let board = self.board().map(str::to_string);
        self.work(
            cx,
            move |muse| muse.import(&files, board.as_deref()),
            |this, result, cx| {
                if let Err(e) = result {
                    log::error!("the import failed: {e:#}");
                }
                this.refresh(cx);
            },
        );
    }

    /// Addresses dragged from a browser go to the open board; a pasted one goes to none.
    pub fn import_addresses(
        &mut self,
        addresses: Vec<String>,
        board: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.change(cx, move |muse, _| {
            for address in addresses {
                if let Err(e) = muse.import_address(&address, board.as_deref()) {
                    log::warn!("couldn't import an address: {e:#}");
                }
            }
            Ok(())
        });
    }

    pub fn import_bytes(&mut self, bytes: Vec<u8>, name: String, cx: &mut Context<Self>) {
        self.change(cx, move |muse, _| {
            muse.import_bytes(&bytes, &name, None).map(drop)
        });
    }

    // MARK: - Dragging

    /// Follows a drag over the window. The shell has said which board it's over.
    pub fn dragged(&mut self, drag: Drag, cx: &mut Context<Self>) {
        let before = (self.incoming, self.over_board.clone());
        match drag {
            Drag::Over { importable, .. } => self.incoming = importable && self.carrying.is_none(),
            Drag::Left => (self.incoming, self.over_board) = (false, None),
            Drag::Ended => (self.carrying, self.over_board) = (None, None),
            Drag::Dropped { what, .. } => {
                self.incoming = false;
                let board = self.over_board.take();
                if let Some((_, ids)) = &self.carrying {
                    if let Some(board) = board {
                        self.move_to(ids.clone(), board, cx);
                    }
                } else {
                    self.take_in(what, cx);
                }
            }
        }
        if before != (self.incoming, self.over_board.clone()) {
            cx.notify();
        }
    }

    fn take_in(&mut self, what: Dropped, cx: &mut Context<Self>) {
        match what {
            Dropped::Files(files) => self.import(files, cx),
            Dropped::Web(web) => {
                let pictures = web.pictures();
                if !pictures.is_empty() {
                    let board = self.board().map(str::to_string);
                    self.import_addresses(pictures, board, cx);
                }
            }
        }
    }

    // MARK: - Changing what's there

    fn close_any(&mut self, ids: &[String], cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|open| ids.contains(open)) {
            self.leave(cx);
        }
    }

    /// To some pictures, one or many. `picked` empties afterwards if there were many.
    fn change_images(
        &mut self,
        ids: Vec<String>,
        cx: &mut Context<Self>,
        job: impl Fn(&Connection, &str) -> Result<()> + Send + 'static,
        then: impl FnOnce(&mut Self, &[String], &mut Context<Self>) + 'static,
    ) {
        let changed = ids.clone();
        self.change_then(
            cx,
            move |_, db| ids.iter().try_for_each(|id| job(db, id)),
            move |this, cx| {
                if changed.len() > 1 {
                    this.picked.clear();
                }
                then(this, &changed, cx);
            },
        );
    }

    pub fn trash(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.change_images(
            ids,
            cx,
            |db, id| Ok(images::trash(db, id)?),
            Self::close_any,
        );
    }

    pub fn restore(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.change_images(
            ids,
            cx,
            |db, id| Ok(images::restore(db, id)?),
            Self::close_any,
        );
    }

    pub fn delete(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.change_images(
            ids,
            cx,
            |db, id| Ok(images::delete(db, id)?),
            Self::close_any,
        );
    }

    pub fn move_to(&mut self, ids: Vec<String>, board: String, cx: &mut Context<Self>) {
        let moved = move |db: &Connection, id: &str| {
            let folder_id = Some(Some(board.clone()));
            images::update(
                db,
                id,
                images::Changes {
                    folder_id,
                    ..Default::default()
                },
            )?;
            Ok(())
        };
        self.change_images(ids, cx, moved, |_, _, _| {});
    }

    /// Adds a tag by name, making it if there's none.
    pub fn add_tag(&mut self, ids: Vec<String>, name: &str, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let known = self
            .tags
            .iter()
            .find(|tag| tag.name.to_lowercase() == name.to_lowercase());
        let known = known.map(|tag| tag.id.clone());
        let many = ids.len() > 1;
        self.work(
            cx,
            move |muse| {
                let db = muse.connect()?;
                let tag = match known {
                    Some(id) => id,
                    None => tags::create(&db, &name, None)?.id,
                };
                for id in ids {
                    tags::add_to_image(&db, &id, &tag, false, None)?;
                }
                Ok(())
            },
            move |this, result, cx| {
                if let Err(e) = result {
                    log::error!("couldn't add a tag: {e:#}");
                }
                if many {
                    this.picked.clear();
                    this.refresh(cx);
                } else {
                    this.load_shown(cx);
                    this.load_tags(cx);
                }
            },
        );
    }

    /// The open picture's title or description.
    pub fn describe(&mut self, id: String, changes: images::Changes, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown.as_mut().filter(|shown| shown.image.id == id) {
            let image = Arc::make_mut(&mut shown.image);
            if let Some(title) = &changes.title {
                image.title.clone_from(title);
            }
            if let Some(alt_text) = &changes.alt_text {
                image.alt_text.clone_from(alt_text);
            }
            cx.notify();
        }
        self.change(cx, move |_, db| {
            images::update(db, &id, changes)?;
            Ok(())
        });
    }

    pub fn remove_tag(&mut self, id: String, tag: String, cx: &mut Context<Self>) {
        self.work(
            cx,
            move |muse| Ok(tags::remove_from_image(&muse.connect()?, &id, &tag)?),
            |this, _, cx| {
                this.load_shown(cx);
                this.load_tags(cx);
            },
        );
    }

    pub fn reanalyze(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let many = ids.len() > 1;
        self.work(
            cx,
            move |muse| Ok(muse.reanalyze(&ids).recv()?),
            move |this, _, cx| {
                if many {
                    this.picked.clear();
                }
                this.refresh(cx);
            },
        );
    }

    pub fn delete_board(&mut self, id: String, cx: &mut Context<Self>) {
        let gone = id.clone();
        self.change_then(
            cx,
            move |_, db| Ok(folders::delete(db, &id)?),
            move |this, _| {
                if this.board() == Some(&gone) {
                    this.view = View::All;
                }
            },
        );
    }

    // MARK: - Hearing from Muse

    pub fn heard(&mut self, event: Event, cx: &mut Context<Self>) {
        match &event {
            Event::Import(progress) => {
                self.import = Some(*progress);
                self.import_clears = Task::ready(());
                if matches!(progress, Progress::Done(_)) {
                    self.import_clears = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(5)).await;
                        this.update(cx, |this, cx| {
                            this.import = None;
                            cx.notify();
                        })
                        .ok();
                    });
                }
                cx.notify();
            }
            Event::LibraryChanged => self.refresh(cx),
            Event::Sync(state) => {
                self.sync = (**state).clone();
                cx.notify();
            }
            _ => {}
        }
        cx.emit(event);
    }
}
