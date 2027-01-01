//! The Ollama that comes with Muse: starting it, and saying what's wrong when it won't.

use std::collections::VecDeque;
use std::fmt;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::fetch::{Source, fetch};
use super::ollama::{Ollama, Pull};

pub(super) const PROGRAM: &str = if cfg!(windows) {
    "ollama.exe"
} else {
    "ollama"
};
/// The first start of something this large also waits for macOS to check it.
const LIMIT: Duration = Duration::from_secs(60);
/// How much of what it last said is kept, to explain why it stopped.
const TAIL: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reason {
    Missing,
    NotExecutable,
    DidNotStart,
    TooSlow,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub reason: Reason,
    /// For whoever is asked to help: a path, an exit code, the last thing it said.
    pub detail: Option<String>,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Missing if cfg!(windows) => "The local AI engine is missing. Muse downloads it the first time it's needed.",
            Self::NotExecutable if cfg!(windows) => "Windows wouldn't let the local AI engine run. Check that your antivirus isn't holding it back, then use Try again.",
            Self::DidNotStart if cfg!(windows) => "The local AI engine failed to start. Restarting the PC usually fixes this.",
            Self::Missing => "The local AI engine is missing from this copy of Muse. Reinstall using the .pkg installer to restore it.",
            Self::NotExecutable => "macOS wouldn't let the local AI engine run. Muse just tried to repair it — use Try again. If it keeps failing, reinstall using the .pkg installer.",
            Self::DidNotStart => "The local AI engine failed to start. Reinstalling with the .pkg installer usually fixes this.",
            Self::TooSlow => "The local AI engine is taking longer than expected to start. Give it a moment and try again.",
            Self::Unknown => "The local AI engine couldn't be started.",
        })
    }
}

pub struct Engine {
    ollama: Ollama,
    /// Holds the program, and the others it needs beside it.
    dir: PathBuf,
    models: PathBuf,
    /// Whether what's in `dir` is Muse's own to repair.
    ours: bool,
    /// What belongs in `dir`, if it's fetched rather than being part of Muse.
    source: Option<Source>,
    fetching: Mutex<()>,
    limit: Duration,
    state: Mutex<State>,
    started: Condvar,
}

#[derive(Default)]
struct State {
    child: Option<Child>,
    starting: bool,
    /// Counts starts, so whoever waited for one knows it's over.
    starts: u64,
    last: Option<Result<(), Failure>>,
    /// Muse is quitting, so nothing may be started any more.
    stopped: bool,
}

impl Engine {
    pub fn new(ollama: Ollama, dir: PathBuf, models: PathBuf, ours: bool) -> Self {
        Self {
            ollama,
            dir,
            models,
            ours,
            source: None,
            fetching: Mutex::default(),
            limit: LIMIT,
            state: Mutex::default(),
            started: Condvar::new(),
        }
    }

    /// One whose program comes from `source` when it's asked for.
    pub fn fetched(mut self, source: Source) -> Self {
        self.source = Some(source);
        self
    }

    /// How much there is to fetch before it can start, if it's that kind and hasn't been.
    pub fn to_fetch(&self) -> Option<u64> {
        let source = self.source.as_ref()?;
        (!source.is_in(&self.dir)).then_some(source.size)
    }

    /// Gets what [`Engine::to_fetch`] is about, if anything.
    pub fn fetch(&self, say: &mut dyn FnMut(Pull)) -> anyhow::Result<()> {
        let _one_at_a_time = self.fetching.lock().unwrap_or_else(PoisonError::into_inner);
        match &self.source {
            Some(source) => fetch(source, &self.dir, say),
            None => Ok(()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Uses the Ollama that's running, or starts Muse's own. Asked for while it's starting, waits
    /// for that rather than taking it for stuck. Asking again after a failure tries again.
    pub fn ensure(&self) -> Result<(), Failure> {
        let mut state = self.state();
        if state.starting {
            let start = state.starts;
            while state.starting && state.starts == start {
                state = self
                    .started
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            return state.last.clone().unwrap_or(Ok(()));
        }
        state.starting = true;
        drop(state);

        let result = self.start();
        let mut state = self.state();
        state.starting = false;
        state.starts += 1;
        state.last = Some(result.clone());
        self.started.notify_all();
        result
    }

    fn start(&self) -> Result<(), Failure> {
        let failed = |reason, detail: String| Failure {
            reason,
            detail: Some(detail).filter(|d| !d.is_empty()),
        };
        if self.ollama.is_running() {
            return Ok(());
        }
        // Started, but not answering: stuck, or on its way out.
        if let Some(child) = self.state().child.take() {
            log::info!("Ollama isn't answering, so it's being restarted");
            end(child);
        }

        let program = self.dir.join(PROGRAM);
        if !program.exists() || self.to_fetch().is_some() {
            return Err(failed(Reason::Missing, program.display().to_string()));
        }
        if self.ours {
            self.repair();
        }
        std::fs::create_dir_all(&self.models)
            .map_err(|e| failed(Reason::Unknown, format!("models folder: {e}")))?;

        let mut command = Command::new(&program);
        command
            .arg("serve")
            .env("OLLAMA_HOST", self.ollama.host())
            .env("OLLAMA_MODELS", &self.models)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        crate::video::without_a_window(&mut command);
        let said = Arc::new(Mutex::new(VecDeque::new()));
        {
            let mut state = self.state();
            if state.stopped {
                return Err(failed(Reason::Unknown, "Muse is quitting".into()));
            }
            let mut child = command.spawn().map_err(|e| {
                let reason = match e.kind() {
                    std::io::ErrorKind::PermissionDenied => Reason::NotExecutable,
                    _ => Reason::DidNotStart,
                };
                failed(reason, format!("{}: {e}", program.display()))
            })?;
            #[cfg(windows)]
            if let Err(e) = tie(&child) {
                log::warn!("Ollama may be left running if Muse is stopped: {e}");
            }
            if let Some(stderr) = child.stderr.take() {
                let said = said.clone();
                thread::spawn(move || listen(stderr, &said));
            }
            state.child = Some(child);
        }
        let tail = || {
            let said = said.lock().unwrap_or_else(PoisonError::into_inner);
            let said: Vec<u8> = said.iter().copied().collect();
            String::from_utf8_lossy(&said).trim().to_owned()
        };

        let began = Instant::now();
        while began.elapsed() < self.limit {
            if self.ollama.is_running() {
                return Ok(());
            }
            let ended = match &mut self.state().child {
                Some(child) => child.try_wait().ok().flatten(),
                None => return Err(failed(Reason::Unknown, "Muse is quitting".into())),
            };
            if let Some(status) = ended {
                self.state().child = None;
                // The last of what it said may still be on its way.
                thread::sleep(Duration::from_millis(50));
                let code = status.code().unwrap_or(-1);
                let detail = match tail() {
                    said if said.is_empty() => format!("exited with code {code}"),
                    said => format!("exited with code {code}: {said}"),
                };
                return Err(failed(Reason::DidNotStart, detail));
            }
            thread::sleep(Duration::from_millis(300));
        }
        Err(failed(Reason::TooSlow, tail()))
    }

    /// Some programs that unpack apps lose the permission to run what's in them.
    fn repair(&self) {
        #[cfg(unix)]
        for name in ["ollama", "llama-server", "llama-quantize"] {
            let program = self.dir.join(name);
            // If it can't be, starting it says what's really wrong.
            if program.exists() {
                crate::video::make_runnable(&program);
            }
        }
    }

    /// Stops the one Muse started, for good. One that was running already is left alone.
    pub fn stop(&self) {
        let mut state = self.state();
        state.stopped = true;
        if let Some(child) = state.child.take() {
            end(child);
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Windows ends everything Ollama started along with Muse, however Muse ends.
#[cfg(windows)]
fn tie(child: &Child) -> windows::core::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    /// Never closed by us: that's what ends them.
    static JOB: OnceLock<isize> = OnceLock::new();
    // SAFETY: a description of ours, and a program that's still held.
    unsafe {
        let job = match JOB.get() {
            Some(job) => HANDLE(*job as *mut _),
            None => {
                let job = CreateJobObjectW(None, None)?;
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                )?;
                HANDLE(*JOB.get_or_init(|| job.0 as isize) as *mut _)
            }
        };
        AssignProcessToJobObject(job, HANDLE(child.as_raw_handle()))
    }
}

/// Ends it and everything it started, which Windows doesn't do by itself.
#[cfg(windows)]
fn end_all(child: &mut Child) {
    let mut command = Command::new("taskkill");
    command.args(["/T", "/F", "/PID", &child.id().to_string()]);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    crate::video::without_a_window(&mut command);
    if !command.status().is_ok_and(|status| status.success()) {
        let _ = child.kill();
    }
}

/// Asks it to stop, so it can stop the programs it started in turn.
fn end(mut child: Child) {
    #[cfg(unix)]
    {
        // Still ours until it's waited for, so the number can't be another program's by now.
        // SAFETY: only sends a signal.
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    }
    #[cfg(windows)]
    end_all(&mut child);
    thread::spawn(move || child.wait());
}

fn listen(mut from: impl Read, said: &Mutex<VecDeque<u8>>) {
    let mut piece = [0; 4096];
    while let Ok(n @ 1..) = from.read(&mut piece) {
        log::debug!("Ollama: {}", String::from_utf8_lossy(&piece[..n]).trim());
        let mut said = said.lock().unwrap_or_else(PoisonError::into_inner);
        said.extend(&piece[..n]);
        let extra = said.len().saturating_sub(TAIL);
        said.drain(..extra);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn engine(script: &str) -> (tempfile::TempDir, Engine) {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("ollama");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Nothing answers there.
        let ollama = Ollama::new("http://127.0.0.1:1");
        let models = dir.path().join("models");
        let mut engine = Engine::new(ollama, dir.path().into(), models, false);
        engine.limit = Duration::from_millis(700);
        (dir, engine)
    }

    #[test]
    fn one_that_never_answers_is_replaced() {
        let (dir, engine) =
            engine("cd \"$(dirname \"$0\")\"\necho $$ >> started\necho hm >&2\nexec sleep 30");
        let failure = engine.ensure().unwrap_err();
        assert_eq!(failure.reason, Reason::TooSlow);
        assert_eq!(failure.detail.as_deref(), Some("hm"));
        engine.ensure().unwrap_err();
        let started = std::fs::read_to_string(dir.path().join("started")).unwrap();
        let ids: Vec<libc::pid_t> = started.lines().map(|l| l.parse().unwrap()).collect();
        assert_eq!(ids.len(), 2);
        // SAFETY: signal 0 only asks whether it's there.
        let runs = |id| unsafe { libc::kill(id, 0) } == 0;
        assert!(runs(ids[1]));
        engine.stop();
        thread::sleep(Duration::from_millis(200));
        assert!(!runs(ids[0]) && !runs(ids[1]));
        assert!(engine.ensure().is_err());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("started")).unwrap(),
            started
        );
    }

    #[test]
    fn asking_twice_starts_it_once() {
        let (dir, engine) = engine("echo x >> \"$(dirname \"$0\")/started\"\nsleep 0.4\nexit 3");
        thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    let failure = engine.ensure().unwrap_err();
                    assert_eq!(failure.reason, Reason::DidNotStart);
                    assert_eq!(failure.detail.as_deref(), Some("exited with code 3"));
                });
            }
        });
        assert_eq!(
            std::fs::read_to_string(dir.path().join("started")).unwrap(),
            "x\n"
        );
    }
}
