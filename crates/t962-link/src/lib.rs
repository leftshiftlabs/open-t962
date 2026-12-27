#![cfg_attr(not(test), no_std)]
//! What the oven chip and the Wi-Fi board say to each other over the serial
//! wires, and how it gets there intact.

pub mod image;
mod msg;
mod wire;

pub use heapless::{self, String, Vec};
pub use msg::*;
pub use wire::{Link, crc16, crc32};

/// Both sides refuse to work together unless this matches.
pub const PROTOCOL: u8 = 1;
pub const BAUD: u32 = 115_200;
