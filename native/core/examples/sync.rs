//! One sync engine, told what to do and saying what happens in lines of JSON. `parity/sync.mjs` puts
//! it where 1.6.0's would be.
//!   sync <user data> <computer's name>
//! With MUSE_BONJOUR set, it looks for others by itself, though only on this computer.

use std::io::{BufRead, stdin};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use anyhow::{Context, Result};
use muse_core::base64;
use muse_core::sync::discovery::{Bonjour, Discovery, Peer, Seen, Sighting};
use muse_core::sync::engine::{Notice, Options, SyncEngine};
use muse_core::sync::protocol::Advertisement;
use muse_core::sync::sealer::Sealer;
use serde::Deserialize;
use serde_json::{Value, json};

/// Whole lines, whichever thread they're from.
fn say(what: &Value) {
    println!("{what}");
}

struct Log;

impl log::Log for Log {
    fn enabled(&self, about: &log::Metadata) -> bool {
        about.target().starts_with("muse_core::sync")
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            say(&json!({ "log": format!("[sync] {}", record.args()) }));
        }
    }

    fn flush(&self) {}
}

struct TestSealer;

impl Sealer for TestSealer {
    fn seal(&self, secret: &[u8]) -> String {
        format!("test:{}", base64::encode(secret))
    }

    fn open(&self, sealed: &str) -> Result<Vec<u8>> {
        Ok(base64::decode(
            sealed.strip_prefix("test:").context("not ours")?,
        ))
    }
}

/// The stand-in for Bonjour, which is on the other side of the pipe.
struct Elsewhere(u64);

impl Discovery for Elsewhere {
    fn advertise(&mut self, port: u16, about: &Advertisement) -> Result<()> {
        say(&json!({ "advertise": self.0, "port": port, "about": about }));
        Ok(())
    }
}

impl Drop for Elsewhere {
    fn drop(&mut self) {
        say(&json!({ "leave": self.0 }));
    }
}

fn main() -> Result<()> {
    static LOG: Log = Log;
    log::set_logger(&LOG).expect("it's the only one");
    log::set_max_level(log::LevelFilter::Info);
    let mut args = std::env::args().skip(1);
    let (user_data, name) = (args.next().context("where?")?, args.next().context("who?")?);
    // Whoever is looking now.
    let looking: Arc<Mutex<(u64, Option<Seen>)>> = Arc::default();
    let last = AtomicU64::new(0);
    let here = [127, 0, 0, 1].into();
    let by_itself = std::env::var_os("MUSE_BONJOUR").is_some();
    let engine = Arc::new(SyncEngine::open(Options {
        user_data: user_data.into(),
        sealer: Box::new(TestSealer),
        name,
        discover: {
            let looking = looking.clone();
            Box::new(move |seen| {
                if by_itself {
                    return Ok(Box::new(Bonjour::start(seen, Some(here))?));
                }
                let id = last.fetch_add(1, SeqCst) + 1;
                *looking.lock().unwrap_or_else(PoisonError::into_inner) = (id, Some(seen));
                say(&json!({ "look": id }));
                Ok(Box::new(Elsewhere(id)))
            })
        },
        // Bonjour gives the address on the network.
        host: (!by_itself).then_some(here),
        notice: Box::new(|notice| {
            say(&match notice {
                Notice::State(state) => json!({ "state": state }),
                Notice::LibraryChanged => json!({ "libraryChanged": true }),
                Notice::Synced(summary) => json!({ "synced": summary }),
            });
        }),
    })?);
    for line in stdin().lock().lines() {
        let line: Value = serde_json::from_str(&line?)?;
        let (id, with) = (line["id"].clone(), line["with"].clone());
        let what = line["do"].as_str().unwrap_or_default().to_owned();
        if what == "seen" {
            let (now, seen) = looking
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if let Some(seen) = seen.filter(|_| line["by"] == now) {
                seen(match with.as_str() {
                    Some(gone) => Sighting::Gone(gone.into()),
                    None => Sighting::Here(Peer::deserialize(with)?),
                });
            }
            continue;
        }
        let doing = engine.clone();
        let text = with.as_str().unwrap_or_default().to_owned();
        let done = move || {
            match what.as_str() {
                "start" => doing.start(),
                "setEnabled" => doing.set_enabled(with == true),
                "setName" => doing.set_name(&text),
                "syncNow" => doing.sync_now(),
                "nudge" => doing.woke(),
                "leave" => doing.leave(),
                "stop" => doing.stop(),
                "pair" => doing.pair(&text),
                "confirmPair" => doing.confirm_pair(),
                "cancelPair" => doing.cancel_pair(),
                "respondToPair" => {
                    doing.respond_to_pair(with[0].as_str().unwrap_or_default(), with[1] == true)
                }
                "addPeer" => doing.add_peer(Peer::deserialize(&with).expect("a peer")),
                _ => panic!("no such thing: {what}"),
            }
            say(&json!({ "id": id, "port": doing.port(), "state": doing.state() }));
        };
        // These wait for the other computer, and more is asked meanwhile.
        if matches!(line["do"].as_str(), Some("pair" | "confirmPair")) {
            thread::spawn(done);
        } else {
            done();
        }
    }
    Ok(())
}
