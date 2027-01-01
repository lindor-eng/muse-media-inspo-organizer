//! Fetching Ollama, on Windows: with what it needs for each kind of graphics card it's larger than
//! everything else in Muse together, so it isn't in the installer.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use super::engine::PROGRAM;
use super::ollama::Pull;

/// One release of Ollama. The checksum is GitHub's for that file, so nothing else will do.
#[derive(Clone, Debug)]
pub struct Source {
    pub version: String,
    pub address: String,
    pub size: u64,
    pub sum: String,
}

impl Source {
    /// The version the Mac app comes with (`scripts/fetch-ollama.mjs`). They change together.
    pub fn pinned() -> Self {
        let version = "v0.32.6";
        Self {
            version: version.into(),
            address: format!(
                "https://github.com/ollama/ollama/releases/download/{version}/ollama-windows-amd64.zip"
            ),
            size: 1_458_528_508,
            sum: "756dd7e41fbde34b8869bd7106d626d913a566cce4d0a95a61aa0579f455ddbc".into(),
        }
    }

    /// Whether `dir` has all of this version.
    pub fn is_in(&self, dir: &Path) -> bool {
        fs::read_to_string(dir.join(VERSION)).is_ok_and(|version| version.trim() == self.version)
            && dir.join(PROGRAM).exists()
    }
}

/// Written last, so a folder without it isn't finished.
const VERSION: &str = ".version";

fn hexadecimal(sum: Sha256) -> String {
    sum.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads `from` to its end, a piece at a time.
fn each_piece(
    mut from: impl Read,
    mut each: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut piece = vec![0; 256 * 1024];
    loop {
        match from.read(&mut piece)? {
            0 => return Ok(()),
            n => each(&piece[..n])?,
        }
    }
}

/// Downloads to `zip`, going on from wherever it got to last time.
fn download(source: &Source, zip: &Path, say: &mut dyn FnMut(Pull)) -> Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(zip)?;
    let mut done = file.metadata()?.len();
    if done > source.size {
        file.set_len(0)?;
        done = 0;
    }
    let mut sum = Sha256::new();
    each_piece(BufReader::new(&file), |piece| {
        sum.update(piece);
        Ok(())
    })?;
    if done < source.size {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent("Muse")
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .build()
            .into();
        let mut response = agent
            .get(&source.address)
            .header("range", format!("bytes={done}-"))
            .call()
            .context("GitHub couldn't be reached")?;
        match response.status().as_u16() {
            206 => _ = file.seek(SeekFrom::End(0))?,
            // All of it, whatever was asked for.
            200 => {
                file.set_len(0)?;
                file.seek(SeekFrom::Start(0))?;
                (done, sum) = (0, Sha256::new());
            }
            status => bail!("GitHub answered with {status}"),
        }
        let body = response.body_mut().with_config().limit(u64::MAX).reader();
        each_piece(body, |piece| {
            file.write_all(piece)?;
            sum.update(piece);
            done += piece.len() as u64;
            say(Pull {
                status: "downloading".into(),
                completed: done,
                total: source.size,
            });
            Ok(())
        })?;
        file.sync_all()?;
    }
    drop(file);
    if done < source.size {
        bail!("the download was cut short");
    }
    if hexadecimal(sum) != source.sum {
        // Going on from this would never come right.
        fs::remove_file(zip)?;
        bail!("the download isn't what Ollama released");
    }
    Ok(())
}

fn unpack(zip: &Path, to: &Path, say: &mut dyn FnMut(Pull)) -> Result<()> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(zip)?))?;
    let mut total = 0;
    for n in 0..zip.len() {
        total += zip.by_index_raw(n)?.size();
    }
    let mut done = 0;
    for n in 0..zip.len() {
        let entry = zip.by_index(n)?;
        let name = entry
            .enclosed_name()
            .context("it has a file with nowhere to go")?;
        let path = to.join(name);
        if entry.is_dir() {
            fs::create_dir_all(&path)?;
            continue;
        }
        fs::create_dir_all(path.parent().unwrap_or(to))?;
        let mut file = BufWriter::new(File::create(&path)?);
        each_piece(entry, |piece| {
            done += piece.len() as u64;
            say(Pull {
                status: "unpacking".into(),
                completed: done,
                total,
            });
            file.write_all(piece)
        })?;
        file.into_inner()?;
    }
    Ok(())
}

/// Antivirus programs look through new files, and nothing holding one can be moved until they're
/// done.
fn move_to(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(_) if tries < 20 => {
                tries += 1;
                thread::sleep(Duration::from_millis(500));
            }
            done => return done,
        }
    }
}

/// Puts `source` in `dir`, in place of whatever version is there. Nothing in it may be running.
pub fn fetch(source: &Source, dir: &Path, say: &mut dyn FnMut(Pull)) -> Result<()> {
    if source.is_in(dir) {
        return Ok(());
    }
    let work = dir.with_file_name("ollama-download");
    fs::create_dir_all(&work)?;
    let zip: PathBuf = work.join(format!("{}.zip", source.version));
    // Parts of a version that's no longer wanted, or an unpacking that was cut short.
    for old in fs::read_dir(&work)?.flatten().map(|old| old.path()) {
        if old == zip {
            continue;
        }
        if old.is_dir() {
            fs::remove_dir_all(old)?;
        } else {
            fs::remove_file(old)?;
        }
    }
    download(source, &zip, say)?;
    let unpacked = work.join("unpacked");
    unpack(&zip, &unpacked, say)?;
    if !unpacked.join(PROGRAM).exists() {
        bail!("there's no {PROGRAM} in it");
    }
    fs::write(unpacked.join(VERSION), &source.version)?;
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    move_to(&unpacked, dir)?;
    if let Err(e) = fs::remove_dir_all(&work) {
        log::warn!("couldn't clear up after fetching Ollama: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(io::Cursor::new(vec![]));
        for (name, content) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// Serves `file` as GitHub does, noting what was asked for. Sends at most `most` bytes of it
    /// the first time.
    fn serve(file: Vec<u8>, most: usize) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/a.zip", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(vec![]));
        let heard = asked.clone();
        thread::spawn(move || {
            let mut most = most;
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = vec![];
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap().to_lowercase();
                let range = request
                    .lines()
                    .find_map(|line| line.strip_prefix("range: bytes="))
                    .unwrap()
                    .to_owned();
                let from: usize = range.trim_end_matches('-').parse().unwrap();
                heard.lock().unwrap().push(range);
                let rest = &file[from..];
                write!(
                    stream,
                    "HTTP/1.1 206 Partial Content\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    rest.len()
                )
                .unwrap();
                stream.write_all(&rest[..rest.len().min(most)]).unwrap();
                most = usize::MAX;
            }
        });
        (address, asked)
    }

    fn source(version: &str, file: &[u8], address: String) -> Source {
        Source {
            version: version.into(),
            address,
            size: file.len() as u64,
            sum: hexadecimal(Sha256::new_with_prefix(file)),
        }
    }

    #[test]
    fn goes_on_from_where_it_was_cut_short() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("ollama");
        let file = zipped(&[(PROGRAM, b"program"), ("lib/ollama/one.dll", &[7; 5000])]);
        let (address, asked) = serve(file.clone(), 100);
        let wanted = source("v2", &file, address);
        // What an older Muse had.
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(PROGRAM), "old").unwrap();
        fs::write(dir.join(VERSION), "v1").unwrap();

        assert!(fetch(&wanted, &dir, &mut |_| ()).is_err());
        assert!(!wanted.is_in(&dir) && dir.join(PROGRAM).exists());
        let mut last = None;
        fetch(&wanted, &dir, &mut |pull| last = Some(pull)).unwrap();
        assert_eq!(*asked.lock().unwrap(), ["0-", "100-"]);
        assert!(wanted.is_in(&dir));
        assert_eq!(fs::read(dir.join(PROGRAM)).unwrap(), b"program");
        assert_eq!(fs::read(dir.join("lib/ollama/one.dll")).unwrap(), [7; 5000]);
        assert!(!home.path().join("ollama-download").exists());
        let last = last.unwrap();
        assert_eq!((last.completed, last.total), (5007, 5007));
        // It's there now, so nothing more is asked for.
        fetch(&wanted, &dir, &mut |_| ()).unwrap();
        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    #[test]
    fn nothing_else_will_do() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("ollama");
        let file = zipped(&[(PROGRAM, b"program")]);
        let (address, asked) = serve(file.clone(), usize::MAX);
        let mut wanted = source("v2", &file, address);
        wanted.sum = "0".repeat(64);
        for _ in 0..2 {
            let why = fetch(&wanted, &dir, &mut |_| ()).unwrap_err().to_string();
            assert!(why.contains("isn't what"), "{why}");
        }
        // From the start again.
        assert_eq!(*asked.lock().unwrap(), ["0-", "0-"]);
        assert!(!dir.exists());
    }
}
