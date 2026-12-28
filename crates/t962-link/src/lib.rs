#![cfg_attr(not(test), no_std)]
//! What the oven chip and the Wi-Fi board say to each other over the serial
//! wires, and how it gets there intact.

pub mod climb;
mod cooldown;
pub mod image;
pub mod mirror;
mod msg;
mod wire;

pub use cooldown::{Cooldown, SAFE10};
pub use heapless::{self, String, Vec};
pub use mirror::Mirror;
pub use msg::*;
pub use wire::{Link, crc16, crc32};

/// Both sides refuse to work together unless this matches.
pub const PROTOCOL: u8 = 1;
pub const BAUD: u32 = 115_200;

/// Reads a version such as "1.20.3".
pub const fn version(s: &str) -> Version {
    let (b, mut v, mut i, mut n) = (s.as_bytes(), [0; 3], 0, 0);
    while i < b.len() {
        match b[i] {
            b'.' => n += 1,
            d @ b'0'..=b'9' => v[n] = v[n] * 10 + d - b'0',
            _ => panic!("a version is three numbers"),
        }
        i += 1;
    }
    v
}
