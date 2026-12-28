//! The oven's own firmware: `t962-ui` and `t962-heat` with a display, keys,
//! sensors, a heater and the serial line to the Wi-Fi board around them.

#![no_std]
#![no_main]

mod boot;
mod saved;
mod tick;

use saved::Saved;
use t962_heat::{Heat, STEP_MS};
use t962_link::{FromOven, Link, Mirror, ToOven, image::Header};
use t962_oven::*;
use t962_ui::{App, Fb, Key, Screen};

static mut PANEL: App = App::new();
static mut FRAME: Fb = Fb::new();
static mut LINK: Link<FromOven, ToOven, 4> = Link::new(0);
static mut MIRROR: Mirror = Mirror::new();

const FRAME_MS: u32 = 40;
/// What the factory firmware adds for the cold end of the thermocouples.
const ROOM: i32 = 200;

/// Settings 2 to 5 correct the sensors: gain in percent, offset in quarter degrees from 100.
fn degrees(raw: [u32; 2], settings: &[i32]) -> [i32; 2] {
    let side = |raw: u32, s: &[i32]| ROOM + raw as i32 * s[0] / 100 + (s[1] - 100) * 5 / 2;
    [side(raw[0], &settings[2..4]), side(raw[1], &settings[4..6])]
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
    let mirror = unsafe { &mut *(&raw mut MIRROR) };
    if let Ok(h) = Header::parse(flash::read(APP_PAGE, 32)) {
        app.version = h.version
    }
    app.new_boot = boot::is_newer();
    let mut saved = Saved::load(app);
    *link = Link::new(count_start() ^ 0x5A5A);
    lcd::init();
    tick::start();

    let mut heat = Heat::new();
    let mut out = |b: &[u8]| send(b);
    let (mut sides, mut drive) = ([240; 2], t962_heat::Drive::default());
    let (mut last, mut stepped, mut drawn, mut checked) = (now(), now(), now(), now());
    let mut held = (0, now(), app.screen);
    let mut seen = app.screen;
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
                if let ToOven::Watch(all) = m {
                    mirror.watch(all, t)
                }
                let begin = matches!(m, ToOven::UpdateBegin(_));
                app.incoming(m);
                if begin && app.screen == Screen::Update && app.update.1 {
                    leave = Some(t + 300)
                }
            }
        }
        if app.boot_go {
            boot::replace()
        }
        app.board_alive(link.alive());

        let (pressed, down) = tick::keys();
        let mut again = false;
        if down != held.0 {
            held = (down, t + 500, app.screen);
        } else if app.screen == held.2 && down != 0 && t.wrapping_sub(held.1) as i32 > 0 {
            held.1 = t + 120;
            again = true;
        }
        for (bit, key) in [(S, Key::S), (F1, Key::F1), (F2, Key::F2), (F3, Key::F3), (F4, Key::F4)] {
            if pressed & bit != 0 || again && down & bit != 0 && app.repeats(key) {
                app.key(key)
            }
        }

        if t - stepped >= STEP_MS {
            stepped = t;
            if let Some(raw) = tick::sensors() {
                sides = degrees(raw, &app.settings);
            }
            drive = heat.step(sides, app.plan(), app.fan_min()).unwrap_or_else(|f| {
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
        if app.screen == Screen::Fault && seen != Screen::Fault {
            tick::beep(0b11111_000_11111_000_11111);
        } else if app.screen == Screen::Done && before != Screen::Done {
            tick::beep(1u32.checked_shl(app.settings[1] as u32).map_or(!0, |b| b - 1));
        }
        seen = app.screen;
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
            for m in core::iter::from_fn(|| mirror.next(&frame.px, t)).take(2) {
                link.tell(&m, &mut out)
            }
        }

        let settled = !app.heating() && app.screen != Screen::Setup;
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
