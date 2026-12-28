//! Starts the app, or takes in a new one from the Wi-Fi board. An update never
//! rewrites this, so a power cut halfway can always be repaired.
//!
//! It waits for a program when the app asks, when there is no intact app, when
//! the app keeps crashing, or when S is held at power-on.
//! It tries the app again every five seconds until a program arrives.

#![no_std]
#![no_main]

use t962_link::image::Header;
use t962_link::{FromBoot, Link, ToBoot, climb, crc32};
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

include!(concat!(env!("OUT_DIR"), "/pictures.rs"));

/// The sun on its way up the mountain. While nothing arrives it walks to and fro.
struct Scene {
    sun: i32,
    waiting: bool,
}

impl Scene {
    fn new(waiting: bool) -> Self {
        let s = Scene { sun: climb::place(0, 1), waiting };
        s.columns(0, 0, 127);
        for (page, w) in WORDS[waiting as usize].iter().enumerate() {
            lcd::row(page, 0, w.iter().copied())
        }
        s
    }

    fn columns(&self, first_page: usize, from: i32, to: i32) {
        for page in first_page..8 {
            let b = |x| climb::column(&TOPS, x, self.sun).to_le_bytes()[page];
            lcd::row(page, from.max(0) as usize, (from.max(0)..=to.min(127)).map(b))
        }
    }

    fn walk(&mut self, to: i32) {
        let from = core::mem::replace(&mut self.sun, to);
        if from != to {
            self.columns(climb::SKY / 8, from.min(to) - climb::REACH, from.max(to) + climb::REACH)
        }
    }

    fn wait(&mut self) {
        let t = now() / 64 % 238;
        if self.waiting {
            self.walk(climb::place(t.min(238 - t), 119))
        }
    }

    fn show(&mut self, done: u32, of: u32) {
        self.walk(climb::place(done, of));
        let percent = (done * 100 / of) as usize;
        for (page, row) in DIGITS.iter().enumerate() {
            let digit = |d: usize| row[d * 6..].iter().take(6);
            let tens = digit(percent / 10 % 10).map(|b| if percent > 9 { *b } else { 0 });
            lcd::row(page, 107, tens.chain(digit(percent % 10).copied()).chain(row[60..].iter().copied()))
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    init();
    let asked = get(STAY) == ASKED;
    put(STAY, 0);
    let mut stay = asked | crashed_too_often();
    // The app has drawn the start of it already, with more words than fit here.
    let mut scene = Scene { sun: climb::place(0, 1), waiting: false };
    let mut boot = count_start() ^ 0xB007;
    let mut shown = asked;
    lcd::init();
    loop {
        // The Wi-Fi board starts on the same supply and pulls it down for a
        // moment, which can make the flash or the key read wrong.
        while !stay {
            if get(PIN0) & S != 0 && Header::parse(flash::read(APP_PAGE, 32)).is_ok_and(|h| intact(&h)) {
                jump(APP)
            }
            stay = now() > 500
        }
        stay = false;
        if !shown {
            shown = true;
            scene = Scene::new(true)
        }
        take_program(boot, &mut scene);
        boot = boot.wrapping_add(1);
    }
}

/// Returns to start over, and leaves by starting the new app.
fn take_program(boot: u16, scene: &mut Scene) {
    let mut link = Link::<FromBoot, ToBoot, 2>::new(boot);
    let mut out = |b: &[u8]| send(b);
    let mut taking: Option<(Header, u32)> = None;
    let mut heard = now();
    let _ = link.send(FromBoot::Bootloader);
    loop {
        feed();
        scene.wait();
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
                if scene.waiting || scene.sun != climb::place(0, 1) {
                    *scene = Scene::new(false)
                }
            }
            ToBoot::UpdateChunk { at, data } => {
                let Some((h, done)) = &mut taking else {
                    continue;
                };
                if at != *done || *done + data.len() as u32 > h.len || data.is_empty() {
                    continue;
                }
                *done += data.len() as u32;
                // The board is silent until this is confirmed, so nothing it
                // says is missed while drawing.
                scene.show(*done, h.len);
                // Confirm first: erasing takes longer than the board waits.
                link.poll(now(), &mut out);
                sent();
                let mut page = Page([0xFF; PAGE]);
                page.0[..data.len()].copy_from_slice(&data);
                if store(APP + at, &page).is_err() {
                    return;
                }
                heard = now();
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
