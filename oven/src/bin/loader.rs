//! Reads and writes the oven's whole flash over its serial port, for the first
//! install and for backups. `tools/oven.py` loads this into RAM through the
//! chip's boot ROM. It keeps the heater off, which the boot ROM doesn't.
//!
//! | Command | Then | Answer |
//! |---|---|---|
//! | `?` | | `T962` |
//! | `R` | address, length | the bytes, CRC-32 |
//! | `E` | first sector, last sector | 0 or an error |
//! | `W` | address, 256 bytes, CRC-32 | 0 or an error |

#![no_std]
#![no_main]

use t962_link::crc32;
use t962_oven::flash::{self, PAGE, Page};
use t962_oven::*;

#[unsafe(no_mangle)]
extern "C" fn interrupt() {
    crash()
}

fn byte() -> Option<u8> {
    let start = now();
    loop {
        feed();
        heat_off();
        if let Some(b) = receive() {
            return Some(b);
        }
        if now().wrapping_sub(start) > 500 {
            return None;
        }
    }
}

fn word() -> Option<u32> {
    let mut w = 0;
    for i in 0..4 {
        w |= (byte()? as u32) << (8 * i);
    }
    Some(w)
}

fn command() -> Option<()> {
    let answer = |r: Result<(), u32>| send(&r.err().unwrap_or(0).to_le_bytes());
    match byte()? {
        b'?' => send(b"T962"),
        b'R' => {
            let (at, len) = (word()?, word()?);
            if at.checked_add(len).is_none_or(|end| end > 128 * 1024) {
                return None;
            }
            let mut crc = 0;
            for part in flash::read(at, len as usize).chunks(256) {
                feed();
                send(part);
                crc = crc32(crc, part);
            }
            send(&crc.to_le_bytes());
        }
        b'E' => {
            let (first, last) = (word()?, word()?);
            answer(flash::erase(first, last));
        }
        b'W' => {
            let at = word()?;
            let mut page = Page([0; PAGE]);
            for b in &mut page.0 {
                *b = byte()?;
            }
            answer(if word()? != crc32(0, &page.0) { Err(100) } else { flash::write(at, &page) });
        }
        _ => {}
    }
    Some(())
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    put(MEMMAP, 1);
    init();
    loop {
        command();
    }
}
