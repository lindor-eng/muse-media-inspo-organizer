//! New versions of Muse, from its releases on GitHub: a `.pkg` that macOS installs, and an `.exe`
//! for Windows.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const RELEASES: &str =
    "https://api.github.com/repos/lindor-eng/muse-media-inspo-organizer/releases/latest";

/// Where `version`'s release notes are.
pub fn notes_page(version: &str) -> String {
    format!("https://github.com/lindor-eng/muse-media-inspo-organizer/releases/tag/v{version}")
}
const AGENT: &str = "Muse-Updater";
/// What the installer for this computer is named after.
const PROCESSOR: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else {
    "x64"
};

/// How its name ends.
const INSTALLER: &str = if cfg!(windows) { ".exe" } else { ".pkg" };

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    /// What changed, in Markdown.
    pub notes: String,
    pub address: String,
    /// 0 if GitHub didn't say.
    pub size: u64,
    pub filename: String,
    /// The SHA-256 GitHub worked out when it was uploaded, in hexadecimal.
    pub sum: Option<String>,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(AGENT)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .build()
        .into()
}

/// The version at `releases` if it's newer than `current`.
pub fn check(releases: &str, current: &str) -> Result<Option<Update>> {
    let mut response = agent()
        .get(releases)
        .header("accept", "application/vnd.github+json")
        .call()
        .context("GitHub couldn't be reached")?;
    let status = response.status().as_u16();
    // Nothing has been released.
    if status == 404 {
        return Ok(None);
    }
    if !response.status().is_success() {
        bail!("GitHub API returned {status}");
    }
    let release: Value = response.body_mut().read_json()?;
    if release["draft"] == true {
        return Ok(None);
    }
    let tag = release["tag_name"]
        .as_str()
        .context("the release has no version")?;
    let version = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
    if !is_newer(version, current) {
        return Ok(None);
    }
    let packages: Vec<(&str, &Value)> = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|asset| Some((asset["name"].as_str()?, asset)))
        .filter(|(name, _)| name.to_lowercase().ends_with(INSTALLER))
        .collect();
    let (filename, package) = packages
        .iter()
        .find(|(name, _)| name.to_lowercase().contains(PROCESSOR))
        .or(packages.first())
        .with_context(|| format!("Latest release has no {INSTALLER} installer attached."))?;
    Ok(Some(Update {
        version: version.into(),
        notes: release["body"].as_str().unwrap_or_default().trim().into(),
        address: package["browser_download_url"]
            .as_str()
            .context("the installer has no address")?
            .into(),
        size: package["size"].as_u64().unwrap_or(0),
        filename: (*filename).into(),
        sum: package["digest"]
            .as_str()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .map(str::to_lowercase),
    }))
}

/// `1.4.3` from `v1.4.3-beta.1`.
fn numbers(version: &str) -> Vec<u64> {
    let version = version.trim();
    let version = version.strip_prefix(['v', 'V']).unwrap_or(version);
    let core = version.split(['-', '+']).next().unwrap_or_default();
    core.split('.')
        .map(|part| {
            let digits = part.trim_start();
            let end = digits
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(digits.len());
            digits[..end].parse().unwrap_or(0)
        })
        .collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (mut a, mut b) = (numbers(candidate), numbers(current));
    let length = a.len().max(b.len());
    a.resize(length, 0);
    b.resize(length, 0);
    a > b
}

/// Fetches the installer to a new temporary folder, saying how many bytes of how many have come.
pub fn download(update: &Update, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf> {
    let mut response = agent().get(&update.address).call()?;
    if !response.status().is_success() {
        bail!("Download failed: {}", response.status().as_u16());
    }
    let told = response.body().content_length().unwrap_or(0);
    let total = if update.size > 0 { update.size } else { told };

    let dir = tempfile::Builder::new().prefix("muse-update-").tempdir()?;
    // Only its name: it mustn't say where to go.
    if cfg!(windows) && update.sum.is_none() {
        // Nothing else vouches for it there, as it isn't signed.
        bail!("GitHub has no checksum for it.");
    }
    let name = Path::new(&update.filename)
        .file_name()
        .context("the installer has no name")?;
    let path = dir.path().join(name);
    let mut file = BufWriter::new(File::create(&path)?);
    let mut body = response.body_mut().with_config().limit(u64::MAX).reader();
    let mut piece = vec![0; 64 * 1024];
    let mut done = 0;
    let mut sum = Sha256::new();
    loop {
        let read = body.read(&mut piece)?;
        if read == 0 {
            break;
        }
        file.write_all(&piece[..read])?;
        sum.update(&piece[..read]);
        done += read as u64;
        progress(done, total);
    }
    file.into_inner()?.sync_all()?;
    if update.size > 0 && done != update.size {
        bail!("The download was cut short.");
    }
    let sum: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if update.sum.as_ref().is_some_and(|wanted| *wanted != sum) {
        bail!("The download isn't what was released.");
    }
    progress(done, if total > 0 { total } else { done });
    // Kept from here on: the installer needs it.
    let _ = dir.keep();
    Ok(path)
}

/// For the shell: nothing inside single quotes means anything to it.
#[cfg(target_os = "macos")]
fn for_shell(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(target_os = "macos")]
fn for_applescript(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\""))
}

/// The path is quoted for the shell, and then the whole command for AppleScript.
#[cfg(target_os = "macos")]
fn script(package: &Path) -> String {
    let command = format!(
        "installer -pkg {} -target /",
        for_shell(&package.to_string_lossy())
    );
    format!(
        "do shell script {} with administrator privileges",
        for_applescript(&command)
    )
}

/// Has macOS install it, which asks for a password. Muse should then reopen as the new version.
#[cfg(target_os = "macos")]
pub fn install(package: &Path) -> Result<()> {
    if !package.exists() {
        bail!("Downloaded installer is missing.");
    }
    let ran = std::process::Command::new("osascript")
        .arg("-e")
        .arg(script(package))
        .output()?;
    if ran.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&ran.stderr);
    if why.contains("User canceled") || why.contains("-128") {
        bail!("Installation was cancelled.");
    }
    if why.is_empty() {
        bail!("The installer failed.");
    }
    bail!("{why}")
}

/// Starts the installer, which waits for Muse to quit, and opens the new version when it's done.
#[cfg(windows)]
pub fn install(package: &Path) -> Result<()> {
    if !package.exists() {
        bail!("Downloaded installer is missing.");
    }
    std::process::Command::new(package)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/REOPEN"])
        .spawn()
        .context("Windows wouldn't start the installer")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        for (candidate, current, newer) in [
            ("v1.6.1", "1.6.0", true),
            ("1.10", "1.9.9", true),
            ("1.6", "1.6.0", false),
            ("2.0.0-beta.1", "2.0.0", false),
            ("2.0.0", "2.0.0-dev", false),
            ("1.7x.1", "1.7.0", true),
            ("nonsense", "0.0.0", false),
        ] {
            assert_eq!(is_newer(candidate, current), newer, "{candidate} {current}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn any_path_survives_both_quotings() {
        let odd = "/tmp/a 'b' \"c\" $d `e` \\f";
        // What AppleScript would run, but for `installer`, and without asking for a password.
        let script = script(Path::new(odd))
            .replace("installer -pkg", "printf %s")
            .replace(" -target /", "")
            .replace(" with administrator privileges", "");
        let ran = std::process::Command::new("osascript")
            .args(["-e", &script])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(ran.stdout).unwrap().trim_end(), odd);
    }
}
