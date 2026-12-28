//! Finding new releases and putting them on both chips, one after the other.
//! Both files are downloaded and checked first. The Wi-Fi board goes first,
//! because it can go back by itself, and the oven follows once that has worked.

use crate::release::{Release, latest};
use crate::{Change, Hub, Staging, VERSION};
use alloc::{format, string::String};
use serde::{Deserialize, Serialize};
use t962_link::{Activity, Doing, News, ToOven, Version};

const DAY: u32 = 24 * 3600 * 1000;
const HOUR: u32 = 3600 * 1000;
/// The first oven firmware that shows an update as steps. Older ones refuse
/// theirs while they show the board's.
const STEPS_SINCE: Version = [0, 2, 5];

/// Something for the caller to get from the internet.
#[derive(Clone, PartialEq, Debug)]
pub enum Fetch {
    /// Answer with [`Hub::checked`].
    Check(String),
    /// Answer with [`Hub::downloading`], then [`Hub::downloaded`] or
    /// [`Hub::not_installed`]. Get only the files for chips that need them.
    Install { release: Release, board: bool, oven: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Work {
    #[default]
    None,
    Checking,
    Downloading(u8),
    /// Restarting into the new firmware, or running it and not sure of it yet.
    Proving,
}

/// Written before starting new firmware and read back by whichever one starts.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub(crate) struct Trial {
    slot: u32,
    /// The oven's file is waiting in flash, to go across after this.
    oven: bool,
    /// How often the power failed since.
    #[serde(default)]
    dips: u8,
}

/// Power that fails this often may be the new firmware's doing.
const DIPS: u8 = 10;

pub struct Updates {
    /// Check once a day. Nothing is installed without being asked for.
    pub automatic: bool,
    /// Which of the two firmware slots is running. Set before `start`.
    pub running: u32,
    pub latest: Option<Release>,
    /// Unix time of the last answer, 0 if the clock wasn't set.
    pub(crate) checked: Option<u64>,
    pub(crate) problem: Option<String>,
    pub(crate) trial: Option<Trial>,
    work: Work,
    wanted: Option<Fetch>,
    next: u32,
    oven_next: bool,
    no_answer: bool,
    /// How many steps a release takes, 0 for a file someone sent, and when the
    /// oven last heard of it.
    pub(crate) steps: u8,
    told: u32,
}

impl Default for Updates {
    fn default() -> Self {
        Updates {
            automatic: true,
            running: 0,
            latest: None,
            checked: None,
            problem: None,
            trial: None,
            work: Work::None,
            wanted: None,
            next: 60_000,
            oven_next: false,
            no_answer: false,
            steps: 0,
            told: 0,
        }
    }
}

impl Hub {
    /// Whether the release that was found is newer than each chip's firmware.
    pub(crate) fn outdated(&self) -> (bool, bool) {
        let new = |have: Version| self.updates.latest.as_ref().is_some_and(|r| r.version > have);
        (new(VERSION), self.oven_version.is_some_and(new))
    }

    fn news(&self) -> News {
        let u = &self.updates;
        match (u.work, self.outdated(), &u.latest) {
            (Work::Checking, ..) => News::Checking,
            _ if u.no_answer => News::NoAnswer,
            _ if u.problem.is_some() => News::NotInstalled,
            (_, (false, false), Some(_)) => News::Current,
            (_, _, Some(r)) => News::New(r.version),
            _ => News::Unknown,
        }
    }

    pub(crate) fn tell_news(&mut self) {
        let _ = self.link.send(ToOven::News(self.news()));
    }

    pub fn set_automatic(&mut self, on: bool) {
        self.updates.automatic = on;
        self.updates.next = self.now;
        let value = Some(if on { b"on".into() } else { b"off".into() });
        self.changes.push(Change { key: "updates".into(), value });
    }

    pub fn check_updates(&mut self) {
        if self.updates.work == Work::None {
            self.updates.work = Work::Checking;
            self.updates.problem = None;
            self.updates.wanted = Some(Fetch::Check(latest()));
            self.tell_news();
        }
    }

    pub fn checked(&mut self, found: Result<Release, &str>) {
        self.updates.work = Work::None;
        self.updates.no_answer = found.is_err();
        self.updates.next = self.now.wrapping_add(if found.is_ok() { DAY } else { HOUR });
        match found {
            Ok(r) => {
                self.updates.latest = Some(r);
                self.updates.checked = Some(self.unix());
            }
            Err(e) => self.updates.problem = Some(e.into()),
        }
        self.tell_news();
    }

    pub fn install_update(&mut self) -> Result<(), (u16, String)> {
        let no = |s: &str| Err((409, s.into()));
        let (board, oven) = self.outdated();
        if self.updates.work == Work::Checking {
            return no("Still checking for a new version. Try again in a moment.");
        }
        if self.busy_updating() || self.oven_update.is_some() || self.status.activity == Activity::Updating {
            return no("An update is being installed.");
        }
        if !self.oven_alive() {
            return no("Switch the oven on first, so both chips get the update.");
        }
        if self.heating() || self.starting() {
            return no("The oven is running. Update it afterwards.");
        }
        let Some(release) = self.updates.latest.clone().filter(|_| board || oven) else {
            return no("Both chips already have the latest version.");
        };
        self.updates.problem = None;
        self.updates.work = Work::Downloading(0);
        self.updates.wanted = Some(Fetch::Install { release, board, oven });
        self.updates.steps = 1 + board as u8 + oven as u8;
        self.tell_step(1, Doing::Download(0));
        Ok(())
    }

    /// Whether a release is on its way to the Wi-Fi board.
    pub fn busy_updating(&self) -> bool {
        matches!(self.updates.work, Work::Downloading(_) | Work::Proving)
    }

    fn tell_step(&mut self, step: u8, doing: Doing) {
        self.updates.told = self.now;
        let _ = self.link.send(ToOven::Step { step, steps: self.updates.steps, doing });
        if let Doing::Download(p) = doing {
            self.board_update(p)
        }
    }

    pub fn to_fetch(&mut self) -> Option<Fetch> {
        self.updates.wanted.take()
    }

    pub fn downloading(&mut self, percent: u8) {
        if self.updates.work != Work::Downloading(percent) {
            self.updates.work = Work::Downloading(percent);
            if percent.is_multiple_of(3) {
                self.tell_step(1, Doing::Download(percent))
            }
        }
    }

    /// Every file arrived and is good. The caller restarts if the board had one.
    pub fn downloaded(&mut self, board: bool, oven: bool) {
        if board {
            self.start_trial(oven)
        } else {
            self.updates.work = Work::None;
            self.updates.oven_next = oven;
        }
    }

    pub fn not_installed(&mut self, why: String) {
        if self.updates.work == Work::Proving {
            self.end_trial()
        }
        self.updates.work = Work::None;
        self.updates.steps = 0;
        self.updates.problem = Some(why);
        self.tell_news();
    }

    /// The board is about to restart into the other slot.
    pub fn start_trial(&mut self, oven: bool) {
        self.updates.work = Work::Proving;
        let t = Trial { slot: 1 - self.updates.running, oven, dips: 0 };
        self.changes.push(Change { key: "trial".into(), value: serde_json::to_vec(&t).ok() });
    }

    /// Whether this firmware still has to prove itself.
    pub fn on_trial(&self) -> bool {
        self.updates.trial.is_some_and(|t| t.slot == self.updates.running)
    }

    /// Whether firmware that restarted while on trial gets to carry on. Weak
    /// power says nothing about the firmware, and anything else does.
    pub fn may_go_on(&mut self) -> bool {
        let Some(t) = &mut self.updates.trial else { return true };
        t.dips = t.dips.saturating_add(1);
        let fine = self.reset.starts_with("power") && t.dips <= DIPS;
        self.changes.push(Change { key: "trial".into(), value: serde_json::to_vec(t).ok() });
        fine
    }

    pub(crate) fn check_trial(&mut self) {
        match self.updates.trial {
            Some(t) if t.slot == self.updates.running => {
                self.updates.work = Work::Proving;
                self.updates.steps = if t.oven { 3 } else { 0 }
            }
            Some(_) => {
                self.end_trial();
                self.updated = Some(false);
                self.updates.problem =
                    Some("The new firmware for the Wi-Fi board didn't work, so it went back to the old one.".into());
            }
            None => {}
        }
    }

    fn end_trial(&mut self) {
        self.updates.trial = None;
        self.changes.push(Change { key: "trial".into(), value: None });
    }

    /// The running firmware has proved itself.
    pub fn trusted(&mut self) {
        if let Some(t) = self.updates.trial {
            self.end_trial();
            self.updates.work = Work::None;
            self.updates.oven_next = t.oven;
            self.updated = Some(true);
        }
    }

    pub(crate) fn poll_updates(&mut self, staging: &dyn Staging) {
        let due = self.now.wrapping_sub(self.updates.next) as i32 >= 0;
        if self.updates.automatic && due && self.online() {
            self.updates.next = self.now.wrapping_add(HOUR);
            self.check_updates()
        }
        let restarted = self.updates.work == Work::Proving && self.updates.trial.is_some_and(|t| t.oven);
        if restarted && self.now.wrapping_sub(self.updates.told) > 3000 {
            self.tell_step(2, Doing::Restart)
        }
        // By the time the board has restarted, older firmware has left its update.
        let willing = self.updates.steps == 3
            || self.oven_version >= Some(STEPS_SINCE)
            || self.status.activity != Activity::Updating;
        if self.updates.oven_next && willing && self.unoccupied().is_ok() {
            self.updates.oven_next = false;
            if let Some(h) = staging.header()
                && self.oven_version.is_some_and(|v| h.version > v)
            {
                self.update_oven(h)
            }
        }
    }

    pub(crate) fn updates_json(&self) -> serde_json::Value {
        let name = |[a, b, c]: Version| format!("{a}.{b}.{c}");
        let u = &self.updates;
        let step = |what: &str, version: Option<Version>, percent: Option<u8>| {
            let number = match what {
                "download" => 1,
                "board" => 2,
                _ => u.steps,
            };
            serde_json::json!({
                "step": what,
                "number": (u.steps > 0).then_some(number),
                "of": (u.steps > 0).then_some(u.steps),
                "version": version.map(name),
                "percent": percent,
            })
        };
        let coming = u.latest.as_ref().map(|r| r.version);
        let installing = match (&self.oven_update, u.work) {
            (Some((h, at)), _) => {
                let done = if *at == u32::MAX { 0 } else { *at as u64 * 100 / h.len as u64 };
                Some(step("oven", Some(h.version), Some(done as u8)))
            }
            (_, Work::Downloading(p)) => Some(step("download", coming, Some(p))),
            (_, Work::Proving) => Some(step("board", None, None)),
            _ if u.oven_next => Some(step("oven", None, Some(0))),
            _ => None,
        };
        let (board, oven) = self.outdated();
        serde_json::json!({
            "board": name(VERSION),
            "oven": self.oven_version.map(name),
            "latest": u.latest.as_ref().map(|r| serde_json::json!({
                "version": name(r.version),
                "newer": board || oven,
                "page": r.page(),
            })),
            "checking": u.work == Work::Checking,
            "checked": u.checked,
            "automatic": u.automatic,
            "installing": installing,
            "last": self.updated.map(|ok| if ok { "installed" } else { "failed" }),
            "problem": u.problem,
        })
    }
}

