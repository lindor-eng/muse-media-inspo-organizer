//! What keeps sync private. Everything after pairing is signed and encrypted with keys made from one
//! secret the paired computers share, the group key:
//!
//! - A request has no body. It's signed: an HMAC of its method, its path and query, the time and a
//!   number used once. An old time or a repeated number is refused, so a request overheard on the
//!   network can't be sent again.
//! - An answer is encrypted with a key made from the group key and that request's number, so it only
//!   opens as the answer to the request it answers. It's AES-256-GCM, with the tag as the last 16
//!   bytes.
//!
//! Pairing has nothing shared yet, so it's an X25519 exchange that people check: both computers show
//! six digits made from it. The one asking commits to its public key before it sees the other's, so
//! something in between can't look for keys that make the digits agree. It has one guess in a
//! million, and each puts a question in front of both people.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::time::SystemTime;

use aes::cipher::{BlockCipherEncrypt, KeyInit, KeyIvInit, StreamCipher};
use anyhow::{Result, bail, ensure};
use ghash::GHash;
use ghash::universal_hash::UniversalHash;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::time;

const MAX_SKEW_MS: i64 = 5 * 60 * 1000;
const TAG: usize = 16;

pub type Key = [u8; 32];

#[derive(Clone)]
pub struct GroupKeys {
    auth: Key,
    enc: Key,
    /// Names the group to others on the network without saying anything about its key.
    pub tag: String,
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    // Without it nothing here is secret, so there's no going on.
    getrandom::fill(&mut bytes).expect("the system gives random numbers");
    bytes
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if !is_hex(text, N * 2) {
        return None;
    }
    let mut bytes = [0; N];
    for (n, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[n * 2..n * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

/// Exactly `length` hexadecimal digits in lower case.
pub fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn derive(key: &[u8], salt: &[u8], purpose: &str) -> Key {
    let mut derived = [0; 32];
    Hkdf::<Sha256>::new(Some(salt), key)
        .expand(purpose.as_bytes(), &mut derived)
        .expect("32 bytes is a length it can make");
    derived
}

impl GroupKeys {
    pub fn new(group: &[u8]) -> Self {
        Self {
            auth: derive(group, &[], "muse-sync auth"),
            enc: derive(group, &[], "muse-sync enc"),
            tag: hex(&derive(group, &[], "muse-sync tag")[..8]),
        }
    }

    /// For the answer to the request with this number.
    pub fn for_answer(&self, nonce: &str) -> Key {
        let nonce = from_hex::<16>(nonce).unwrap_or_default();
        derive(&self.enc, &nonce, "muse-sync response")
    }

    fn signature(
        &self,
        method: &str,
        target: &str,
        time: &str,
        nonce: &str,
        device: &str,
    ) -> Hmac<Sha256> {
        let mut signing =
            <Hmac<Sha256> as KeyInit>::new_from_slice(&self.auth).expect("any length will do");
        let method = method.to_uppercase();
        signing.update([&method, target, time, nonce, device].join("\n").as_bytes());
        signing
    }

    pub fn sign(&self, method: &str, target: &str, device: &str) -> Signed {
        let time = time::millis(SystemTime::now()).to_string();
        let nonce = hex(&random::<16>());
        let signature = self.signature(method, target, &time, &nonce, device);
        Signed {
            device: device.into(),
            time,
            signature: hex(&signature.finalize().into_bytes()),
            nonce,
        }
    }

    /// Whether it's from a computer in the group, just now, for the first time. If not, why not.
    pub fn verify(
        &self,
        method: &str,
        target: &str,
        signed: Option<&Signed>,
        seen: &mut Nonces,
    ) -> Result<(), &'static str> {
        let signed = signed.ok_or("unsigned")?;
        let (Some(_), Some(signature)) = (
            from_hex::<16>(&signed.nonce),
            from_hex::<32>(&signed.signature),
        ) else {
            return Err("malformed");
        };
        let now = time::millis(SystemTime::now());
        let at: i64 = signed.time.parse().map_err(|_| "signature")?;
        if now.abs_diff(at) > MAX_SKEW_MS as u64 {
            return Err("clock");
        }
        self.signature(method, target, &signed.time, &signed.nonce, &signed.device)
            .verify_slice(&signature)
            .map_err(|_| "signature")?;
        if !seen.claim(&signed.nonce, now) {
            return Err("replay");
        }
        Ok(())
    }
}

/// What goes with a request to show who it's from, as `x-muse-device`, `-time`, `-nonce` and `-sig`.
#[derive(Clone, Debug)]
pub struct Signed {
    pub device: String,
    pub time: String,
    pub nonce: String,
    pub signature: String,
}

/// The numbers used lately.
#[derive(Default)]
pub struct Nonces(HashMap<String, i64>);

impl Nonces {
    fn claim(&mut self, nonce: &str, now: i64) -> bool {
        if self.0.len() > 5000 {
            self.0.retain(|_, at| now - *at <= 2 * MAX_SKEW_MS);
        }
        if self.0.contains_key(nonce) {
            return false;
        }
        self.0.insert(nonce.into(), now);
        true
    }
}

/// AES-256-GCM a piece at a time, as a video is too large to hold.
struct Gcm {
    stream: ctr::Ctr32BE<aes::Aes256>,
    hash: GHash,
    /// What's been hashed but for this, too little to be a block.
    partial: Vec<u8>,
    length: u64,
    /// The tag is this and the hash.
    mask: [u8; TAG],
}

impl Gcm {
    fn new(key: &Key, iv: &[u8; 12]) -> Self {
        let aes = aes::Aes256::new(key.into());
        let mut subkey = [0; 16].into();
        aes.encrypt_block(&mut subkey);
        let mut counter = [0; 16];
        counter[..12].copy_from_slice(iv);
        counter[15] = 1;
        let mut mask = counter.into();
        aes.encrypt_block(&mut mask);
        counter[15] = 2;
        Self {
            stream: ctr::Ctr32BE::new(key.into(), &counter.into()),
            hash: GHash::new(&subkey),
            partial: Vec::with_capacity(16),
            length: 0,
            mask: mask.into(),
        }
    }

    fn hash(&mut self, mut sealed: &[u8]) {
        self.length += sealed.len() as u64;
        if !self.partial.is_empty() {
            let fits = sealed.len().min(16 - self.partial.len());
            self.partial.extend_from_slice(&sealed[..fits]);
            sealed = &sealed[fits..];
            if self.partial.len() < 16 {
                return;
            }
            self.hash.update_padded(&self.partial);
            self.partial.clear();
        }
        let whole = sealed.len() / 16 * 16;
        self.hash.update_padded(&sealed[..whole]);
        self.partial.extend_from_slice(&sealed[whole..]);
    }

    fn seal(&mut self, piece: &mut [u8]) {
        self.stream.apply_keystream(piece);
        self.hash(piece);
    }

    fn open(&mut self, piece: &mut [u8]) {
        self.hash(piece);
        self.stream.apply_keystream(piece);
    }

    fn tag(mut self) -> [u8; TAG] {
        self.hash.update_padded(&self.partial);
        let mut lengths = [0; 16];
        // The first half is for what's only signed, and there's none.
        lengths[8..].copy_from_slice(&(self.length * 8).to_be_bytes());
        self.hash.update(&[lengths.into()]);
        let mut tag: [u8; TAG] = self.hash.finalize().into();
        tag.iter_mut().zip(self.mask).for_each(|(t, m)| *t ^= m);
        tag
    }

    fn check(self, tag: &[u8]) -> Result<()> {
        // All of it is always compared, so how long it takes says nothing.
        let different = self
            .tag()
            .iter()
            .zip(tag)
            .fold(0, |found, (a, b)| found | (a ^ b));
        ensure!(tag.len() == TAG && different == 0, "it was tampered with");
        Ok(())
    }
}

/// Gives the iv, which goes along in the open, and the sealed bytes.
pub fn seal(key: &Key, plain: &[u8]) -> (String, Vec<u8>) {
    let iv = random();
    let mut gcm = Gcm::new(key, &iv);
    let mut sealed = Vec::with_capacity(plain.len() + TAG);
    sealed.extend_from_slice(plain);
    gcm.seal(&mut sealed);
    sealed.extend_from_slice(&gcm.tag());
    (hex(&iv), sealed)
}

pub fn open(key: &Key, iv: &str, mut sealed: Vec<u8>) -> Result<Vec<u8>> {
    let Some(iv) = from_hex(iv) else {
        bail!("bad iv");
    };
    let Some(length) = sealed.len().checked_sub(TAG) else {
        bail!("response too short");
    };
    let tag = sealed.split_off(length);
    let mut gcm = Gcm::new(key, &iv);
    gcm.open(&mut sealed);
    gcm.check(&tag)?;
    Ok(sealed)
}

const PIECE: usize = 64 * 1024;

pub fn new_iv() -> ([u8; 12], String) {
    let iv = random();
    (iv, hex(&iv))
}

/// Seals all of `from`, with the tag after it.
pub fn seal_stream(
    key: &Key,
    iv: &[u8; 12],
    mut from: impl Read,
    to: &mut dyn Write,
) -> io::Result<()> {
    let mut gcm = Gcm::new(key, iv);
    let mut piece = vec![0; PIECE];
    loop {
        let read = from.read(&mut piece)?;
        if read == 0 {
            return to.write_all(&gcm.tag());
        }
        gcm.seal(&mut piece[..read]);
        to.write_all(&piece[..read])?;
    }
}

/// Opens what [`seal_stream`] sealed. Whether it's whole and untouched is only known at the end, so
/// if this fails, whatever `to` was given has to be thrown away.
pub fn open_stream(
    key: &Key,
    iv: &str,
    mut from: impl Read,
    mut to: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let Some(iv) = from_hex(iv) else {
        bail!("bad iv");
    };
    let mut gcm = Gcm::new(key, &iv);
    let mut held = vec![0; PIECE + TAG];
    let mut have = 0;
    loop {
        let read = from.read(&mut held[have..])?;
        if read == 0 {
            break;
        }
        have += read;
        // The last 16 may be the tag.
        if have > TAG {
            let sure = have - TAG;
            gcm.open(&mut held[..sure]);
            to(&held[..sure])?;
            held.copy_within(sure..have, 0);
            have = TAG;
        }
    }
    ensure!(have == TAG, "stream too short");
    gcm.check(&held[..TAG])
}

// MARK: - Pairing

pub struct PairKeys {
    private: StaticSecret,
    pub public: Key,
}

impl PairKeys {
    pub fn generate() -> Self {
        let private = StaticSecret::from(random::<32>());
        let public = PublicKey::from(&private).to_bytes();
        Self { private, public }
    }

    /// What the two of them share. `asking` and `asked` are their public keys; one is this.
    pub fn agree(&self, asking: &Key, asked: &Key) -> Result<Agreed> {
        let theirs = if self.public == *asking {
            asked
        } else {
            asking
        };
        let shared = self.private.diffie_hellman(&PublicKey::from(*theirs));
        // A key chosen so that the result is known to anyone.
        ensure!(shared.was_contributory(), "bad public key");
        let transcript = [&asking[..], asked].concat();
        let code = derive(shared.as_bytes(), &transcript, "muse-sync pairing code");
        let number = u32::from_be_bytes([code[0], code[1], code[2], code[3]]);
        Ok(Agreed {
            code: format!("{:06}", number % 1_000_000),
            wrap: derive(shared.as_bytes(), &transcript, "muse-sync pairing wrap"),
        })
    }
}

#[derive(Clone)]
pub struct Agreed {
    /// The six digits people compare.
    pub code: String,
    /// Seals the group key on its way to the one asking.
    pub wrap: Key,
}

pub fn commitment(public: &[u8]) -> String {
    hex(&Sha256::digest(public))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(length: usize) -> Vec<u8> {
        (0..length).map(|n| (n * 7 % 251) as u8).collect()
    }

    /// Made by 1.6.0's `crypto.ts`.
    #[test]
    fn matches_1_6_0() {
        let keys = GroupKeys::new(&bytes(32));
        let vectors: serde_json::Value =
            serde_json::from_str(include_str!("vectors.json")).unwrap();
        let text = |key: &str| vectors[key].as_str().unwrap().to_owned();
        assert_eq!(keys.tag, text("tag"));
        let signature = keys.signature(
            "get",
            "/v1/changes?since=0&limit=50",
            "1700000000000",
            &text("nonce"),
            &"d".repeat(32),
        );
        assert_eq!(hex(&signature.finalize().into_bytes()), text("signature"));
        let key = keys.for_answer(&text("nonce"));
        assert_eq!(hex(&key), text("responseKey"));
        let sealed = crate::base64::decode(&text("sealed"));
        assert_eq!(open(&key, &text("iv"), sealed).unwrap(), bytes(1000));

        let secret = |n: u8| {
            let private = StaticSecret::from([n; 32]);
            let public = PublicKey::from(&private).to_bytes();
            PairKeys { private, public }
        };
        let (asking, asked) = (secret(3), secret(4));
        for side in [&asking, &asked] {
            let agreed = side.agree(&asking.public, &asked.public).unwrap();
            assert_eq!(agreed.code, text("code"));
            assert_eq!(hex(&agreed.wrap), text("wrap"));
        }
        assert_eq!(commitment(&asking.public), text("commitment"));
        assert!(asking.agree(&asking.public, &[0; 32]).is_err());
    }

    #[test]
    fn sealed_things_open_only_whole() {
        let key = random();
        for length in [0, 1, 15, 16, 17, 100, PIECE - 1, PIECE, PIECE + 17, 200_000] {
            let plain = bytes(length);
            let (iv, sealed) = seal(&key, &plain);
            assert_eq!(open(&key, &iv, sealed.clone()).unwrap(), plain);

            let (iv, iv_text) = new_iv();
            let mut stream = Vec::new();
            seal_stream(&key, &iv, &plain[..], &mut stream).unwrap();
            assert_eq!(open(&key, &iv_text, stream.clone()).unwrap(), plain);
            /// As it comes over a network: in pieces of any size.
            struct Dribble<'a>(&'a [u8], usize);
            impl Read for Dribble<'_> {
                fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
                    self.1 = self.1 * 5 % 7919 + 1;
                    let n = self.1.min(to.len()).min(self.0.len());
                    to[..n].copy_from_slice(&self.0[..n]);
                    self.0 = &self.0[n..];
                    Ok(n)
                }
            }
            let read = |sealed: &[u8]| {
                let mut out = Vec::new();
                open_stream(&key, &iv_text, Dribble(sealed, 1), |piece| {
                    out.extend_from_slice(piece);
                    Ok(())
                })
                .map(|()| out)
            };
            assert_eq!(read(&stream).unwrap(), plain);
            assert!(read(&stream[..stream.len() - 1]).is_err());
            let middle = stream.len() / 2;
            stream[middle] ^= 1;
            assert!(read(&stream).is_err() && open(&key, &iv_text, stream).is_err());
        }
    }

    #[test]
    fn requests_are_taken_once() {
        let keys = GroupKeys::new(&bytes(32));
        let mut seen = Nonces::default();
        let signed = keys.sign("GET", "/v1/a", "me");
        let mut verify =
            |target, signed: Option<&Signed>| keys.verify("GET", target, signed, &mut seen);
        assert_eq!(verify("/v1/b", Some(&signed)), Err("signature"));
        assert_eq!(verify("/v1/a", Some(&signed)), Ok(()));
        assert_eq!(verify("/v1/a", Some(&signed)), Err("replay"));
        assert_eq!(verify("/v1/a", None), Err("unsigned"));
        let short = Signed {
            nonce: "ab".into(),
            ..signed.clone()
        };
        assert_eq!(verify("/v1/a", Some(&short)), Err("malformed"));
        let late = Signed {
            time: (signed.time.parse::<i64>().unwrap() - 301_000).to_string(),
            ..signed
        };
        assert_eq!(verify("/v1/a", Some(&late)), Err("clock"));
    }
}
