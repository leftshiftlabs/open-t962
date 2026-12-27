//! Oven firmware file: a 32 byte header, then the program.

use crate::{Version, crc32};
use serde::{Deserialize, Serialize};

pub const MAGIC: [u8; 8] = *b"T962OVEN";
pub const HEADER: usize = 32;
/// The 128 KB flash starts with the bootloader, saved settings and a page for the header.
pub const MAX_LEN: u32 = 128 * 1024 - 0x4100;
pub const BOARD: u8 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Header {
    pub version: Version,
    pub board: u8,
    pub len: u32,
    pub crc: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    NotOven,
    WrongBoard,
    BadHeader,
    BadLength,
    BadCrc,
}

impl Header {
    pub fn new(version: Version, program: &[u8]) -> Self {
        Header {
            version,
            board: BOARD,
            len: program.len() as u32,
            crc: crc32(0, program),
        }
    }

    pub fn to_bytes(&self) -> [u8; HEADER] {
        let mut b = [0; HEADER];
        b[..8].copy_from_slice(&MAGIC);
        b[8..11].copy_from_slice(&self.version);
        b[11] = self.board;
        b[12..16].copy_from_slice(&self.len.to_le_bytes());
        b[16..20].copy_from_slice(&self.crc.to_le_bytes());
        let sum = crc32(0, &b[..28]);
        b[28..].copy_from_slice(&sum.to_le_bytes());
        b
    }

    pub fn parse(b: &[u8]) -> Result<Self, Error> {
        if b.len() < HEADER || b[..8] != MAGIC {
            return Err(Error::NotOven);
        }
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        if word(28) != crc32(0, &b[..28]) {
            return Err(Error::BadHeader);
        }
        let h = Header {
            version: [b[8], b[9], b[10]],
            board: b[11],
            len: word(12),
            crc: word(16),
        };
        h.check().map(|()| h)
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.board != BOARD {
            Err(Error::WrongBoard)
        } else if self.len < 64 || self.len > MAX_LEN {
            Err(Error::BadLength)
        } else {
            Ok(())
        }
    }
}

/// Checks a whole file and returns its header.
pub fn check(file: &[u8]) -> Result<Header, Error> {
    let h = Header::parse(file)?;
    let program = &file[HEADER..];
    if program.len() != h.len as usize {
        Err(Error::BadLength)
    } else if crc32(0, program) != h.crc {
        Err(Error::BadCrc)
    } else {
        Ok(h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_flipped_bit_is_caught() {
        let program: Vec<u8> = (0..500u32).map(|i| (i * 7) as u8).collect();
        let mut file = Header::new([1, 2, 3], &program).to_bytes().to_vec();
        file.extend(&program);
        assert_eq!(check(&file).unwrap().version, [1, 2, 3]);
        for i in 0..file.len() * 8 {
            let mut bad = file.clone();
            bad[i / 8] ^= 1 << (i % 8);
            assert!(check(&bad).is_err(), "bit {i}");
        }
        assert_eq!(check(&file[..file.len() - 1]), Err(Error::BadLength));
    }
}
