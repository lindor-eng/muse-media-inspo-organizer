//! Finding other Muses on the network.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use mdns_sd::{IfKind, ResolvedService, ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::Deserialize;

use super::protocol::{Advertisement, VERSION};
use super::timers::{Timer, Timers};

const SERVICE: &str = "_muse-sync._tcp.local.";

/// Announcements are said again after this long, then three times as long and so on up to an hour,
/// as 1.6.0's are: Wi-Fi loses them easily. The first repeat also has to be more than a second
/// after, as what hasn't changed isn't sent again sooner, and 1.6.0 takes no notice of only the
/// part that has.
const REPEAT_AFTER: Duration = Duration::from_millis(1500);

/// Another Muse with sync on.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    pub device_id: String,
    pub name: String,
    /// Of its group.
    pub tag: String,
    pub host: IpAddr,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Sighting {
    Here(Peer),
    /// By device id.
    Gone(String),
}

/// Told from another thread, and never while in a call to the [`Discovery`].
pub type Seen = Arc<dyn Fn(Sighting) + Send + Sync>;

/// Looks until it's dropped, which also takes back what it advertised.
pub trait Discovery: Send {
    /// Says this Muse is here, or what's new about it.
    fn advertise(&mut self, port: u16, about: &Advertisement) -> Result<()>;
    /// Asks again who's there.
    fn refresh(&self) {}
}

/// Starts looking.
pub type Discover = Box<dyn Fn(Seen) -> Result<Box<dyn Discovery>> + Send + Sync>;

pub struct Bonjour {
    daemon: ServiceDaemon,
    looking: Arc<Looking>,
    /// What's advertised, and when it's next said again.
    advertised: Arc<Advertised>,
    timers: Arc<Timers>,
}

struct Looking {
    seen: Seen,
    own_id: Mutex<String>,
    /// By service name. Only what's new is passed on: asking again brings the same answers.
    known: Mutex<HashMap<String, Peer>>,
    ended: AtomicBool,
}

impl Bonjour {
    /// On every network this computer is on, or only that of `address`.
    pub fn start(seen: Seen, address: Option<IpAddr>) -> Result<Self> {
        let daemon = ServiceDaemon::new()?;
        if let Some(address) = address {
            daemon.disable_interface(IfKind::All)?;
            daemon.enable_interface(address)?;
        } else {
            // 1.6.0 only looks over IPv4.
            daemon.disable_interface(vec![IfKind::IPv6, IfKind::LoopbackV4])?;
        }
        let looking = Arc::new(Looking {
            seen,
            own_id: Mutex::default(),
            known: Mutex::default(),
            ended: AtomicBool::new(false),
        });
        Ok(Self {
            daemon,
            looking,
            advertised: Arc::default(),
            timers: Arc::default(),
        })
    }

    fn repeat_after(&self, wait: Duration) -> Timer {
        let (daemon, timers) = (self.daemon.clone(), Arc::downgrade(&self.timers));
        repeat_after(&self.timers, timers, daemon, self.advertised.clone(), wait)
    }

    /// Browsing again asks again. The thread from before ends, as its channel does.
    fn browse(&self) -> Result<()> {
        let events = self.daemon.browse(SERVICE)?;
        let looking = self.looking.clone();
        thread::spawn(move || {
            for event in events.iter() {
                if looking.ended.load(SeqCst) {
                    return;
                }
                looking.take(event);
            }
        });
        Ok(())
    }
}

impl Looking {
    fn take(&self, event: ServiceEvent) {
        let known = || self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let sighting = match event {
            ServiceEvent::ServiceResolved(service) => {
                let Some(peer) = read(&service) else { return };
                let own = self.own_id.lock().unwrap_or_else(PoisonError::into_inner);
                if peer.device_id == *own {
                    return;
                }
                let before = known().insert(service.fullname, peer.clone());
                if before.as_ref() == Some(&peer) {
                    return;
                }
                Sighting::Here(peer)
            }
            ServiceEvent::ServiceRemoved(_, name) => {
                let Some(peer) = known().remove(&name) else {
                    return;
                };
                Sighting::Gone(peer.device_id)
            }
            _ => return,
        };
        (self.seen)(sighting);
    }
}

fn read(service: &ResolvedService) -> Option<Peer> {
    let about = |key| service.get_property_val_str(key).unwrap_or_default();
    let id = about("id");
    if id.is_empty() || about("v") != VERSION.to_string() {
        return None;
    }
    let mut addresses: Vec<Ipv4Addr> = service.get_addresses_v4().into_iter().collect();
    // One a router didn't give is a last resort.
    addresses.sort_by_key(|a| (a.is_link_local(), *a));
    let name = about("name");
    Some(Peer {
        device_id: id.into(),
        name: if name.is_empty() { "Mac" } else { name }.into(),
        tag: about("tag").into(),
        host: (*addresses.first()?).into(),
        port: service.get_port(),
    })
}

impl Discovery for Bonjour {
    fn advertise(&mut self, port: u16, about: &Advertisement) -> Result<()> {
        // Only has to be unlike any other on the network: people see the name in what goes with it.
        let short = &about.id[..about.id.len().min(8)];
        let about_it = [
            ("id", about.id.as_str()),
            ("name", &about.name),
            ("tag", &about.tag),
            ("v", &about.v),
        ];
        let mut service = ServiceInfo::new(
            SERVICE,
            &format!("Muse {short}"),
            // Its own, as the system answers for the computer's.
            &format!("muse-{short}.local."),
            "",
            port,
            &about_it[..],
        )?
        .enable_addr_auto();
        // Nobody else has these names.
        service.set_requires_probe(false);
        *self
            .looking
            .own_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = about.id.clone();
        let mut advertised = lock(&self.advertised);
        self.daemon.register(service.clone())?;
        let before = advertised.replace((service, self.repeat_after(REPEAT_AFTER)));
        drop(advertised);
        match before {
            Some((_, timer)) => self.timers.cancel(timer),
            None => self.browse()?,
        }
        Ok(())
    }

    fn refresh(&self) {
        if let Err(e) = self.browse() {
            log::warn!("couldn't look for other computers again: {e}");
        }
    }
}

impl Drop for Bonjour {
    fn drop(&mut self) {
        self.looking.ended.store(true, SeqCst);
        // Others would think it's still here if it left without saying so.
        let until = Instant::now() + Duration::from_millis(500);
        if let Some((service, _)) = lock(&self.advertised).take()
            && let Ok(said) = self.daemon.unregister(service.get_fullname())
        {
            let _ = said.recv_deadline(until);
        }
        if let Ok(ended) = self.daemon.shutdown() {
            let _ = ended.recv_deadline(until);
        }
    }
}

type Advertised = Mutex<Option<(ServiceInfo, Timer)>>;

fn lock(advertised: &Advertised) -> MutexGuard<'_, Option<(ServiceInfo, Timer)>> {
    advertised.lock().unwrap_or_else(PoisonError::into_inner)
}

fn repeat_after(
    timers: &Timers,
    later: Weak<Timers>,
    daemon: ServiceDaemon,
    advertised: Arc<Advertised>,
    wait: Duration,
) -> Timer {
    timers.after(wait, move |timer| {
        let Some(timers) = later.upgrade() else {
            return;
        };
        let mut now = lock(&advertised);
        let Some((service, next)) = now.as_mut().filter(|(_, next)| *next == timer) else {
            return;
        };
        if let Err(e) = daemon.register(service.clone()) {
            log::warn!("advertising failed: {e}");
        }
        let wait = wait * 3;
        if wait < Duration::from_secs(60 * 60) {
            *next = repeat_after(&timers, later, daemon, advertised.clone(), wait);
        }
    })
}

/// This computer's addresses, which change with the network it's on.
pub fn network() -> Vec<Ipv4Addr> {
    let mut addresses: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.ip() {
            IpAddr::V4(address) => Some(address),
            IpAddr::V6(_) => None,
        })
        .collect();
    addresses.sort();
    addresses
}
