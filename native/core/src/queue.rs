//! Having the AI look at pictures one at a time, since two at once would only slow each other down.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::Connection;

use crate::ai::ollama::Ollama;
use crate::ai::{search, tagging};
use crate::db::{self, images};
use crate::{Event, Events, Work, media, palette};

/// Who a picture is being looked at for. What someone asked for goes first, and is all the count
/// they see is of: otherwise importing two pictures could say it had nine to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lane {
    /// Someone imported it or asked for it.
    User,
    /// Muse decided to by itself.
    Background,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Tagging,
    Indexing,
}

#[derive(Default)]
struct Waiting {
    ids: VecDeque<String>,
    /// Since the queue was last empty, those done included.
    total: usize,
    done: usize,
}

#[derive(Default)]
struct Lanes {
    user: Waiting,
    background: Waiting,
    /// To have what the model said before replaced, not added to.
    refresh: HashSet<String>,
    current: Option<String>,
    running: bool,
    /// Told once this many of the user's are done.
    told: Vec<(usize, Sender<()>)>,
}

impl Lanes {
    fn lane(&mut self, lane: Lane) -> &mut Waiting {
        match lane {
            Lane::User => &mut self.user,
            Lane::Background => &mut self.background,
        }
    }

    /// The one shown. The user's keeps its place once done, to say that it is.
    fn shown(&self) -> Lane {
        if self.user.total > 0 {
            Lane::User
        } else {
            Lane::Background
        }
    }

    fn add(&mut self, ids: &[String], lane: Lane, refresh: bool) -> usize {
        let mut added = 0;
        for id in ids {
            if self.lane(lane).ids.contains(id) {
                continue;
            }
            match lane {
                Lane::User => {
                    let waiting = &mut self.background;
                    if let Some(at) = waiting.ids.iter().position(|other| other == id) {
                        waiting.ids.remove(at);
                        waiting.total -= 1;
                    }
                }
                Lane::Background => {
                    if self.user.ids.contains(id) || self.current.as_ref() == Some(id) {
                        continue;
                    }
                }
            }
            if refresh {
                self.refresh.insert(id.clone());
            }
            let waiting = self.lane(lane);
            waiting.ids.push_back(id.clone());
            waiting.total += 1;
            added += 1;
        }
        added
    }

    fn next(&mut self) -> Option<(String, Lane)> {
        let user = self.user.ids.pop_front().map(|id| (id, Lane::User));
        let next = user.or_else(|| Some((self.background.ids.pop_front()?, Lane::Background)));
        self.current = next.as_ref().map(|(id, _)| id.clone());
        next
    }

    fn finish(&mut self, lane: Lane) {
        self.lane(lane).done += 1;
        let done = self.user.done;
        self.told.retain(|(target, tell)| {
            let waits = *target > done;
            if !waits {
                let _ = tell.send(());
            }
            waits
        });
    }

    fn event(&mut self, stage: Stage, finished: bool) -> Event {
        let shown = self.shown();
        let &mut Waiting { total, done, .. } = self.lane(shown);
        let n = (done + 1).min(total);
        let status = match (finished, stage, shown) {
            (false, _, Lane::Background) => format!("Upgrading captions {n} of {total}..."),
            (false, Stage::Tagging, _) => format!("Analyzing item {n} of {total}..."),
            (false, Stage::Indexing, _) => format!("Indexing item {n} of {total}..."),
            (true, Stage::Tagging, _) if done >= total => "Auto-tagging complete".into(),
            (true, Stage::Indexing, _) if done >= total => "Indexing complete".into(),
            (true, Stage::Tagging, _) => format!("Analyzed {done} of {total}"),
            (true, Stage::Indexing, _) => format!("Indexed {done} of {total}"),
        };
        let work = Work {
            done,
            total,
            status,
        };
        match stage {
            Stage::Tagging => Event::Tagging(work),
            Stage::Indexing => Event::Indexing(work),
        }
    }
}

#[derive(Clone)]
pub struct Queue(Arc<Shared>);

struct Shared {
    lanes: Mutex<Lanes>,
    /// `library.db`, for a connection of its own.
    file: PathBuf,
    ollama: Ollama,
    events: Events,
}

impl Queue {
    pub fn new(file: PathBuf, ollama: Ollama, events: Events) -> Self {
        let lanes = Mutex::default();
        Self(Arc::new(Shared {
            lanes,
            file,
            ollama,
            events,
        }))
    }

    /// Adds what isn't waiting already, giving how many that was.
    pub fn add(&self, ids: &[String], lane: Lane, refresh: bool) -> usize {
        let mut lanes = self.0.lanes();
        let added = lanes.add(ids, lane, refresh);
        if added > 0 {
            (self.0.events)(lanes.event(Stage::Tagging, false));
            self.start(&mut lanes);
        }
        added
    }

    /// Describes these afresh. The receiver hears once they, and all the user asked for before
    /// them, are done.
    pub fn redo(&self, ids: &[String]) -> Receiver<()> {
        self.add(ids, Lane::User, true);
        let (tell, told) = channel();
        let mut lanes = self.0.lanes();
        if lanes.user.done < lanes.user.total {
            let target = lanes.user.total;
            lanes.told.push((target, tell));
        }
        // If they're done already, dropping `tell` says so.
        told
    }

    pub fn is_running(&self) -> bool {
        self.0.lanes().running
    }

    fn start(&self, lanes: &mut Lanes) {
        if !lanes.running {
            lanes.running = true;
            let shared = self.0.clone();
            std::thread::spawn(move || shared.work());
        }
    }
}

impl Shared {
    fn lanes(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn work(&self) {
        let db = match db::connect(&self.file) {
            Ok(db) => db,
            Err(e) => {
                log::error!("the AI couldn't open the library: {e:#}");
                *self.lanes() = Lanes::default();
                return;
            }
        };
        loop {
            let mut lanes = self.lanes();
            let Some((id, lane)) = lanes.next() else {
                // Counts start again from here, and so does whose they are.
                *lanes = Lanes::default();
                return;
            };
            let refresh = lanes.refresh.remove(&id);
            drop(lanes);

            self.say(lane, &[Stage::Tagging], false);
            tagging::describe(&db, &self.ollama, &id, refresh);
            self.say(lane, &[Stage::Indexing], false);
            if let Err(e) = self.index(&db, &id) {
                log::warn!("couldn't index {id}: {e:#}");
            }
            self.lanes().finish(lane);
            self.say(lane, &[Stage::Tagging, Stage::Indexing], true);
        }
    }

    /// Nothing is said of a lane that isn't the one shown.
    fn say(&self, lane: Lane, stages: &[Stage], finished: bool) {
        let mut lanes = self.lanes();
        if lanes.shown() == lane {
            for stage in stages {
                (self.events)(lanes.event(*stage, finished));
            }
        }
    }

    fn index(&self, db: &Connection, id: &str) -> anyhow::Result<()> {
        let Some(image) = images::get(db, id)? else {
            return Ok(());
        };
        let thumbnail = image
            .thumbnail_path
            .as_deref()
            .filter(|path| !path.is_empty());
        // A video is hashed by its poster.
        let is_video = media::is_video(image.file_type.as_deref().unwrap_or_default());
        let picture = thumbnail
            .filter(|_| is_video)
            .unwrap_or(&image.original_path);
        if let Err(e) = search::index(db, &self.ollama, id, Path::new(picture)) {
            log::warn!("couldn't embed {id}: {e:#}");
        }
        if let Some(thumbnail) = thumbnail {
            palette::store(db, id, Path::new(thumbnail))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &str) -> Vec<String> {
        names.split_whitespace().map(str::to_owned).collect()
    }

    fn status(lanes: &mut Lanes, finished: bool) -> String {
        match lanes.event(Stage::Tagging, finished) {
            Event::Tagging(work) => format!("{}/{} {}", work.done, work.total, work.status),
            _ => unreachable!(),
        }
    }

    #[test]
    fn what_someone_asks_for_goes_first_and_is_all_that_is_counted() {
        let mut lanes = Lanes::default();
        assert_eq!(lanes.add(&ids("a b c"), Lane::Background, true), 3);
        assert_eq!(
            status(&mut lanes, false),
            "0/3 Upgrading captions 1 of 3..."
        );
        assert_eq!(lanes.next(), Some(("a".into(), Lane::Background)));

        // `b` moves up; `a` is being done, so asking again means once more afterwards.
        assert_eq!(lanes.add(&ids("b a x"), Lane::User, false), 3);
        assert_eq!(lanes.background.total, 2);
        assert_eq!(lanes.add(&ids("b a c"), Lane::Background, true), 0);
        assert_eq!(status(&mut lanes, false), "0/3 Analyzing item 1 of 3...");
        lanes.finish(Lane::Background);

        for (n, id) in ["b", "a", "x"].into_iter().enumerate() {
            assert_eq!(lanes.next(), Some((id.into(), Lane::User)));
            lanes.finish(Lane::User);
            let said = status(&mut lanes, true);
            assert_eq!(
                said.starts_with("3/3 Auto-tagging complete"),
                n == 2,
                "{said}"
            );
        }
        assert_eq!(lanes.next(), Some(("c".into(), Lane::Background)));
        assert!(lanes.shown() == Lane::User, "it still says it's complete");
    }

    #[test]
    fn whoever_waits_is_told_when_theirs_are_done() {
        let mut lanes = Lanes::default();
        lanes.add(&ids("a b"), Lane::User, false);
        let (tell, told) = channel();
        lanes.told.push((2, tell));
        lanes.finish(Lane::User);
        assert!(told.try_recv().is_err());
        lanes.finish(Lane::Background);
        assert!(told.try_recv().is_err());
        lanes.finish(Lane::User);
        assert!(told.try_recv().is_ok());
    }
}
