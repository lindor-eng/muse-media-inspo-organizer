//! How the group's key is kept in `sync.json`: sealed by the system, so a copy of the file is no
//! use to anyone.

use anyhow::{Result, bail};

use crate::base64;

pub trait Sealer: Send + Sync {
    fn seal(&self, secret: &[u8]) -> String;
    fn open(&self, sealed: &str) -> Result<Vec<u8>>;
}

/// Not sealed at all, for a Muse being developed, which shouldn't touch the keychain.
pub struct Unsealed;

const PLAIN: &str = "b64:";

impl Sealer for Unsealed {
    fn seal(&self, secret: &[u8]) -> String {
        format!("{PLAIN}{}", base64::encode(secret))
    }

    fn open(&self, sealed: &str) -> Result<Vec<u8>> {
        match sealed.strip_prefix(PLAIN) {
            Some(plain) => Ok(base64::decode(plain)),
            None => bail!("unrecognised key format"),
        }
    }
}

#[cfg(target_os = "macos")]
pub use keychain::Keychain;

#[cfg(target_os = "macos")]
mod keychain {
    use aes::Aes128;
    use anyhow::{Context, Result, anyhow, bail};
    use cbc::cipher::block_padding::Pkcs7;
    use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
    use security_framework::passwords;
    use sha1::Sha1;

    use super::{Sealer, Unsealed};
    use crate::{base64, sync::crypto};

    const SEALED: &str = "ss:";
    /// Goes before what's sealed this way.
    const VERSION: &[u8] = b"v10";
    const IV: [u8; 16] = [b' '; 16];
    /// What the Security framework says when there's no such item.
    const NOT_FOUND: i32 = -25300;

    /// As 1.6.0 does it, with a password that Electron's `safeStorage` made and keeps in the
    /// keychain. So each can read what the other sealed, and computers stay paired. Holds the app's
    /// name, which the item is named after.
    pub struct Keychain(pub String);

    impl Sealer for Keychain {
        fn seal(&self, secret: &[u8]) -> String {
            match password(&self.0, true) {
                Ok(password) => seal_with(&password, secret),
                Err(e) => {
                    log::warn!(
                        "the keychain can't be used, so the sync key is stored as it is: {e:#}"
                    );
                    Unsealed.seal(secret)
                }
            }
        }

        fn open(&self, sealed: &str) -> Result<Vec<u8>> {
            match sealed.strip_prefix(SEALED) {
                Some(sealed) => open_with(&password(&self.0, false)?, sealed),
                None => Unsealed.open(sealed),
            }
        }
    }

    /// Made if there isn't one and it's wanted, in the way Chromium makes one.
    fn password(app: &str, make: bool) -> Result<Vec<u8>> {
        let (service, account) = (format!("{app} Safe Storage"), format!("{app} Key"));
        match passwords::get_generic_password(&service, &account) {
            Err(e) if e.code() == NOT_FOUND && make => {
                let new = base64::encode(&crypto::random::<16>()).into_bytes();
                passwords::set_generic_password(&service, &account, &new)?;
                Ok(new)
            }
            found => found.context("couldn't read the keychain"),
        }
    }

    fn key(password: &[u8]) -> [u8; 16] {
        pbkdf2::pbkdf2_hmac_array::<Sha1, 16>(password, b"saltysalt", 1003)
    }

    /// The text of a secret is what's sealed, since `safeStorage` only takes text.
    pub(super) fn seal_with(password: &[u8], secret: &[u8]) -> String {
        let text = base64::encode(secret);
        let sealed = cbc::Encryptor::<Aes128>::new(&key(password).into(), &IV.into())
            .encrypt_padded_vec::<Pkcs7>(text.as_bytes());
        format!("{SEALED}{}", base64::encode(&[VERSION, &sealed].concat()))
    }

    pub(super) fn open_with(password: &[u8], sealed: &str) -> Result<Vec<u8>> {
        let sealed = base64::decode(sealed);
        let Some(sealed) = sealed.strip_prefix(VERSION) else {
            bail!("sealed in some other way");
        };
        let text = cbc::Decryptor::<Aes128>::new(&key(password).into(), &IV.into())
            .decrypt_padded_vec::<Pkcs7>(sealed)
            .map_err(|_| anyhow!("sealed with another password"))?;
        Ok(base64::decode(std::str::from_utf8(&text)?))
    }
}

#[cfg(windows)]
pub use account::Account;

#[cfg(windows)]
mod account {
    use anyhow::{Context, Result, ensure};
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    use super::{Sealer, Unsealed};
    use crate::base64;

    const SEALED: &str = "dp:";

    /// Windows seals it for whoever is signed in, on this computer.
    pub struct Account;

    impl Sealer for Account {
        fn seal(&self, secret: &[u8]) -> String {
            match sealed(secret) {
                Ok(sealed) => format!("{SEALED}{}", base64::encode(&sealed)),
                Err(e) => {
                    log::warn!("Windows can't seal the sync key, so it's stored as it is: {e:#}");
                    Unsealed.seal(secret)
                }
            }
        }

        fn open(&self, sealed: &str) -> Result<Vec<u8>> {
            match sealed.strip_prefix(SEALED) {
                Some(sealed) => opened(&base64::decode(sealed)),
                None => Unsealed.open(sealed),
            }
        }
    }

    fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: bytes.len().try_into()?,
            // Only read from.
            pbData: bytes.as_ptr().cast_mut(),
        })
    }

    /// Copies what Windows made, and gives its memory back.
    fn taken(made: CRYPT_INTEGER_BLOB) -> Result<Vec<u8>> {
        ensure!(!made.pbData.is_null(), "Windows gave nothing back");
        // SAFETY: Windows says how long it is, and leaves freeing it to us.
        unsafe {
            let bytes = std::slice::from_raw_parts(made.pbData, made.cbData as usize).to_vec();
            LocalFree(Some(HLOCAL(made.pbData.cast())));
            Ok(bytes)
        }
    }

    fn sealed(secret: &[u8]) -> Result<Vec<u8>> {
        let mut made = CRYPT_INTEGER_BLOB::default();
        let how = CRYPTPROTECT_UI_FORBIDDEN;
        // SAFETY: what's pointed to is there until it returns.
        unsafe { CryptProtectData(&blob(secret)?, None, None, None, None, how, &mut made)? };
        taken(made)
    }

    fn opened(sealed: &[u8]) -> Result<Vec<u8>> {
        let mut made = CRYPT_INTEGER_BLOB::default();
        let how = CRYPTPROTECT_UI_FORBIDDEN;
        // SAFETY: what's pointed to is there until it returns.
        unsafe { CryptUnprotectData(&blob(sealed)?, None, None, None, None, how, &mut made) }
            .context("sealed by someone else, or on another computer")?;
        taken(made)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn opens_what_it_sealed() {
            let secret: Vec<u8> = (0..32).collect();
            let sealed = Account.seal(&secret);
            assert!(sealed.starts_with(SEALED) && !sealed.contains(&base64::encode(&secret)));
            assert_eq!(Account.open(&sealed).unwrap(), secret);
            assert_eq!(Account.open(&Unsealed.seal(&secret)).unwrap(), secret);
            let mut spoilt = base64::decode(&sealed[SEALED.len()..]);
            *spoilt.last_mut().unwrap() ^= 1;
            assert!(
                Account
                    .open(&format!("{SEALED}{}", base64::encode(&spoilt)))
                    .is_err()
            );
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::keychain::{open_with, seal_with};
    use super::{Sealer, Unsealed};

    /// Sealed by Electron's own `safeStorage`, run with `--use-mock-keychain`, whose password
    /// is always this.
    #[test]
    fn as_electron_seals() {
        let secret: Vec<u8> = (0..32).collect();
        let sealed = "ss:djEwsZA/cC5tNSkbbAK/uJs9zqhZmapc0CdmnTTehjtVccAGQU8/cQQiPaoaE8tuTGsM";
        let password = b"mock_password";
        assert_eq!(seal_with(password, &secret), sealed);
        assert_eq!(open_with(password, &sealed[3..]).unwrap(), secret);
        assert!(open_with(b"another", &sealed[3..]).is_err());
        assert!(open_with(password, "bm90IHNlYWxlZA==").is_err());
        assert_eq!(Unsealed.open(&Unsealed.seal(&secret)).unwrap(), secret);
        assert!(Unsealed.open(sealed).is_err());
    }
}
