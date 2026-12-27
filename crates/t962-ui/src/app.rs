use crate::gfx::{Fb, Pages};
use crate::profile::{BUILTIN, Curve};
use crate::typing::Typing;
use t962_heat::Plan;
use t962_link::heapless::{Deque, String, Vec};
use t962_link::{
    self as link, Activity, End, Fault, Found, FromOven, Net, NetState, News, PasswordKey, Refusal,
    SLOTS, Status, ToOven, UNIT,
};

pub const VERSION: link::Version = link::version(env!("CARGO_PKG_VERSION"));

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    F1,
    F2,
    F3,
    F4,
    S,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Boot,
    Home,
    Pick,
    Edit,
    Bake,
    Baking,
    Setup,
    About,
    Run,
    Done,
    Fault,
    Wifi,
    Networks,
    Typing,
    /// QR code for a phone, to set up Wi-Fi or to open the web page.
    Scan,
    Password,
    Update,
    Firmware,
}

pub struct Setting {
    pub name: &'static str,
    pub min: i32,
    pub max: i32,
}

pub const SETTINGS: [Setting; UNIT + 1] = [
    Setting {
        name: "Fan minimum",
        min: 0,
        max: 254,
    },
    Setting {
        name: "Finish beep",
        min: 0,
        max: 254,
    },
    Setting {
        name: "Left gain",
        min: 10,
        max: 190,
    },
    Setting {
        name: "Left offset",
        min: 0,
        max: 200,
    },
    Setting {
        name: "Right gain",
        min: 10,
        max: 190,
    },
    Setting {
        name: "Right offset",
        min: 0,
        max: 200,
    },
    Setting {
        name: "Degrees",
        min: 0,
        max: 1,
    },
];
/// Wi-Fi comes first, then the unit, the other settings, Firmware and About.
pub const SETUP_ROWS: usize = SETTINGS.len() + 3;

/// Which setting is on a row, from row 1.
pub(crate) fn setting(row: usize) -> usize {
    match row {
        1 => UNIT,
        _ => row - 2,
    }
}

fn celsius(f: i32) -> i32 {
    ((f - 32) * 10 + 9) / 18
}

pub const BAKE_MIN: i32 = 30;
pub const BAKE_MAX: i32 = 300;
const DISSOLVE_MS: u32 = 320;
const BOOT_MS: u32 = 3200;
pub const SAFE: i32 = 50;
pub const CONFIRM_MS: u32 = 4000;
/// A Wi-Fi board update that stops moving for this long has failed.
const UPDATE_MS: u32 = 15_000;

pub struct App {
    pub version: link::Version,
    pub screen: Screen,
    /// Milliseconds since power-up, for animation only.
    pub now: u32,
    pub entered: u32,
    /// Oven temperature in tenths of a degree.
    pub temp10: i32,
    pub fault: Fault,
    pub sel: usize,
    /// `sel` and `row` eased towards their targets, in 1/256 steps.
    pub sel_pos: i32,
    pub row: usize,
    pub row_pos: i32,
    /// The curve chosen before the list was opened, as [`App::mark`] gives it.
    was: usize,
    pub point: usize,
    /// The curve as it was before editing, or `None` for a new one.
    before: Option<link::Curve>,
    pub slots: [Option<link::Curve>; SLOTS],
    /// Curve sent over Wi-Fi for this run only.
    pub guest: Option<link::Curve>,
    pub settings: [i32; SETTINGS.len()],
    pub bake_temp: i32,
    pub bake_secs: i32,
    /// Whether + and - change the time instead of the temperature.
    pub bake_time: bool,
    pub bake_left_ms: i32,
    pub bake_hot: bool,
    pub run_ms: u32,
    pub ran_ms: u32,
    /// Measured temperature for each screen column reached so far.
    pub hist: [u16; 128],
    pub hist_len: usize,
    /// Whether the Wi-Fi board is answering.
    pub board: bool,
    pub board_version: link::Version,
    pub news: News,
    pub net: Net,
    pub net_at: u32,
    /// Whether Wi-Fi was opened from the home screen, not the menu.
    pub(crate) wifi_from_home: bool,
    pub found: Vec<Found, 10>,
    pub scanning: bool,
    pub net_row: usize,
    pub net_pos: i32,
    pub typing: Typing,
    pub password: Option<String<12>>,
    pub password_at: u32,
    pub rotate_asked: Option<u32>,
    /// Percent done, and whether it is the oven's own firmware.
    pub update: (u8, bool),
    update_at: u32,
    update_len: u32,
    out: Deque<FromOven, 4>,
    sync: usize,
    old: Pages,
    snapshot: bool,
    dissolve_from: Option<u32>,
}

impl App {
    pub const fn new() -> Self {
        App {
            version: VERSION,
            screen: Screen::Boot,
            now: 0,
            entered: 0,
            temp10: 240,
            fault: Fault::LeftSensor,
            sel: 0,
            sel_pos: 0,
            row: 0,
            row_pos: 0,
            was: 0,
            point: 0,
            before: None,
            slots: [const { None }; SLOTS],
            guest: None,
            settings: [8, 10, 100, 100, 100, 100, 0],
            bake_temp: 120,
            bake_secs: 3600,
            bake_time: false,
            bake_left_ms: 0,
            bake_hot: false,
            run_ms: 0,
            ran_ms: 0,
            hist: [0; 128],
            hist_len: 0,
            board: false,
            board_version: [0; 3],
            news: News::Unknown,
            net: Net {
                state: NetState::Off,
                ssid: String::new(),
                ip: [0; 4],
                bars: 0,
                setup_password: String::new(),
            },
            net_at: 0,
            wifi_from_home: false,
            found: Vec::new(),
            scanning: false,
            net_row: 0,
            net_pos: 0,
            typing: Typing::new(),
            password: None,
            password_at: 0,
            rotate_asked: None,
            update: (0, false),
            update_at: 0,
            update_len: 0,
            out: Deque::new(),
            sync: SYNCED,
            old: [[0; 128]; 8],
            snapshot: false,
            dissolve_from: None,
        }
    }

    /// Slot number behind a line of the curve list.
    pub fn slot(&self, i: usize) -> Option<usize> {
        let n = i.checked_sub(BUILTIN.len())?;
        (0..SLOTS).filter(|&s| self.slots[s].is_some()).nth(n)
    }

    /// Names a line of the curve list in a way that holds when others come and go.
    fn mark(&self, i: usize) -> usize {
        self.slot(i).map_or(i, |s| BUILTIN.len() + s)
    }

    /// The line a mark stands for, or the first if that curve is gone.
    fn place(&self, mark: usize) -> usize {
        match mark.checked_sub(BUILTIN.len()) {
            None => mark,
            Some(s) if self.slots[s].is_some() => BUILTIN.len() + self.slots[..s].iter().flatten().count(),
            _ => 0,
        }
    }

    fn used(&self) -> usize {
        BUILTIN.len() + self.slots.iter().flatten().count()
    }

    /// Lines in the curve list. "New curve" is the last while a slot is free.
    pub fn count(&self) -> usize {
        (self.used() + 1).min(BUILTIN.len() + SLOTS)
    }

    pub fn name(&self, i: usize) -> &str {
        match self.slot(i).and_then(|s| self.slots[s].as_ref()) {
            Some(c) => &c.name,
            None => BUILTIN.get(i).map_or("New curve", |b| b.name),
        }
    }

    pub fn curve(&self, i: usize) -> Curve<'_> {
        match self.slot(i).and_then(|s| self.slots[s].as_ref()) {
            Some(c) => Curve(&c.temps),
            None => Curve(BUILTIN.get(i).unwrap_or(&BUILTIN[0]).temps),
        }
    }

    pub fn melt(&self, i: usize) -> i32 {
        match self.slot(i).and_then(|s| self.slots[s].as_ref()) {
            Some(c) => c.melt as i32,
            None => BUILTIN.get(i).unwrap_or(&BUILTIN[0]).melt,
        }
    }

    pub fn run_curve(&self) -> Curve<'_> {
        match &self.guest {
            Some(c) => Curve(&c.temps),
            None => self.curve(self.sel),
        }
    }

    pub fn run_melt(&self) -> i32 {
        self.guest
            .as_ref()
            .map_or_else(|| self.melt(self.sel), |c| c.melt as i32)
    }

    fn new_curve(&mut self) {
        let Some(s) = self.slots.iter().position(Option::is_none) else {
            return;
        };
        let mut name = String::new();
        let _ = name.push_str("Mine ");
        let _ = name.push((b'1' + s as u8) as char);
        self.slots[s] = Some(link::Curve {
            name,
            melt: BUILTIN[0].melt as u16,
            temps: BUILTIN[0].temps.iter().copied().collect(),
        });
        self.sel = BUILTIN.len() + self.slots[..s].iter().flatten().count();
        self.before = None;
        self.point = 0;
        self.go(Screen::Edit);
    }

    /// Leaves the editor with the curve as it was.
    fn undo(&mut self) {
        if let Some(s) = self.slot(self.sel) {
            self.slots[s] = self.before.take();
        }
        self.sel = self.sel.min(self.used());
        self.go(Screen::Pick)
    }

    fn set_slot(&mut self, slot: usize, curve: Option<link::Curve>) {
        let held = self.slot(self.sel);
        let fresh = held.is_none() && self.sel >= BUILTIN.len();
        if self.screen == Screen::Edit && held == Some(slot) {
            self.before.clone_from(&curve)
        }
        self.slots[slot] = curve;
        if held.is_some_and(|h| self.slots[h].is_none()) || fresh {
            self.sel = 0;
            if self.screen == Screen::Edit {
                self.go(Screen::Pick)
            }
        } else if let Some(h) = held {
            self.sel = BUILTIN.len() + self.slots[..h].iter().flatten().count();
            let last = self.curve(self.sel).0.len() - 1;
            self.point = self.point.min(last);
        }
    }

    pub fn temp(&self) -> i32 {
        (self.temp10 + 5).div_euclid(10)
    }

    pub fn fahrenheit(&self) -> bool {
        self.settings[UNIT] == 1
    }

    /// The oven's temperature in the unit on show.
    pub fn temp_shown(&self) -> i32 {
        if self.fahrenheit() {
            (self.temp10 * 9 / 5 + 325).div_euclid(10)
        } else {
            self.temp()
        }
    }

    /// A set temperature in the unit on show. They are kept in whole °C, which
    /// can be a degree out in °F, so this prefers the multiple of 5 it came from.
    pub fn shown(&self, c: i32) -> i32 {
        if !self.fahrenheit() {
            return c;
        }
        let f = (c * 18 + 5) / 10 + 32;
        let five = (f + 2) / 5 * 5;
        if celsius(five) == c { five } else { f }
    }

    /// One press of - or +: 5 °C, or to the next 10 °F.
    fn step(&self, c: i32, up: bool, min: i32) -> i32 {
        let c = match (self.fahrenheit(), up) {
            (false, false) => c - 5,
            (false, true) => c + 5,
            (true, false) => celsius((self.shown(c) - 1) / 10 * 10),
            (true, true) => celsius((self.shown(c) / 10 + 1) * 10),
        };
        c.clamp(min, BAKE_MAX)
    }

    /// Temperature the oven should hold now, or `None` for heater off.
    pub fn setpoint(&self) -> Option<i32> {
        match self.screen {
            Screen::Run => Some(self.run_curve().at(self.run_ms as i32 / 1000)),
            Screen::Baking => Some(self.bake_temp),
            _ => None,
        }
    }

    /// The same for the heater control, which also looks ahead.
    pub fn plan(&self) -> Option<Plan> {
        let aim = self.setpoint()? * 10;
        let (next, peak) = match self.screen {
            Screen::Run => {
                let c = self.run_curve();
                (c.at(self.run_ms as i32 / 1000 + 10) * 10, c.peak() * 10)
            }
            _ => (aim, aim),
        };
        Some(Plan { aim, next, peak })
    }

    /// Slowest fan during a run, in percent.
    pub fn fan_min(&self) -> u8 {
        (self.settings[0] * 100 / 255) as u8
    }

    pub fn raise(&mut self, f: Fault) {
        self.fault = f;
        self.end(End::Fault, Screen::Fault);
    }

    fn say(&mut self, m: FromOven) {
        if self.board {
            let _ = self.out.push_back(m);
        }
    }

    pub fn heating(&self) -> bool {
        matches!(self.screen, Screen::Run | Screen::Baking)
    }

    fn end(&mut self, e: End, s: Screen) {
        if self.heating() {
            self.say(FromOven::Ended(e))
        }
        self.go(s)
    }

    fn stop(&mut self) {
        let s = if self.temp() > SAFE {
            Screen::Done
        } else {
            Screen::Home
        };
        self.end(End::Stopped, s)
    }

    pub(crate) fn go(&mut self, s: Screen) {
        self.screen = s;
        self.entered = self.now;
        self.dissolve_from = Some(self.now);
        self.snapshot = true;
    }

    pub fn start_run(&mut self) {
        self.run_ms = 0;
        self.ran_ms = 0;
        self.hist_len = 0;
        if self.board {
            let c = self.guest.clone().unwrap_or_else(|| link::Curve {
                name: self.name(self.sel).try_into().unwrap_or_default(),
                melt: self.melt(self.sel) as u16,
                temps: self.curve(self.sel).0.iter().copied().collect(),
            });
            self.say(FromOven::Started(c));
        }
        self.go(Screen::Run);
    }

    fn start_bake(&mut self) {
        self.bake_left_ms = self.bake_secs * 1000;
        self.bake_hot = false;
        self.ran_ms = 0;
        self.say(FromOven::BakeStarted {
            temp: self.bake_temp as u16,
            secs: self.bake_secs as u16,
        });
        self.go(Screen::Baking);
    }

    #[inline(never)]
    pub fn key(&mut self, k: Key) {
        use Key::*;
        use Screen::*;
        let asked = self.rotate_asked.take();
        let count = self.count();
        match (self.screen, k) {
            (Boot, _) => self.go(Home),
            (Home, F1) => {
                self.bake_time = false;
                self.go(Bake)
            }
            (Home, F2) => {
                self.was = self.mark(self.sel);
                self.go(Pick)
            }
            (Home, F3) => self.go(Setup),
            (Home, F4) if self.board => {
                self.wifi_from_home = true;
                self.go(Wifi)
            }
            // A second press of Back must not start the heater.
            (Home, S) if self.now.wrapping_sub(self.entered) < DISSOLVE_MS => {}
            (Home, S) => {
                self.guest = None;
                self.start_run()
            }
            (Pick, F1) => {
                self.sel = self.place(self.was);
                self.go(Home)
            }
            (Pick, F2) => self.sel = (self.sel + count - 1) % count,
            (Pick, F3) => self.sel = (self.sel + 1) % count,
            (Pick, S) if self.sel >= self.used() => self.new_curve(),
            (Pick, F4) => {
                if let Some(s) = self.slot(self.sel) {
                    self.before.clone_from(&self.slots[s]);
                    self.point = 0;
                    self.go(Edit)
                }
            }
            (Edit, F1) if self.point == 0 => self.undo(),
            (Edit, F1) => self.point = self.point.saturating_sub(1),
            (Edit, F2) => self.point = (self.point + 1).min(self.curve(self.sel).0.len() - 1),
            (Edit, F3 | F4) => {
                let Some(slot) = self.slot(self.sel) else {
                    return;
                };
                let v = self.step(self.curve(self.sel).0[self.point] as i32, k == F4, 20);
                if let Some(c) = &mut self.slots[slot] {
                    c.temps[self.point] = v as u16
                }
            }
            (Bake, F1) => self.go(Home),
            (Bake | Baking, F2) => self.bake_time = !self.bake_time,
            (Bake | Baking, F3 | F4) if !self.bake_time => {
                self.bake_temp = self.step(self.bake_temp, k == F4, BAKE_MIN)
            }
            (Bake, F3) => self.bake_secs = (self.bake_secs - 300).max(300),
            (Bake, F4) => self.bake_secs = (self.bake_secs + 300).min(5700),
            (Bake, S) => self.start_bake(),
            (Baking, F3) => self.bake_left_ms = (self.bake_left_ms - 300_000).max(0),
            (Baking, F4) => {
                self.bake_left_ms = (self.bake_left_ms + 300_000).min(5_700_000);
                self.bake_secs = self.bake_secs.max(self.bake_left_ms / 1000);
            }
            (Setup, F1) => self.row = self.row.saturating_sub(1),
            (Setup, F2) => self.row = (self.row + 1).min(SETUP_ROWS - 1),
            (Setup, F3) if self.row == 0 || self.row > SETTINGS.len() => {}
            (Setup, F3 | F4) => match self.row {
                0 => {
                    self.wifi_from_home = false;
                    self.go(Wifi)
                }
                r if r == SETTINGS.len() + 1 => self.go(Firmware),
                r if r > SETTINGS.len() => self.go(About),
                r => {
                    let i = setting(r);
                    let s = &SETTINGS[i];
                    let v = &mut self.settings[i];
                    *v = (*v + if k == F3 { -1 } else { 1 }).clamp(s.min, s.max);
                }
            },
            (Edit, S) => {
                if let Some(slot) = self.slot(self.sel) {
                    let curve = self.slots[slot].clone();
                    self.say(FromOven::Slot {
                        slot: slot as u8,
                        curve,
                    });
                }
                self.go(Home)
            }
            (Setup, S) => {
                self.say_settings();
                self.go(Home)
            }
            (Pick, S) => self.go(Home),
            (About | Firmware, S) => self.go(Setup),
            (Firmware, F1) if self.can_check() => self.say(FromOven::CheckUpdate),
            (Firmware, F4) if matches!(self.news, News::New(_)) => self.say(FromOven::InstallUpdate),
            (Run | Baking, S) => self.stop(),
            (Done | Fault, S) => {
                self.guest = None;
                self.go(Home)
            }
            (Wifi | Networks | Typing | Scan | Password, _) => self.wifi_key(k, asked),
            _ => {}
        }
    }

    /// Whether holding a key repeats it: only where it moves along or changes a
    /// number, never where it opens or leaves a screen.
    pub fn repeats(&self, k: Key) -> bool {
        use Key::*;
        match (self.screen, k) {
            (_, S) => false,
            (Screen::Edit, F1) => self.point > 0,
            (Screen::Edit, _) | (Screen::Bake | Screen::Baking, F3 | F4) => true,
            (Screen::Setup | Screen::Networks, F1 | F2) => true,
            (Screen::Setup, _) => self.row > 0 && self.row <= SETTINGS.len(),
            (Screen::Typing, F4) => !self.typing.choosing(),
            _ => false,
        }
    }

    /// Moves time on. `ui_ms` drives animation and `oven_ms` drives runs. They
    /// are equal on the oven and differ only in the simulator.
    pub fn advance(&mut self, ui_ms: u32, oven_ms: u32, temp10: i32) {
        self.now = self.now.wrapping_add(ui_ms);
        self.temp10 = temp10;
        self.sel_pos = ease_ring(
            self.sel_pos,
            self.sel as i32 * 256,
            self.count() as i32 * 256,
            ui_ms,
        );
        self.row_pos = ease(self.row_pos, self.row as i32 * 256, ui_ms);
        self.net_pos = ease(self.net_pos, self.net_row as i32 * 256, ui_ms);
        if self.rotate_asked.is_some_and(|t| self.now - t > CONFIRM_MS) {
            self.rotate_asked = None
        }
        if self.heating() {
            self.ran_ms = self.ran_ms.saturating_add(oven_ms);
        }
        match self.screen {
            Screen::Boot if self.now - self.entered > BOOT_MS => self.go(Screen::Home),
            Screen::Update if self.now - self.update_at > UPDATE_MS => self.board_updated(),
            Screen::Run => {
                self.run_ms += oven_ms;
                let secs = self.run_curve().secs();
                let col = (self.run_ms as i32 / 100 * 127 / (secs * 10)).min(127) as usize;
                while self.hist_len <= col {
                    self.hist[self.hist_len] = self.temp().clamp(0, 400) as u16;
                    self.hist_len += 1;
                }
                if self.run_ms as i32 >= secs * 1000 {
                    self.end(End::Finished, Screen::Done)
                }
            }
            Screen::Baking => {
                self.bake_hot |= self.temp() >= self.bake_temp - 2;
                if self.bake_hot {
                    self.bake_left_ms -= oven_ms as i32;
                    if self.bake_left_ms <= 0 {
                        self.end(End::Finished, Screen::Done)
                    }
                }
            }
            _ => {}
        }
    }

    fn settings_message(&self) -> FromOven {
        FromOven::Settings(core::array::from_fn(|i| self.settings[i] as i16))
    }

    fn say_settings(&mut self) {
        let v = self.settings_message();
        self.say(v);
        self.say(FromOven::Fahrenheit(self.fahrenheit()))
    }

    /// Call when the Wi-Fi board starts or stops answering.
    pub fn board_alive(&mut self, alive: bool) {
        if alive == self.board {
            return;
        }
        self.board = alive;
        self.out.clear();
        self.scanning = false;
        self.sync = if alive { 0 } else { SYNCED };
        if !alive {
            self.net = Net::default();
            self.news = News::Unknown;
            if matches!(
                self.screen,
                Screen::Networks | Screen::Typing | Screen::Scan | Screen::Password
            ) {
                self.go(Screen::Wifi)
            } else {
                self.board_updated()
            }
        }
    }

    fn board_updated(&mut self) {
        if self.screen == Screen::Update && !self.update.1 {
            self.go(Screen::Home)
        }
    }

    /// The next message for the Wi-Fi board.
    pub fn outgoing(&mut self) -> Option<FromOven> {
        if self.sync == SYNCED {
            return self.out.pop_front();
        }
        self.sync += 1;
        Some(match self.sync {
            1 => FromOven::Hello {
                protocol: link::PROTOCOL,
                version: self.version,
            },
            2 => self.settings_message(),
            3 => FromOven::Fahrenheit(self.fahrenheit()),
            n => FromOven::Slot {
                slot: n as u8 - 4,
                curve: self.slots[n - 4].clone(),
            },
        })
    }

    #[inline(never)]
    pub fn incoming(&mut self, m: ToOven) {
        match m {
            // The board says this when it starts, often too soon to be missed.
            ToOven::Hello { version, .. } => {
                self.board_version = version;
                self.sync = 0;
                self.board_updated()
            }
            ToOven::Net(n) => {
                if n.state != self.net.state {
                    self.net_at = self.now;
                    if self.screen == Screen::Scan
                        && matches!(n.state, NetState::Online | NetState::Joining)
                    {
                        self.go(Screen::Wifi)
                    }
                }
                self.net = n;
            }
            ToOven::Found { index, network } => match network {
                Some(n) => {
                    if index == 0 {
                        self.found.clear();
                        self.net_row = 0;
                    }
                    let _ = self.found.push(n);
                }
                None => {
                    if index == 0 {
                        self.found.clear();
                    }
                    self.scanning = false
                }
            },
            ToOven::Password(p) => {
                if p != self.password {
                    self.password_at = self.now;
                }
                self.password = p;
            }
            ToOven::Start(c) => {
                if let Some(r) = self.busy() {
                    self.say(FromOven::Refused(r))
                } else if !c.valid() {
                    self.say(FromOven::Refused(Refusal::BadCurve))
                } else {
                    self.guest = Some(c);
                    self.start_run()
                }
            }
            ToOven::Bake { temp, secs } => {
                let ok = (BAKE_MIN..=BAKE_MAX).contains(&(temp as i32))
                    && (60..=5700).contains(&secs);
                if let Some(r) = self.busy() {
                    self.say(FromOven::Refused(r))
                } else if !ok {
                    self.say(FromOven::Refused(Refusal::BadCurve))
                } else {
                    self.bake_temp = temp as i32;
                    self.bake_secs = secs as i32;
                    self.start_bake()
                }
            }
            ToOven::Stop => {
                if self.heating() {
                    self.stop()
                }
            }
            ToOven::Slot { slot, curve } => {
                if slot as usize >= SLOTS || self.heating() && self.guest.is_none() {
                    self.say(FromOven::Refused(Refusal::BadSlot))
                } else if curve.as_ref().is_some_and(|c| !c.valid()) {
                    self.say(FromOven::Refused(Refusal::BadCurve))
                } else {
                    self.set_slot(slot as usize, curve.clone());
                    self.say(FromOven::Slot { slot, curve })
                }
            }
            ToOven::Setting { index, value } => {
                if let Some(s) = SETTINGS.get(index as usize) {
                    self.settings[index as usize] = (value as i32).clamp(s.min, s.max);
                }
                self.say_settings()
            }
            ToOven::News(n) => {
                self.news = n;
                if n == News::NotInstalled && self.screen == Screen::Update && !self.update.1 {
                    self.go(Screen::Firmware)
                }
            }
            ToOven::BoardUpdate(p) => {
                if !self.heating() && self.screen != Screen::Fault {
                    self.update = (p.min(100), false);
                    self.update_at = self.now;
                    if self.screen != Screen::Update {
                        self.go(Screen::Update)
                    }
                }
            }
            ToOven::UpdateBegin(h) => {
                if let Some(r) = self.busy() {
                    self.say(FromOven::Refused(r))
                } else if h.check().is_err() {
                    self.say(FromOven::Refused(Refusal::BadImage))
                } else {
                    self.update = (0, true);
                    self.update_len = h.len;
                    self.go(Screen::Update)
                }
            }
            ToOven::UpdateChunk { at, data } => {
                if self.screen == Screen::Update {
                    let done = (at + data.len() as u32).min(self.update_len);
                    self.update.0 = (done * 100 / self.update_len.max(1)) as u8;
                }
            }
        }
    }

    pub(crate) fn can_check(&self) -> bool {
        self.board && self.net.state == NetState::Online && self.news != News::Checking
    }

    fn busy(&self) -> Option<Refusal> {
        match self.screen {
            Screen::Run | Screen::Baking | Screen::Update => Some(Refusal::Busy),
            Screen::Fault => Some(Refusal::Fault),
            _ => None,
        }
    }

    /// What the panel knows. The caller adds the sensors, heater and fan.
    pub fn status(&self) -> Status {
        let run = (self.run_ms / 1000) as u16;
        let bake = (self.bake_secs - self.bake_left_ms / 1000) as u16;
        let (activity, elapsed, total) = match self.screen {
            Screen::Run => (Activity::Reflow, run, self.run_curve().secs() as u16),
            Screen::Baking => (Activity::Bake, bake, self.bake_secs as u16),
            Screen::Fault => (Activity::Fault, 0, 0),
            Screen::Update => (Activity::Updating, 0, 0),
            _ if self.temp() > SAFE => (Activity::Cooling, 0, 0),
            _ => (Activity::Idle, 0, 0),
        };
        Status {
            activity,
            fault: (self.screen == Screen::Fault).then_some(self.fault),
            temp10: self.temp10 as i16,
            aim: self.setpoint().map(|t| t as u16),
            ran: (self.ran_ms / 1000).min(u16::MAX as u32) as u16,
            elapsed,
            total,
            ..Default::default()
        }
    }

    pub(crate) fn tell_password(&mut self, k: PasswordKey) {
        self.say(FromOven::Password(k))
    }

    pub(crate) fn tell(&mut self, m: FromOven) {
        self.say(m)
    }

    /// Draws the next frame. `fb` must still hold the previous one.
    pub fn draw(&mut self, fb: &mut Fb) {
        if self.snapshot {
            self.snapshot = false;
            self.old = fb.px;
        }
        fb.clear();
        self.scene(fb);
        if let Some(t0) = self.dissolve_from {
            let dt = self.now.wrapping_sub(t0);
            if dt >= DISSOLVE_MS {
                self.dissolve_from = None
            } else {
                fb.dissolve(&self.old, (dt * 64 / DISSOLVE_MS) as i32)
            }
        }
    }
}

const SYNCED: usize = 3 + SLOTS;

fn ease(v: i32, to: i32, ms: u32) -> i32 {
    let d = to - v;
    let step = d * ms.min(90) as i32 / 90;
    if step == 0 { v + d.signum() } else { v + step }
}

fn ease_ring(v: i32, to: i32, n: i32, ms: u32) -> i32 {
    let d = (to - v + n / 2).rem_euclid(n) - n / 2;
    ease(v, v + d, ms).rem_euclid(n)
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> App {
        let mut a = App::new();
        a.key(Key::S);
        a.now += DISSOLVE_MS;
        a
    }

    #[test]
    fn heater_is_only_asked_for_in_a_run_or_bake() {
        let mut a = home();
        for k in [Key::F1, Key::S] {
            assert_eq!(a.setpoint(), None);
            a.key(k);
        }
        assert_eq!(a.setpoint(), Some(120));
        a.key(Key::S);
        assert_eq!(a.setpoint(), None);
    }

    #[test]
    fn a_run_follows_the_curve_then_ends() {
        let mut a = home();
        a.key(Key::S);
        for _ in 0..2400 {
            a.advance(100, 100, 1000);
        }
        assert_eq!((a.screen, a.setpoint()), (Screen::Run, Some(245)));
        for _ in 0..1500 {
            a.advance(100, 100, 1000);
        }
        assert_eq!(
            (a.screen, a.setpoint(), a.hist_len),
            (Screen::Done, None, 128)
        );
    }

    #[test]
    fn a_fault_during_a_run_turns_the_heater_off() {
        let mut a = home();
        a.key(Key::S);
        assert!(a.setpoint().is_some());
        a.raise(Fault::LeftSensor);
        assert_eq!(a.setpoint(), None);
    }

    #[test]
    fn bake_timer_waits_for_the_oven_to_get_hot() {
        let mut a = home();
        a.key(Key::F1);
        a.key(Key::S);
        a.advance(1000, 1000, 240);
        assert_eq!(a.bake_left_ms, 3_600_000);
        a.advance(1000, 1000, 1190);
        assert_eq!(a.bake_left_ms, 3_599_000);
    }

    fn curve(name: &str, temps: &[u16]) -> link::Curve {
        link::Curve {
            name: name.try_into().unwrap(),
            melt: 183,
            temps: temps.iter().copied().collect(),
        }
    }

    fn random_message(h: u32) -> ToOven {
        let n = h >> 8;
        let c = curve("Any", &[(n % 400) as u16, 200, 50][..2 + (n % 2) as usize]);
        let name = ["Workshop", "A network with a long name 5G", "caf\u{e9} \u{4e2d}"][n as usize % 3];
        match h % 12 {
            0 | 1 => ToOven::Net(Net {
                state: [
                    NetState::Off,
                    NetState::Unset,
                    NetState::Joining,
                    NetState::Online,
                    NetState::WrongPassword,
                    NetState::NotFound,
                    NetState::PhoneSetup,
                ][n as usize % 7],
                ssid: name.try_into().unwrap(),
                ip: n.to_le_bytes(),
                bars: (n % 5) as u8,
                setup_password: "ABCD2345".try_into().unwrap(),
            }),
            2 | 3 => ToOven::Found {
                index: (n % 12) as u8,
                network: (n % 5 > 0).then(|| Found {
                    ssid: name.try_into().unwrap(),
                    bars: (n % 5) as u8,
                    locked: n % 2 == 0,
                }),
            },
            4 => ToOven::Password((n % 2 == 0).then(|| "ABCD2345EFGH".try_into().unwrap())),
            5 => ToOven::Start(c),
            6 => ToOven::Bake {
                temp: (n % 400) as u16,
                secs: (n % 7000) as u16,
            },
            7 => ToOven::Stop,
            8 => ToOven::Slot {
                slot: (n % 8) as u8,
                curve: (n % 3 > 0).then_some(c),
            },
            9 => ToOven::Setting {
                index: (n % 8) as u8,
                value: n as i16,
            },
            10 => ToOven::BoardUpdate(n as u8),
            11 => ToOven::News([News::Checking, News::Current, News::NoAnswer, News::NotInstalled, News::New([9, 10, n as u8])][n as usize % 5]),
            _ => ToOven::UpdateBegin(link::image::Header {
                version: [1, 0, 0],
                board: 1,
                len: n % 200_000,
                crc: 0,
            }),
        }
    }

    #[test]
    fn every_screen_draws_with_random_keys_messages_and_temperatures() {
        let mut a = App::new();
        let mut fb = Fb::new();
        let keys = [Key::F1, Key::F2, Key::F3, Key::F4, Key::S];
        let mut seen = 0u32;
        for i in 1..90_000u32 {
            let h = crate::gfx::hash(i);
            if h % 7 == 0 {
                a.key(keys[(h >> 8) as usize % 5]);
            }
            if h % 97 == 0 {
                a.board_alive(h >> 8 & 7 != 0);
            }
            if h % 11 == 0 && a.board {
                a.incoming(random_message(crate::gfx::hash(h)));
            }
            if a.screen == Screen::Update && h % 50 == 0 {
                a.go(Screen::Home);
            }
            if h % 997 == 0 {
                a.raise(Fault::TooHot);
            }
            a.outgoing();
            a.advance(
                h >> 4 & 127,
                (h >> 12) % 9000,
                (h >> 16) as i32 % 5000 - 300,
            );
            a.draw(&mut fb);
            assert!(a.setpoint().is_none_or(|t| t <= 300));
            seen |= 1 << a.screen as u32;
        }
        assert_eq!(seen, (1 << 18) - 1);
    }

    fn online() -> App {
        let mut a = home();
        a.board_alive(true);
        while a.outgoing().is_some() {}
        a
    }

    #[test]
    fn a_web_start_runs_its_curve_and_reports_both_ends() {
        let mut a = online();
        let c = curve("Lead", &[50, 150, 210, 50]);
        a.incoming(ToOven::Start(c.clone()));
        assert_eq!(a.outgoing(), Some(FromOven::Started(c.clone())));
        a.advance(20_000, 20_000, 2000);
        assert_eq!(a.setpoint(), Some(210));
        a.incoming(ToOven::Start(c));
        assert_eq!(a.outgoing(), Some(FromOven::Refused(Refusal::Busy)));
        a.incoming(ToOven::Stop);
        assert_eq!(a.outgoing(), Some(FromOven::Ended(End::Stopped)));
        assert_eq!((a.setpoint(), a.screen), (None, Screen::Done));
    }

    #[test]
    fn a_run_survives_losing_the_wifi_board() {
        let mut a = online();
        a.key(Key::S);
        a.board_alive(false);
        a.advance(100, 100, 300);
        assert_eq!((a.screen, a.setpoint()), (Screen::Run, Some(50)));
    }

    #[test]
    fn the_update_screen_leaves_when_the_wifi_board_restarts_or_gives_up() {
        let mut a = online();
        a.incoming(ToOven::BoardUpdate(99));
        assert_eq!(a.screen, Screen::Update);
        a.incoming(ToOven::Hello { protocol: 1, version: [0, 1, 0] });
        assert_eq!(a.screen, Screen::Home);

        for p in [10, 20] {
            a.incoming(ToOven::BoardUpdate(p));
            a.advance(14_000, 14_000, 240);
            assert_eq!(a.screen, Screen::Update);
        }
        a.advance(2000, 2000, 240);
        assert_eq!(a.screen, Screen::Home);
    }

    #[test]
    fn bad_curves_and_faults_refuse_a_web_start() {
        let mut a = online();
        for t in [&[50][..], &[50, 301], &[5, 100]] {
            a.incoming(ToOven::Start(curve("Bad", t)));
            assert_eq!(a.outgoing(), Some(FromOven::Refused(Refusal::BadCurve)));
        }
        a.raise(Fault::LeftSensor);
        a.incoming(ToOven::Start(curve("Good", &[50, 100])));
        assert_eq!(a.outgoing(), Some(FromOven::Refused(Refusal::Fault)));
        assert_eq!(a.setpoint(), None);
    }

    #[test]
    fn the_chosen_curve_stays_chosen_when_others_come_and_go() {
        let mut a = online();
        for (slot, name) in [(1, "One"), (3, "Three"), (4, "Four")] {
            let curve = Some(curve(name, &[50, 100]));
            a.incoming(ToOven::Slot { slot, curve });
        }
        a.sel = 6;
        assert_eq!(a.name(a.sel), "Three");
        a.incoming(ToOven::Slot { slot: 1, curve: None });
        assert_eq!((a.sel, a.name(a.sel)), (5, "Three"));
        a.incoming(ToOven::Slot { slot: 3, curve: None });
        assert_eq!(a.sel, 0);
    }

    #[test]
    fn joining_a_network_from_the_panel_sends_what_was_typed() {
        let mut a = online();
        a.incoming(ToOven::Net(Net {
            state: NetState::Unset,
            ..Default::default()
        }));
        for k in [Key::F4, Key::F2] {
            a.key(k)
        }
        assert_eq!(a.outgoing(), Some(FromOven::Scan));
        let network = Some(Found {
            ssid: "Workshop".try_into().unwrap(),
            bars: 3,
            locked: true,
        });
        a.incoming(ToOven::Found { index: 0, network });
        a.key(Key::F4);
        a.key(Key::F1);
        for _ in 0..8 {
            while !a.typing.text.ends_with('a') || a.typing.choice(0).len() != 6 {
                a.key(Key::F1)
            }
            a.typing.text.push('b').unwrap();
        }
        a.key(Key::S);
        a.key(Key::S);
        assert!(
            matches!(a.outgoing(), Some(FromOven::Join { ssid, password })
            if ssid == "Workshop" && password == "abababababababab")
        );
        assert_eq!((a.screen, a.typing.text.len()), (Screen::Wifi, 0));
    }

    #[test]
    fn a_dissolve_starts_from_the_frame_on_screen() {
        let mut a = home();
        let mut fb = Fb::new();
        for k in [Key::F1, Key::S, Key::S, Key::F3] {
            for _ in 0..10 {
                a.advance(100, 0, 240);
                a.draw(&mut fb);
            }
            let shown = fb.px;
            a.key(k);
            a.advance(1, 0, 240);
            a.draw(&mut fb);
            assert_eq!(fb.px, shown, "{k:?}");
        }
    }

    #[test]
    fn choosing_a_curve_settles_on_it() {
        let mut a = home();
        a.key(Key::F2);
        a.key(Key::F2);
        for _ in 0..100 {
            a.advance(40, 40, 240);
        }
        assert_eq!((a.sel, a.sel_pos), (5, 5 * 256));
    }

    #[test]
    fn fahrenheit_stays_round_and_changes_nothing_but_the_numbers() {
        let mut a = App::new();
        a.settings[UNIT] = 1;
        a.temp10 = 250;
        assert_eq!((a.temp_shown(), a.temp()), (77, 25));
        assert_eq!([245, 217, 50, 20, 300].map(|c| a.shown(c)), [473, 423, 122, 68, 572]);
        // Every multiple of 5 a person can ask for comes back as itself.
        for f in (70..=570).step_by(5) {
            assert_eq!(a.shown(celsius(f)), f)
        }
        a.screen = Screen::Bake;
        a.bake_temp = 120;
        let mut seen = Vec::<i32, 8>::new();
        for k in [Key::F4, Key::F4, Key::F3, Key::F3, Key::F3] {
            a.key(k);
            let _ = seen.push(a.shown(a.bake_temp));
        }
        assert_eq!(seen, [250, 260, 250, 240, 230]);
        for _ in 0..60 {
            a.key(Key::F4)
        }
        assert_eq!(a.bake_temp, BAKE_MAX);
        a.key(Key::F3);
        assert_eq!(a.shown(a.bake_temp), 570);
        for _ in 0..60 {
            a.key(Key::F3)
        }
        assert_eq!(a.bake_temp, BAKE_MIN);
    }

    #[test]
    fn bake_changes_one_number_at_a_time_and_can_be_left() {
        let mut a = home();
        for k in [Key::F1, Key::F4, Key::F2, Key::F3, Key::F3] {
            a.key(k)
        }
        assert_eq!((a.bake_temp, a.bake_secs), (125, 3000));
        a.key(Key::F1);
        assert_eq!((a.screen, a.setpoint()), (Screen::Home, None));
        for k in [Key::F1, Key::S, Key::F1, Key::F4, Key::F2, Key::F4] {
            a.key(k)
        }
        assert_eq!((a.screen, a.setpoint(), a.bake_left_ms), (Screen::Baking, Some(130), 3_300_000));
    }

    #[test]
    fn leaving_the_curve_list_keeps_the_curve_chosen_before() {
        let mut a = online();
        for (slot, name) in [(1, "One"), (3, "Three")] {
            a.incoming(ToOven::Slot { slot, curve: Some(curve(name, &[50, 100])) });
        }
        a.sel = 6;
        for k in [Key::F2, Key::F3, Key::F3, Key::F3] {
            a.key(k)
        }
        a.incoming(ToOven::Slot { slot: 0, curve: Some(curve("Zero", &[50, 100])) });
        a.key(Key::F1);
        assert_eq!((a.screen, a.name(a.sel)), (Screen::Home, "Three"));
    }

    #[test]
    fn leaving_the_editor_undoes_it() {
        let mut a = online();
        let mine = curve("Mine", &[50, 100, 150]);
        a.incoming(ToOven::Slot { slot: 0, curve: Some(mine.clone()) });
        while a.outgoing().is_some() {}
        a.sel = 5;
        for k in [Key::F2, Key::F4, Key::F4, Key::F2, Key::F4] {
            a.key(k)
        }
        assert_ne!(a.slots[0], Some(mine.clone()));
        assert!(a.repeats(Key::F1));
        a.key(Key::F1);
        assert!(a.screen == Screen::Edit && !a.repeats(Key::F1));
        a.key(Key::F1);
        assert_eq!((a.screen, &a.slots[0]), (Screen::Pick, &Some(mine)));
        assert_eq!(a.outgoing(), None);

        a.key(Key::F3);
        a.key(Key::S);
        assert_eq!((a.screen, a.name(a.sel)), (Screen::Edit, "Mine 2"));
        a.key(Key::F1);
        assert_eq!((a.screen, a.name(a.sel), a.slots[1].is_none()), (Screen::Pick, "New curve", true));
    }

    #[test]
    fn back_goes_to_the_screen_before() {
        let mut a = online();
        for (keys, to) in [
            (&[Key::F4, Key::S][..], Screen::Home),
            (&[Key::F3, Key::F4, Key::S], Screen::Setup),
            (&[Key::S], Screen::Home),
        ] {
            keys.iter().for_each(|k| a.key(*k));
            assert_eq!(a.screen, to);
        }
        // Too soon after Back to be meant as Start.
        a.key(Key::S);
        assert_eq!((a.screen, a.setpoint()), (Screen::Home, None));
        a.now += DISSOLVE_MS;
        a.key(Key::S);
        assert_eq!(a.screen, Screen::Run);
    }

    #[test]
    fn a_half_typed_password_is_kept_for_its_network_only() {
        let mut a = online();
        a.incoming(ToOven::Net(Net { state: NetState::Unset, ..Default::default() }));
        a.key(Key::F4);
        a.key(Key::F2);
        for (index, ssid) in [(0, "One"), (1, "Two")] {
            let network = Some(Found { ssid: ssid.try_into().unwrap(), bars: 3, locked: true });
            a.incoming(ToOven::Found { index, network });
        }
        a.key(Key::F4);
        a.typing.text.push_str("abc").unwrap();
        a.key(Key::S);
        assert_eq!(a.screen, Screen::Networks);
        a.key(Key::F4);
        assert_eq!((a.screen, a.typing.text.as_str()), (Screen::Typing, "abc"));
        for k in [Key::S, Key::F2, Key::F4] {
            a.key(k)
        }
        assert_eq!((a.screen, a.typing.text.as_str()), (Screen::Typing, ""));
    }

    #[test]
    fn each_settings_row_changes_its_own_setting() {
        let mut a = App::new();
        a.screen = Screen::Setup;
        let mut seen = [false; SETTINGS.len()];
        for _ in 0..SETTINGS.len() {
            a.key(Key::F2);
            let before = a.settings;
            a.key(Key::F4);
            let i = (0..SETTINGS.len()).find(|&i| a.settings[i] != before[i]).unwrap();
            assert!(!seen[i] && a.screen == Screen::Setup);
            seen[i] = true;
        }
        a.key(Key::F2);
        a.key(Key::F4);
        assert_eq!(a.screen, Screen::Firmware);
        a.key(Key::S);
        a.key(Key::F2);
        a.key(Key::F4);
        assert_eq!(a.screen, Screen::About);
    }
}
