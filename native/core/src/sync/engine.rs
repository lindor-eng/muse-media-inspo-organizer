//! Keeps this library and those of paired computers on the same network the same.
//!
//! Each runs a small web server and says so over Bonjour. Those that are paired share a key, and
//! each pulls from the others: what changed since the last change it saw from there, then the files
//! those need, and then it applies it all at once (see [`super::changes`]). One with a change of its
//! own pokes the others so they pull right away, and each pulls every minute anyway in case that got
//! lost. What's pulled counts as a change to pass on, so two that can't see each other still get
//! each other's through a third.

use std::collections::{BTreeSet, HashMap, HashSet};
#[cfg(unix)]
use std::fs;
use std::fs::File;
use std::io::Write;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, TcpListener};
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow, bail, ensure};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::changes::{self, Applied, Kind, Needed};
use super::config::{Config, Cursor, Group, Known};
use super::crypto::{self, GroupKeys, Key, Nonces, PairKeys, Signed};
use super::discovery::{Discover, Discovery, Peer, Sighting, network};
use super::protocol::{Advertisement, Grant, Member, Page, Reference, Row, VERSION, is_file_name};
use super::schema;
use super::sealer::Sealer;
use super::timers::{Timer, Timers};
use crate::http::{Content, Request, Response, Server};
use crate::{OTHER, THIS};
use crate::{base64, db, time};

/// Small, so pictures appear steadily and not many at once.
const PAGE: usize = 50;
const DOWNLOADS_AT_ONCE: usize = 3;
const LOOK_FOR_CHANGES: Duration = Duration::from_millis(1500);
/// So a run of changes is one poke.
const POKE_AFTER: Duration = Duration::from_millis(800);
const PULL_ANYWAY: Duration = Duration::from_secs(60);
const LOOK_AT_NETWORK: Duration = Duration::from_secs(5);
/// For Wi-Fi to come back after waking or changing networks.
const COME_BACK: Duration = Duration::from_secs(3);
/// What was brought in is only summed up once there's been no more of it for this long.
const SUM_UP_AFTER: Duration = Duration::from_secs(3);
/// Failures that aren't shown, and how long until trying again.
const QUIET_RETRIES: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];
/// Files go one after another, so sending isn't over as soon as one is.
const STILL_SENDING: Duration = Duration::from_millis(2500);
const SHOW_PAIRED: Duration = Duration::from_millis(2500);
const PAIR_WITHIN: Duration = Duration::from_secs(120);

const ANSWER_WITHIN: Duration = Duration::from_secs(30);
const FILE_WITHIN: Duration = Duration::from_secs(600);
const PAIR_ANSWER_WITHIN: Duration = Duration::from_secs(15);
/// Longer than someone has to press Allow.
const ALLOW_WITHIN: Duration = Duration::from_secs(130);

// MARK: - What it says

/// Everything Settings shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncState {
    pub enabled: bool,
    /// What others see this computer as.
    pub name: String,
    pub device_id: String,
    pub paired: bool,
    /// Whether others can reach it.
    pub listening: bool,
    /// Why sync couldn't start.
    pub error: Option<String>,
    pub peers: Vec<PeerState>,
    /// Those that could be paired with.
    pub nearby: Vec<Nearby>,
    pub outgoing_pair: Option<OutgoingPair>,
    pub incoming_pair: Option<IncomingPair>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerState {
    pub device_id: String,
    pub name: String,
    pub online: bool,
    pub status: Status,
    /// `None` when there are no files to come, only edits.
    pub progress: Option<Counted>,
    /// Whether it's copying files from here now.
    pub sending: bool,
    /// Milliseconds since 1970.
    pub last_synced_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Idle,
    Syncing,
    Error,
}

/// Pictures and videos taken in, out of how many are coming.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Counted {
    pub done: usize,
    pub total: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Nearby {
    pub device_id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingPair {
    pub device_id: String,
    pub name: String,
    pub phase: Asking,
    pub code: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Asking {
    Connecting,
    /// The code is shown, for the person here to compare.
    Confirm,
    /// For Allow there.
    Waiting,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingPair {
    pub session: String,
    pub name: String,
    pub code: String,
    pub phase: Asked,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Asked {
    /// Allow or Don't Allow.
    Ask,
    /// Allowed here; for Codes Match there.
    Waiting,
}

/// What came from one computer, for the toast.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSummary {
    pub device_id: String,
    pub name: String,
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    State(Box<SyncState>),
    /// Another computer's changes are in.
    LibraryChanged,
    Synced(SyncSummary),
}

// MARK: - What it knows

pub struct Options {
    /// Holds the library and `sync.json`.
    pub user_data: PathBuf,
    pub sealer: Box<dyn Sealer>,
    /// The computer's own name, until someone gives another.
    pub name: String,
    pub discover: Discover,
    /// To listen on only this address, not on every network.
    pub host: Option<IpAddr>,
    /// Must only pass them on: calling back from here can wait for ever.
    pub notice: Box<dyn Fn(Notice) + Send + Sync>,
}

pub struct SyncEngine(Arc<Inner>);

struct Inner {
    options: Options,
    file: PathBuf,
    library: PathBuf,
    device: String,
    connections: Connections,
    web: ureq::Agent,
    timers: Timers,
    state: Mutex<State>,
    /// Someone answered a request to pair, or it ended.
    answered: Condvar,
    /// A pull ended.
    pulled: Condvar,
}

#[derive(Default)]
struct State {
    config: Config,
    joined: Option<Joined>,
    online: Option<Online>,
    /// Goes up when sync is turned off or left. What was going on before then stops.
    epoch: u64,
    error: Option<String>,
    /// By device id, as are the next two.
    found: HashMap<String, Peer>,
    pulls: HashMap<String, Pulls>,
    sending: HashMap<String, Sending>,
    /// Pulls going on, including those that are to stop.
    pulling: usize,
    nonces: Nonces,
    outgoing: Option<Outgoing>,
    incoming: Option<Incoming>,
    /// The newest change when last looked.
    latest: i64,
    network: Vec<std::net::Ipv4Addr>,
    poke: Option<Timer>,
    nudge: Option<Timer>,
    /// The window is about to be told the state.
    telling: bool,
}

/// A group of paired computers.
struct Joined {
    key: Vec<u8>,
    keys: GroupKeys,
}

struct Online {
    /// The epoch it began in, which tells it from another time online.
    since: u64,
    server: Server,
    discovery: Option<Box<dyn Discovery>>,
}

/// How pulling from one computer is going.
#[derive(Default)]
struct Pulls {
    status: Status,
    progress: Option<Counted>,
    error: Option<String>,
    running: bool,
    /// There's reason for another once this one is done.
    again: bool,
    /// In a row.
    failures: usize,
    retry: Option<Timer>,
    /// What came since it was last summed up.
    brought: Applied,
    sum_up: Option<Timer>,
    sum_up_at: Option<Instant>,
    /// Files counted since then. A pull that soon follows another counts on from it.
    carried: usize,
}

#[derive(Default)]
struct Sending {
    files: usize,
    ends: Option<Timer>,
}

struct Outgoing {
    peer: Peer,
    name: String,
    phase: Asking,
    code: Option<String>,
    error: Option<String>,
    /// Tells this attempt from another.
    attempt: String,
    session: Option<String>,
    wrap: Option<Key>,
}

struct Incoming {
    session: String,
    device: String,
    name: String,
    commitment: String,
    keys: PairKeys,
    /// Once the other has shown its key.
    agreed: Option<crypto::Agreed>,
    allowed: bool,
    ends: Timer,
}

type Held<'a> = MutexGuard<'a, State>;

/// The other computer turned this one away.
#[derive(Debug)]
struct NotPaired;

impl std::error::Error for NotPaired {}

impl std::fmt::Display for NotPaired {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("not paired")
    }
}

impl State {
    fn tag(&self) -> Option<&str> {
        self.joined.as_ref().map(|j| j.keys.tag.as_str())
    }

    fn is_in_group(&self, peer: &Peer) -> bool {
        self.tag() == Some(&peer.tag)
    }

    /// Those in the group that are here.
    fn group(&self) -> Vec<Peer> {
        let here = self.found.values();
        here.filter(|p| self.is_in_group(p)).cloned().collect()
    }

    /// Remembers that computer as paired, and when it last synced if it was before.
    fn remember(&mut self, device: &str, name: &str) {
        let known = self.config.peers.entry(device.into()).or_default();
        known.name = name.into();
    }
}

impl Applied {
    fn news(&self) -> usize {
        self.added + self.removed + self.changed
    }
}

/// Connections to the library, kept for the next thread that needs one.
struct Connections {
    file: PathBuf,
    spare: Mutex<Vec<Connection>>,
}

struct Lent<'a>(&'a Connections, Option<Connection>);

impl Connections {
    fn get(&self) -> Result<Lent<'_>> {
        let spare = self
            .spare
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        let connection = match spare {
            Some(connection) => connection,
            None => db::connect(&self.file)?,
        };
        Ok(Lent(self, Some(connection)))
    }
}

impl Deref for Lent<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.1.as_ref().expect("it's only taken when dropped")
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        let mut spare = self.0.spare.lock().unwrap_or_else(PoisonError::into_inner);
        if spare.len() < 4 {
            spare.extend(self.1.take());
        }
    }
}

// MARK: - Turning it on and off

impl SyncEngine {
    /// The library has to have been opened before. Nothing goes on until [`SyncEngine::start`].
    pub fn open(options: Options) -> Result<Self> {
        let library = db::library_dir(&options.user_data);
        let connections = Connections {
            file: library.join("library.db"),
            spare: Mutex::default(),
        };
        let device = schema::device_id(&*connections.get()?)?;
        let file = options.user_data.join("sync.json");
        let mut config = Config::load(&file);
        let mut joined = None;
        if let Some(group) = &config.group {
            match options.sealer.open(&group.sealed_key) {
                Ok(key) => joined = Some(Joined::new(key)),
                // What sealed it is gone, as when only the files came from a backup.
                Err(e) => {
                    log::warn!("couldn't unseal the group key, forgetting the pairing: {e:#}");
                    config.group = None;
                    save(&config, &file);
                }
            }
        }
        let web = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(None)
            .max_redirects(0)
            .user_agent("Muse")
            // 1.6.0 hangs up after 5.
            .max_idle_age(Duration::from_secs(4))
            .build()
            .into();
        Ok(Self(Arc::new(Inner {
            options,
            file,
            library,
            device,
            connections,
            web,
            timers: Timers::default(),
            state: Mutex::new(State {
                config,
                joined,
                ..Default::default()
            }),
            answered: Condvar::new(),
            pulled: Condvar::new(),
        })))
    }

    /// Goes on as sync was left.
    pub fn start(&self) {
        let mut st = self.0.lock();
        if st.config.enabled {
            self.0.go_online(&mut st);
        }
        self.0.tell(&mut st);
    }

    pub fn set_enabled(&self, enabled: bool) {
        let inner = &self.0;
        let mut st = inner.lock();
        if enabled == st.config.enabled && (!enabled || st.online.is_some()) {
            return;
        }
        st.config.enabled = enabled;
        inner.save(&st);
        if enabled {
            inner.go_online(&mut st);
        } else {
            drop(st);
            inner.go_offline();
            st = inner.lock();
        }
        inner.tell(&mut st);
    }

    /// To be called as Muse quits, so others know at once. Sync is on again next time.
    pub fn stop(&self) {
        self.0.go_offline();
    }

    pub fn state(&self) -> SyncState {
        self.0.describe(&self.0.lock())
    }

    pub fn port(&self) -> Option<u16> {
        self.0.lock().online.as_ref().map(|o| o.server.port())
    }

    /// Empty for the computer's own.
    pub fn set_name(&self, name: &str) {
        let mut st = self.0.lock();
        st.config.name = short(name.trim());
        self.0.save(&st);
        self.0.advertise(&mut st);
        self.0.tell(&mut st);
    }

    /// Pulls from all of them, and has them pull from here.
    pub fn sync_now(&self) {
        self.0.sync_now(&mut self.0.lock());
    }

    /// The computer woke up, so others may have changes from meanwhile.
    pub fn woke(&self) {
        self.0.nudge(&mut self.0.lock(), "waking");
    }

    /// Forgets the group's key and who's in it.
    pub fn leave(&self) {
        let mut st = self.0.lock();
        st.epoch += 1;
        st.config.group = None;
        st.config.peers.clear();
        st.config.cursors.clear();
        st.joined = None;
        st.pulls.clear();
        self.0.save(&st);
        self.0.advertise(&mut st);
        self.0.tell(&mut st);
    }

    /// For a computer that can't be found by itself.
    pub fn add_peer(&self, peer: Peer) {
        self.0.seen(Sighting::Here(peer));
    }
}

impl Joined {
    fn new(key: Vec<u8>) -> Self {
        let keys = GroupKeys::new(&key);
        Self { key, keys }
    }
}

fn save(config: &Config, file: &std::path::Path) {
    if let Err(e) = config.save(file) {
        log::warn!("couldn't save sync's settings: {e:#}");
    }
}

/// As much of a name as others are shown: 60, counted as 1.6.0 does.
fn short(name: &str) -> String {
    let mut units = 0;
    let fits = |c: &char| {
        units += c.len_utf16();
        units <= 60
    };
    name.chars().take_while(fits).collect()
}

impl Inner {
    fn lock(&self) -> Held<'_> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fails if sync has been turned off or left since `epoch`.
    fn still(&self, epoch: u64) -> Result<Held<'_>> {
        let st = self.lock();
        ensure!(st.epoch == epoch, "sync was turned off");
        Ok(st)
    }

    fn save(&self, st: &State) {
        save(&st.config, &self.file);
    }

    fn say(&self, notice: Notice) {
        (self.options.notice)(notice);
    }

    fn name(&self, st: &State) -> String {
        match st.config.name.trim() {
            "" => self.options.name.clone(),
            name => name.into(),
        }
    }

    fn later(
        self: &Arc<Self>,
        wait: Duration,
        job: impl FnOnce(&Arc<Self>, Timer) + Send + 'static,
    ) -> Timer {
        let inner = Arc::downgrade(self);
        self.timers.after(wait, move |timer| {
            if let Some(inner) = inner.upgrade() {
                job(&inner, timer);
            }
        })
    }

    /// Does `job` again and again until sync is turned off.
    fn every(self: &Arc<Self>, wait: Duration, since: u64, job: fn(&Arc<Self>, &mut State)) {
        self.later(wait, move |inner, _| {
            let mut st = inner.lock();
            if st.online.as_ref().is_some_and(|o| o.since == since) {
                job(inner, &mut st);
                inner.every(wait, since, job);
            }
        });
    }

    fn cancel(&self, timer: &mut Option<Timer>) {
        if let Some(timer) = timer.take() {
            self.timers.cancel(timer);
        }
    }

    /// Has the window told, soon: often there's more to come.
    fn tell(self: &Arc<Self>, st: &mut State) {
        if st.telling {
            return;
        }
        st.telling = true;
        self.later(Duration::from_millis(50), |inner, _| {
            let mut st = inner.lock();
            st.telling = false;
            inner.say(Notice::State(Box::new(inner.describe(&st))));
        });
    }

    fn go_online(self: &Arc<Self>, st: &mut State) {
        if st.online.is_some() {
            return;
        }
        st.error = None;
        let inner = Arc::downgrade(self);
        let server = listen(self.options.host).and_then(|listener| {
            Server::on(listener, move |request| match inner.upgrade() {
                Some(inner) => inner.answer(request),
                None => refused(500, "internal"),
            })
        });
        let server = match server {
            Ok(server) => server,
            Err(e) => {
                log::warn!("couldn't start: {e}");
                st.error = Some(format!("Couldn't start: {e}"));
                return;
            }
        };
        let port = server.port();
        let id = &self.device[..self.device.len().min(8)];
        log::info!("listening on port {port} as {id} ({})", self.name(st));
        let since = st.epoch;
        st.online = Some(Online {
            since,
            server,
            discovery: None,
        });
        if let Err(e) = self.look(st) {
            log::warn!("couldn't look for other computers: {e:#}");
            st.error = Some(format!("Couldn't look for other {OTHER}s: {e}"));
        }
        st.latest = self.latest().unwrap_or_default();
        st.network = network();
        self.every(LOOK_FOR_CHANGES, since, |inner, st| {
            inner.look_for_changes(st);
        });
        self.every(LOOK_AT_NETWORK, since, |inner, st| {
            let now = network();
            if now != st.network {
                st.network = now;
                inner.nudge(st, "a network change");
            }
        });
        self.every(PULL_ANYWAY, since, |inner, st| {
            st.refresh();
            for peer in st.group() {
                inner.pull_from(st, &peer.device_id, false);
            }
        });
    }

    fn go_offline(self: &Arc<Self>) {
        let mut st = self.lock();
        st.epoch += 1;
        let online = st.online.take();
        let State { poke, nudge, .. } = &mut *st;
        self.cancel(poke);
        self.cancel(nudge);
        for mut pulls in std::mem::take(&mut st.pulls).into_values() {
            self.cancel(&mut pulls.retry);
            self.cancel(&mut pulls.sum_up);
        }
        for mut sending in std::mem::take(&mut st.sending).into_values() {
            self.cancel(&mut sending.ends);
        }
        st.found.clear();
        self.end_incoming(&mut st);
        st.outgoing = None;
        drop(st);
        // These take a moment, and what they stop may be waiting for the state.
        drop(online);
        // One waiting for an answer from the network can't be stopped, but won't do anything with it.
        let enough = Duration::from_secs(2);
        let _ = self
            .pulled
            .wait_timeout_while(self.lock(), enough, |st| st.pulling > 0);
    }

    /// Starts looking for others, or starts over.
    fn look(self: &Arc<Self>, st: &mut State) -> Result<()> {
        let Some(online) = &mut st.online else {
            return Ok(());
        };
        online.discovery = None;
        let inner = Arc::downgrade(self);
        online.discovery = Some((self.options.discover)(Arc::new(move |sighting| {
            if let Some(inner) = Weak::upgrade(&inner) {
                inner.seen(sighting);
            }
        }))?);
        self.try_advertise(st)
    }

    fn try_advertise(&self, st: &mut State) -> Result<()> {
        let about = Advertisement {
            id: self.device.clone(),
            name: self.name(st),
            tag: st.tag().unwrap_or_default().into(),
            v: VERSION.to_string(),
        };
        match &mut st.online {
            Some(Online {
                server,
                discovery: Some(discovery),
                ..
            }) => discovery.advertise(server.port(), &about),
            _ => Ok(()),
        }
    }

    /// Tells others what's new about this computer.
    fn advertise(&self, st: &mut State) {
        if let Err(e) = self.try_advertise(st) {
            log::warn!("advertising failed: {e:#}");
        }
    }

    fn sync_now(self: &Arc<Self>, st: &mut State) {
        st.refresh();
        for peer in st.group() {
            self.pull_from(st, &peer.device_id, true);
        }
        self.poke_all(st);
    }

    /// Looks afresh, as what was looking may belong to the network from before, and pulls.
    fn nudge(self: &Arc<Self>, st: &mut State, after: &'static str) {
        if st.online.is_none() {
            return;
        }
        self.cancel(&mut st.nudge);
        st.nudge = Some(self.later(COME_BACK, move |inner, timer| {
            let mut st = inner.lock();
            if st.nudge.take_if(|t| *t == timer).is_none() {
                return;
            }
            log::info!("checking for changes after {after}");
            if let Err(e) = inner.look(&mut st) {
                log::warn!("couldn't look for other computers again: {e:#}");
            }
            inner.sync_now(&mut st);
        }));
    }

    // MARK: - Others

    fn seen(self: &Arc<Self>, sighting: Sighting) {
        let mut st = self.lock();
        if st.online.is_none() {
            return;
        }
        match sighting {
            Sighting::Here(peer) => {
                if peer.device_id == self.device {
                    return;
                }
                let id = peer.device_id.clone();
                let before = st.found.insert(id.clone(), peer.clone());
                if st.is_in_group(&peer) {
                    if before.is_none_or(|b| (b.host, b.port) != (peer.host, peer.port)) {
                        log::info!("{} is here ({}:{})", peer.name, peer.host, peer.port);
                    }
                    // Back from sleep or another network, perhaps, and with changes.
                    self.pull_from(&mut st, &id, true);
                }
            }
            Sighting::Gone(id) => {
                if st.found.remove(&id).is_none() {
                    return;
                }
            }
        }
        self.tell(&mut st);
    }

    fn describe(&self, st: &State) -> SyncState {
        let mut ids: BTreeSet<&String> = st.config.peers.keys().collect();
        if st.joined.is_some() {
            ids.extend(st.sending.keys());
        }
        let (group, others): (Vec<_>, Vec<_>) =
            st.found.iter().partition(|(_, peer)| st.is_in_group(peer));
        ids.extend(group.iter().map(|(id, _)| *id));
        let mut peers: Vec<_> = ids
            .into_iter()
            .map(|id| {
                let (here, known) = (st.found.get(id), st.config.peers.get(id));
                let name = here.map(|p| &p.name).or(known.map(|k| &k.name));
                let pulls = st.pulls.get(id);
                PeerState {
                    device_id: id.clone(),
                    name: name.cloned().unwrap_or_else(|| "Mac".into()),
                    online: here.is_some_and(|peer| st.is_in_group(peer)),
                    status: pulls.map(|p| p.status).unwrap_or_default(),
                    progress: pulls.and_then(|p| p.progress),
                    sending: st.sending.contains_key(id),
                    last_synced_at: known.and_then(|k| k.last_synced_at),
                    error: pulls.and_then(|p| p.error.clone()),
                }
            })
            .collect();
        peers.sort_by_cached_key(|p| (!p.online, p.name.to_lowercase()));
        let mut nearby: Vec<_> = others
            .into_iter()
            .map(|(id, peer)| Nearby {
                device_id: id.clone(),
                name: peer.name.clone(),
            })
            .collect();
        nearby.sort_by_cached_key(|n| (n.name.to_lowercase(), n.device_id.clone()));
        SyncState {
            enabled: st.config.enabled,
            name: self.name(st),
            device_id: self.device.clone(),
            paired: st.config.group.is_some(),
            listening: st.online.is_some(),
            error: st.error.clone(),
            peers,
            nearby,
            outgoing_pair: st.outgoing.as_ref().map(|out| OutgoingPair {
                device_id: out.peer.device_id.clone(),
                name: out.name.clone(),
                phase: out.phase,
                code: out.code.clone(),
                error: out.error.clone(),
            }),
            incoming_pair: st.incoming.as_ref().and_then(|inc| {
                Some(IncomingPair {
                    session: inc.session.clone(),
                    name: inc.name.clone(),
                    code: inc.agreed.as_ref()?.code.clone(),
                    phase: if inc.allowed {
                        Asked::Waiting
                    } else {
                        Asked::Ask
                    },
                })
            }),
        }
    }

    // MARK: - Changes here

    fn latest(&self) -> Result<i64> {
        Ok(changes::latest(&*self.connections.get()?)?)
    }

    fn look_for_changes(self: &Arc<Self>, st: &mut State) {
        let Ok(latest) = self.latest() else { return };
        if latest <= st.latest {
            return;
        }
        st.latest = latest;
        self.cancel(&mut st.poke);
        st.poke = Some(self.later(POKE_AFTER, |inner, timer| {
            let mut st = inner.lock();
            if st.poke.take_if(|t| *t == timer).is_some() {
                inner.poke_all(&st);
            }
        }));
    }

    fn poke_all(self: &Arc<Self>, st: &State) {
        for peer in st.group() {
            let inner = self.clone();
            // Someone who misses it pulls within a minute.
            thread::spawn(move || inner.call(&peer, "POST", "/v1/poke", Duration::from_secs(5)));
        }
    }
}

impl State {
    fn refresh(&self) {
        if let Some(discovery) = self.online.as_ref().and_then(|o| o.discovery.as_ref()) {
            discovery.refresh();
        }
    }
}

/// On every network, over IPv6 too where there is any, or only at `host`.
fn listen(host: Option<IpAddr>) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    if let Some(host) = host {
        return TcpListener::bind((host, 0));
    }
    let both = || {
        let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
        socket.set_only_v6(false)?;
        socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)).into())?;
        socket.listen(128)?;
        Ok(socket.into())
    };
    both().or_else(|_: std::io::Error| TcpListener::bind(("0.0.0.0", 0)))
}

// MARK: - Pulling

impl Inner {
    /// `fresh` is a new reason to, so one that's waiting to try again does so now.
    fn pull_from(self: &Arc<Self>, st: &mut State, id: &str, fresh: bool) {
        if st.online.is_none() {
            return;
        }
        let pulls = st.pulls.entry(id.into()).or_default();
        if fresh {
            self.cancel(&mut pulls.retry);
        }
        if pulls.retry.is_some() {
            return;
        }
        if pulls.running {
            pulls.again = true;
            return;
        }
        pulls.running = true;
        st.pulling += 1;
        let (inner, id, epoch) = (self.clone(), id.to_owned(), st.epoch);
        thread::spawn(move || {
            inner.pull(&id, epoch);
            let mut st = inner.lock();
            st.pulling -= 1;
            inner.pulled.notify_all();
            if st.epoch != epoch {
                return;
            }
            let pulls = st.pulls.entry(id.clone()).or_default();
            pulls.running = false;
            if std::mem::take(&mut pulls.again) {
                inner.pull_from(&mut st, &id, false);
            }
        });
    }

    fn pull(self: &Arc<Self>, id: &str, epoch: u64) {
        let (peer, done, news_before) = {
            let Ok(mut st) = self.still(epoch) else {
                return;
            };
            let peer = st.found.get(id).filter(|p| st.is_in_group(p)).cloned();
            let pulls = st.pulls.entry(id.into()).or_default();
            let Some(peer) = peer else {
                // It left before a pull that was to follow another right away.
                if pulls.status == Status::Syncing {
                    pulls.status = Status::Idle;
                    pulls.progress = None;
                    self.tell(&mut st);
                }
                return;
            };
            pulls.status = Status::Syncing;
            pulls.error = None;
            // Otherwise it'd go out with half of what this brings.
            self.cancel(&mut pulls.sum_up);
            let done = pulls.progress.map_or(pulls.carried, |p| p.done);
            let news = pulls.brought.news();
            self.tell(&mut st);
            (peer, done, news)
        };
        let counted = Mutex::new(Counted { done, total: done });
        let result = self.take_changes(&peer, epoch, &counted);
        let counted = *counted.lock().unwrap_or_else(PoisonError::into_inner);

        let Ok(mut st) = self.still(epoch) else {
            return;
        };
        let pulls = st.pulls.entry(id.into()).or_default();
        match result {
            Ok(()) if pulls.again => {
                // Still syncing, as another follows right away.
                pulls.failures = 0;
                if counted.total > 0 {
                    pulls.progress = Some(Counted {
                        total: counted.done,
                        ..counted
                    });
                }
            }
            Ok(()) => {
                pulls.status = Status::Idle;
                pulls.failures = 0;
                pulls.progress = None;
                pulls.carried = counted.done;
                // What Muse works out by itself can trickle in for long, and doesn't hold it up.
                let at = match pulls.sum_up_at {
                    Some(at) if pulls.brought.news() == news_before => at,
                    _ => Instant::now() + SUM_UP_AFTER,
                };
                pulls.sum_up_at = Some(at);
                let peer = peer.clone();
                let wait = at.saturating_duration_since(Instant::now());
                pulls.sum_up = Some(self.later(wait, move |inner, timer| {
                    let mut st = inner.lock();
                    if let Some(pulls) = st.pulls.get_mut(&peer.device_id)
                        && pulls.sum_up == Some(timer)
                    {
                        inner.sum_up(pulls, &peer);
                    }
                }));
            }
            Err(e) => {
                log::info!("pull from {} failed: {e:#}", peer.name);
                pulls.progress = None;
                // What came before it failed is here all the same.
                self.sum_up(pulls, &peer);
                if e.is::<NotPaired>() {
                    pulls.status = Status::Error;
                    pulls.error = Some(format!(
                        "{} isn't paired with this {THIS} any more. Pair them again.",
                        peer.name
                    ));
                } else if let Some(wait) = QUIET_RETRIES.get(pulls.failures) {
                    // Most likely one of the two is just waking up.
                    pulls.status = Status::Idle;
                    pulls.failures += 1;
                    let id = id.to_owned();
                    pulls.retry = Some(self.later(*wait, move |inner, timer| {
                        let mut st = inner.lock();
                        let pulls = st.pulls.get_mut(&id);
                        if pulls.is_some_and(|p| p.retry.take_if(|t| *t == timer).is_some()) {
                            inner.pull_from(&mut st, &id, false);
                        }
                    }));
                } else {
                    pulls.status = Status::Error;
                    pulls.error = Some(format!("Couldn't reach {}. Muse keeps trying.", peer.name));
                }
            }
        }
        self.tell(&mut st);
    }

    fn sum_up(&self, pulls: &mut Pulls, peer: &Peer) {
        self.cancel(&mut pulls.sum_up);
        pulls.sum_up_at = None;
        pulls.carried = 0;
        let brought = std::mem::take(&mut pulls.brought);
        if brought.news() > 0 {
            self.say(Notice::Synced(SyncSummary {
                device_id: peer.device_id.clone(),
                name: peer.name.clone(),
                added: brought.added,
                removed: brought.removed,
                changed: brought.changed,
            }));
        }
    }

    /// Everything new from that computer, a page at a time.
    fn take_changes(
        self: &Arc<Self>,
        peer: &Peer,
        epoch: u64,
        counted: &Mutex<Counted>,
    ) -> Result<()> {
        let id = &peer.device_id;
        let mut counting = false;
        loop {
            let cursor = self.still(epoch)?.config.cursors.get(id).cloned();
            let since = cursor.as_ref().map_or(0, |c| c.seq);
            let page: Page = self.ask(peer, &format!("/v1/changes?since={since}&limit={PAGE}"))?;
            if since > 0 && cursor.is_some_and(|c| c.epoch != page.epoch) {
                let name = &peer.name;
                log::info!("{name} has a new change log; reading it from the start");
                let place = Cursor {
                    epoch: page.epoch,
                    seq: 0,
                };
                self.still(epoch)?.config.cursors.insert(id.clone(), place);
                continue;
            }
            if !counting {
                counting = true;
                let names: Vec<String> = self.ask(peer, &format!("/v1/pending?since={since}"))?;
                let originals = self.library.join(Kind::Original.folder());
                let coming = names
                    .iter()
                    .filter(|name| is_file_name(name) && !originals.join(name).exists())
                    .count();
                self.count(peer, epoch, counted, |c| c.total = c.done + coming)?;
                if coming > 0 {
                    let files = if coming == 1 { "file" } else { "files" };
                    log::info!("receiving {coming} {files} from {}", peer.name);
                }
            }

            let db = self.connections.get()?;
            let mut rows = changes::wanted(&db, page.rows)?;
            if !rows.is_empty() {
                rows = self.with_references(peer, &db, rows)?;
                rows = self.with_files(peer, epoch, rows, counted)?;
                drop(self.still(epoch)?);
                let taken = changes::apply(&db, &self.library, rows)?;
                if taken.applied > 0 {
                    let (n, s) = (taken.applied, if taken.applied == 1 { "" } else { "s" });
                    log::info!("took {n} change{s} from {}", peer.name);
                    self.say(Notice::LibraryChanged);
                }
                let mut st = self.still(epoch)?;
                let brought = &mut st.pulls.entry(id.clone()).or_default().brought;
                brought.added += taken.added;
                brought.removed += taken.removed;
                brought.changed += taken.changed;
            }
            let mut st = self.still(epoch)?;
            let place = Cursor {
                epoch: page.epoch,
                seq: page.next,
            };
            st.config.cursors.insert(id.clone(), place);
            if !page.more {
                let known = Known {
                    name: peer.name.clone(),
                    last_synced_at: Some(time::millis(SystemTime::now())),
                };
                st.config.peers.insert(id.clone(), known);
                self.save(&st);
                return Ok(());
            }
            self.save(&st);
            ensure!(page.next > since, "{} repeats itself", peer.name);
        }
    }

    /// Changes the countdown and has it shown.
    fn count(
        self: &Arc<Self>,
        peer: &Peer,
        epoch: u64,
        counted: &Mutex<Counted>,
        change: impl FnOnce(&mut Counted),
    ) -> Result<()> {
        let mut st = self.still(epoch)?;
        let mut counted = counted.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut counted);
        let pulls = st.pulls.entry(peer.device_id.clone()).or_default();
        pulls.progress = (counted.total > 0).then_some(*counted);
        self.tell(&mut st);
        Ok(())
    }

    /// Adds what these refer to that this library has never had.
    fn with_references(
        &self,
        peer: &Peer,
        db: &Connection,
        mut rows: Vec<Row>,
    ) -> Result<Vec<Row>> {
        let mut asked = HashSet::new();
        // Each can refer to others in turn, as boards inside boards do.
        for _ in 0..8 {
            let mut missing = changes::missing(db, &rows)?;
            missing.retain(|r| asked.insert(r.clone()));
            if missing.is_empty() {
                break;
            }
            for some in missing.chunks(40) {
                let refs = encode(&serde_json::to_string(some)?);
                let found: Vec<Row> = self.ask(peer, &format!("/v1/rows?refs={refs}"))?;
                rows.splice(0..0, changes::wanted(db, found)?);
            }
        }
        Ok(rows)
    }

    /// Downloads the files these need. A picture can't be shown without its original, so is left
    /// out if the other no longer has that. One without a thumbnail comes without.
    fn with_files(
        self: &Arc<Self>,
        peer: &Peer,
        epoch: u64,
        rows: Vec<Row>,
        counted: &Mutex<Counted>,
    ) -> Result<Vec<Row>> {
        let needed = changes::missing_files(&self.library, &rows);
        let lost = Mutex::new(HashSet::new());
        let next = AtomicUsize::new(0);
        let fetch = || -> Result<()> {
            while let Some(file) = needed.get(next.fetch_add(1, SeqCst)) {
                let fetched = self.download(peer, epoch, file).inspect_err(|_| {
                    // The others needn't go on.
                    next.store(needed.len(), SeqCst);
                })?;
                if !fetched {
                    let mut lost = lost.lock().unwrap_or_else(PoisonError::into_inner);
                    lost.insert((file.kind, file.name.as_str()));
                }
                if file.kind == Kind::Original {
                    self.count(peer, epoch, counted, |c| {
                        c.done += 1;
                        // More was imported there meanwhile.
                        c.total = c.total.max(c.done);
                    })?;
                }
            }
            Ok(())
        };
        thread::scope(|scope| {
            let at_once = DOWNLOADS_AT_ONCE.min(needed.len());
            let fetching: Vec<_> = (0..at_once).map(|_| scope.spawn(fetch)).collect();
            let results: Vec<_> = fetching
                .into_iter()
                .map(|f| f.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                .collect();
            results.into_iter().collect::<Result<()>>()
        })?;
        let lost = lost.into_inner().unwrap_or_else(PoisonError::into_inner);
        let has = |kind, name: Option<&str>| {
            name.is_some_and(|name| is_file_name(name) && !lost.contains(&(kind, name)))
        };
        let mut kept = Vec::with_capacity(rows.len());
        for mut row in rows {
            if row.is_picture() {
                if !has(Kind::Original, row.text("original")) {
                    let what = row.text("filename").unwrap_or(&row.key);
                    let name = &peer.name;
                    log::info!("{name} no longer has the file for {what}; skipping it");
                    continue;
                }
                if !has(Kind::Thumbnail, row.text("thumbnail"))
                    && let Some(data) = &mut row.data
                {
                    data["thumbnail"] = Value::Null;
                }
            }
            kept.push(row);
        }
        Ok(kept)
    }

    /// Whether the other had it.
    fn download(&self, peer: &Peer, epoch: u64, file: &Needed) -> Result<bool> {
        let Needed { kind, name, hash } = file;
        let target = format!("/v1/files/{}/{name}", kind.folder());
        let (response, key) = self.call(peer, "GET", &target, FILE_WITHIN)?;
        if response.status() == 404 {
            return Ok(false);
        }
        let iv =
            header(&response, "x-muse-iv").with_context(|| format!("bad response for {name}"))?;
        // Goes if it isn't finished.
        let mut partial = tempfile::Builder::new()
            .prefix(&format!("{name}.part-"))
            .tempfile_in(self.library.join(kind.folder()))?;
        let mut digest = Sha256::new();
        let body = response.into_body().into_reader();
        crypto::open_stream(&key, &iv, body, |piece| {
            drop(self.still(epoch)?);
            digest.update(piece);
            partial.write_all(piece)?;
            Ok(())
        })?;
        if let Some(hash) = hash {
            ensure!(
                crypto::hex(&digest.finalize()) == *hash,
                "{name} arrived damaged"
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // As for any other file in the library. Temporary ones are private.
            partial
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o644))?;
        }
        partial.persist(self.library.join(kind.folder()).join(name))?;
        Ok(true)
    }

    // MARK: - Asking a paired computer

    /// Also gives the key its answer is sealed with. It can answer 404; anything else that isn't
    /// what was asked for is an error.
    fn call(
        &self,
        peer: &Peer,
        method: &str,
        target: &str,
        limit: Duration,
    ) -> Result<(ureq::http::Response<ureq::Body>, Key)> {
        let (signed, key, port, name) = {
            let st = self.lock();
            let keys = &st.joined.as_ref().ok_or(NotPaired)?.keys;
            let signed = keys.sign(method, target, &self.device);
            let key = keys.for_answer(&signed.nonce);
            let port = st.online.as_ref().map_or(0, |o| o.server.port());
            (signed, key, port, self.name(&st))
        };
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(address(peer, target))
            .header("x-muse-device", signed.device)
            .header("x-muse-time", signed.time)
            .header("x-muse-nonce", signed.nonce)
            .header("x-muse-sig", signed.signature)
            .header("x-muse-port", port.to_string())
            .header("x-muse-name", encode(&name))
            .body(())?;
        let request = self
            .web
            .configure_request(request)
            .timeout_global(Some(limit))
            .build();
        let response = self.web.run(request)?;
        match response.status().as_u16() {
            401 | 403 => Err(NotPaired.into()),
            200..=299 | 404 => Ok((response, key)),
            status => bail!("{} answered {status}", peer.name),
        }
    }

    fn ask<T: DeserializeOwned>(&self, peer: &Peer, target: &str) -> Result<T> {
        let (response, key) = self.call(peer, "GET", target, ANSWER_WITHIN)?;
        ensure!(response.status() != 404, "{} answered 404", peer.name);
        let iv = header(&response, "x-muse-iv").context("unsealed response")?;
        let mut body = response.into_body();
        let sealed = body.with_config().limit(256 * 1024 * 1024).read_to_vec()?;
        Ok(serde_json::from_slice(&crypto::open(&key, &iv, sealed)?)?)
    }
}

fn address(peer: &Peer, target: &str) -> String {
    format!("http://{}{target}", SocketAddr::new(peer.host, peer.port))
}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    Some(response.headers().get(name)?.to_str().ok()?.to_owned())
}

/// For an address or a header.
fn encode(text: &str) -> String {
    const PLAIN: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    utf8_percent_encode(text, PLAIN).to_string()
}

// MARK: - Answering

fn refused(status: u16, why: &str) -> Response {
    Response::json(status, &json!({ "error": why }))
}

fn sealed(key: &Key, body: &impl Serialize) -> Result<Response> {
    let (iv, body) = crypto::seal(key, &serde_json::to_vec(body)?);
    Ok(Response::new(200)
        .with("content-type", "application/octet-stream")
        .with("x-muse-iv", iv)
        .holding(Content::Whole(body)))
}

impl Inner {
    fn answer(self: &Arc<Self>, request: &mut Request) -> Response {
        self.try_answer(request).unwrap_or_else(|e| {
            log::warn!("request failed: {e:#}");
            refused(500, "internal")
        })
    }

    fn try_answer(self: &Arc<Self>, request: &mut Request) -> Result<Response> {
        let (method, path) = (request.method.clone(), request.path().to_owned());
        if (method.as_str(), path.as_str()) == ("GET", "/v1/hello") {
            let name = self.name(&self.lock());
            let hello = json!({ "device": self.device, "name": name, "protocol": VERSION });
            return Ok(Response::json(200, &hello));
        }
        if method == "POST"
            && let Some(step) = path.strip_prefix("/v1/pair/")
        {
            return self.answer_pairing(step, request);
        }

        let part = |name| {
            let part = request.header(name).filter(|p| !p.is_empty());
            part.map(str::to_owned)
        };
        let signed = || {
            Some(Signed {
                device: part("x-muse-device")?,
                time: part("x-muse-time")?,
                nonce: part("x-muse-nonce")?,
                signature: part("x-muse-sig")?,
            })
        };
        let signed = signed();
        let (key, device) = {
            let mut st = self.lock();
            let State { joined, nonces, .. } = &mut *st;
            let Some(Joined { keys, .. }) = joined else {
                return Ok(refused(403, "not paired"));
            };
            if let Err(why) = keys.verify(&method, &request.target, signed.as_ref(), nonces) {
                return Ok(refused(401, why));
            }
            let signed = signed.context("only what's signed is verified")?;
            let key = keys.for_answer(&signed.nonce);
            self.heard_from(&mut st, &signed.device, request);
            (key, signed.device)
        };

        let number = |name| request.query(name)?.parse::<i64>().ok();
        let since = number("since").unwrap_or(0).max(0);
        match (method.as_str(), path.as_str()) {
            ("GET", "/v1/changes") => {
                let limit = number("limit").filter(|n| *n != 0).unwrap_or(PAGE as i64);
                let db = self.connections.get()?;
                sealed(
                    &key,
                    &changes::read(&db, since, limit.clamp(1, 500) as usize)?,
                )
            }
            ("GET", "/v1/pending") => {
                sealed(&key, &changes::pending(&*self.connections.get()?, since)?)
            }
            ("GET", "/v1/rows") => {
                let refs = request.query("refs").unwrap_or_else(|| "[]".into());
                let Ok(refs) = serde_json::from_str::<Vec<Value>>(&refs) else {
                    return Ok(refused(400, "bad refs"));
                };
                let refs: Vec<Reference> = refs
                    .into_iter()
                    .take(100)
                    .filter_map(|r| serde_json::from_value(r).ok())
                    .collect();
                sealed(&key, &changes::read_rows(&*self.connections.get()?, &refs)?)
            }
            ("POST", "/v1/poke") => {
                self.pull_from(&mut self.lock(), &device, true);
                sealed(&key, &json!({ "ok": true }))
            }
            ("GET", path) if path.starts_with("/v1/files/") => {
                let mut parts = path["/v1/files/".len()..].split('/');
                match (parts.next(), parts.next(), parts.next()) {
                    (Some(folder @ ("originals" | "thumbnails")), Some(name), None)
                        if !name.is_empty() =>
                    {
                        Ok(self.send_file(&key, device, folder, name))
                    }
                    _ => Ok(refused(404, "not found")),
                }
            }
            _ => Ok(refused(404, "not found")),
        }
    }

    fn send_file(self: &Arc<Self>, key: &Key, to: String, folder: &str, name: &str) -> Response {
        if !is_file_name(name) {
            return refused(400, "bad name");
        }
        let Ok(file) = File::open(self.library.join(folder).join(name)) else {
            return refused(404, "missing");
        };
        let ((iv, iv_text), key) = (crypto::new_iv(), *key);
        let sending = FileGoing::new(self, to);
        Response::new(200)
            .with("content-type", "application/octet-stream")
            .with("x-muse-iv", iv_text)
            .holding(Content::Stream(Box::new(move |to| {
                let _until_sent = sending;
                Ok(crypto::seal_stream(&key, &iv, file, to)?)
            })))
    }

    /// A paired computer said where it can be reached, which it does with every request. Bonjour
    /// usually has by then, but doesn't get through on every network.
    fn heard_from(self: &Arc<Self>, st: &mut State, device: &str, request: &Request) {
        let port = request.header("x-muse-port").and_then(|p| p.parse().ok());
        let (Some(port @ 1..), Some(tag)) = (port, st.tag()) else {
            return;
        };
        let known = st.found.get(device);
        if known.is_some_and(|k| (k.host, k.port, k.tag.as_str()) == (request.from, port, tag)) {
            return;
        }
        let said = request.header("x-muse-name").unwrap_or_default();
        let said = percent_decode_str(said).decode_utf8().unwrap_or_default();
        let name = match (said.as_ref(), st.config.peers.get(device)) {
            ("", Some(before)) => before.name.clone(),
            ("", None) => "Mac".into(),
            (said, _) => said.to_owned(),
        };
        let peer = Peer {
            device_id: device.into(),
            name: known.map_or_else(|| name.clone(), |k| k.name.clone()),
            tag: tag.into(),
            host: request.from,
            port,
        };
        st.found.insert(device.into(), peer);
        if !st.config.peers.contains_key(device) {
            st.remember(device, &name);
            self.save(st);
        }
        self.tell(st);
    }
}

/// A file on its way to another computer, until this is dropped.
struct FileGoing(Arc<Inner>, String, u64);

impl FileGoing {
    fn new(inner: &Arc<Inner>, to: String) -> Self {
        let mut st = inner.lock();
        let epoch = st.epoch;
        let sending = st.sending.entry(to.clone()).or_default();
        inner.cancel(&mut sending.ends);
        sending.files += 1;
        if sending.files == 1 {
            inner.tell(&mut st);
        }
        Self(inner.clone(), to, epoch)
    }
}

impl Drop for FileGoing {
    fn drop(&mut self) {
        let Self(inner, to, epoch) = self;
        let Ok(mut st) = inner.still(*epoch) else {
            return;
        };
        let Some(sending) = st.sending.get_mut(to) else {
            return;
        };
        sending.files = sending.files.saturating_sub(1);
        if sending.files > 0 {
            return;
        }
        let to = to.clone();
        sending.ends = Some(inner.later(STILL_SENDING, move |inner, timer| {
            let mut st = inner.lock();
            if st.sending.get(&to).is_some_and(|s| s.ends == Some(timer)) {
                st.sending.remove(&to);
                inner.tell(&mut st);
            }
        }));
    }
}

// MARK: - Asking to pair

/// What the other says when first asked.
#[derive(serde::Deserialize)]
struct Started {
    session: String,
    #[serde(rename = "pub")]
    public: String,
    device: String,
    #[serde(default)]
    name: String,
}

#[derive(serde::Deserialize, Serialize)]
struct SealedGrant {
    iv: String,
    payload: String,
}

impl SyncEngine {
    /// Asks a computer nearby. It returns once there's a code to compare, or it failed, and the
    /// state says which.
    pub fn pair(&self, device: &str) {
        let inner = &self.0;
        let attempt = crypto::hex(&crypto::random::<16>());
        let (peer, name) = {
            let mut st = inner.lock();
            let Some(peer) = st.found.get(device).cloned() else {
                return;
            };
            if st.outgoing.is_some() {
                return;
            }
            st.outgoing = Some(Outgoing {
                name: peer.name.clone(),
                peer: peer.clone(),
                phase: Asking::Connecting,
                code: None,
                error: None,
                attempt: attempt.clone(),
                session: None,
                wrap: None,
            });
            inner.tell(&mut st);
            (peer, inner.name(&st))
        };
        let ask = || -> Result<()> {
            let keys = PairKeys::generate();
            let started: Started = inner.post(
                &peer,
                "start",
                &json!({
                    "device": inner.device,
                    "name": name,
                    "commit": crypto::commitment(&keys.public),
                }),
                PAIR_ANSWER_WITHIN,
            )?;
            ensure!(
                started.device == peer.device_id,
                "A different {OTHER} answered."
            );
            let session = json!({ "session": started.session });
            {
                let mut st = inner.lock();
                let Some(out) = st.asking(&attempt) else {
                    // Cancelled before there was anything to cancel over there.
                    drop(st);
                    let _: Result<Value> =
                        inner.post(&peer, "cancel", &session, PAIR_ANSWER_WITHIN);
                    return Ok(());
                };
                out.session = Some(started.session.clone());
                if !started.name.is_empty() {
                    out.name = started.name;
                }
            }
            let public = base64::encode(&keys.public);
            let reveal = json!({ "session": started.session, "pub": public });
            let _: Value = inner.post(&peer, "reveal", &reveal, PAIR_ANSWER_WITHIN)?;
            let theirs: Key = base64::decode(&started.public)
                .try_into()
                .map_err(|_| anyhow!("bad public key"))?;
            let agreed = keys.agree(&keys.public, &theirs)?;
            if let Some(out) = inner.lock().asking(&attempt) {
                out.code = Some(agreed.code);
                out.wrap = Some(agreed.wrap);
                out.phase = Asking::Confirm;
            }
            Ok(())
        };
        inner.asked(&attempt, ask());
    }

    /// The person here says the codes match. It returns once the other computer has answered.
    pub fn confirm_pair(&self) {
        let inner = &self.0;
        let (peer, attempt, session, wrap) = {
            let mut st = inner.lock();
            let Some(Outgoing {
                peer,
                phase: phase @ Asking::Confirm,
                attempt,
                session: Some(session),
                wrap: Some(wrap),
                ..
            }) = &mut st.outgoing
            else {
                return;
            };
            *phase = Asking::Waiting;
            let asked = (peer.clone(), attempt.clone(), session.clone(), *wrap);
            inner.tell(&mut st);
            asked
        };
        let finish = || -> Result<()> {
            let session = json!({ "session": session });
            let reply: SealedGrant = inner.post(&peer, "finish", &session, ALLOW_WITHIN)?;
            let payload = base64::decode(&reply.payload);
            let grant: Grant = serde_json::from_slice(&crypto::open(&wrap, &reply.iv, payload)?)?;
            ensure!(
                grant.device == peer.device_id,
                "A different {OTHER} answered."
            );
            // Even if it was cancelled just now, as the other has it down as paired.
            let mut st = inner.lock();
            inner.join(&mut st, &grant, &peer);
            if let Some(out) = st.asking(&attempt) {
                out.phase = Asking::Done;
            }
            log::info!("paired with {}", grant.name);
            let attempt = attempt.clone();
            inner.later(SHOW_PAIRED, move |inner, _| {
                let mut st = inner.lock();
                if st.asking(&attempt).is_some() {
                    st.outgoing = None;
                    inner.tell(&mut st);
                }
            });
            Ok(())
        };
        inner.asked(&attempt, finish());
    }

    /// Stops asking, or puts away how that ended.
    pub fn cancel_pair(&self) {
        let inner = &self.0;
        let mut st = inner.lock();
        let Some(out) = st.outgoing.take() else {
            return;
        };
        inner.tell(&mut st);
        drop(st);
        if let Some(session) = out.session
            && !matches!(out.phase, Asking::Done | Asking::Failed)
        {
            let inner = inner.clone();
            thread::spawn(move || {
                let session = json!({ "session": session });
                let _: Result<Value> =
                    inner.post(&out.peer, "cancel", &session, PAIR_ANSWER_WITHIN);
            });
        }
    }

    /// The person here answers a computer that's asking.
    pub fn respond_to_pair(&self, session: &str, allow: bool) {
        let inner = &self.0;
        let mut st = inner.lock();
        let Some(inc) = &mut st.incoming else { return };
        if inc.session != session || inc.agreed.is_none() || inc.allowed {
            return;
        }
        if allow {
            inc.allowed = true;
            if st.joined.is_none() {
                let id = uuid::Uuid::new_v4().to_string();
                inner.enter(&mut st, id, crypto::random::<32>().to_vec());
                inner.save(&st);
                inner.advertise(&mut st);
            }
            inner.answered.notify_all();
        } else {
            inner.end_incoming(&mut st);
        }
        inner.tell(&mut st);
    }
}

impl State {
    /// If it's still that attempt.
    fn asking(&mut self, attempt: &str) -> Option<&mut Outgoing> {
        self.outgoing.as_mut().filter(|out| out.attempt == attempt)
    }
}

impl Inner {
    /// Shows how it went, unless it was given up meanwhile.
    fn asked(self: &Arc<Self>, attempt: &str, result: Result<()>) {
        let mut st = self.lock();
        if let Err(e) = result
            && let Some(out) = st.asking(attempt)
        {
            out.phase = Asking::Failed;
            out.error = Some(e.to_string());
        }
        self.tell(&mut st);
    }

    /// Before there's a key to sign or seal with.
    fn post<T: DeserializeOwned>(
        &self,
        peer: &Peer,
        step: &str,
        body: &Value,
        limit: Duration,
    ) -> Result<T> {
        let name = &peer.name;
        let sent = self
            .web
            .post(address(peer, &format!("/v1/pair/{step}")))
            .config()
            .timeout_global(Some(limit))
            .build()
            .send_json(body);
        let mut response = sent.map_err(|e| match e {
            ureq::Error::Timeout(_) => {
                anyhow!("Couldn't reach {name}. It took too long to answer.")
            }
            _ => anyhow!("Couldn't reach {name}."),
        })?;
        let answer: Value = response.body_mut().read_json().unwrap_or_default();
        if !response.status().is_success() {
            match answer["error"].as_str() {
                Some(why) => bail!("{why}"),
                None => bail!("{name} answered {}", response.status().as_u16()),
            }
        }
        T::deserialize(answer).with_context(|| format!("{name} gave an answer Muse can't read."))
    }

    fn enter(&self, st: &mut State, id: String, key: Vec<u8>) {
        let sealed_key = self.options.sealer.seal(&key);
        st.config.group = Some(Group { id, sealed_key });
        st.joined = Some(Joined::new(key));
    }

    /// Into the group of the one that allowed it.
    fn join(self: &Arc<Self>, st: &mut State, grant: &Grant, peer: &Peer) {
        self.enter(st, grant.group_id.clone(), base64::decode(&grant.group_key));
        st.remember(&grant.device, &grant.name);
        for Member { device_id, name } in &grant.members {
            if *device_id != self.device && !st.config.peers.contains_key(device_id) {
                st.remember(device_id, name);
            }
        }
        self.save(st);
        self.advertise(st);
        let now = Peer {
            name: grant.name.clone(),
            tag: st.tag().unwrap_or_default().into(),
            ..peer.clone()
        };
        st.found.insert(peer.device_id.clone(), now);
        for peer in st.group() {
            self.pull_from(st, &peer.device_id, false);
        }
    }

    // MARK: - Being asked to pair

    fn end_incoming(&self, st: &mut State) {
        if let Some(inc) = st.incoming.take() {
            self.timers.cancel(inc.ends);
            self.answered.notify_all();
        }
    }

    fn answer_pairing(self: &Arc<Self>, step: &str, request: &mut Request) -> Result<Response> {
        let body: Option<Value> = request
            .body(16 * 1024)
            .ok()
            .and_then(|body| serde_json::from_slice(&body).ok());
        let Some(body) = body.filter(Value::is_object) else {
            return Ok(refused(400, "bad request"));
        };
        let text = |name: &str| body[name].as_str().unwrap_or_default();
        let mut st = self.lock();
        if step == "start" {
            return Ok(self.start_pairing(&mut st, text("device"), &body["name"], text("commit")));
        }
        let session = text("session");
        let Some(inc) = st.incoming.as_mut().filter(|inc| inc.session == session) else {
            return Ok(refused(404, "That pairing request has ended."));
        };
        match step {
            "reveal" => {
                if inc.agreed.is_some() {
                    return Ok(refused(409, "out of order"));
                }
                // It said beforehand which key this would be, so can't have picked one to go with
                // this computer's.
                let agreed = Key::try_from(base64::decode(text("pub")))
                    .ok()
                    .filter(|key| crypto::commitment(key) == inc.commitment)
                    .and_then(|key| inc.keys.agree(&key, &inc.keys.public).ok());
                let answer = if agreed.is_some() {
                    log::info!("{} is asking to pair", inc.name);
                    inc.agreed = agreed;
                    Response::json(200, &json!({ "ok": true }))
                } else {
                    self.end_incoming(&mut st);
                    refused(400, "bad key")
                };
                self.tell(&mut st);
                Ok(answer)
            }
            "finish" => {
                if inc.agreed.is_none() {
                    return Ok(refused(409, "out of order"));
                }
                let session = session.to_owned();
                let undecided = |st: &mut State| {
                    let inc = st.incoming.as_ref();
                    inc.is_some_and(|inc| inc.session == session && !inc.allowed)
                };
                let waited = self.answered.wait_while(st, undecided);
                st = waited.unwrap_or_else(PoisonError::into_inner);
                self.finish_pairing(&mut st, &session)
            }
            "cancel" => {
                self.end_incoming(&mut st);
                self.tell(&mut st);
                Ok(Response::json(200, &json!({ "ok": true })))
            }
            _ => Ok(refused(404, "not found")),
        }
    }

    fn start_pairing(
        self: &Arc<Self>,
        st: &mut State,
        device: &str,
        name: &Value,
        commitment: &str,
    ) -> Response {
        if !st.config.enabled {
            return refused(403, &format!("Sync is off on that {OTHER}."));
        }
        if st.incoming.is_some() || st.outgoing.is_some() {
            let busy =
                &format!("That {OTHER} is busy pairing with another. Try again in a minute.");
            return refused(409, busy);
        }
        if !crypto::is_hex(device, 32) || !crypto::is_hex(commitment, 64) {
            return refused(400, "bad request");
        }
        let keys = PairKeys::generate();
        let session = crypto::hex(&crypto::random::<16>());
        let answer = json!({
            "session": session,
            "pub": base64::encode(&keys.public),
            "device": self.device,
            "name": self.name(st),
        });
        let ends = self.later(PAIR_WITHIN, |inner, timer| {
            let mut st = inner.lock();
            if st.incoming.as_ref().is_some_and(|inc| inc.ends == timer) {
                inner.end_incoming(&mut st);
                inner.tell(&mut st);
            }
        });
        st.incoming = Some(Incoming {
            session,
            device: device.into(),
            name: short(name.as_str().unwrap_or("A Mac")),
            commitment: commitment.into(),
            keys,
            agreed: None,
            allowed: false,
            ends,
        });
        Response::json(200, &answer)
    }

    /// Gives the group's key, if that was allowed.
    fn finish_pairing(self: &Arc<Self>, st: &mut State, session: &str) -> Result<Response> {
        let name = self.name(st);
        let allowed = st
            .incoming
            .as_ref()
            .filter(|inc| inc.session == session && inc.allowed);
        let (Some(inc), Some(joined), Some(group)) = (allowed, &st.joined, &st.config.group) else {
            return Ok(refused(403, &format!("{name} didn't allow it.")));
        };
        let known = st.config.peers.iter();
        let grant = Grant {
            group_id: group.id.clone(),
            group_key: base64::encode(&joined.key),
            device: self.device.clone(),
            name,
            members: known
                .map(|(id, known)| Member {
                    device_id: id.clone(),
                    name: known.name.clone(),
                })
                .collect(),
        };
        let wrap = &inc.agreed.as_ref().context("only shown after")?.wrap;
        let (iv, sealed) = crypto::seal(wrap, &serde_json::to_vec(&grant)?);
        let payload = base64::encode(&sealed);
        let (device, asker) = (inc.device.clone(), inc.name.clone());
        st.remember(&device, &asker);
        self.save(st);
        log::info!("paired with {asker}");
        self.end_incoming(st);
        self.tell(st);
        Ok(Response::json(200, &SealedGrant { iv, payload }))
    }
}
