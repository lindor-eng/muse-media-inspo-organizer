//! Stills from videos, through the ffmpeg Muse comes with.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};

use crate::pictures::{self, Fit, Resize, Source, Steps};

/// A broken file mustn't hold up everything behind it.
const TIME_LIMIT: Duration = Duration::from_secs(60);
const OUTPUT_LIMIT: u64 = 96 * 1024 * 1024;

const SHEET_FRAMES: usize = 6;
const SHEET_COLUMNS: usize = 3;
const SHEET_CELL: i32 = 512;

const NAME: &str = if cfg!(windows) {
    "ffmpeg.exe"
} else {
    "ffmpeg"
};

/// In the app when packaged; what `scripts/fetch-ffmpeg.mjs` fetched, or an installed one, while
/// developing.
fn ffmpeg() -> &'static Path {
    static FFMPEG: OnceLock<PathBuf> = OnceLock::new();
    FFMPEG.get_or_init(|| {
        if let Some(path) = std::env::var_os("MUSE_FFMPEG") {
            return path.into();
        }
        let exe = std::env::current_exe().unwrap_or_default();
        let dir = exe.parent().unwrap_or(Path::new("."));
        let packaged = [
            dir.join("../Resources/ffmpeg").join(NAME),
            dir.join("resources/ffmpeg").join(NAME),
        ];
        if let Some(path) = packaged.into_iter().find(|path| path.exists()) {
            #[cfg(unix)]
            make_runnable(&path);
            return path;
        }
        let fetched = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../resources/ffmpeg")
            .join(NAME);
        [
            fetched.clone(),
            "/opt/homebrew/bin/ffmpeg".into(),
            "/usr/local/bin/ffmpeg".into(),
        ]
        .into_iter()
        .find(|path| path.exists())
        .unwrap_or(fetched)
    })
}

/// Some programs that unpack apps lose the permission to run what's in them.
#[cfg(unix)]
pub(crate) fn make_runnable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    // Once installed it belongs to the system, so even changing nothing would fail.
    let runnable = |file: std::fs::Metadata| file.permissions().mode() & 0o111 == 0o111;
    if path.metadata().is_ok_and(runnable) {
        return;
    }
    if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)) {
        log::warn!("couldn't make {} runnable: {e}", path.display());
    }
}

pub fn is_available() -> bool {
    ffmpeg().exists()
}

struct Ran {
    output: Vec<u8>,
    messages: String,
    /// Why it failed, in words for a person.
    failure: Option<String>,
}

/// Windows opens one for every program that writes text, unless it's asked not to.
#[cfg(windows)]
pub(crate) fn without_a_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

fn run(program: &Path, args: &[&OsStr], limit: Duration) -> Ran {
    let failed = |why: &str| Ran {
        output: Vec::new(),
        messages: String::new(),
        failure: Some(why.into()),
    };
    let mut command = Command::new(program);
    // With an input to read, ffmpeg can stop to ask a question nobody will see.
    command.arg("-nostdin").args(args);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    without_a_window(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return failed("video decoder not found");
        }
        Err(e) => return failed(&e.to_string()),
    };

    let read = |from: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(from) = from {
                // One byte over the limit says there was more.
                let _ = from.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let output = read(child.stdout.take().map(|p| Box::new(p) as _));
    let messages = read(child.stderr.take().map(|p| Box::new(p) as _));

    let started = Instant::now();
    let mut wait = Duration::from_millis(1);
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < limit => {
                std::thread::sleep(wait);
                wait = (wait * 2).min(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let output = output.join().unwrap_or_default();
    let messages = messages.join().unwrap_or_default();
    let messages = String::from_utf8_lossy(&messages).into_owned();
    let failure = match ended {
        None => Some("decoding timed out".into()),
        Some(_) if output.len() as u64 > OUTPUT_LIMIT => Some("the frame is too large".into()),
        Some(status) if status.success() => None,
        Some(status) => {
            Some(cause(&messages).unwrap_or_else(|| format!("ffmpeg failed ({status})")))
        }
    };
    Ran {
        output,
        messages,
        failure,
    }
}

/// ffmpeg's first line, which is nearly always the reason, without the `[mov @ 0x1234]` before it.
fn cause(messages: &str) -> Option<String> {
    messages
        .lines()
        .map(
            |line| match line.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
                Some((_, rest)) => rest.trim(),
                None => line.trim(),
            },
        )
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// The length in what ffmpeg says about a file.
fn length_in(messages: &str) -> Option<i64> {
    let mut rest = messages;
    while let Some((_, after)) = rest.split_once("Duration:") {
        rest = after;
        let text: String = after
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_digit() || matches!(c, ':' | '.'))
            .collect();
        let parts: Vec<&str> = text.split(':').collect();
        if let [h, m, s] = parts[..]
            && let (Ok(h), Ok(m), Ok(s)) = (h.parse::<f64>(), m.parse::<f64>(), s.parse::<f64>())
        {
            let ms = ((h * 3600.0 + m * 60.0 + s) * 1000.0).round() as i64;
            return (ms > 0).then_some(ms);
        }
    }
    None
}

/// In milliseconds, if the file says.
pub fn duration(video: &Path) -> Option<i64> {
    // Asked to do nothing with a file, ffmpeg describes it and then complains.
    length_in(&run(ffmpeg(), &["-i".as_ref(), video.as_os_str()], TIME_LIMIT).messages)
}

/// Seconds as ffmpeg is given them. Exact halves, which are all sixteenths, go up.
fn seconds(at: f64) -> String {
    let thousandths = at.max(0.0) * 1000.0;
    if thousandths.fract() == 0.5 && (at * 16.0).fract() == 0.0 {
        return format!("{:.3}", thousandths.ceil() / 1000.0);
    }
    format!("{:.3}", at.max(0.0))
}

/// One frame, as a PNG, turned the way the video asks to be.
fn frame(video: &Path, at: f64) -> Result<Vec<u8>> {
    let at_text = seconds(at);
    let before = ["-loglevel", "error", "-ss", &at_text, "-i"];
    let after = ["-frames:v", "1", "-f", "image2", "-vcodec", "png", "-"];
    let args: Vec<&OsStr> = (before.iter().map(OsStr::new))
        .chain([video.as_os_str()])
        .chain(after.iter().map(OsStr::new))
        .collect();
    let ran = run(ffmpeg(), &args, TIME_LIMIT);
    if let Some(why) = ran.failure {
        bail!(why);
    }
    if ran.output.is_empty() {
        bail!("no frame decoded at {at}s");
    }
    Ok(ran.output)
}

pub struct Poster {
    pub png: Vec<u8>,
    pub width: i32,
    pub height: i32,
}

/// The middle frame, or the first if there's no getting that one.
pub fn poster(video: &Path, duration_ms: Option<i64>) -> Result<Poster> {
    let middle = duration_ms.map_or(0.0, |ms| ms as f64 / 1000.0 / 2.0);
    let png = frame(video, middle).or_else(|e| {
        log::warn!("no middle frame, so using the first: {e}");
        frame(video, 0.0)
    })?;
    let (width, height) = pictures::dimensions(Source::Bytes(&png))?;
    Ok(Poster { png, width, height })
}

/// Frames from right through a video on one picture, for the AI to describe it by.
/// A copy in a form any Mac plays, for one of the few that Chromium could and this one can't. It's
/// deleted once it's let go of.
pub fn playable_copy(video: &Path) -> Result<tempfile::TempPath> {
    let about = run(ffmpeg(), &["-i".as_ref(), video.as_os_str()], TIME_LIMIT).messages;
    let copy = tempfile::Builder::new()
        .prefix("Muse ")
        .suffix(".mp4")
        .tempfile()?
        .into_temp_path();
    let make = |how: &[&str]| -> Result<()> {
        let mut args: Vec<&OsStr> = ["-v", "error", "-y", "-i"].map(OsStr::new).to_vec();
        args.push(video.as_os_str());
        args.extend(["-map", "0:v:0", "-map", "0:a:0?"].map(OsStr::new));
        args.extend(how.iter().map(OsStr::new));
        args.push(copy.as_os_str());
        // Long enough for a film.
        match run(ffmpeg(), &args, Duration::from_secs(20 * 60)).failure {
            Some(why) => bail!(why),
            None => Ok(()),
        }
    };
    // Often only the name of the format is the matter, and the pictures can stay as they are.
    if about.contains("Video: hevc") && make(&["-c", "copy", "-tag:v", "hvc1"]).is_ok() {
        return Ok(copy);
    }
    make(&[
        "-c:v",
        "h264_videotoolbox",
        "-q:v",
        "65",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
    ])?;
    Ok(copy)
}

pub struct ContactSheet {
    pub png: Vec<u8>,
    /// When each is from, in seconds, left to right and then down.
    pub times: Vec<f64>,
}

pub fn contact_sheet(video: &Path, duration_ms: Option<i64>) -> Result<ContactSheet> {
    let length = duration_ms
        .filter(|&ms| ms > 0)
        .map(|ms| ms as f64 / 1000.0);
    let (mut frames, mut times) = (Vec::new(), Vec::new());
    for n in 0..SHEET_FRAMES {
        // The middle of each sixth, since videos tend to start and end on nothing much. Without a
        // length, all there's sure to be is a beginning.
        let at = match length {
            Some(length) => length * (n as f64 + 0.5) / SHEET_FRAMES as f64,
            None => n as f64 * 0.5,
        };
        match frame(video, at) {
            Ok(png) => {
                frames.push(png);
                times.push(at);
            }
            Err(e) => log::warn!("no frame at {at:.2} s: {e}"),
        }
    }
    let first = frames
        .first()
        .ok_or_else(|| anyhow!("no frames could be decoded for contact sheet"))?;
    let (width, height) = pictures::dimensions(Source::Bytes(first))?;
    let cell = Resize {
        width: SHEET_CELL,
        height: ((f64::from(SHEET_CELL) * (f64::from(height) / f64::from(width))).round() as i32)
            .max(1),
        fit: Fit::Cover,
        only_shrink: false,
    };
    let cells = frames
        .iter()
        .map(|png| {
            pictures::png(
                Source::Bytes(png),
                Steps {
                    resize: Some(cell),
                    ..Default::default()
                },
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let columns = SHEET_COLUMNS.min(cells.len());
    Ok(ContactSheet {
        png: pictures::tile(&cells, cell.width, cell.height, columns)?,
        times,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_readable() {
        let said = "\n[mov,mp4 @ 0x7f8] moov atom not found\n/tmp/x.mp4: Invalid data\n";
        assert_eq!(cause(said).as_deref(), Some("moov atom not found"));
        assert_eq!(cause("[a @ 0x1]\n\n  \n"), None);
    }

    #[test]
    fn lengths() {
        assert_eq!(
            length_in("  Duration: 01:02:03.45, start: 0.0"),
            Some(3_723_450)
        );
        assert_eq!(length_in("  Duration: N/A, bitrate: N/A"), None);
        assert_eq!(length_in("  Duration: 00:00:00.00"), None);
        assert_eq!(
            (seconds(0.0625), seconds(-1.0), seconds(1.2345)),
            ("0.063".into(), "0.000".into(), "1.234".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn stuck_programs_are_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let stuck = dir.path().join("stuck");
        std::fs::write(&stuck, "#!/bin/sh\nexec sleep 30\n").unwrap();
        make_runnable(&stuck);
        let started = Instant::now();
        let ran = run(&stuck, &[], Duration::from_millis(100));
        assert_eq!(ran.failure.as_deref(), Some("decoding timed out"));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(
            run(&dir.path().join("none"), &[], TIME_LIMIT)
                .failure
                .as_deref(),
            Some("video decoder not found")
        );
    }
}
