//! The 128 x 64 display: two KS0108 controllers side by side.

use crate::{CLR0, DIR1, PIN1, SET0, get, put};

const E: u32 = 1 << 18;
const READ: u32 = 1 << 19;
const DATA: u32 = 1 << 22;
const LEFT: u32 = 1 << 13;
const RIGHT: u32 = 1 << 12;
pub const PINS: u32 = E | READ | DATA | LEFT | RIGHT;

/// At least 300 ns.
#[inline(always)]
fn settle() {
    for _ in 0..4 {
        get(PIN1);
    }
}

fn write(side: u32, kind: u32, b: u8) {
    put(CLR0, (LEFT | RIGHT | DATA) & !side);
    put(SET0, side | READ);
    put(DIR1, 0);
    put(SET0, E);
    settle();
    // A few microseconds at most. Gives up on a display that never answers.
    for _ in 0..100 {
        if get(PIN1) & 0x80_0000 == 0 {
            break;
        }
    }
    put(CLR0, E);
    settle();
    put(CLR0, READ);
    put(SET0, kind);
    put(DIR1, 0xFF_0000);
    put(PIN1, (b as u32) << 16);
    settle();
    put(SET0, E);
    settle();
    put(CLR0, E);
}

pub fn init() {
    for side in [LEFT, RIGHT] {
        write(side, 0, 0xC0);
        write(side, 0, 0x3F);
    }
}

/// Draws one of the eight rows of bytes, starting at column `x`.
pub fn row(page: usize, x: usize, bytes: impl Iterator<Item = u8>) {
    let first = x;
    for (x, b) in (x..128).zip(bytes) {
        let side = if x < 64 { LEFT } else { RIGHT };
        if x == first || x == 64 {
            write(side, 0, 0xB8 | page as u8);
            write(side, 0, 0x40 | (x % 64) as u8);
        }
        write(side, DATA, b);
    }
}
