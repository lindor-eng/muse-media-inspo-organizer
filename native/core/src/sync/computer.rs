//! Which computer this is.

#[cfg(target_os = "macos")]
use std::process::Command;

/// Something a copy of the library doesn't bring along to another computer.
#[cfg(target_os = "macos")]
pub fn id() -> Option<String> {
    let about = said("/usr/sbin/ioreg", &["-rd1", "-c", "IOPlatformExpertDevice"])?;
    let (_, after) = about.split_once("\"IOPlatformUUID\" = \"")?;
    let (id, _) = after.split_once('"')?;
    Some(id.to_owned()).filter(|id| !id.is_empty())
}

#[cfg(not(target_os = "macos"))]
pub fn id() -> Option<String> {
    None
}

/// The name it has in System Settings › General › Sharing, which AirDrop shows too.
#[cfg(target_os = "macos")]
pub fn name() -> String {
    let name =
        said("/usr/sbin/scutil", &["--get", "ComputerName"]).or_else(|| said("/bin/hostname", &[]));
    let name = name.unwrap_or_default();
    let name = name.trim().trim_end_matches(".local");
    if name.is_empty() { "Mac" } else { name }.into()
}

#[cfg(not(target_os = "macos"))]
pub fn name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

#[cfg(target_os = "macos")]
fn said(command: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(command).args(args).output().ok()?;
    let said = String::from_utf8(output.stdout).ok()?;
    output.status.success().then_some(said)
}
