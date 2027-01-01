//! Which computer this is.

pub use system::{id, name};

#[cfg(target_os = "macos")]
mod system {
    use std::process::Command;

    /// Something a copy of the library doesn't bring along to another computer.
    pub fn id() -> Option<String> {
        let about = said("/usr/sbin/ioreg", &["-rd1", "-c", "IOPlatformExpertDevice"])?;
        let (_, after) = about.split_once("\"IOPlatformUUID\" = \"")?;
        let (id, _) = after.split_once('"')?;
        Some(id.to_owned()).filter(|id| !id.is_empty())
    }

    /// The name it has in System Settings › General › Sharing, which AirDrop shows too.
    pub fn name() -> String {
        let name = said("/usr/sbin/scutil", &["--get", "ComputerName"])
            .or_else(|| said("/bin/hostname", &[]));
        let name = name.unwrap_or_default();
        let name = name.trim().trim_end_matches(".local");
        if name.is_empty() { "Mac" } else { name }.into()
    }

    fn said(command: &str, args: &[&str]) -> Option<String> {
        let output = Command::new(command).args(args).output().ok()?;
        let said = String::from_utf8(output.stdout).ok()?;
        output.status.success().then_some(said)
    }
}

#[cfg(windows)]
mod system {
    use windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
    };
    use windows::core::w;

    /// Something a copy of the library doesn't bring along to another computer: Windows makes it up
    /// when it's installed.
    pub fn id() -> Option<String> {
        let mut id = [0u16; 64];
        let mut length = size_of_val(&id) as u32;
        // SAFETY: says how much room there is.
        unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!(r"SOFTWARE\Microsoft\Cryptography"),
                w!("MachineGuid"),
                RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
                None,
                Some(id.as_mut_ptr().cast()),
                Some(&mut length),
            )
        }
        .ok()
        .ok()?;
        let id = String::from_utf16_lossy(id.split(|unit| *unit == 0).next()?);
        Some(id).filter(|id| !id.is_empty())
    }

    /// The name it has in Settings › System › About.
    pub fn name() -> String {
        std::env::var("COMPUTERNAME")
            .ok()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "PC".into())
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn this_one_is_known() {
            let id = super::id().unwrap();
            assert_eq!(id.len(), 36, "{id}");
            assert_eq!(super::id(), Some(id));
            assert!(!super::name().is_empty());
        }
    }
}
