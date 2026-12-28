//! Flash, written by routines in the chip's boot ROM.

use crate::{CLOCK, get, quiet};

pub const PAGE: usize = 256;

/// Data for the ROM has to start on a word.
#[repr(C, align(4))]
pub struct Page(pub [u8; PAGE]);

fn rom(command: [u32; 5]) -> Result<(), u32> {
    let mut result = [0; 3];
    let call: extern "C" fn(*const u32, *mut u32) = unsafe { core::mem::transmute(0x7FFF_FFF1usize) };
    // Nothing in flash can run while it is being changed, interrupts included.
    quiet(|| call(command.as_ptr(), result.as_mut_ptr()));
    if result[0] == 0 { Ok(()) } else { Err(result[0]) }
}

/// Eight sectors of 4 KB, then three of 32 KB.
pub fn sector(at: u32) -> u32 {
    if at < 0x8000 { at >> 12 } else { 7 + (at >> 15) }
}

pub fn starts_sector(at: u32) -> bool {
    at.is_multiple_of(if at < 0x8000 { 0x1000 } else { 0x8000 })
}

/// Takes about 400 ms, with interrupts off.
pub fn erase(first: u32, last: u32) -> Result<(), u32> {
    rom([50, first, last, 0, 0])?;
    rom([52, first, last, CLOCK / 1000, 0])
}

/// Writes 256 bytes to erased flash and reads them back.
pub fn write(at: u32, data: &Page) -> Result<(), u32> {
    let s = sector(at);
    rom([50, s, s, 0, 0])?;
    rom([51, at, data.0.as_ptr() as u32, PAGE as u32, CLOCK / 1000])?;
    if holds(at, &data.0) { Ok(()) } else { Err(10) }
}

/// Whether flash has these bytes. Works at address 0 too, where a slice can't
/// start: the compiler takes that for a null pointer.
pub fn holds(at: u32, bytes: &[u8]) -> bool {
    let words = bytes.as_chunks::<4>().0.iter();
    words.enumerate().all(|(i, w)| get((at + i as u32 * 4) as *mut u32) == u32::from_le_bytes(*w))
}

/// `at` must be inside the 128 KB of flash.
pub fn read(at: u32, len: usize) -> &'static [u8] {
    unsafe { core::slice::from_raw_parts(at as *const u8, len) }
}
