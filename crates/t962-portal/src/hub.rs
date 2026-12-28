use crate::{Export, Paste, Profile, Updates, VERSION, starter_pastes, starter_profiles, zone};
use alloc::{boxed::Box, format, string::String, vec, vec::Vec};
use serde::{Deserialize, Serialize};
use t962_link::{image::Header, mirror};
use t962_link::{
    Activity, CHUNK, Cooldown, Curve, End, Found, FromOven, Link, Net, NetState, PROTOCOL, PasswordKey,
    Refusal, SETTINGS, SLOTS, Status, ToOven, Version,
};

const SAMPLES: usize = 300;
const RUNS: usize = 30;
/// The first byte of a stored run.
const RECORD: u8 = 1;
/// Seconds between writes of the run in progress, so a restart doesn't lose it.
const KEEP: usize = 30;
/// How long the oven may be silent before its run counts as over.
const SILENT: u32 = 60_000;
/// How long the oven's screen is kept up to date after someone looked at it.
const LOOK: u32 = 3000;
/// How often the oven hears the state of the Wi-Fi even if it's the same.
const NET_AGAIN: u32 = 5000;
const LETTERS: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

/// A record to keep in flash, or to delete when `value` is `None`.
#[derive(Clone, PartialEq, Debug)]
pub struct Change {
    pub key: String,
    pub value: Option<Vec<u8>>,
}

/// What the Wi-Fi radio should do.
#[derive(Clone, PartialEq, Debug)]
pub enum NetCommand {
    Off,
    Join { ssid: String, password: String },
    /// Radio on without a network.
    Wait,
    Scan,
    PhoneSetup { ssid: String, password: String },
}

/// Holds an oven firmware file while it is sent across.
pub trait Staging {
    /// Reads the program, without its header.
    fn read(&mut self, at: u32, buf: &mut [u8]);
    /// The header of a complete, checked file.
    fn header(&self) -> Option<Header>;
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
struct Wifi {
    on: bool,
    ssid: String,
    password: String,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub profile: Option<u32>,
    #[serde(default)]
    pub paste: Option<Paste>,
    /// Unix time, 0 when the clock wasn't set.
    pub started: u64,
    pub planned: Vec<u16>,
    /// Seconds between samples.
    pub step: u16,
    /// Tenths of a degree.
    pub samples: Vec<i16>,
    /// How far each sensor was from that. The left one read this many fifths of
    /// a degree more, and the right one that many less.
    #[serde(default)]
    pub apart: Vec<i8>,
    /// Percent, on average since the sample before.
    #[serde(default)]
    pub heat: Vec<u8>,
    #[serde(default)]
    pub fan: Vec<u8>,
    /// What a bake was set to. Runs of a profile have `planned`.
    #[serde(default)]
    pub bake: Option<u16>,
    /// `finished`, `stopped`, `fault`, or `running`.
    pub result: String,
    #[serde(default)]
    pub notes: String,
}

/// A run in flash. The rest of it is only read when someone asks, because a full
/// list of runs would leave too little memory for an update.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Kept {
    pub id: u32,
    pub started: u64,
    pub step: u16,
    pub samples: u16,
}

impl From<&Run> for Kept {
    fn from(r: &Run) -> Self {
        Kept { id: r.id, started: r.started, step: r.step, samples: r.samples.len() as u16 }
    }
}

impl Kept {
    /// Stands in for a run whose record is damaged, so it can still be deleted.
    pub(crate) fn unreadable(&self) -> Run {
        Run {
            id: self.id,
            name: format!("Run {}", self.id),
            profile: None,
            paste: None,
            started: self.started,
            planned: Vec::new(),
            step: self.step,
            samples: Vec::new(),
            apart: Vec::new(),
            heat: Vec::new(),
            fan: Vec::new(),
            bake: None,
            result: "lost".into(),
            notes: String::new(),
        }
    }
}

fn read_run(value: &[u8]) -> Option<Run> {
    // Until 0.2.2 these were JSON.
    match value.split_first() {
        Some((&RECORD, v)) => postcard::from_bytes(v).ok(),
        _ => serde_json::from_slice(value).ok(),
    }
}

/// `reset` after the supply voltage dropped.
pub const DIPPED: &str = "power dipped";

/// The oven's screen, while someone looks at it.
#[derive(Default)]
pub(crate) struct Screen {
    pub px: Vec<u8>,
    /// A bit for each page that has arrived.
    pub pages: u8,
    /// When it was last looked at, since when, and when the oven was last asked.
    looked: Option<u32>,
    since: u32,
    asked: Option<u32>,
    /// Damaged frames by then. One of them may have been a part of it.
    bad: u32,
}

/// The oven replaces its bootloader by itself. If that is cut off, it can't start
/// and the board has to write it with [`crate::repair`].
#[derive(Default)]
pub(crate) struct Mend {
    /// It may be half written. Kept in flash until the oven has started again.
    pub open: bool,
    /// When the oven was told to go ahead.
    told: Option<u32>,
    asked: bool,
    saved: bool,
    /// Not before then.
    next: u32,
    pub problem: Option<&'static str>,
}

/// How long a healthy oven may take to say something after the power comes on.
const WAKING: u32 = 3000;

pub struct Hub {
    pub link: Link<ToOven, FromOven, 8>,
    rand: fn() -> u32,
    pub(crate) now: u32,
    /// Unix time at `now` = 0.
    pub clock: Option<u64>,
    pub status: Status,
    pub oven_version: Option<Version>,
    pub mismatch: bool,
    pub refusal: Option<Refusal>,
    pub settings: [i16; SETTINGS],
    /// Whether the oven shows °F. `None` until it says, and from oven firmware before 0.2.
    pub fahrenheit: Option<bool>,
    pub slots: [Option<Curve>; SLOTS],
    pub pastes: Vec<Paste>,
    pub profiles: Vec<Profile>,
    pub runs: Vec<Kept>,
    pub current: Option<Run>,
    /// Runs that were still going when the board last stopped.
    cut_off: Vec<Run>,
    /// Reads a stored record back.
    pub stored: Option<Box<dyn Fn(&str) -> Option<Vec<u8>>>>,
    asked: Option<(u32, u32)>,
    pub password: Option<String>,
    /// Someone chose password mode on or off, or a password was already made.
    password_set: bool,
    pub(crate) sessions: Vec<String>,
    wifi: Wifi,
    pub net: Net,
    net_told: u32,
    pub found: Vec<Found>,
    found_sent: Option<usize>,
    pub(crate) changes: Vec<Change>,
    commands: Vec<NetCommand>,
    pub oven_update: Option<(Header, u32)>,
    /// Outcome of the last oven update.
    pub updated: Option<bool>,
    update_begun: u32,
    pub updates: Updates,
    pub(crate) export: Export,
    /// Such as `Europe/London`. Times are given in UTC until it is set.
    pub zone: Option<String>,
    was_alive: bool,
    pub(crate) mend: Mend,
    /// An update someone asked for is going in, and when it was done.
    renew: Option<Option<u32>>,
    pub(crate) cooldown: Cooldown,
    /// When the last status came.
    told: u32,
    /// Last time the oven's status agreed with `current`.
    heated: u32,
    /// Heat and fan added up since the last sample, and how many times.
    power: [u32; 3],
    pub(crate) screen: Screen,
    /// Why the board last started, and the memory it has left.
    pub reset: String,
    pub free: u32,
    /// How hot the board's own chip is, in tenths of a degree.
    pub chip10: Option<i16>,
}

impl Hub {
    pub fn new(rand: fn() -> u32) -> Self {
        Hub {
            link: Link::new(rand() as u16),
            rand,
            now: 0,
            clock: None,
            status: Status::default(),
            oven_version: None,
            mismatch: false,
            refusal: None,
            settings: [0; SETTINGS],
            fahrenheit: None,
            slots: [const { None }; SLOTS],
            pastes: starter_pastes(),
            profiles: starter_profiles(),
            runs: Vec::new(),
            current: None,
            cut_off: Vec::new(),
            stored: None,
            asked: None,
            password: None,
            password_set: false,
            sessions: Vec::new(),
            wifi: Wifi::default(),
            net: Net::default(),
            net_told: 0,
            found: Vec::new(),
            found_sent: None,
            changes: Vec::new(),
            commands: Vec::new(),
            oven_update: None,
            updated: None,
            update_begun: 0,
            updates: Updates::default(),
            export: Export::default(),
            zone: None,
            was_alive: false,
            mend: Mend::default(),
            renew: None,
            cooldown: Cooldown::new(),
            told: 0,
            heated: 0,
            power: [0; 3],
            screen: Screen::default(),
            reset: String::new(),
            free: 0,
            chip10: None,
        }
    }

    /// Restores one stored record. Call for each before `start`.
    pub fn load(&mut self, key: &str, value: &[u8]) {
        fn put<T>(v: &mut Vec<T>, id: fn(&T) -> u32, new: Option<T>) {
            if let Some(n) = new {
                v.retain(|o| id(o) != id(&n));
                v.push(n);
                v.sort_by_key(id);
            }
        }
        let gone = value.is_empty();
        match key.split_once('/') {
            Some((kind, id)) if gone => {
                let id = id.parse().unwrap_or(0);
                match kind {
                    "paste" => self.pastes.retain(|p| p.id != id),
                    "profile" => self.profiles.retain(|p| p.id != id),
                    _ => {}
                }
            }
            Some(("paste", _)) => put(&mut self.pastes, |p| p.id, serde_json::from_slice(value).ok()),
            Some(("profile", _)) => {
                put(&mut self.profiles, |p| p.id, serde_json::from_slice(value).ok())
            }
            Some(("run", _)) => {
                let Some(run) = read_run(value) else { return };
                self.cut_off.retain(|r| r.id != run.id);
                self.runs.retain(|r| r.id != run.id);
                if run.result == "running" {
                    put(&mut self.cut_off, |r| r.id, Some(run))
                } else {
                    put(&mut self.runs, |r| r.id, Some(Kept::from(&run)))
                }
            }
            _ if key == "password" => {
                // An empty record means password mode was switched off.
                self.password = String::from_utf8(value.to_vec()).ok().filter(|p| !p.is_empty());
                self.password_set = true;
            }
            _ if key == "sessions" => self.sessions = serde_json::from_slice(value).unwrap_or_default(),
            _ if key == "updates" => self.updates.automatic = value != b"off",
            _ if key == "trial" => self.updates.trial = serde_json::from_slice(value).ok(),
            _ if key == "export" || key == "exported" => self.load_export(key, value),
            _ if key == "mend" => self.mend = Mend { open: true, next: WAKING, ..Default::default() },
            _ if key == "zone" => self.zone = String::from_utf8(value.to_vec()).ok().filter(|z| zone::known(z)),
            _ if key == "wifi" => self.wifi = serde_json::from_slice(value).unwrap_or_default(),
            _ => {}
        }
    }

    pub fn start(&mut self) {
        if !self.password_set {
            self.set_password(Some(self.random_text(12)));
        }
        for r in core::mem::take(&mut self.cut_off) {
            self.end_run("lost");
            self.current = Some(r)
        }
        self.check_trial();
        self.net = self.net_soon();
        self.connect();
        self.hello();
    }

    fn hello(&mut self) {
        let _ = self.link.send(ToOven::Hello {
            protocol: PROTOCOL,
            version: VERSION,
        });
    }

    /// Records to write to flash.
    pub fn changes(&mut self) -> Vec<Change> {
        // The caller has written these by the next `poll`.
        self.mend.saved |= core::mem::take(&mut self.mend.asked);
        core::mem::take(&mut self.changes)
    }

    pub fn commands(&mut self) -> Vec<NetCommand> {
        core::mem::take(&mut self.commands)
    }

    pub(crate) fn keep<T: Serialize>(&mut self, kind: &str, id: u32, v: Option<&T>) {
        self.changes.push(Change {
            key: format!("{kind}/{id}"),
            value: match v {
                Some(v) => serde_json::to_vec(v).ok(),
                // An empty record hides a built-in one.
                None if kind != "run" => Some(Vec::new()),
                None => None,
            },
        })
    }

    pub(crate) fn keep_run(&mut self, r: &Run) {
        self.changes.push(Change {
            key: format!("run/{}", r.id),
            value: postcard::to_extend(r, Vec::from([RECORD])).ok(),
        })
    }

    /// A run that is over.
    pub(crate) fn run(&self, id: u32) -> Option<Run> {
        self.runs.iter().find(|r| r.id == id)?;
        let key = format!("run/{id}");
        match self.changes.iter().rfind(|c| c.key == key) {
            Some(c) => read_run(c.value.as_ref()?),
            None => read_run(&self.stored.as_ref()?(&key)?),
        }
    }

    pub(crate) fn random_text(&self, n: usize) -> String {
        (0..n)
            .map(|_| LETTERS[((self.rand)() >> 7) as usize & 31] as char)
            .collect()
    }

    /// So a restart, such as for an update, doesn't sign anyone out.
    pub(crate) fn keep_sessions(&mut self) {
        let value = serde_json::to_vec(&self.sessions).ok();
        self.changes.push(Change { key: "sessions".into(), value });
    }

    fn set_password(&mut self, p: Option<String>) {
        self.sessions.clear();
        self.keep_sessions();
        self.changes.push(Change {
            key: "password".into(),
            value: Some(p.clone().unwrap_or_default().into_bytes()),
        });
        self.password_set = true;
        self.password = p;
        self.tell_password();
    }

    /// `None` for UTC.
    pub(crate) fn set_zone(&mut self, zone: Option<&str>) {
        self.zone = zone.map(Into::into);
        self.changes.push(Change {
            key: "zone".into(),
            value: self.zone.clone().map(String::into_bytes),
        })
    }

    fn tell_password(&mut self) {
        let p = self.password.as_deref().and_then(|p| p.try_into().ok());
        let _ = self.link.send(ToOven::Password(p));
    }

    fn net_soon(&self) -> Net {
        Net {
            state: match (self.wifi.on, self.wifi.ssid.is_empty()) {
                (false, _) => NetState::Off,
                (_, true) => NetState::Unset,
                _ => NetState::Joining,
            },
            ssid: self.wifi.ssid.as_str().try_into().unwrap_or_default(),
            ..Default::default()
        }
    }

    fn connect(&mut self) {
        // The radio takes a moment to say so itself, and the panel waits for it.
        let soon = self.net_soon();
        self.net_changed(soon);
        let w = &self.wifi;
        self.commands.push(if !w.on {
            NetCommand::Off
        } else if w.ssid.is_empty() {
            NetCommand::Wait
        } else {
            NetCommand::Join {
                ssid: w.ssid.clone(),
                password: w.password.clone(),
            }
        });
        self.changes.push(Change {
            key: "wifi".into(),
            value: serde_json::to_vec(w).ok(),
        });
    }

    pub fn join(&mut self, ssid: &str, password: &str) {
        self.wifi = Wifi {
            on: true,
            ssid: ssid.into(),
            password: password.into(),
        };
        self.connect();
    }

    pub fn wifi_off(&mut self) {
        self.wifi.on = false;
        self.connect();
    }

    pub fn scan(&mut self) {
        self.commands.push(NetCommand::Scan)
    }

    /// The radio's state changed.
    pub fn net_changed(&mut self, n: Net) {
        if n != self.net {
            let _ = self.link.send(ToOven::Net(n.clone()));
            self.net = n;
        }
    }

    /// A scan finished. Strongest first.
    pub fn net_found(&mut self, mut f: Vec<Found>) {
        f.sort_by_key(|n| core::cmp::Reverse(n.bars));
        let mut seen: Vec<Found> = Vec::new();
        for n in f {
            if !n.ssid.is_empty() && !seen.iter().any(|s| s.ssid == n.ssid) {
                seen.push(n)
            }
        }
        seen.truncate(10);
        self.found = seen;
        self.found_sent = Some(0);
    }

    pub fn oven_alive(&self) -> bool {
        self.link.alive() && self.oven_version.is_some()
    }

    pub fn heating(&self) -> bool {
        matches!(self.status.activity, Activity::Reflow | Activity::Bake)
    }

    pub fn unix(&self) -> u64 {
        self.clock.map_or(0, |c| c + self.now as u64 / 1000)
    }

    /// Call often, and with `now` in milliseconds since start.
    pub fn poll(&mut self, now: u32, staging: &mut dyn Staging, out: &mut impl FnMut(&[u8])) {
        if self.now == 0 {
            self.heated = now
        }
        self.now = now;
        if core::mem::take(&mut self.mend.saved) {
            self.mend.told = Some(now);
            let _ = self.link.send(ToOven::Replace);
        }
        self.poll_updates(staging);
        // By now the oven has read its sensors.
        if let Some(Some(t)) = self.renew
            && now.wrapping_sub(t) > 2000
        {
            self.renew = None;
            // If the power is weak, someone has to be there and ask for it.
            if self.reset != DIPPED && self.status.activity == Activity::Idle {
                let _ = self.link.send(ToOven::Renew);
            }
        }
        // Messages get lost when either side restarts at the wrong moment.
        if now.wrapping_sub(self.net_told) > NET_AGAIN && self.oven_version.is_some() && self.link.room() > 6 {
            self.net_told = now;
            let _ = self.link.send(ToOven::Net(self.net.clone()));
        }
        while let Some(i) = self.found_sent {
            if self.link.room() < 3 {
                break;
            }
            let _ = self.link.send(ToOven::Found {
                index: i as u8,
                network: self.found.get(i).cloned(),
            });
            self.found_sent = (i < self.found.len()).then_some(i + 1);
        }
        if let Some((h, at)) = &mut self.oven_update {
            let begun = *at != u32::MAX;
            while begun && *at < h.len && self.link.room() > 4 {
                let mut buf = [0; CHUNK];
                let n = (h.len - *at).min(CHUNK as u32) as usize;
                staging.read(*at, &mut buf[..n]);
                let data = buf[..n].iter().copied().collect();
                let _ = self.link.send(ToOven::UpdateChunk { at: *at, data });
                *at += n as u32;
            }
            if now.wrapping_sub(self.update_begun) > 120_000 {
                self.oven_update = None;
                self.updates.steps = 0;
                self.updated = Some(false);
                self.renew = None;
            }
        }
        let ago = |t: Option<u32>| t.map_or(u32::MAX, |t| now.wrapping_sub(t));
        if ago(self.screen.looked) < LOOK {
            if self.oven_alive() && ago(self.screen.asked) >= 500 {
                self.screen.asked = Some(now);
                let bad = core::mem::replace(&mut self.screen.bad, self.link.bad_frames);
                self.link.tell(&ToOven::Watch(self.screen.pages != 0xff || bad != self.link.bad_frames), out)
            }
        } else if !self.screen.px.is_empty() {
            self.screen = Screen::default()
        }
        self.link.poll(now, out);
        let alive = self.link.alive();
        if self.was_alive && !alive {
            self.oven_version = None;
            self.status = Status::default();
            self.cooldown = Cooldown::new();
            self.mend.next = now;
            (self.screen.pages, self.screen.since) = (0, now);
        }
        self.was_alive = alive;
        if self.current.is_some() && now.wrapping_sub(self.heated) > SILENT {
            self.end_run("lost")
        }
    }

    /// Whether the oven has stopped partway through replacing its bootloader.
    /// Then run [`crate::repair`] and say how it went with [`Hub::repaired`].
    pub fn needs_repair(&self) -> bool {
        self.mend.open && !self.link.alive() && self.now.wrapping_sub(self.mend.next) as i32 >= 0
    }

    /// Seconds until a hot oven is cool enough to touch, once that can be told.
    pub fn cool_in(&self) -> Option<u16> {
        self.cooldown.left()
    }

    pub fn repaired(&mut self, now: u32, how: Result<(), &'static str>) {
        self.mend.problem = how.err();
        self.mend.next = now.wrapping_add(if how.is_ok() { 3 * WAKING } else { WAKING });
    }

    /// The oven's bootloader works.
    fn mended(&mut self) {
        // It may not have begun yet, but by then it has given up waiting.
        let over = self.mend.told.is_none_or(|t| self.now.wrapping_sub(t) > 5000);
        if self.mend.open && over && !self.mend.asked && !self.mend.saved {
            self.mend = Mend::default();
            self.changes.push(Change { key: "mend".into(), value: None });
        }
    }

    /// Sends the staged firmware to the oven.
    pub fn update_oven(&mut self, h: Header) {
        self.updated = None;
        self.update_begun = self.now;
        self.oven_update = Some((h, u32::MAX));
        self.renew = Some(None);
        let _ = self.link.send(ToOven::UpdateBegin(h));
    }

    pub fn board_update(&mut self, percent: u8) {
        let _ = self.link.send(ToOven::BoardUpdate(percent));
    }

    pub fn receive(&mut self, byte: u8, staging: &dyn Staging) {
        let Some(m) = self.link.receive(byte) else {
            return;
        };
        match m {
            FromOven::Hello { protocol, version } => {
                self.mismatch = protocol != PROTOCOL;
                if let Some((h, at)) = self.oven_update
                    && at == h.len
                {
                    self.updated = Some(version == h.version);
                    self.oven_update = None;
                    self.renew = self.renew.filter(|_| version == h.version).map(|_| Some(self.now));
                    self.updates.steps = 0;
                }
                self.oven_version = Some(version);
                let _ = self.link.send(ToOven::Version(VERSION));
                let _ = self.link.send(ToOven::Net(self.net.clone()));
                self.tell_password();
                self.tell_news();
            }
            FromOven::Replace if self.oven_update.is_none() && !self.busy_updating() && !self.heating() => {
                self.mend = Mend { open: true, asked: true, ..Default::default() };
                self.changes.push(Change { key: "mend".into(), value: Some(Vec::from([1])) });
            }
            FromOven::Replace => {}
            FromOven::Bootloader => {
                self.mended();
                self.oven_version = None;
                if let Some(h) = staging.header() {
                    self.update_begun = self.now;
                    self.oven_update = Some((h, 0));
                    let _ = self.link.send(ToOven::UpdateBegin(h));
                }
            }
            FromOven::Status(s) => {
                if self.oven_version.is_none() && self.oven_update.is_none() {
                    self.hello();
                }
                self.mended();
                self.status = s;
                if s.activity == Activity::Cooling {
                    self.cooldown.add(self.now.wrapping_sub(self.told), s.temp10 as i32)
                } else {
                    self.cooldown = Cooldown::new()
                }
                self.told = self.now;
                if self.heating() || self.current.is_none() {
                    self.heated = self.now;
                } else if self.now.wrapping_sub(self.heated) > 2000 {
                    self.end_run("lost");
                }
                self.sample();
            }
            FromOven::Started(c) => {
                let profile = self.asked.take().map(|a| a.0).or_else(|| {
                    let same = |p: &&Profile| {
                        p.slot.is_some() && p.name == c.name.as_str() && p.temps[..] == c.temps[..]
                    };
                    self.profiles.iter().find(same).map(|p| p.id)
                });
                let paste = self
                    .profiles
                    .iter()
                    .find(|p| Some(p.id) == profile)
                    .and_then(|p| self.pastes.iter().find(|q| Some(q.id) == p.paste))
                    .cloned();
                self.begin(c.name.as_str().into(), profile, paste, c.temps.to_vec(), None);
            }
            FromOven::BakeStarted { temp, .. } => {
                self.begin(format!("Bake at {temp} °C"), None, None, Vec::new(), Some(temp))
            }
            FromOven::Ended(e) => self.end_run(match e {
                End::Finished => "finished",
                End::Stopped => "stopped",
                End::Fault => "fault",
            }),
            FromOven::Refused(r) => {
                self.asked = None;
                self.refusal = Some(r);
                if self.oven_update.is_some() {
                    self.oven_update = None;
                    self.updates.steps = 0;
                    self.updated = Some(false);
                    self.renew = None;
                }
            }
            FromOven::Slot { slot, curve } => self.slot_changed(slot, curve),
            FromOven::Settings(s) => self.settings = s,
            FromOven::Screen { page, tiles, data } => {
                let s = &mut self.screen;
                if mirror::place(&mut s.px, page, tiles, &data) {
                    s.pages |= 1 << page
                }
            }
            FromOven::Fahrenheit(f) => self.fahrenheit = Some(f),
            FromOven::Wifi(on) => {
                self.wifi.on = on;
                self.connect();
            }
            FromOven::Scan => self.scan(),
            FromOven::Join { ssid, password } => self.join(&ssid, &password),
            FromOven::Forget => {
                self.wifi = Wifi {
                    on: true,
                    ..Default::default()
                };
                self.connect();
            }
            FromOven::PhoneSetup(true) => {
                let password = self.random_text(8);
                self.commands.push(NetCommand::PhoneSetup {
                    ssid: "T962".into(),
                    password,
                })
            }
            FromOven::CheckUpdate => self.check_updates(),
            FromOven::InstallUpdate => {
                if let Err((_, why)) = self.install_update() {
                    self.not_installed(why)
                }
            }
            FromOven::PhoneSetup(false) => self.connect(),
            FromOven::Password(k) => {
                let p = (k != PasswordKey::Off).then(|| self.random_text(12));
                self.set_password(p)
            }
        }
    }

    /// Someone looks at the oven's screen. Gives it once all of it has arrived,
    /// and how long that has taken so far if it hasn't.
    /// Whether someone would notice a radio that dozes between messages.
    pub fn in_a_hurry(&self) -> bool {
        self.screen.looked.is_some_and(|t| self.now.wrapping_sub(t) < LOOK) || self.busy_updating()
    }

    pub(crate) fn look(&mut self) -> Result<&[u8], u32> {
        let s = &mut self.screen;
        if s.looked.is_none() {
            s.px = vec![0; mirror::PAGE * mirror::PAGES];
            s.since = self.now;
        }
        s.looked = Some(self.now);
        if s.pages == 0xff { Ok(&s.px) } else { Err(self.now.wrapping_sub(s.since)) }
    }

    fn slot_changed(&mut self, slot: u8, curve: Option<Curve>) {
        let Some(s) = self.slots.get_mut(slot as usize) else {
            return;
        };
        s.clone_from(&curve);
        let held = self.profiles.iter().position(|p| p.slot == Some(slot));
        match (held, curve) {
            (Some(i), None) => {
                self.profiles[i].slot = None;
                self.keep_profile(i);
            }
            (Some(i), Some(c)) => {
                let p = &mut self.profiles[i];
                if p.temps[..] != c.temps[..] || p.name != c.name.as_str() {
                    if p.temps[..] != c.temps[..] {
                        p.recipe = None
                    }
                    p.name = c.name.as_str().into();
                    p.temps = c.temps.to_vec();
                    self.keep_profile(i);
                }
            }
            (None, Some(c)) => {
                let id = self.next_profile();
                self.profiles.push(Profile {
                    id,
                    name: c.name.as_str().into(),
                    paste: self
                        .pastes
                        .iter()
                        .find(|p| p.melts_at as u16 == c.melt)
                        .map(|p| p.id),
                    recipe: None,
                    temps: c.temps.to_vec(),
                    slot: Some(slot),
                    notes: "Made on the oven.".into(),
                });
                self.keep_profile(self.profiles.len() - 1);
            }
            (None, None) => {}
        }
    }

    pub(crate) fn keep_profile(&mut self, i: usize) {
        let p = self.profiles[i].clone();
        self.keep("profile", p.id, Some(&p));
    }

    pub(crate) fn next_profile(&self) -> u32 {
        self.profiles.iter().map(|p| p.id).max().unwrap_or(0).max(99) + 1
    }

    pub(crate) fn free_slot(&self) -> Option<u8> {
        (0..SLOTS)
            .find(|&s| self.slots[s].is_none() && !self.profiles.iter().any(|p| p.slot == Some(s as u8)))
            .map(|s| s as u8)
    }

    pub(crate) fn curve(&self, p: &Profile) -> Curve {
        let melt = self
            .pastes
            .iter()
            .find(|q| Some(q.id) == p.paste)
            .map_or(0, |q| q.melts_at as u16);
        Curve {
            name: p.name.as_str().try_into().unwrap_or_default(),
            melt,
            temps: p.temps.iter().copied().collect(),
        }
    }

    pub(crate) fn ask_start(&mut self, p: &Profile) -> bool {
        self.refusal = None;
        self.asked = Some((p.id, self.now));
        self.link.send(ToOven::Start(self.curve(p))).is_ok()
    }

    /// Whether a start has been sent and not yet answered.
    pub fn starting(&self) -> bool {
        self.asked
            .is_some_and(|(_, t)| self.now.wrapping_sub(t) < 2000)
            && self.oven_alive()
    }

    fn begin(&mut self, name: String, profile: Option<u32>, paste: Option<Paste>, planned: Vec<u16>, bake: Option<u16>) {
        let known = |r: &Run| r.name == name && r.planned == planned && (self.heating() || r.samples.len() < 5);
        if self.current.as_ref().is_some_and(known) {
            return;
        }
        // Most of this one is missing, so its record would be wrong.
        if self.heating() && self.status.ran > 20 {
            return;
        }
        self.end_run("lost");
        self.refusal = None;
        self.heated = self.now;
        self.power = [0; 3];
        let id = self.next_run();
        self.export_from(id);
        self.current = Some(Run {
            id,
            name,
            profile,
            paste,
            started: self.unix(),
            planned,
            step: 2,
            samples: Vec::new(),
            apart: Vec::new(),
            heat: Vec::new(),
            fan: Vec::new(),
            bake,
            result: "running".into(),
            notes: String::new(),
        });
    }

    pub(crate) fn next_run(&self) -> u32 {
        self.runs.iter().map(|r| r.id).max().unwrap_or(0) + 1
    }

    fn sample(&mut self) {
        let unix = self.unix();
        let Some(r) = &mut self.current else {
            return;
        };
        let s = &self.status;
        // The clock was set after the run began.
        if r.started == 0 && unix > 0 {
            r.started = unix.saturating_sub(s.ran as u64)
        }
        for (sum, v) in self.power.iter_mut().zip([s.heat as u32, s.fan as u32, 1]) {
            *sum += v
        }
        let [heat, fan] = [self.power[0], self.power[1]].map(|p| (p / self.power[2]) as u8);
        let apart = ((s.left10 as i32 - s.right10 as i32) / 4).clamp(-128, 127) as i8;
        let due = (s.ran / r.step) as usize;
        let had = r.samples.len();
        // Joins up what was missed while the board restarted.
        let from = r.samples.last().map_or(self.status.temp10, |&t| t) as i32;
        let (rise, gap) = (self.status.temp10 as i32 - from, (due + 1).saturating_sub(had) as i32);
        while r.samples.len() <= due {
            if r.samples.len() == SAMPLES {
                halve(&mut r.samples);
                halve(&mut r.apart);
                halve(&mut r.heat);
                halve(&mut r.fan);
                r.step *= 2;
                return;
            }
            let n = (r.samples.len() - had) as i32 + 1;
            r.samples.push((from + rise * n / gap) as i16);
            r.apart.push(apart);
            r.heat.push(heat);
            r.fan.push(fan);
            self.power = [0; 3]
        }
        let every = KEEP / r.step as usize;
        if had / every < r.samples.len() / every {
            let r = r.clone();
            self.keep_run(&r)
        }
    }

    fn end_run(&mut self, result: &str) {
        let Some(mut r) = self.current.take() else {
            return;
        };
        r.result = result.into();
        r.samples.shrink_to_fit();
        r.apart.shrink_to_fit();
        r.heat.shrink_to_fit();
        r.fan.shrink_to_fit();
        self.keep_run(&r);
        self.runs.push(Kept::from(&r));
        if self.runs.len() > RUNS {
            let old = self.runs.remove(0);
            self.keep::<Run>("run", old.id, None);
        }
    }

    /// Whether Wi-Fi is as it was asked to be. A new firmware has to manage this.
    pub fn settled(&self) -> bool {
        !self.wifi.on || self.wifi.ssid.is_empty() || matches!(self.net.state, NetState::Online | NetState::PhoneSetup)
    }

    pub fn online(&self) -> bool {
        self.net.state == NetState::Online
    }
}

/// Drops every second one.
fn halve<T>(v: &mut Vec<T>) {
    let mut keep = false;
    v.retain(|_| {
        keep = !keep;
        keep
    })
}
