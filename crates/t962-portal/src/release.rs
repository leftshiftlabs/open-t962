//! New versions published on GitHub. A release is described by a small signed
//! file. The board trusts that signature and nothing else, so it doesn't
//! matter which servers and networks the files pass through.

use alloc::{format, string::String};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use t962_link::Version;

pub const REPO: &str = "https://github.com/leftshiftlabs/open-t962";
/// Name of the signed description within a release.
pub const MANIFEST: &str = "update.txt";
/// Longer than any description will be.
pub const MANIFEST_MAX: usize = 2048;
const KEY: &[u8; 32] = include_bytes!("../release.pub");

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct File {
    pub name: String,
    pub size: u32,
    #[serde(deserialize_with = "hex")]
    pub sha256: [u8; 32],
}

/// What a release holds, once its signature has been checked.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Release {
    pub version: Version,
    pub board: File,
    pub oven: File,
}

fn bytes<const N: usize>(s: &str) -> Option<[u8; N]> {
    let mut out = [0; N];
    if s.len() != N * 2 || !s.is_ascii() {
        return None;
    }
    for (o, h) in out.iter_mut().zip(s.as_bytes().chunks(2)) {
        *o = u8::from_str_radix(core::str::from_utf8(h).ok()?, 16).ok()?;
    }
    Some(out)
}

fn hex<'a, D: serde::Deserializer<'a>>(d: D) -> Result<[u8; 32], D::Error> {
    let s = <&str>::deserialize(d)?;
    bytes(s).ok_or_else(|| serde::de::Error::custom("not a hash"))
}

impl Release {
    /// Reads the signed description: a signature in hex on the first line, and
    /// what it signs after that.
    pub fn open(text: &[u8]) -> Option<Self> {
        Self::open_with(text, KEY)
    }

    fn open_with(text: &[u8], key: &[u8; 32]) -> Option<Self> {
        let (first, rest) = text.split_at_checked(129)?;
        let sig = bytes::<64>(core::str::from_utf8(first).ok()?.strip_suffix('\n')?)?;
        VerifyingKey::from_bytes(key)
            .ok()?
            .verify_strict(rest, &Signature::from_bytes(&sig))
            .ok()?;
        let r: Release = serde_json::from_slice(rest).ok()?;
        let plain = |f: &File| f.name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        (plain(&r.board) && plain(&r.oven)).then_some(r)
    }

    pub fn url(&self, f: &File) -> String {
        let [a, b, c] = self.version;
        format!("{REPO}/releases/download/v{a}.{b}.{c}/{}", f.name)
    }

    pub fn page(&self) -> String {
        let [a, b, c] = self.version;
        format!("{REPO}/releases/tag/v{a}.{b}.{c}")
    }
}

pub fn latest() -> String {
    format!("{REPO}/releases/latest/download/{MANIFEST}")
}

/// Reads the start of an HTTP answer as it arrives. GitHub sends about 6 KB of
/// it, so only the lines that matter are kept.
#[derive(Default)]
pub struct Answer {
    line: String,
    status: u16,
    pub length: u32,
    /// Where the server says to look instead.
    pub next: Option<String>,
}

impl Answer {
    /// Returns what follows the headers, once they have all arrived.
    pub fn read<'a>(&mut self, b: &'a [u8]) -> Result<Option<&'a [u8]>, &'static str> {
        for (i, &c) in b.iter().enumerate() {
            if c != b'\n' {
                if self.line.len() < 2048 {
                    self.line.push(c as char);
                }
                continue;
            }
            let line = core::mem::take(&mut self.line);
            let line = line.trim();
            if self.status == 0 {
                self.status = line.split(' ').nth(1).and_then(|s| s.parse().ok()).ok_or("GitHub's answer makes no sense.")?;
            } else if line.is_empty() {
                return match (self.status, &self.next) {
                    (200, _) => {
                        self.next = None;
                        Ok(Some(&b[i + 1..]))
                    }
                    (301..=308, Some(_)) => Ok(Some(&b[i + 1..])),
                    (404, _) => Err("There's no release on GitHub yet."),
                    _ => Err("GitHub didn't send the file."),
                };
            } else if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("location") {
                    self.next = Some(v.trim().into())
                } else if k.eq_ignore_ascii_case("content-length") {
                    self.length = v.trim().parse().unwrap_or(0)
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const TEXT: &str = r#"{"version":[0,2,0],"board":{"name":"b.bin","size":5,"sha256":"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"},"oven":{"name":"o.t962","size":6,"sha256":"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"}}"#;

    fn sign(key: &SigningKey, text: &str) -> Vec<u8> {
        let sig: String = key.sign(text.as_bytes()).to_bytes().iter().map(|b| format!("{b:02x}")).collect();
        format!("{sig}\n{text}").into_bytes()
    }

    #[test]
    fn only_an_untouched_release_with_our_signature_opens() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let ours = key.verifying_key().to_bytes();
        let good = sign(&key, TEXT);
        let r = Release::open_with(&good, &ours).unwrap();
        assert_eq!((r.version, r.oven.size), ([0, 2, 0], 6));
        assert!(r.url(&r.board).ends_with("/releases/download/v0.2.0/b.bin"));
        assert_eq!(Release::open(&good), None, "someone else's key");
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 1;
            assert_eq!(Release::open_with(&bad, &ours), None, "byte {i}");
        }
        for n in 0..good.len() {
            assert_eq!(Release::open_with(&good[..n], &ours), None);
        }
        let odd = sign(&key, &TEXT.replace("b.bin", "../../b"));
        assert_eq!(Release::open_with(&odd, &ours), None);
    }

    #[test]
    fn answers_are_read_whatever_pieces_they_come_in() {
        let moved = b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\nLOCATION: https://a.b/c?d=1:2\r\n\r\n";
        let file = b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nX: y\r\n\r\nhello";
        for n in 1..70 {
            let (mut a, mut end) = (Answer::default(), false);
            for part in moved.chunks(n) {
                end |= a.read(part).unwrap().is_some()
            }
            assert_eq!((end, a.next.as_deref()), (true, Some("https://a.b/c?d=1:2")));
            let (mut a, mut body) = (Answer::default(), None::<Vec<u8>>);
            for part in file.chunks(n) {
                match &mut body {
                    Some(b) => b.extend(part),
                    None => body = a.read(part).unwrap().map(|b| b.to_vec()),
                }
            }
            assert_eq!((a.length, body.unwrap()), (5, b"hello".to_vec()));
        }
        assert!(Answer::default().read(b"HTTP/1.1 404 Not Found\r\n\r\n").is_err());
    }
}
