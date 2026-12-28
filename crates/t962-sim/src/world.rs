use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use t962_heat::{Drive, Heat, Model, STEP_MS};
use t962_link::image::{self, Header};
use t962_link::{Doing, Found, FromOven, Link, Mirror, Net, NetState, ToOven};
use t962_portal::release::{File, Release};
use t962_portal::{Body, Fetch, Hub, NetCommand, Package, Post, Reply, Request, Response, Staging, VERSION, sniff};
use t962_ui::{App, Fb, Key, Screen};

const TICK: u32 = 10;
/// 115200 baud moves 11 bytes a millisecond.
const PER_TICK: usize = 11 * TICK as usize;

thread_local!(static SEED: Cell<u32> = const { Cell::new(1) });

type Flash = Rc<RefCell<BTreeMap<String, Vec<u8>>>>;

fn reader(flash: &Flash) -> Box<dyn Fn(&str) -> Option<Vec<u8>>> {
    let flash = flash.clone();
    Box::new(move |key| flash.borrow().get(key).cloned())
}

fn rand() -> u32 {
    SEED.with(|s| {
        let mut x = s.get();
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        s.set(x);
        x.wrapping_mul(0x9e37_79b1)
    })
}

#[derive(Default)]
struct Staged {
    header: Option<Header>,
    program: Vec<u8>,
}

impl Staging for Staged {
    fn read(&mut self, at: u32, buf: &mut [u8]) {
        buf.copy_from_slice(&self.program[at as usize..][..buf.len()])
    }
    fn header(&self) -> Option<Header> {
        self.header
    }
}

/// The oven's bootloader, taking in a new program.
struct Loader {
    header: Option<Header>,
    program: Vec<u8>,
    /// Busy erasing until then.
    until: u32,
}

pub struct World {
    pub app: App,
    pub fb: Fb,
    pub air: Model,
    heat: Heat,
    drive: Drive,
    /// Oven time since the heater control last ran.
    unheated: u32,
    now: u32,
    oven: Link<FromOven, ToOven, 4>,
    told: u32,
    mirror: Mirror,
    /// Whether the oven's firmware is from before it could send its screen.
    pub no_mirror: bool,
    /// Oven time since the last reading was sent.
    untold: u32,
    loader: Option<Loader>,
    reboot: Option<u32>,
    pub hub: Hub,
    /// The Wi-Fi board is off until then.
    board_back: Option<u32>,
    board_update: Option<u32>,
    /// The newest version on GitHub. `None` when GitHub can't be reached.
    pub released: Option<[u8; 3]>,
    /// What the board is getting from there, since when.
    fetch: Option<(u32, Fetch)>,
    /// Answers what is sent to a collector. An error is one that can't be reached.
    pub collector: Box<dyn FnMut(&Post) -> Result<Vec<u8>, &'static str>>,
    slot: u32,
    /// The next firmware for the board won't start.
    pub dud: bool,
    booted: u32,
    flash: Flash,
    staged: Staged,
    to_oven: VecDeque<u8>,
    to_board: VecDeque<u8>,
    radio: VecDeque<(u32, Air)>,
    unix: u64,
}

enum Air {
    Net(Net),
    Found,
}

impl World {
    pub fn new(seed: u32) -> Self {
        SEED.set(seed.max(1));
        let mut app = App::new();
        app.slots[0] = Some(crate::sample());
        let flash = Flash::default();
        let mut hub = Hub::new(rand);
        hub.stored = Some(reader(&flash));
        hub.start();
        World {
            app,
            fb: Fb::new(),
            air: Model::new(),
            heat: Heat::new(),
            drive: Drive::default(),
            unheated: 0,
            now: 0,
            oven: Link::new(rand() as u16),
            told: 0,
            mirror: Mirror::new(),
            no_mirror: false,
            untold: 0,
            loader: None,
            reboot: None,
            hub,
            board_back: None,
            board_update: None,
            released: Some(VERSION),
            fetch: None,
            collector: Box::new(|_| Ok(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".into())),
            slot: 0,
            dud: false,
            booted: 0,
            flash,
            staged: Staged::default(),
            to_oven: VecDeque::new(),
            to_board: VecDeque::new(),
            radio: VecDeque::new(),
            unix: 0,
        }
    }

    pub fn set_clock(&mut self, unix: u64) {
        self.unix = unix;
        self.hub.clock = Some(unix.saturating_sub(self.now as u64 / 1000));
    }

    pub fn key(&mut self, k: Key) {
        if self.loader.is_none() {
            self.app.key(k)
        }
    }

    pub fn show_update(&mut self, percent: u8) {
        self.app.incoming(ToOven::BoardUpdate(percent))
    }

    pub fn show_step(&mut self, step: u8, doing: Doing) {
        self.app.incoming(ToOven::Step { step, steps: 3, doing })
    }

    /// `ui_ms` is real time, for the panel and the serial line. `oven_ms` is
    /// how long the oven heats for, and may run faster.
    pub fn step(&mut self, ui_ms: u32, oven_ms: u32) {
        let n = (oven_ms / 1000).clamp(1, (ui_ms / TICK).max(1));
        for i in 0..n {
            let part = |all: u32| all * (i + 1) / n - all * i / n;
            self.pass(part(ui_ms), part(oven_ms));
        }
        self.app.draw(&mut self.fb);
    }

    fn pass(&mut self, ui_ms: u32, oven_ms: u32) {
        self.untold += oven_ms;
        let mut left = oven_ms;
        loop {
            let dt = left.min(STEP_MS - self.unheated);
            self.air.step(self.drive, dt as f32 / 1000.0);
            let temp = (self.air.temp * 10.0) as i32;
            self.unheated += dt;
            if self.unheated == STEP_MS {
                self.unheated = 0;
                let sides = [temp + 6, temp - 6];
                self.drive = self
                    .heat
                    .step(sides, self.app.plan(), self.app.fan_min())
                    .unwrap_or_else(|f| {
                        self.app.raise(f);
                        Drive::default()
                    });
            }
            self.app.advance(if left == oven_ms { ui_ms } else { 0 }, dt, temp);
            left -= dt;
            if left == 0 {
                break;
            }
        }
        for _ in 0..ui_ms.div_ceil(TICK) {
            self.now += TICK;
            self.serial();
            self.board();
        }
    }

    fn serial(&mut self) {
        let wire = &mut self.to_board;
        if self.loader.is_none() {
            while self.oven.room() > 1
                && let Some(m) = self.app.outgoing()
            {
                let _ = self.oven.send(m);
            }
            if self.now - self.told >= 250 || self.untold >= 1000 {
                self.untold = 0;
                self.told = self.now;
                let mut s = self.app.status();
                s.left10 = s.temp10 + 6;
                s.right10 = s.temp10 - 6;
                (s.heat, s.fan) = (self.drive.heat, self.drive.fan);
                self.oven.tell(&FromOven::Status(s), &mut |b| wire.extend(b));
            }
            if self.now % 40 == 0 {
                for m in std::iter::from_fn(|| self.mirror.next(&self.fb.px, self.now)).take(2) {
                    self.oven.tell(&m, &mut |b| wire.extend(b))
                }
            }
        }
        self.oven.poll(self.now, &mut |b| wire.extend(b));
        for _ in 0..PER_TICK.min(self.to_oven.len()) {
            let Some(b) = self.to_oven.pop_front() else {
                break;
            };
            if let Some(m) = self.oven.receive(b) {
                self.oven_hears(m)
            }
        }
        if self.loader.is_none() {
            self.app.board_alive(self.oven.alive());
        }
        if self.reboot.is_some_and(|t| self.now >= t) {
            self.reboot = None;
            self.loader = Some(Loader {
                header: None,
                program: Vec::new(),
                until: 0,
            });
            self.oven = Link::new(rand() as u16);
            let _ = self.oven.send(FromOven::Bootloader);
        }
    }

    fn oven_hears(&mut self, m: ToOven) {
        let Some(l) = &mut self.loader else {
            let begin = matches!(m, ToOven::UpdateBegin(_));
            if let ToOven::Watch(all) = m
                && !self.no_mirror
            {
                self.mirror.watch(all, self.now)
            }
            self.app.incoming(m);
            if self.app.boot_go {
                self.restarted(self.app.version)
            }
            if begin && self.app.screen == Screen::Update {
                self.reboot = Some(self.now + 400);
            }
            return;
        };
        self.app.incoming(m.clone());
        match m {
            ToOven::UpdateBegin(h) => {
                l.header = Some(h);
                l.program.clear();
                l.until = self.now + 800;
            }
            ToOven::UpdateChunk { at, data } if at as usize == l.program.len() => {
                assert!(l.until > 0);
                l.program.extend(data)
            }
            _ => {}
        }
        let Some(h) = l.header.filter(|h| l.program.len() >= h.len as usize) else {
            return;
        };
        if Header::new(h.version, &l.program) == h {
            self.restarted(h.version);
            self.loader = None;
        } else {
            l.header = None;
            self.oven = Link::new(rand() as u16);
            let _ = self.oven.send(FromOven::Bootloader);
        }
    }

    /// The oven's firmware starts again, with what it had saved.
    fn restarted(&mut self, version: [u8; 3]) {
        let old = std::mem::take(&mut self.app);
        self.app.version = version;
        self.app.slots = old.slots;
        self.app.settings = old.settings;
        self.oven = Link::new(rand() as u16);
    }

    /// The oven is switched off and on again.
    pub fn restart_oven(&mut self) {
        self.app = App::new();
        self.oven = Link::new(rand() as u16);
        self.to_oven.clear()
    }

    /// The power to the Wi-Fi board fails for a moment.
    pub fn restart_board(&mut self) {
        self.board_back = Some(self.now + 1500)
    }

    fn board(&mut self) {
        if let Some(t) = self.board_back {
            self.to_board.clear();
            if self.now >= t {
                self.board_back = None;
                self.booted = self.now;
                self.slot ^= !std::mem::take(&mut self.dud) as u32;
                self.hub = Hub::new(rand);
                for (k, v) in &*self.flash.borrow() {
                    self.hub.load(k, v)
                }
                self.hub.stored = Some(reader(&self.flash));
                self.hub.updates.running = self.slot;
                self.hub.start();
                self.set_clock(self.unix);
            }
            return;
        }
        for _ in 0..PER_TICK.min(self.to_board.len()) {
            if let Some(b) = self.to_board.pop_front() {
                self.hub.receive(b, &self.staged)
            }
        }
        let wire = &mut self.to_oven;
        self.hub.chip10 = Some((410.0 + (self.air.temp - Model::ROOM) * 0.8) as i16);
        self.hub.poll(self.now, &mut self.staged, &mut |b| wire.extend(b));
        self.store();
        for c in self.hub.commands() {
            self.radio(c)
        }
        while self.radio.front().is_some_and(|r| self.now >= r.0) {
            match self.radio.pop_front() {
                Some((_, Air::Net(n))) => self.hub.net_changed(n),
                Some((_, Air::Found)) => self.hub.net_found(networks()),
                None => {}
            }
        }
        if self.now - self.booted == 5000 && self.hub.settled() {
            self.hub.trusted()
        }
        if let Some(f) = self.hub.to_fetch() {
            self.fetch = Some((self.now, f))
        }
        self.fetch();
        if let Some(p) = self.hub.to_send() {
            let mut reply = Reply::default();
            let answer = (self.collector)(&p).map(|b| {
                reply.read(&b);
                reply
            });
            self.hub.sent(answer)
        }
        if let Some(t0) = self.board_update {
            let p = (self.now - t0) / 40;
            if p > 100 {
                self.board_update = None;
                self.hub.start_trial(false);
                self.store();
                self.board_back = Some(self.now + 1500);
                self.to_oven.clear();
            } else if (self.now - t0) % 200 == 0 {
                self.hub.board_update(p as u8)
            }
        }
    }

    fn store(&mut self) {
        let mut flash = self.flash.borrow_mut();
        for c in self.hub.changes() {
            match c.value {
                Some(v) => flash.insert(c.key, v),
                None => flash.remove(&c.key),
            };
        }
    }

    /// Plays the part of GitHub.
    fn fetch(&mut self) {
        let Some((t0, f)) = &self.fetch else { return };
        let age = self.now - t0;
        match f {
            Fetch::Check(_) if age >= 1500 => {
                let file = |name: &str| File { name: name.into(), size: 60_000, sha256: [0; 32] };
                let found = self.released.map(|version| Release {
                    version,
                    board: file("board.bin"),
                    oven: file("oven.t962"),
                });
                self.hub.checked(found.ok_or("GitHub can't be found. Is there internet?"));
                self.fetch = None;
            }
            Fetch::Install { release, board, oven } if age >= 4000 => {
                let (version, board, oven) = (release.version, *board, *oven);
                self.fetch = None;
                if self.released.is_none() {
                    return self.hub.not_installed("The connection to GitHub was lost.".into());
                }
                if oven {
                    let program: Vec<u8> = (0..60_000u32).map(|i| (i * i >> 7) as u8).collect();
                    self.staged = Staged { header: Some(Header::new(version, &program)), program };
                }
                self.hub.downloaded(board, oven);
                if board {
                    self.store();
                    self.board_back = Some(self.now + 1500);
                    self.to_oven.clear();
                }
            }
            Fetch::Install { .. } => self.hub.downloading((age / 40) as u8),
            _ => {}
        }
    }

    fn radio(&mut self, c: NetCommand) {
        let net = |state, ssid: &str| Net {
            state,
            ssid: ssid.try_into().unwrap_or_default(),
            ..Default::default()
        };
        if c != NetCommand::Scan {
            self.radio.retain(|r| matches!(r.1, Air::Found));
        }
        let mut then = |ms, a| self.radio.push_back((self.now + ms, a));
        match c {
            NetCommand::Off => then(0, Air::Net(net(NetState::Off, ""))),
            NetCommand::Wait => then(0, Air::Net(net(NetState::Unset, ""))),
            NetCommand::Scan => then(1200, Air::Found),
            NetCommand::PhoneSetup { ssid, password } => then(
                300,
                Air::Net(Net {
                    setup_password: password.as_str().try_into().unwrap_or_default(),
                    ip: [192, 168, 4, 1],
                    ..net(NetState::PhoneSetup, &ssid)
                }),
            ),
            NetCommand::Join { ssid, password } => {
                then(0, Air::Net(net(NetState::Joining, &ssid)));
                let near = networks().into_iter().find(|n| n.ssid == ssid.as_str());
                let end = match near {
                    None => net(NetState::NotFound, &ssid),
                    Some(n) if n.locked && password.contains("wrong") => {
                        net(NetState::WrongPassword, &ssid)
                    }
                    Some(n) => Net {
                        ip: [192, 168, 1, 42],
                        bars: n.bars,
                        ..net(NetState::Online, &ssid)
                    },
                };
                then(1800, Air::Net(end))
            }
        }
    }

    /// Answers one HTTP request.
    pub fn serve(&mut self, r: &Request) -> Response {
        if self.board_back.is_some() {
            return error(503, "The Wi-Fi board is restarting.");
        }
        if (r.method, r.path) != ("POST", "/api/v1/updates") {
            let mut reply = self.hub.handle(r);
            if let Body::List(l) = reply.body {
                reply.body = Body::Bytes(self.hub.whole(l))
            }
            return reply;
        }
        match self.hub.allow(r).and_then(|()| self.install(r.body)) {
            Ok(what) => Response {
                status: 202,
                kind: "application/json",
                body: Body::Bytes(format!("{{\"installing\":\"{what}\"}}").into_bytes()),
                headers: Vec::new(),
            },
            Err((status, why)) => error(status, &why),
        }
    }

    fn install(&mut self, file: &[u8]) -> Result<&'static str, (u16, String)> {
        let bad = |e: &str| (422, e.to_string());
        if self.board_update.is_some() || self.hub.oven_update.is_some() {
            return Err((409, "An update is being installed.".into()));
        }
        match sniff(file).map_err(bad)? {
            Package::Board => {
                if self.hub.heating() {
                    return Err((409, "The oven is already running.".into()));
                }
                self.board_update = Some(self.now + TICK);
                Ok("board")
            }
            Package::Oven(_) => {
                let h = image::check(file)
                    .map_err(|_| bad("This firmware file is damaged. Download it again."))?;
                self.hub.ready()?;
                self.staged = Staged {
                    header: Some(h),
                    program: file[image::HEADER..].to_vec(),
                };
                self.hub.update_oven(h);
                Ok("oven")
            }
        }
    }

    pub fn px(&self) -> *const u8 {
        self.fb.px.as_ptr().cast()
    }
}

fn error(status: u16, why: &str) -> Response {
    Response {
        status,
        kind: "application/json",
        body: Body::Bytes(format!("{{\"error\":\"{why}\"}}").into_bytes()),
        headers: Vec::new(),
    }
}

fn networks() -> Vec<Found> {
    [("Workshop", 4, true), ("Workshop 5G", 3, true), ("Maple House", 2, true), ("Library Guest", 1, false), ("printer-setup", 1, true)]
        .map(|(ssid, bars, locked)| Found {
            ssid: ssid.try_into().unwrap_or_default(),
            bars,
            locked,
        })
        .into()
}

/// A request to the simulated address, for tests and the browser.
pub fn request<'a>(method: &'a str, path: &'a str, body: &'a [u8]) -> Request<'a> {
    Request {
        method,
        path,
        host: "192.168.1.42",
        content_type: "application/json",
        body,
        ..Default::default()
    }
}
