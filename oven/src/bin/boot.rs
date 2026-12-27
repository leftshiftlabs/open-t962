//! Starts the app, or takes in a new one from the Wi-Fi board. An update never
//! rewrites this, so a power cut halfway can always be repaired.
//!
//! It waits for a program when the app asks, when there is no intact app, when
//! the app keeps crashing, or when S is held at power-on.

#![no_std]
#![no_main]

use t962_link::image::Header;
use t962_link::{FromBoot, Link, ToBoot, crc32};
use t962_oven::flash::{self, PAGE, Page};
use t962_oven::*;

#[unsafe(no_mangle)]
extern "C" fn interrupt() {
    crash()
}

fn intact(h: &Header) -> bool {
    let mut crc = 0;
    let mut at = 0;
    while at < h.len {
        let n = (h.len - at).min(8192);
        crc = crc32(crc, flash::read(APP + at, n as usize));
        at += n;
        feed();
    }
    crc == h.crc
}

fn crashed_too_often() -> bool {
    let before = get(CRASHES) ^ NO_CRASHES;
    let watchdog = get(RSIR) & 4 != 0;
    put(RSIR, 0xF);
    let count = if watchdog && before < 0xFF { before + 1 } else { 0 };
    put(CRASHES, NO_CRASHES | count);
    count >= 3
}

fn bar(percent: u32) {
    let edge = (percent * 124 / 100) as usize;
    let b = |x| match x {
        0 | 127 => 0x7E,
        1 | 126 => 0x42,
        x if x - 2 < edge => 0x5A,
        _ => 0x42,
    };
    lcd::row(7, 0, (0..128).map(b))
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    init();
    let asked = get(STAY) == ASKED;
    put(STAY, 0);
    let stay = asked | crashed_too_often() | (get(PIN0) & S == 0);
    if !stay && Header::parse(flash::read(APP_PAGE, 32)).is_ok_and(|h| intact(&h)) {
        jump(APP)
    }
    lcd::init();
    if !asked {
        for page in 0..7 {
            lcd::row(page, 0, core::iter::repeat_n(0, 128))
        }
    }
    bar(0);
    put(CRASHES, NO_CRASHES);
    let mut boot = count_start() ^ 0xB007;

    loop {
        take_program(boot);
        boot = boot.wrapping_add(1);
    }
}

/// Returns to start over, and leaves by starting the new app.
fn take_program(boot: u16) {
    let mut link = Link::<FromBoot, ToBoot, 2>::new(boot);
    let mut out = |b: &[u8]| send(b);
    let mut taking: Option<(Header, u32)> = None;
    let mut heard = now();
    let _ = link.send(FromBoot::Bootloader);
    loop {
        feed();
        link.poll(now(), &mut out);
        // Until a board answers there is nobody to ask, so ask again.
        if now().wrapping_sub(heard) > 5000 {
            return;
        }
        let Some(m) = receive().and_then(|b| link.receive(b)) else {
            continue;
        };
        match m {
            ToBoot::UpdateBegin(h) if h.check().is_ok() => {
                taking = Some((h, 0));
                heard = now();
                bar(0);
            }
            ToBoot::UpdateChunk { at, data } => {
                let Some((h, done)) = &mut taking else {
                    continue;
                };
                if at != *done || *done + data.len() as u32 > h.len || data.is_empty() {
                    continue;
                }
                // Confirm first: erasing takes longer than the board waits.
                link.poll(now(), &mut out);
                sent();
                let mut page = Page([0xFF; PAGE]);
                page.0[..data.len()].copy_from_slice(&data);
                if store(APP + at, &page).is_err() {
                    return;
                }
                *done += data.len() as u32;
                heard = now();
                bar(*done * 100 / h.len);
                if *done == h.len {
                    finish(h);
                    return;
                }
            }
            _ => {}
        }
    }
}

fn store(at: u32, page: &Page) -> Result<(), u32> {
    let sector = flash::sector(at);
    if at == APP {
        flash::erase(sector, sector)?;
    }
    if flash::starts_sector(at) {
        flash::erase(sector, sector)?;
    }
    feed();
    flash::write(at, page)
}

/// The header goes in last. Without it there is no app to start.
fn finish(h: &Header) {
    if !intact(h) {
        return;
    }
    let mut page = Page([0xFF; PAGE]);
    page.0[..32].copy_from_slice(&h.to_bytes());
    if flash::write(APP_PAGE, &page).is_ok() {
        sent();
        jump(APP)
    }
}
