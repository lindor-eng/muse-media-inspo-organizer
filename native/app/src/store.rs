//! What the window shows and what it asks of Muse: 1.6.0's `app-store.ts`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use gpui::{AppContext as _, Bounds, Context, EventEmitter, Pixels, Task};
use muse_core::Connection;
use muse_core::db::folders::{self, Folder};
use muse_core::db::images::{self, Counts, Filter, Image};
use muse_core::db::tags::{self, Tag};
use muse_core::import::Progress;
use muse_core::sync::engine::SyncState;
use muse_core::{Event, Muse};

use crate::choices::{Choices, SIDEBAR_MAX, SIDEBAR_MIN, THUMB_MAX, THUMB_MIN};
use crate::platform::{Drag, Dropped};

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
#[expect(dead_code, reason = "Settings comes next")]
pub enum Section {
    #[default]
    General,
    Sync,
    Library,
    Ai,
    Extension,
    Shortcuts,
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
    /// Goes up when a picture may have been described again behind the details panel's back.
    pub described: u64,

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
            described: 0,
            carrying: None,
            incoming: false,
            over_board: None,
            sync: muse_sync,
            settings: None,
            last_section: Section::default(),
            new_board: false,
            ai_toast: false,
        };
        store.refresh(cx);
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

    pub fn image(&self, id: &str) -> Option<&Arc<Image>> {
        self.images.iter().find(|image| image.id == id)
    }

    // MARK: - Getting about

    pub fn show(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.open = None;
        self.load_images(cx);
        cx.notify();
    }

    pub fn open(&mut self, id: String, from: Option<Bounds<Pixels>>, cx: &mut Context<Self>) {
        self.open = Some(id);
        self.opened_from = from;
        self.closing = false;
        self.picked.clear();
        cx.notify();
    }

    #[expect(dead_code, reason = "the focus view comes next")]
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.opened_from = None;
        self.closing = false;
        self.picked.clear();
        cx.notify();
    }

    pub fn is_picked(&self, id: &str) -> bool {
        self.picked.iter().any(|picked| picked == id)
    }

    pub fn pick(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.is_picked(id) {
            self.picked.retain(|picked| picked != id);
        } else {
            self.picked.push(id.into());
        }
        self.open = None;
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
                for hit in muse_core::ai::search::by_text(&db, muse.ollama(), &query, 20, false)? {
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
        let choices = &mut self.choices;
        choices.thumb_height = choices.thumb_height.round().clamp(THUMB_MIN, THUMB_MAX);
        choices.sidebar_width = choices
            .sidebar_width
            .round()
            .clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        if *choices != before {
            choices.save(&self.user_data);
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

    fn close_any(&mut self, ids: &[String]) {
        if self.open.as_ref().is_some_and(|open| ids.contains(open)) {
            self.open = None;
        }
    }

    /// To some pictures, one or many. `picked` empties afterwards if there were many.
    fn change_images(
        &mut self,
        ids: Vec<String>,
        cx: &mut Context<Self>,
        job: impl Fn(&Connection, &str) -> Result<()> + Send + 'static,
        then: impl FnOnce(&mut Self, &[String]) + 'static,
    ) {
        let changed = ids.clone();
        self.change_then(
            cx,
            move |_, db| ids.iter().try_for_each(|id| job(db, id)),
            move |this, _| {
                if changed.len() > 1 {
                    this.picked.clear();
                }
                then(this, &changed);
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
        self.change_images(ids, cx, moved, |_, _| {});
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
                    this.load_tags(cx);
                }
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
                this.described += 1;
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
