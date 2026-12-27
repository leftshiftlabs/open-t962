use t962_link::image::{self, Header};

/// Bytes needed from the start of a file to tell what it is.
pub const SNIFF: usize = 288;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Package {
    Board,
    Oven(Header),
}

/// Works out which chip a file is for from its first bytes.
pub fn sniff(b: &[u8]) -> Result<Package, &'static str> {
    if b.len() < SNIFF {
        return Err("This file is too short to be firmware.");
    }
    if b[0] == 0xe9 {
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        return if b[12] != 9 || b[13] != 0 {
            Err("This is firmware for a different ESP32 chip.")
        } else if word(32) != 0xabcd_5432 || !b[32 + 48..32 + 80].starts_with(b"open-t962\0") {
            Err("This ESP32 firmware isn't for this oven. Use the app image, not a merged one.")
        } else {
            Ok(Package::Board)
        };
    }
    match Header::parse(b) {
        Ok(h) => Ok(Package::Oven(h)),
        Err(image::Error::NotOven) => Err("This isn't firmware for the oven or its Wi-Fi board."),
        Err(image::Error::WrongBoard) => Err("This firmware is for a different oven."),
        Err(_) => Err("This firmware file is damaged. Download it again."),
    }
}
