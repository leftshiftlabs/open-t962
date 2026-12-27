//! The oven's own firmware: `t962-ui` and `t962-heat` with a display, keys,
//! sensors, a heater and the serial line to the Wi-Fi board around them.

#![no_std]
#![no_main]

mod saved;
mod tick;

use saved::Saved;
use t962_heat::{Heat, Plan, STEP_MS};
use t962_link::{FromOven, Link, ToOven, image::Header};
use t962_oven::*;
use t962_ui::{App, Fb, Key, Screen};

static mut PANEL: App = App::new();
static mut FRAME: Fb = Fb::new();
static mut LINK: Link<FromOven, ToOven, 4> = Link::new(0);

const FRAME_MS: u32 = 40;
/// What the factory firmware adds for the cold end of the thermocouples.
const ROOM: i32 = 200;

/// Settings 2 to 5 correct the sensors: gain in percent, offset in quarter degrees from 100.
fn degrees(raw: [u32; 2], settings: &[i32; 6]) -> [i32; 2] {
    let side = |raw: u32, s: &[i32]| ROOM + raw as i32 * s[0] / 100 + (s[1] - 100) * 5 / 2;
    [side(raw[0], &settings[2..4]), side(raw[1], &settings[4..6])]
}

fn plan(app: &App) -> Option<Plan> {
    match app.screen {
        Screen::Run => {
            let (c, s) = (app.run_curve(), app.run_ms as i32 / 1000);
            Some(Plan { aim: c.at(s) * 10, next: c.at(s + 10) * 10, peak: c.peak() * 10 })
        }
        Screen::Baking => {
            let t = app.bake_temp * 10;
            Some(Plan { aim: t, next: t, peak: t })
        }
        _ => None,
    }
}

/// Holding a key repeats it, on screens where it changes a number or moves along.
fn repeats(s: Screen) -> bool {
    matches!(s, Screen::Edit | Screen::Bake | Screen::Baking | Screen::Setup)
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    init();
    // The vectors have to be in RAM: the ones in flash belong to the bootloader.
    for i in 0..16 {
        put((0x4000_0000 + i * 4) as *mut u32, get((APP + i * 4) as *mut u32));
    }
    put(MEMMAP, 2);

    let (app, frame, link) = unsafe { (&mut *(&raw mut PANEL), &mut *(&raw mut FRAME), &mut *(&raw mut LINK)) };
    if let Ok(h) = Header::parse(flash::read(APP_PAGE, 32)) {
        app.version = h.version
    }
    let mut saved = Saved::load(app);
    *link = Link::new(count_start() ^ 0x5A5A);
    lcd::init();
    tick::start();

    let mut heat = Heat::new();
    let mut out = |b: &[u8]| send(b);
    let (mut sides, mut drive) = ([240; 2], t962_heat::Drive::default());
    let (mut last, mut stepped, mut drawn, mut checked) = (now(), now(), now(), now());
    let mut held = (0, now(), app.screen);
    let mut leave: Option<u32> = None;

    loop {
        feed();
        if !stack_whole() {
            crash()
        }
        let t = now();
        if t > 10_000 {
            put(CRASHES, NO_CRASHES)
        }

        while let Some(b) = tick::read() {
            if let Some(m) = link.receive(b) {
                let begin = matches!(m, ToOven::UpdateBegin(_));
                app.incoming(m);
                if begin && app.screen == Screen::Update && app.update.1 {
                    leave = Some(t + 300)
                }
            }
        }
        app.board_alive(link.alive());

        let (mut pressed, down) = tick::keys();
        if down != held.0 || app.screen != held.2 {
            held = (down, t + 500, app.screen);
        } else if repeats(app.screen) && down & !S != 0 && t.wrapping_sub(held.1) as i32 > 0 {
            held.1 = t + 120;
            pressed |= down & !S;
        }
        for (bit, key) in [(S, Key::S), (F1, Key::F1), (F2, Key::F2), (F3, Key::F3), (F4, Key::F4)] {
            if pressed & bit != 0 {
                app.key(key)
            }
        }

        if t - stepped >= STEP_MS {
            stepped = t;
            if let Some(raw) = tick::sensors() {
                sides = degrees(raw, &app.settings);
            }
            drive = heat.step(sides, plan(app), (app.settings[0] * 100 / 255) as u8).unwrap_or_else(|f| {
                app.raise(f);
                Default::default()
            });
            let mut s = app.status();
            [s.left10, s.right10] = sides.map(|t| t as i16);
            (s.heat, s.fan) = (drive.heat, drive.fan);
            link.tell(&FromOven::Status(s), &mut out);
        }

        let before = app.screen;
        app.advance(t - last, t - last, (sides[0] + sides[1]) / 2);
        last = t;
        if app.screen == Screen::Fault && held.2 != Screen::Fault {
            tick::beep(0b11111_000_11111_000_11111);
        } else if app.screen == Screen::Done && before != Screen::Done {
            tick::beep(1u32.checked_shl(app.settings[1] as u32).map_or(!0, |b| b - 1));
        }
        // A stop from any source counts at once, not at the next step.
        if !app.heating() {
            drive.heat = 0
        }
        tick::drive(drive.heat, drive.fan);

        while link.room() > 1
            && let Some(m) = app.outgoing()
        {
            let _ = link.send(m);
        }
        link.poll(t, &mut out);

        if t - drawn >= FRAME_MS {
            drawn = t;
            app.draw(frame);
            for (i, page) in frame.px.iter().enumerate() {
                lcd::row(i, 0, page.iter().copied())
            }
        }

        let settled = !app.heating() && !matches!(app.screen, Screen::Edit | Screen::Setup);
        if settled && drive.heat == 0 && t - checked > 1000 {
            checked = t;
            saved.update(app)
        }
        if leave.is_some_and(|at| t >= at) {
            sent();
            put(STAY, ASKED);
            jump(0)
        }
    }
}
