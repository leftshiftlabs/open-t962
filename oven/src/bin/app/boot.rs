//! Replaces the bootloader with the one this app brings along. If the power fails
//! in the half second it takes, the chip can't start by itself any more and the
//! Wi-Fi board writes the bootloader instead, so it has to agree first.

use t962_oven::flash::{self, PAGE, Page};
use t962_oven::*;

static NEW: &[u8; BOOT] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/target/boot.bin"));

pub fn is_newer() -> bool {
    let old = get((BOOT - 4) as *mut u32);
    // The first one had no number, which reads as all ones.
    old == !0 || NEW.last_chunk().is_some_and(|n| u32::from_le_bytes(*n) > old)
}

/// The app itself stays as it is, so a failed write can be repeated from here.
/// Page 0 goes last: without it the chip waits in its boot ROM for the board.
#[inline(never)]
pub fn replace() -> ! {
    quiet(|| {
        heat_off();
        // The app has the first 64 bytes of RAM show up at address 0.
        put(MEMMAP, 1);
        for _ in 0..5 {
            feed();
            let written = flash::erase(0, 1).is_ok()
                && NEW.as_chunks::<PAGE>().0.iter().enumerate().rev().all(|(i, page)| {
                    feed();
                    flash::write((i * PAGE) as u32, &Page(*page)).is_ok()
                });
            if written && flash::holds(0, NEW) {
                jump(0)
            }
        }
        crash()
    })
}
