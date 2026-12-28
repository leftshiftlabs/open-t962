//! Runs the oven's real bootloader and app against the Wi-Fi board's real code.
//! Build them first with `python3 tools/oven.py build`.

use serde_json::Value;
use std::collections::VecDeque;
use t962_chip::{Chip, Key};
use t962_link::image::{HEADER, Header};
use t962_link::{Activity, Fault};
use t962_portal::{Body, Hub, Staging};

const BUILT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../oven/target/");
const ON_CHIP: usize = 0x4000;

fn built(name: &str) -> Vec<u8> {
    std::fs::read(format!("{BUILT}{name}")).expect("run python3 tools/oven.py build first")
}

/// Where the app's variables end in RAM: the end of the last section that takes
/// up memory but no space in the file.
fn variables_end() -> usize {
    let elf = built("lpc2134/release/app");
    let word = |at: usize| u32::from_le_bytes(elf[at..at + 4].try_into().unwrap()) as usize;
    let sections = (0..word(48) & 0xFFFF).map(|i| word(32) + i * 40);
    let end = sections.filter(|&s| word(s + 4) == 8).map(|s| word(s + 12) + word(s + 20)).max();
    end.unwrap() - 0x4000_0000
}

#[derive(Default)]
struct Staged(Option<Header>, Vec<u8>);

impl Staging for Staged {
    fn read(&mut self, at: u32, buf: &mut [u8]) {
        buf.copy_from_slice(&self.1[at as usize..][..buf.len()])
    }
    fn header(&self) -> Option<Header> {
        self.0
    }
}

struct Rig {
    chip: Chip,
    hub: Hub,
    staged: Staged,
    wire: VecDeque<u8>,
}

impl Rig {
    fn new() -> Self {
        Self::with(&built("oven-flash.img"))
    }

    fn with(flash: &[u8]) -> Self {
        let mut hub = Hub::new(|| 0x1234_5678);
        hub.start();
        Rig { chip: Chip::new(flash), hub, staged: Staged::default(), wire: VecDeque::new() }
    }

    /// Serial bytes take as long as they do at 115200 baud.
    fn ms(&mut self, n: u32) {
        for _ in 0..n {
            let k = self.wire.len().min(11);
            self.chip.incoming(self.wire.drain(..k));
            self.chip.ms();
            if self.chip.bus.now % 10 == 0 {
                for b in std::mem::take(&mut self.chip.bus.tx) {
                    self.hub.receive(b, &self.staged)
                }
                let wire = &mut self.wire;
                self.hub.poll(self.chip.bus.now, &mut self.staged, &mut |b| wire.extend(b));
                self.hub.changes();
                self.hub.commands();
            }
        }
        assert_eq!(self.chip.bus.faults, [""; 0]);
    }

    fn until(&mut self, limit: u32, what: impl Fn(&Self) -> bool) -> u32 {
        let from = self.chip.bus.now;
        while !what(self) {
            assert!(self.chip.bus.now - from < limit, "took over {limit} ms");
            self.ms(10)
        }
        self.chip.bus.now - from
    }

    fn ready(&mut self) {
        self.until(5000, |r| r.hub.oven_alive() && r.hub.ready().is_ok());
    }

    fn press(&mut self, k: Key) {
        self.chip.bus.down.push(k);
        self.ms(60);
        self.chip.bus.down.clear();
        self.ms(200);
    }

    fn ask(&mut self, method: &str, path: &str, body: &str) -> (u16, Value) {
        let key = self.hub.password.clone().unwrap_or_default();
        let r = self.hub.handle(&t962_portal::Request {
            api_key: &key,
            ..t962_sim::request(method, path, body.as_bytes())
        });
        let b = match r.body {
            Body::Bytes(b) => b,
            Body::List(l) => self.hub.whole(l),
            _ => panic!("{path}"),
        };
        (r.status, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    fn flash(&mut self, file: &[u8]) {
        let h = t962_link::image::check(file).unwrap();
        self.staged = Staged(Some(h), file[HEADER..].to_vec());
        self.hub.ready().unwrap();
        self.hub.update_oven(h);
    }

    /// Memory never reached above the variables. The start-up code fills it with
    /// 0xA5. Deep calls can skip over some, so gaps further up don't count.
    fn stack_left(&self) -> usize {
        let stack = &self.chip.bus.ram[variables_end()..];
        stack.chunks(4).take_while(|w| *w == [0xA5; 4]).count() * 4
    }

    fn picture(&self, name: &str) {
        if let Ok(dir) = std::env::var("PICTURES") {
            std::fs::write(format!("{dir}/{name}.pgm"), self.chip.picture()).unwrap()
        }
    }
}

/// The same program under another version number.
fn version(v: [u8; 3]) -> Vec<u8> {
    let file = built("oven.t962");
    let mut new = Header::new(v, &file[HEADER..]).to_bytes().to_vec();
    new.extend(&file[HEADER..]);
    new
}

#[test]
fn starts_and_shows_every_kind_of_screen() {
    let mut r = Rig::new();
    r.ready();
    assert_eq!(r.chip.bus.heater_ms, 1, "only before the first instruction");
    r.ms(1500);
    r.picture("boot");
    r.ms(2500);
    r.picture("home");
    for (k, name) in [(Key::F2, "curves"), (Key::S, "home2"), (Key::F1, "bake"), (Key::S, "baking"), (Key::S, "stopped"), (Key::F2, "curves2"), (Key::F4, "change"), (Key::S, "shape"), (Key::F4, "shape2"), (Key::F1, "change2"), (Key::F3, "dots"), (Key::F1, "change3"), (Key::F2, "name"), (Key::F4, "name2")] {
        r.press(k);
        r.ms(500);
        r.picture(name);
    }
    assert_eq!(r.chip.bus.watchdog_resets, 0);
    println!("stack left {}", r.stack_left());
    assert!(r.stack_left() > 1000, "{}", r.stack_left());
}

#[test]
fn wifi_pages_fit_in_memory() {
    use t962_link::{Found, Net, NetState};
    let mut r = Rig::new();
    r.ready();
    r.press(Key::S);
    r.hub.net_changed(Net { state: NetState::Online, ssid: "A name of thirty-two characters!".try_into().unwrap(), ip: [192, 168, 100, 142], bars: 3, ..Default::default() });
    let look = |r: &mut Rig, k, name| {
        r.press(k);
        r.ms(400);
        r.picture(name);
    };
    look(&mut r, Key::F4, "wifi");
    look(&mut r, Key::F3, "qr");
    r.press(Key::S);
    look(&mut r, Key::F4, "password");
    r.press(Key::S);
    r.press(Key::F2);
    let one = |i: u8| Found { ssid: format!("Workshop number {}", i as char).as_str().try_into().unwrap(), bars: 2, locked: true };
    r.hub.net_found((b'a'..b'j').map(one).collect());
    r.ms(1500);
    r.picture("networks");
    r.press(Key::F4);
    look(&mut r, Key::F1, "typing");
    // The highlight goes to the last row, then to Back.
    for k in [Key::F3, Key::F3, Key::F3, Key::F1, Key::S, Key::S] {
        r.press(k);
    }
    r.hub.net_changed(Net { state: NetState::PhoneSetup, ssid: "T962".try_into().unwrap(), ip: [192, 168, 4, 1], bars: 4, setup_password: "ABCD2345".try_into().unwrap() });
    r.ms(500);
    r.press(Key::F3);
    r.ms(1500);
    r.picture("phone");
    r.press(Key::S);
    r.press(Key::S);
    look(&mut r, Key::F3, "settings");
    for _ in 0..9 {
        r.press(Key::F2);
    }
    look(&mut r, Key::F4, "about");
    println!("stack left {}", r.stack_left());
    assert!(r.stack_left() > 1000, "{}", r.stack_left());
    assert_eq!(r.chip.bus.watchdog_resets, 0);
}

#[test]
fn the_web_page_shows_what_the_display_shows() {
    let mut r = Rig::new();
    r.ready();
    let look = |r: &mut Rig| {
        let key = r.hub.password.clone().unwrap_or_default();
        let ask = t962_portal::Request { api_key: &key, ..t962_sim::request("GET", "/api/v1/screen", b"") };
        let reply = r.hub.handle(&ask);
        let Body::Bytes(b) = reply.body else { panic!() };
        (reply.status, b)
    };
    assert_eq!(look(&mut r).0, 202);
    r.ms(700);
    for key in ["", "F3", "F3", "F2", "S"] {
        if !key.is_empty() {
            assert_eq!(r.ask("POST", "/api/v1/key", &format!(r#"{{"key":"{key}"}}"#)).0, 202);
        }
        r.ms(300);
        let mut wrong = 0;
        let same = (0..60).any(|_| {
            r.ms(50);
            let (status, px) = look(&mut r);
            wrong = (0..8192).filter(|i| {
                let (x, y) = (i % 128, i / 128);
                (px[y / 8 * 128 + x] >> (y % 8) & 1 != 0) != r.chip.lit(x, y)
            }).count();
            status == 200 && wrong == 0
        });
        assert!(same, "after {key:?}, {wrong} dots differ");
        r.picture(&format!("mirror {key}"));
    }
    println!("stack left {}", r.stack_left());
    assert!(r.stack_left() > 1000);
    assert_eq!(r.chip.bus.watchdog_resets, 0);
}

/// Several minutes: `cargo test -p t962-chip -- --ignored`
#[test]
#[ignore]
fn runs_a_whole_solder_curve() {
    let mut r = Rig::new();
    r.ready();
    assert_eq!(r.ask("POST", "/api/v1/start", r#"{"profile":1}"#).0, 202);
    r.ms(2000);
    assert_eq!(r.hub.status.activity, Activity::Reflow);
    let (mut top, mut off, mut behind, mut full) = (0, 0, 0, 0);
    while r.hub.status.activity == Activity::Reflow {
        r.ms(1000);
        let s = r.hub.status;
        top = top.max(s.temp10);
        // The oven can't cool as fast as the last part asks.
        if (60..200).contains(&s.elapsed) {
            let by = (s.temp10 - s.aim.unwrap_or(0) as i16 * 10).abs();
            // At full heat it's the oven that is slow. The elements take their
            // time, so it still is for a few seconds after that.
            if s.heat == 100 {
                full = s.elapsed
            }
            if s.elapsed > full + 5 { off = off.max(by) } else { behind = behind.max(by) }
        }
        if s.elapsed % 30 == 0 {
            println!("{:4} s aim {:?} temp {} heat {} fan {}", s.elapsed, s.aim, s.temp10, s.heat, s.fan);
        }
    }
    r.ms(1500);
    r.picture("done");
    println!("{}", r.ask("GET", "/api/v1/runs", "").1);
    println!("top {top}, off by up to {off}, {behind} at full heat");
    assert_eq!(r.hub.status.fault, None);
    assert!((2300..2500).contains(&top));
    assert!(off < 100 && behind < 150);
}

#[test]
fn bakes_when_asked_and_stops_when_told() {
    let mut r = Rig::new();
    r.ready();
    assert_eq!(r.ask("POST", "/api/v1/bake", r#"{"temp":60,"minutes":5}"#).0, 202);
    r.until(60_000, |r| r.chip.bus.oven.temp > 45.0);
    let (mut asked, before) = (0, r.chip.bus.heater_ms);
    for _ in 0..600 {
        r.ms(50);
        asked += r.hub.status.heat as u32;
    }
    let (asked, got) = (asked / 2, r.chip.bus.heater_ms - before);
    println!("heater on for {got} ms, asked for {asked}");
    assert!(asked > 500 && got.abs_diff(asked) < 100);
    let s = r.hub.status;
    assert_eq!((s.activity, s.aim), (Activity::Bake, Some(60)));
    assert!((580..640).contains(&s.temp10), "{s:?}");
    assert!((s.left10 - s.right10 - 20).abs() <= 10, "{s:?}");
    assert_eq!(r.ask("POST", "/api/v1/stop", "").0, 202);
    r.ms(300);
    let heated = r.chip.bus.heater_ms;
    r.ms(2000);
    assert_eq!(r.chip.bus.heater_ms, heated);
    assert_eq!(r.hub.status.fan, 100);
}

#[test]
fn the_fan_turns_for_long_enough_to_move_air() {
    let mut r = Rig::new();
    r.ready();
    r.ask("POST", "/api/v1/bake", r#"{"temp":100,"minutes":5}"#);
    r.ms(5000);
    assert!(r.chip.bus.fan_turns.is_empty(), "{:?}", r.chip.bus.fan_turns);
    assert_eq!(r.ask("PATCH", "/api/v1/settings", r#"{"fanMinimum":77}"#).0, 200);
    r.ms(2000);
    r.chip.bus.fan_turns.clear();
    r.ms(10_000);
    let turns = &r.chip.bus.fan_turns;
    println!("{turns:?}");
    assert!((3900..=4100).contains(&turns.iter().sum::<u32>()));
    assert!(turns[1..turns.len() - 1].iter().all(|&n| n >= 99), "{turns:?}");
}

#[test]
fn a_cut_off_sensor_switches_the_heater_off() {
    let mut r = Rig::new();
    r.ready();
    r.ask("POST", "/api/v1/bake", r#"{"temp":100,"minutes":5}"#);
    r.ms(5000);
    assert!(r.chip.bus.heater_ms > 3000);
    r.chip.bus.sensors[1] = Some(1023);
    r.until(1500, |r| r.hub.status.fault == Some(Fault::RightSensor));
    let heated = r.chip.bus.heater_ms;
    r.ms(3000);
    r.picture("fault");
    assert_eq!(r.chip.bus.heater_ms, heated);
    assert!(r.chip.bus.beeper_ms > 1000);
    assert_ne!(r.ask("POST", "/api/v1/bake", r#"{"temp":100,"minutes":5}"#).0, 202);
    r.chip.bus.sensors[1] = None;
    r.press(Key::S);
    r.ms(500);
    assert_eq!(r.hub.status.fault, None);
}

#[test]
fn a_hung_program_loses_the_heater_then_restarts() {
    for interrupts in [true, false] {
        let mut r = Rig::new();
        r.ready();
        r.ask("POST", "/api/v1/bake", r#"{"temp":100,"minutes":5}"#);
        r.ms(4000);
        // An endless loop in place of the program.
        r.chip.bus.ram[0x3000..0x3004].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes());
        use armv4t_emu::{Mode, reg};
        let psr = 0x1F | if interrupts { 0 } else { 0x80 };
        r.chip.cpu.reg_set(Mode::User, reg::PC, 0x4000_3000);
        r.chip.cpu.reg_set(Mode::User, reg::CPSR, psr);
        let heated = r.chip.bus.heater_ms;
        r.until(2500, |r| r.chip.bus.watchdog_resets == 1);
        let limit = if interrupts { 650 } else { 2100 };
        assert!(r.chip.bus.heater_ms - heated < limit);
        r.until(5000, |r| r.hub.status.activity != Activity::Bake && r.hub.oven_alive());
        let heated = r.chip.bus.heater_ms;
        r.ms(1000);
        assert_eq!(r.chip.bus.heater_ms, heated);
    }
}

#[test]
fn settings_and_curves_survive_power_cuts() {
    let mut r = Rig::new();
    r.ready();
    assert_eq!(r.ask("PUT", "/api/v1/profiles/1/oven", "").0, 200);
    r.until(1500, |r| r.hub.slots[0].is_some());
    let kept = r.hub.slots.clone();
    for i in 0..12 {
        let beep = format!(r#"{{"finishBeep":{}}}"#, i as f32 / 10.0);
        assert_eq!(r.ask("PATCH", "/api/v1/settings", &beep).0, 200);
        r.ms(2600);
        if i == 9 {
            // This change is lost halfway through being written.
            r.chip.bus.cut_after = Some(2);
            r.ask("PATCH", "/api/v1/settings", r#"{"finishBeep":20}"#);
            r.until(3000, |r| r.chip.bus.off);
        }
        r.chip.power_cycle();
        r.hub.settings = [-1; 6];
        r.hub.slots = Default::default();
        r.until(6000, |r| r.hub.settings[1] == i && r.hub.slots == kept);
        r.ready();
    }
    assert!(r.chip.bus.erases <= 4, "{}", r.chip.bus.erases);
}

#[test]
fn starts_on_the_curve_picked_last() {
    let started = |r: &mut Rig| {
        r.press(Key::S);
        r.ms(500);
        let run = r.ask("GET", "/api/v1/status", "").1["run"]["name"].clone();
        r.press(Key::S);
        r.press(Key::S);
        run
    };
    let mut r = Rig::new();
    r.ready();
    assert_eq!(r.ask("PUT", "/api/v1/profiles/2/oven", "").0, 200);
    r.until(1500, |r| r.hub.slots[0].is_some());
    // The start-up picture takes the first key.
    r.ms(6000);
    // The line above the first is the last one, which is the profile.
    for k in [Key::F2, Key::F2, Key::S] {
        r.press(k)
    }
    r.ms(1500);
    r.chip.power_cycle();
    r.ms(8000);
    assert_eq!(started(&mut r), "Leaded 63/37");

    // Looking at another one without picking it changes nothing.
    r.ms(1500);
    for k in [Key::F2, Key::F3] {
        r.press(k)
    }
    r.ms(1500);
    r.chip.power_cycle();
    r.ms(8000);
    assert_eq!(started(&mut r), "Leaded 63/37");
}

#[test]
fn updates_itself_without_letting_go_of_the_heater() {
    let mut r = Rig::new();
    r.ready();
    r.flash(&version([9, 8, 7]));
    r.ms(3000);
    r.picture("updating");
    let took = 3000 + r.until(60_000, |r| r.hub.oven_version == Some([9, 8, 7]));
    println!("update took {took} ms");
    r.ms(4000);
    r.picture("updated");
    assert_eq!(r.hub.updated, Some(true));
    assert_eq!(r.chip.bus.heater_ms, 1);
    let mut again = version([9, 8, 7]);
    again.truncate(HEADER);
    assert_eq!(r.chip.bus.flash[ON_CHIP..][..HEADER], again);
}

/// The bootloader draws without fonts or a frame buffer. It has to match.
#[test]
fn the_bootloader_draws_the_same_picture_as_the_app() {
    use t962_link::climb::place;
    use t962_ui::gfx::{Align::*, BOLD, Fb, SMALL};
    let wrong = |r: &Rig, words: [&str; 2], sun: i32, percent: Option<u32>| {
        let mut fb = Fb::new();
        t962_ui::climbing(&mut fb, sun);
        fb.label(&BOLD, words[0], 2, 10, Left);
        fb.label(&SMALL, words[1], 2, 21, Left);
        if let Some(p) = percent {
            fb.label(&BOLD, format_args!("{p}%"), 126, 10, Right);
        }
        let dots = (0..64 * 128).map(|i| (i % 128, i / 128));
        dots.filter(|&(x, y)| (fb.px[y / 8][x] >> (y % 8) & 1 != 0) != r.chip.lit(x, y)).collect::<Vec<_>>()
    };
    let mut r = Rig::new();
    r.ready();
    let file = version([9, 8, 7]);
    let len = (file.len() - HEADER) as u32;
    r.flash(&file);
    for part in 1..=6 {
        // Between two pieces nothing is being drawn.
        r.until(20_000, |r| r.hub.oven_update.is_some_and(|(_, done)| (len * part / 8..len).contains(&done)));
        let closest = (0..60).map(|_| {
            r.ms(1);
            // The board may be a few pieces ahead of what is drawn.
            let done = r.hub.oven_update.unwrap().1;
            let ahead = (0..12).map(|i| {
                let d = done + 512 - i * 256;
                wrong(&r, ["Updating oven", "Leave it plugged in"], place(d, len), Some(d * 100 / len))
            });
            ahead.min_by_key(Vec::len).unwrap()
        });
        let closest = closest.min_by_key(Vec::len).unwrap();
        r.picture(&format!("climb{part}"));
        assert!(closest.is_empty(), "part {part}: {closest:?}");
    }

    // With no program and no board it says so, and the sun walks to and fro.
    let mut flash = built("oven-flash.img");
    flash[ON_CHIP..][..HEADER].fill(0xFF);
    let mut r = Rig::with(&flash);
    let mut suns = Vec::new();
    for _ in 0..80 {
        for _ in 0..203 {
            r.chip.ms()
        }
        suns.extend((0..128).find(|&s| wrong(&r, ["Waiting", "for Wi-Fi board"], s, None).is_empty()));
        if suns.len() == 40 {
            r.picture("waiting")
        }
    }
    println!("sun at {suns:?}");
    assert!(suns.len() > 60 && suns.iter().any(|s| *s < 12) && suns.iter().any(|s| *s > 115));
    assert_eq!(r.chip.bus.heater_ms, 1);
}

#[test]
fn an_update_finishes_after_a_power_cut() {
    for pages in [0, 1, 150] {
        let mut r = Rig::new();
        r.ready();
        r.flash(&version([2, 0, 0]));
        r.chip.bus.cut_after = Some(pages);
        r.until(60_000, |r| r.chip.bus.off);
        r.ms(1000);
        r.chip.power_cycle();
        r.until(60_000, |r| r.hub.oven_version == Some([2, 0, 0]));
        assert!(r.chip.bus.heater_ms - r.chip.bus.floating_ms == 0);
    }
}

/// The Wi-Fi board starts on the same supply and pulls it down for a moment.
#[test]
fn a_weak_start_goes_straight_to_the_app() {
    let mut r = Rig::new();
    r.ready();
    let erases = r.chip.bus.erases;
    let start = |r: &mut Rig, weak: u32, key: u32, limit: u32| {
        r.chip.power_cycle();
        r.hub = Hub::new(|| 0x1234_5678);
        r.hub.start();
        let now = r.chip.bus.now;
        r.chip.bus.weak_until = now + weak;
        r.chip.bus.down.push(Key::S);
        r.ms(key);
        r.chip.bus.down.clear();
        r.until(limit, |r| r.hub.oven_version.is_some());
    };
    let file = built("oven.t962");
    r.staged = Staged(Header::parse(&file).ok(), file[HEADER..].to_vec());
    for (weak, key) in [(0, 10), (300, 10), (10, 300), (300, 300)] {
        start(&mut r, weak, key, 1500);
        assert_eq!((r.hub.updated, r.chip.bus.erases), (None, erases), "{weak} {key}");
    }
    // Without a board to ask, it tries again by itself.
    r.staged = Staged::default();
    start(&mut r, 3000, 10, 7000);
    start(&mut r, 0, 3000, 7000);
    assert_eq!(r.chip.bus.erases, erases);
}

#[test]
fn an_app_that_keeps_crashing_can_be_replaced() {
    let mut flash = built("oven-flash.img");
    // Its first instruction jumps to itself.
    let mut app = vec![0; 256];
    app[..4].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes());
    app[32..36].copy_from_slice(&0x4100u32.to_le_bytes());
    flash[ON_CHIP..][..HEADER].copy_from_slice(&Header::new([1, 0, 0], &app).to_bytes());
    flash[ON_CHIP + 256..][..256].copy_from_slice(&app);
    let mut r = Rig::with(&flash);
    r.staged = Staged(None, Vec::new());
    r.until(20_000, |r| r.chip.bus.watchdog_resets == 3);
    r.ms(1000);
    let file = built("oven.t962");
    let header = Header::parse(&file).unwrap();
    r.staged = Staged(Some(header), file[HEADER..].to_vec());
    r.until(60_000, |r| r.hub.oven_version == Some(header.version));
    assert!(r.chip.bus.watchdog_resets <= 4, "it may try the old one again first");
}

/// The board's wires to the chip, one of them cut off now and then.
struct Wires<'a> {
    chip: &'a mut Chip,
    baud: u32,
    got: VecDeque<u8>,
    /// The power fails after this many milliseconds.
    cut: Option<u32>,
}

impl<'a> Wires<'a> {
    fn new(chip: &'a mut Chip) -> Self {
        Wires { chip, baud: t962_link::BAUD, got: VecDeque::new(), cut: None }
    }

    fn ms(&mut self) {
        if self.cut == Some(0) {
            self.chip.bus.off = true
        }
        self.cut = self.cut.map(|n| n.saturating_sub(1));
        self.chip.ms();
        let said = std::mem::take(&mut self.chip.bus.tx);
        if self.chip.bus.baud.abs_diff(self.baud) < self.baud / 50 {
            self.got.extend(said)
        } else {
            self.got.extend(said.iter().map(|b| b ^ 0x5A))
        }
    }
}

impl t962_portal::Wires for Wires<'_> {
    async fn restart(&mut self, boot_rom: bool, baud: u32) {
        self.baud = baud;
        self.chip.bus.isp = boot_rom;
        self.wait(10).await;
        self.chip.reset();
        self.wait(200).await;
        self.chip.bus.isp = false;
        self.got.clear();
    }
    async fn speed(&mut self, baud: u32) {
        self.baud = baud
    }
    async fn send(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(self.baud as usize / 10_000) {
            if self.chip.bus.isp_mode.is_some() && self.chip.bus.baud == 0 {
                self.chip.bus.baud = self.baud
            }
            self.chip.incoming(part.iter().copied());
            self.ms()
        }
    }
    async fn byte(&mut self, ms: u32) -> Option<u8> {
        for _ in 0..ms {
            if !self.got.is_empty() {
                break;
            }
            self.ms()
        }
        self.got.pop_front()
    }
    async fn wait(&mut self, ms: u32) {
        (0..ms).for_each(|_| self.ms())
    }
}

/// Nothing here ever waits for anything else.
fn now<T>(f: impl Future<Output = T>) -> T {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match std::pin::pin!(f).poll(&mut cx) {
        std::task::Poll::Ready(t) => t,
        _ => panic!("waited"),
    }
}

/// An oven with the first bootloader, which had no number.
fn first_boot() -> Vec<u8> {
    let mut flash = built("oven-flash.img");
    flash[0x1FFC..0x2000].fill(0xFF);
    flash
}

impl Rig {
    /// Does what the board's main loop does.
    fn mend(&mut self) {
        if self.hub.needs_repair() {
            let how = now(t962_portal::repair(&mut Wires::new(&mut self.chip), &built("loader.bin"), &built("boot.bin")));
            self.hub.repaired(self.chip.bus.now, how)
        }
    }

    /// The board loses power too, and starts with what it had written.
    fn restart_board(&mut self, kept: &[(String, Vec<u8>)]) {
        self.hub = Hub::new(|| 0x1234_5678);
        kept.iter().for_each(|(k, v)| self.hub.load(k, v));
        self.hub.start();
        self.wire.clear();
        self.chip.bus.now = 0;
    }

    fn ask_for_new_boot(&mut self, cut_after: Option<u32>) {
        use t962_link::{Net, NetState};
        self.ready();
        self.hub.net_changed(Net { state: NetState::Online, ..Default::default() });
        self.ms(4000);
        self.press(Key::F3);
        for _ in 0..8 {
            self.press(Key::F2)
        }
        self.press(Key::F4);
        self.ms(400);
        self.picture("new loading screen offered");
        self.press(Key::F4);
        self.ms(400);
        self.picture("new loading screen");
        self.chip.bus.cut_after = cut_after;
        self.press(Key::F4);
    }
}

#[test]
fn replaces_its_own_bootloader() {
    let mut r = Rig::with(&first_boot());
    r.ask_for_new_boot(None);
    let saved = r.chip.bus.flash[0x2000..].to_vec();
    r.until(3000, |r| r.chip.bus.flash[..0x2000] == built("boot.bin"));
    r.ms(9000);
    assert!(r.chip.bus.flash[0x2000..] == saved);
    assert!(r.hub.oven_alive() && !r.hub.needs_repair());
    assert_eq!((r.chip.bus.heater_ms, r.chip.bus.watchdog_resets), (1, 0), "the heater's pin never floats");
    assert_eq!(r.ask("GET", "/api/v1/status", "").1["activity"], "idle");

    // Then there is nothing to offer.
    let erases = r.chip.bus.erases;
    r.ask_for_new_boot(None);
    r.ms(4000);
    assert_eq!(r.chip.bus.erases, erases);
    assert!(r.stack_left() > 1000, "{}", r.stack_left());
}

#[test]
fn an_update_brings_the_new_bootloader_along() {
    for (why, comes) in [("power", true), (t962_portal::DIPPED, false)] {
        let mut r = Rig::with(&first_boot());
        r.hub.reset = why.into();
        r.ready();
        r.flash(&version([9, 8, 7]));
        r.until(60_000, |r| r.hub.oven_version == Some([9, 8, 7]));
        r.ms(9000);
        assert_eq!(r.chip.bus.flash[..0x2000] == built("boot.bin"), comes, "{why}");
        assert_eq!(r.hub.updated, Some(true));
        assert_eq!((r.chip.bus.heater_ms, r.chip.bus.watchdog_resets), (1, 0));
        assert_eq!(r.ask("GET", "/api/v1/status", "").1["activity"], "idle");
        assert!(!r.hub.needs_repair());
    }
}

#[test]
fn the_board_repairs_a_bootloader_that_was_cut_off() {
    // After erasing, halfway, and with only page 0 missing.
    for pages in [0, 1, 15, 31] {
        let mut r = Rig::with(&first_boot());
        r.ask_for_new_boot(Some(pages));
        let saved = r.chip.bus.flash[0x2000..].to_vec();
        r.until(3000, |r| r.chip.bus.off);
        r.ms(500);
        r.chip.power_cycle();
        r.restart_board(&[("mend".into(), vec![1])]);
        assert!(r.chip.bus.isp_mode.is_some(), "it can't start by itself");
        r.ms(100);
        assert_eq!(r.ask("GET", "/api/v1/status", "").1["activity"], "repairing");
        let took = r.until(5000, |r| r.hub.needs_repair());
        r.mend();
        println!("heater pin floated for {} ms, {took} of them before the repair", r.chip.bus.floating_ms);
        assert!(r.chip.bus.floating_ms < 8000);
        r.until(8000, |r| r.hub.oven_alive());
        assert!(r.chip.bus.flash[..0x2000] == built("boot.bin") && r.chip.bus.flash[0x2000..] == saved);
        r.ms(1000);
        assert_eq!(r.ask("GET", "/api/v1/status", "").1["activity"], "idle");
        assert!(!r.hub.needs_repair());
    }
}

#[test]
fn a_repair_can_be_cut_off_too() {
    let mut whole = 0;
    let mut stopped = 0;
    for cut in (0..).map(|i| 50 + i * 370) {
        let mut flash = first_boot();
        flash[..0x2000].fill(0xFF);
        let mut chip = Chip::new(&flash);
        let mut wires = Wires { cut: Some(cut), ..Wires::new(&mut chip) };
        let boot = built("boot.bin");
        let how = now(t962_portal::repair(&mut wires, &built("loader.bin"), &boot));
        if how.is_ok() {
            whole = cut;
            break;
        }
        stopped += 1;
        chip.power_cycle();
        assert_eq!(now(t962_portal::repair(&mut Wires::new(&mut chip), &built("loader.bin"), &boot)), Ok(()));
        assert!(chip.bus.flash[..0x2000] == boot && chip.bus.flash[0x2000..] == flash[0x2000..]);
        assert_eq!(chip.bus.faults, [""; 0]);
    }
    println!("a repair takes {whole} ms, cut off at {stopped} points");
    assert!(stopped > 5 && whole < 9000);
}

#[test]
fn a_repair_leaves_a_healthy_oven_working() {
    // The power failed before the oven began, so there was nothing to repair.
    let mut r = Rig::with(&first_boot());
    r.restart_board(&[("mend".into(), vec![1])]);
    for _ in 0..800 {
        r.ms(10);
        assert!(!r.hub.needs_repair());
    }
    assert_eq!(r.ask("GET", "/api/v1/status", "").1["activity"], "idle");
    assert_eq!(r.chip.bus.heater_ms, 1);

    // The ISP pin gets the board in even if the chip would have started.
    let how = now(t962_portal::repair(&mut Wires::new(&mut r.chip), &built("loader.bin"), &built("boot.bin")));
    assert_eq!(how, Ok(()));
    assert!(r.chip.bus.flash[..0x2000] == built("boot.bin"));
    r.until(8000, |r| r.hub.oven_alive() && r.hub.status.activity == Activity::Idle);
}

#[test]
fn the_loader_reads_and_writes_the_whole_chip() {
    let old: Vec<u8> = (0..t962_chip::FLASH as u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    let mut c = Chip::new(&old);
    c.run_in_ram(&built("loader.bin"));
    let mut ask = |bytes: &[u8], want: usize| {
        c.bus.tx.clear();
        for part in bytes.chunks(11) {
            c.incoming(part.iter().copied());
            c.ms()
        }
        for _ in 0..30_000 {
            if c.bus.tx.len() >= want {
                break;
            }
            c.ms()
        }
        assert_eq!(c.bus.faults, [""; 0]);
        std::mem::take(&mut c.bus.tx)
    };
    let word = |n: u32| n.to_le_bytes();
    ask(&[], 1);
    assert_eq!(ask(b"?", 4), b"T962");
    let all = ask(&[b"R".as_slice(), &word(0), &word(0x20000)].concat(), 0x20004);
    assert_eq!(all[..0x20000], old);
    assert_eq!(all[0x20000..], word(t962_link::crc32(0, &old)));
    assert_eq!(ask(&[b"E".as_slice(), &word(0), &word(10)].concat(), 4), word(0));
    for at in [0, 0x1FF00] {
        let page: Vec<u8> = (0..=255).rev().collect();
        let w = [b"W".as_slice(), &word(at), &page, &word(t962_link::crc32(0, &page))].concat();
        assert_eq!(ask(&w, 4), word(0));
        let mut bad = w.clone();
        bad[9] ^= 1;
        assert_eq!(ask(&bad, 4), word(100));
        assert_eq!(ask(&w, 4), word(0), "writing the same again is harmless");
        let back = ask(&[b"R".as_slice(), &word(at), &word(256)].concat(), 260);
        assert_eq!(back[..256], page);
    }
    assert!(c.bus.heater_ms <= 1);
}
