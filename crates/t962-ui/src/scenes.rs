use crate::app::{App, SAFE, SETTINGS, SETUP_ROWS, Screen, setting};
use crate::gfx::{Align::*, *};
use crate::profile::{BUILTIN, Curve};
use core::fmt::{self, Display, Formatter};
use t962_link::{Fault, climb, NetState, News, UNIT, Version};

pub(crate) type Ridge = [i16; 128];

pub(crate) struct Clock(pub i32);
impl Display for Clock {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(f, "{}:{:02}", self.0 / 60, self.0 % 60)
    }
}

pub(crate) struct Dots(pub Version);
impl Display for Dots {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

pub(crate) fn rise(temp: i32, h: i32) -> i32 {
    ((temp - 20) * h / 230).clamp(0, h + 8)
}

/// Whole minutes, such as "4 min".
pub(crate) struct Minutes(pub u16);
impl Display for Minutes {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self.0 {
            0..60 => write!(f, "1 min"),
            s => write!(f, "{} min", (s + 30) / 60),
        }
    }
}

/// Curve heights across `w` columns starting at `x0`. Columns outside are -1.
pub(crate) fn ridge(c: Curve, x0: i32, w: i32, h: i32) -> Ridge {
    let mut r = [-1; 128];
    let secs = c.secs();
    for i in 0..w {
        if let Some(v) = r.get_mut((x0 + i) as usize) {
            *v = rise(c.at(i * secs / (w - 1)), h) as i16
        }
    }
    r
}

pub(crate) fn stars(fb: &mut Fb, now: u32, floor: i32, count: u32) {
    for i in 0..count {
        let h = hash(i + 40);
        let (x, y) = ((h & 127) as i32, ((h >> 8) % floor as u32) as i32);
        let beat = (now / 160 + (h >> 16)) % 40;
        if beat > 1 {
            fb.set(x, y, true)
        }
        if i % 7 == 0 && beat > 32 {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                fb.set(x + dx, y + dy, true)
            }
        }
    }
    let t = now % 9000;
    if t < 420 {
        let h = hash(now / 9000);
        let (x, y) = (
            20 + (h % 60) as i32 + t as i32 / 9,
            1 + (h >> 8) as i32 % 8 + t as i32 / 26,
        );
        for i in 0..9 {
            fb.glow(x - i, y - i / 3, 64 - i * 6)
        }
    }
}

pub(crate) fn hills(fb: &mut Fb, base: i32, h: i32, level: i32) {
    for x in 0..W {
        let v = h + (sin(x * 3 + 20) * h / 3 + sin(x * 7) * h / 6 + sin(x * 17 + 9) * h / 14) / 127;
        for y in base - v..base {
            fb.shade(x, y, if y == base - v { level * 3 } else { level })
        }
    }
}

/// A peak lit from the right, with a broken shadow edge falling from the summit.
pub(crate) fn mountain(fb: &mut Fb, r: &Ridge, base: i32) {
    let mut top = 0;
    for x in 0..128 {
        if r[x] > r[top] {
            top = x
        }
    }
    let crest = base - r[top] as i32;
    for x in 0..W {
        let v = r[x as usize] as i32;
        if v < 0 {
            continue;
        }
        for y in base - v..base {
            let d = y - crest;
            let edge = top as i32 + (sin(d * 23) * (3 + d / 5) + sin(d * 57) * 2) / 127 - d / 4;
            let depth = y - (base - v);
            fb.shade(
                x,
                y,
                if x > edge {
                    58 - depth * 2 - (x - edge) / 3
                } else {
                    9 - depth / 3
                },
            )
        }
        fb.set(x, base - v, true);
        if x > 0 && r[x as usize - 1] >= 0 {
            let p = r[x as usize - 1] as i32;
            for y in base - v.max(p)..base - v.min(p) {
                fb.set(x, y, true)
            }
        }
    }
}

/// The first row of an update's mountain in each column.
pub fn tops() -> [u8; 128] {
    ridge(Curve(BUILTIN[0].temps), 0, W, 27).map(|v| (H - v as i32) as u8)
}

/// The mountain with the sun at column `sun` on its way up.
pub fn climbing(fb: &mut Fb, sun: i32) {
    let tops = tops();
    for x in 0..128 {
        for (p, b) in climb::column(&tops, x, sun).to_le_bytes().into_iter().enumerate() {
            fb.px[p][x as usize] = b
        }
    }
}

pub(crate) fn halo(fb: &mut Fb, cx: i32, cy: i32, r: i32, level: i32) {
    let r2 = r * r;
    let k = level * 1024 / r2.max(1);
    for y in (cy - r).max(0)..(cy + r + 1).min(H) {
        let dy2 = (y - cy) * (y - cy);
        for x in (cx - r).max(0)..(cx + r + 1).min(W) {
            let d2 = dy2 + (x - cx) * (x - cx);
            if d2 < r2 {
                fb.glow(x, y, (r2 - d2) * k >> 10)
            }
        }
    }
}

fn sun(fb: &mut Fb, cx: i32, cy: i32, r: i32, rays: i32, now: u32) {
    fb.disc(cx, cy, r + 2, false);
    fb.disc(cx, cy, r, true);
    if rays > 0 {
        for i in 0..10 {
            let a = i * 256 / 10 + (now / 55) as i32;
            let len = r + 5 + rays + sin((now / 7) as i32 + i * 85) * 2 / 127;
            for (turn, lit) in [(-7, false), (7, false), (0, true)] {
                let (c, s) = (cos(a + turn), sin(a + turn));
                for d in r + 3..len {
                    fb.set(cx + (c * d + 64) / 127, cy + (s * d + 64) / 127, lit)
                }
            }
        }
    }
}

/// A moon lit by `lit`/256, filling from the right.
fn moon(fb: &mut Fb, cx: i32, cy: i32, r: i32, lit: i32) {
    for dy in -r..=r {
        let w = ((r * r + r - dy * dy) as u32).isqrt() as i32;
        let edge = w * (128 - lit) / 128;
        for dx in -w..=w {
            let rough = (hash((dy + 60) as u32) & 1) as i32;
            if dx >= edge + rough || lit >= 256 {
                let crater = |x: i32, y: i32, s: i32| {
                    let d = (dx * 20 - x * r) * (dx * 20 - x * r)
                        + (dy * 20 - y * r) * (dy * 20 - y * r);
                    d < s * s * r * r
                };
                let sea = crater(5, -7, 6)
                    || crater(-6, 2, 7)
                    || crater(8, 7, 4)
                    || crater(-2, -12, 3)
                    || crater(1, 12, 3);
                fb.shade(cx + dx, cy + dy, if sea && r > 9 { 38 } else { 64 })
            } else {
                fb.shade(cx + dx, cy + dy, if r > 9 { 5 } else { 0 })
            }
        }
    }
}

/// Where the keys' names and labels start.
pub(crate) const FOOT: i32 = 47;
/// Height of a row in a list. Four fit above the keys.
pub(crate) const ROW: i32 = 12;
/// Middles of the labels for F1 to F4.
const KEYS: [i32; 4] = [11, 36, 62, 88];

/// The name printed on a key, three pixels wide a letter.
fn key_name(fb: &mut Fb, name: &str, cx: i32, top: i32) {
    let x = cx - name.len() as i32 * 2 + 1;
    for (i, c) in name.bytes().enumerate() {
        let rows = match c {
            b'F' => [7, 4, 6, 4, 4],
            b'1' => [2, 6, 2, 2, 7],
            b'2' => [6, 1, 2, 4, 7],
            b'3' => [6, 1, 2, 1, 6],
            b'4' => [5, 5, 7, 1, 1],
            _ => [3, 4, 2, 1, 6],
        };
        for (y, r) in rows.into_iter().enumerate() {
            for dx in 0..3 {
                if r >> (2 - dx) & 1 != 0 {
                    fb.set(x + i as i32 * 4 + dx, top + 1 + y as i32, false)
                }
            }
        }
    }
}

/// A small key cap.
pub(crate) fn cap(fb: &mut Fb, name: &str, cx: i32, top: i32) {
    fb.pill(cx - 6, top, 13, 7);
    key_name(fb, name, cx, top);
}

/// What S does, on a key cap in the right corner, as S is the last key.
pub(crate) fn button(fb: &mut Fb, s: &str) {
    let x = 101;
    fb.rect(x - 1, FOOT - 2, 30, 19, false);
    fb.pill(x, FOOT, 27, 17);
    key_name(fb, "S", x + 13, FOOT);
    fb.text(&SMALL, s, x + 13, 62, Center, false);
}

/// Labels for F1 to F4 and S, each under a cap with the key's name. The keys are
/// spread wider than the display, so position alone doesn't say which is which.
/// A key with an empty label does nothing and gets no cap. A space gives it one
/// and leaves room for a picture.
pub(crate) fn keys(fb: &mut Fb, k: [&str; 4], main: &str) {
    fb.rect(0, FOOT, W, H - FOOT, false);
    for ((s, name), cx) in k.into_iter().zip(["F1", "F2", "F3", "F4"]).zip(KEYS) {
        if s.is_empty() {
            continue;
        }
        cap(fb, name, cx, FOOT);
        let half = (width(&SMALL, s) + 1) / 2;
        fb.text(&SMALL, s, cx.clamp(half, 99 - half), 62, Center, true);
    }
    if !main.is_empty() {
        button(fb, main)
    }
}

impl App {
    pub(crate) fn scene(&self, fb: &mut Fb) {
        let age = self.now.wrapping_sub(self.entered) as i32;
        match self.screen {
            Screen::Boot => self.boot(fb, age),
            Screen::Home => self.home(fb),
            Screen::Pick => self.pick(fb),
            Screen::Change => self.change(fb),
            Screen::Shape => self.reshaping(fb),
            Screen::Dots => self.dots(fb),
            Screen::Bake | Screen::Baking => self.bake(fb),
            Screen::Setup => self.setup(fb),
            Screen::About => self.about(fb),
            Screen::Run => self.run(fb),
            Screen::Done => self.done(fb),
            Screen::Fault => self.fault(fb),
            Screen::Wifi => self.wifi(fb, age),
            Screen::Networks => self.networks(fb),
            Screen::Typing | Screen::Naming => self.typing(fb),
            Screen::Scan => self.scan(fb),
            Screen::Password => self.password(fb),
            Screen::Update => self.updating(fb),
            Screen::Firmware => self.firmware(fb),
            Screen::Loading => self.loading(fb),
        }
    }

    fn boot(&self, fb: &mut Fb, age: i32) {
        let t = age.min(2000);
        let up = 2000 - (2000 - t) * (2000 - t) / 2000;
        let cy = 74 - up * 36 / 2000;
        stars(fb, self.now, 40, ((2000 - t) / 60) as u32);
        halo(fb, 78, cy, 14 + up * 26 / 2000, 46);
        sun(fb, 78, cy, 9, up * 9 / 2000, self.now);
        hills(fb, H, 12, 8);
        mountain(fb, &ridge(self.curve(0), 0, W, 27), H);
        let show = (age - 900) / 12;
        if show > 0 {
            let before = fb.px;
            fb.label(&TITLE, "open t962", 4, 17, Left);
            fb.dissolve(&before, show.min(64));
        }
    }

    fn home(&self, fb: &mut Fb) {
        stars(fb, self.now, 34, 26);
        moon(fb, 115, 11, 8, 84);
        hills(fb, FOOT, 13, 10);
        mountain(fb, &ridge(self.curve(self.sel), 0, W, 29), FOOT);
        fb.degrees(&NUM32, self.temp_shown(), self.letter(), 1, 34, 3);
        fb.label(
            &SMALL,
            if self.temp() > SAFE { "Hot" } else { "Ready" },
            2,
            45,
            Left,
        );
        fb.label(&BOLD, self.name(self.sel), 127, 45, Right);
        keys(fb, ["Bake", "Curve", "Menu", if self.board || self.wifi_trouble() { " " } else { "" }], "Start");
        if self.wifi_trouble() {
            // Three digits leave no room for the words.
            if self.temp_shown() < 100 {
                fb.label(&SMALL, "No Wi-Fi", 84, 9, Center);
            }
            self.signal(fb, 85, 62);
            if self.now / 500 % 4 != 0 {
                fb.rect(94, 55, 2, 5, true);
                fb.rect(94, 61, 2, 2, true)
            }
        } else if self.board {
            self.signal(fb, 88, 62)
        }
        if matches!(self.news, News::New(_)) {
            fb.disc(77, 57, 1, true)
        }
    }

    fn pick(&self, fb: &mut Fb) {
        let count = self.count() as i32;
        let ring = count * 256;
        for back in (0..count).rev() {
            let i = (self.sel_pos / 256 + back).rem_euclid(count);
            let d = (i * 256 - self.sel_pos + 256).rem_euclid(ring) - 256;
            if d > 900 {
                continue;
            }
            let scale = 256 - d.max(0) * 22 / 256;
            let w = 126 * scale / 256;
            let base = if d < 0 {
                45 - d * 32 / 256
            } else {
                45 - d * 4 / 256
            };
            let r = ridge(self.curve(i as usize), (W - w) / 2, w, 24 * scale / 256);
            if d.abs() < 40 {
                mountain(fb, &r, base);
                continue;
            }
            let mut prev = -1;
            for x in 0..W {
                let v = r[x as usize] as i32;
                if v >= 0 {
                    for y in base - v..base {
                        fb.set(x, y, false)
                    }
                    let p = if prev < 0 { v } else { prev };
                    for y in base - v.max(p)..=base - v.min(p) {
                        fb.shade(x, y, 64 - d.max(0) / 40)
                    }
                }
                prev = v;
            }
        }
        self.heading(fb);
        keys(fb, ["Back", "<", ">", "Edit"], "Use");
    }

    /// The chosen curve's name, peak and length.
    pub(crate) fn heading(&self, fb: &mut Fb) {
        let c = self.curve(self.sel);
        fb.label(&BOLD, self.name(self.sel), 1, 9, Left);
        fb.label(
            &SMALL,
            format_args!("{}{} {}", self.shown(c.peak()), self.letter(), Clock(c.secs())),
            127,
            9,
            Right,
        );
    }

    fn bake(&self, fb: &mut Fb) {
        const SEA: i32 = 38;
        let running = self.screen == Screen::Baking;
        let r = 8 + (self.bake_temp - 30) * 7 / 270;
        let left = if running {
            self.bake_left_ms / 1000
        } else {
            self.bake_secs
        };
        let high = SEA - r - 5;
        let low = SEA + r + 1;
        let cy = if running && !self.bake_hot {
            low - (low - high) * (self.temp() - 24).max(0) / (self.bake_temp - 24).max(1)
        } else if running {
            low - (low - high) * left / self.bake_secs.max(1)
        } else {
            low - (low - high) * (left + 1200) / 6900
        };
        let cx = 62;
        stars(fb, self.now, SEA - 8, 12);
        halo(fb, cx, cy, r * 2 + 8 + sin((self.now / 14) as i32) / 80, 34);
        sun(fb, cx, cy, r, 0, self.now);
        fb.rect(0, SEA, W, H - SEA, false);
        for x in 0..W {
            fb.set(x, SEA, true)
        }
        for y in SEA + 2..FOOT {
            let d = y - SEA;
            let phase = (self.now / 9) as i32;
            let wob = sin(phase + d * 47) * (1 + d / 4) / 127;
            let w = r + 2 - d / 3 + sin(phase / 2 + d * 90) * 3 / 127;
            if d % 2 == 0 {
                for x in cx + wob - w..=cx + wob + w {
                    fb.glow(x, y, 70 - (x - cx - wob).abs() * 3)
                }
                for i in 0..3u32 {
                    let h = hash(d as u32 * 9 + i);
                    let x = ((h & 0xfff) as i32 + self.now as i32 / (90 - d * 4)) % 150 - 10;
                    for k in 0..2 + d / 3 {
                        fb.set(x + k, y, true)
                    }
                }
            }
        }
        // The number that + and - change is lit from behind.
        let (x, w) = if self.bake_time {
            let w = width(&NUM18, Clock(left)) + 3;
            (W - w, w)
        } else {
            (0, width(&NUM18, self.shown(self.bake_temp)) + 16)
        };
        fb.rect(x, 0, w, 23, false);
        fb.degrees(&NUM18, self.shown(self.bake_temp), self.letter(), 1, 20, 2);
        fb.label(&NUM18, Clock(left), 127, 20, Right);
        for y in 0..23 {
            for x in x..x + w {
                fb.flip(x, y)
            }
        }
        fb.label(&SMALL, format_args!("now {}{}", self.temp_shown(), self.letter()), 2, 32, Left);
        let state = if !running {
            "bake"
        } else if self.bake_hot {
            "left"
        } else {
            "heating"
        };
        fb.label(&SMALL, state, 126, 32, Right);
        let f = self.fahrenheit();
        let (other, less, more) = match (self.bake_time, f) {
            (true, _) => ("Temp", "-5m", "+5m"),
            (_, true) => ("Time", "-10F", "+10F"),
            _ => ("Time", "-5C", "+5C"),
        };
        keys(
            fb,
            [if running { "" } else { "Back" }, other, less, more],
            if running { "Stop" } else { "Start" },
        );
    }

    pub(crate) fn letter(&self) -> char {
        if self.fahrenheit() { 'F' } else { 'C' }
    }

    fn setup(&self, fb: &mut Fb) {
        let scroll = (self.row_pos - 256).clamp(0, (SETUP_ROWS as i32 - 4) * 256) * ROW / 256;
        let bar = self.row_pos * ROW / 256 - scroll;
        for i in 0..SETUP_ROWS {
            let y = i as i32 * ROW - scroll;
            if !(-ROW..FOOT).contains(&y) {
                continue;
            }
            if i == 0 {
                fb.text(&BOLD, "Wi-Fi", 5, y + 9, Left, true);
                fb.text(&SMALL, self.wifi_word(), 109, y + 9, Right, true);
                fb.text(&BOLD, ">", 118, y + 9, Right, true);
                continue;
            }
            if i > SETTINGS.len() {
                if i == SETTINGS.len() + 1 {
                    if matches!(self.news, News::New(_)) {
                        // This only just fits.
                        fb.text(&SMALL, "Firmware", 3, y + 9, Left, true);
                        fb.text(&SMALL, "Update available", 114, y + 9, Right, true);
                        fb.text(&SMALL, ">", 120, y + 9, Right, true);
                        continue;
                    }
                    fb.text(&BOLD, "Firmware", 5, y + 9, Left, true);
                    fb.text(&SMALL, Dots(self.version), 109, y + 9, Right, true);
                    fb.text(&BOLD, ">", 118, y + 9, Right, true);
                    continue;
                }
                fb.text(&BOLD, "About this oven", 5, y + 9, Left, true);
                fb.text(&BOLD, ">", 118, y + 9, Right, true);
                continue;
            }
            let i = setting(i);
            let v = self.settings[i];
            fb.text(&SMALL, SETTINGS[i].name, 5, y + 9, Left, true);
            match i {
                0 => fb.text(&BOLD, v, 118, y + 9, Right, true),
                1 => fb.text(
                    &BOLD,
                    format_args!("{}.{} s", v / 10, v % 10),
                    118,
                    y + 9,
                    Right,
                    true,
                ),
                2 | 4 => fb.text(
                    &BOLD,
                    format_args!("{}.{:02}", v / 100, v % 100),
                    118,
                    y + 9,
                    Right,
                    true,
                ),
                UNIT => fb.text(&BOLD, if self.fahrenheit() { "Fahrenheit" } else { "Celsius" }, 118, y + 9, Right, true),
                _ => {
                    let q = (v - 100) * if self.fahrenheit() { 45 } else { 25 };
                    let sign = if q < 0 { "-" } else { "+" };
                    fb.text(
                        &BOLD,
                        format_args!("{sign}{}.{:02}", q.abs() / 100, q.abs() % 100),
                        118,
                        y + 9,
                        Right,
                        true,
                    )
                }
            };
        }
        for y in bar..bar + ROW - 1 {
            for x in 1..122 {
                if !((x == 1 || x == 121) && (y == bar || y == bar + ROW - 2)) {
                    fb.flip(x, y)
                }
            }
        }
        for y in 0..45 {
            fb.shade(126, y, 14)
        }
        fb.rect(
            125,
            self.row_pos * 33 / ((SETUP_ROWS as i32 - 1) * 256),
            3,
            12,
            true,
        );
        let opens = self.row == 0 || self.row > SETTINGS.len();
        keys(
            fb,
            [
                "Up",
                "Down",
                match self.row {
                    1 => "C",
                    _ if opens => "",
                    _ => "-",
                },
                match self.row {
                    1 => "F",
                    _ if opens => "Select",
                    _ => "+",
                },
            ],
            "Done",
        );
    }

    fn firmware(&self, fb: &mut Fb) {
        const X: i32 = 105;
        let new = matches!(self.news, News::New(_));
        stars(fb, self.now, 40, 26);
        hills(fb, FOOT, 12, 9);
        // A new version hangs from a parachute until someone lets it land.
        let (sway, y) = match self.news {
            News::Current => (0, 36),
            _ => (sin((self.now / 26) as i32) * 5 / 127, 25 + sin((self.now / 17) as i32) * 2 / 127),
        };
        let (x, top) = (X + sway, y - 15);
        if self.news != News::Current {
            for i in -13..=13i32 {
                let h = (13 * 13 - i * i).isqrt() * 10 / 13;
                for v in 0..=h {
                    fb.set(x + i, top - v, v == h || v == 0 && i % 9 != 0 || i.abs() % 9 == 4);
                }
            }
            for i in [-13, -4, 4, 13] {
                fb.line(x + i, top, X + sway / 2 + i.signum() * 3, y, true)
            }
        }
        let bx = X + sway / 2;
        fb.rect(bx - 6, y, 13, 11, false);
        fb.rect(bx - 5, y + 1, 11, 9, true);
        fb.line(bx, y + 1, bx, y + 9, false);
        fb.line(bx - 5, y + 4, bx + 5, y + 4, false);
        fb.rect(0, 3, 84, 46, false);
        let net = self.net.state;
        match self.news {
            _ if !self.board => fb.label(&BOLD, "No Wi-Fi", 2, 13, Left),
            _ if net == NetState::Off => fb.label(&BOLD, "Wi-Fi is off", 2, 13, Left),
            _ if net == NetState::Joining => fb.label(&BOLD, "Joining Wi-Fi", 2, 13, Left),
            _ if !self.online() => fb.label(&BOLD, "Not on Wi-Fi", 2, 13, Left),
            News::New(_) => fb.label(&BOLD, "Update available", 2, 13, Left),
            News::Checking => fb.label(&BOLD, "Checking", 2, 13, Left),
            News::Current => fb.label(&BOLD, "Up to date", 2, 13, Left),
            News::NoAnswer => fb.label(&BOLD, "No answer", 2, 13, Left),
            News::NotInstalled => fb.label(&BOLD, "Didn't install", 2, 13, Left),
            News::Unknown => fb.label(&BOLD, "Firmware", 2, 13, Left),
        };
        fb.label(&SMALL, format_args!("Oven {}", Dots(self.version)), 2, 26, Left);
        if self.board {
            fb.label(&SMALL, format_args!("Wi-Fi board {}", Dots(self.board_version)), 2, 36, Left);
        } else {
            fb.label(&SMALL, "Wi-Fi board missing", 2, 36, Left);
        }
        let hint = match self.news {
            _ if !self.board => "Check its power.",
            _ if !self.online() => "Updates need Wi-Fi.",
            News::NotInstalled => "The web page says why.",
            _ if self.offers_boot() => "New loading screen",
            _ => "",
        };
        match self.news {
            News::New(v) if self.online() => fb.label(&SMALL, format_args!("New version {}", Dots(v)), 2, 45, Left),
            _ => fb.label(&SMALL, hint, 2, 45, Left),
        };
        let first = match net {
            _ if self.can_check() => "Check",
            _ if !self.board => "",
            NetState::Off => "Turn on",
            NetState::Unset => "Set up",
            _ if self.can_rejoin() => "Join",
            _ => "",
        };
        let third = if self.board && !self.online() && net != NetState::Unset { "Wi-Fi" } else { "" };
        let last = if new && self.online() || self.offers_boot() { "Install" } else { "" };
        keys(fb, [first, "", third, last], "Back");
    }

    /// Shows what the new bootloader draws.
    fn loading(&self, fb: &mut Fb) {
        let t = self.now / 64 % 238;
        climbing(fb, climb::place(t.min(238 - t), 119));
        // The keys would hide most of the mountain.
        fb.px.rotate_left(1);
        let (title, hint, last) = match self.boot_asked {
            Some(_) if self.awaits_boot() => ("Installing", "Leave it plugged in", ""),
            Some(_) => ("Didn't install", "No answer from the board", "Again"),
            None if self.temp() > SAFE => ("New loading screen", "Let the oven cool first", ""),
            None => ("New loading screen", "Takes two seconds", "Install"),
        };
        fb.label(&BOLD, title, 2, 10, Left);
        match self.cooldown.left() {
            Some(s) if self.boot_asked.is_none() => fb.label(&SMALL, format_args!("Cool enough in {}", Minutes(s)), 2, 21, Left),
            _ => fb.label(&SMALL, hint, 2, 21, Left),
        };
        keys(fb, ["", "", "", last], "Back");
    }

    fn about(&self, fb: &mut Fb) {
        stars(fb, self.now, 63, 30);
        let turn = (self.now / 40) as i32;
        let tilt = 40 + sin((self.now / 60) as i32) * 10 / 127;
        let (st, ct, sp, cp) = (sin(turn), cos(turn), sin(tilt), cos(tilt));
        let at = |x: i32, y: i32, z: i32| {
            let (u, v) = ((x * ct - y * st) / 127, (x * st + y * ct) / 127);
            (32 + u, 31 + (v * sp - z * cp) / 127)
        };
        const E: i32 = 17;
        let near = [ct, -st, -ct, st];
        let corners = [(E, E), (-E, E), (-E, -E), (E, -E)];
        let pins = |fb: &mut Fb, front: bool| {
            for side in 0..4 {
                if (near[side] > 0) != front {
                    continue;
                }
                for i in -3..=3 {
                    let t = i * 5;
                    let p = |out: i32, z: i32| match side {
                        0 => at(t, E + out, z),
                        1 => at(-E - out, t, z),
                        2 => at(t, -E - out, z),
                        _ => at(E + out, t, z),
                    };
                    let (a, b, c) = (p(0, 0), p(4, 0), p(5, -5));
                    fb.line(a.0, a.1, b.0, b.1, true);
                    fb.line(b.0, b.1, c.0, c.1, true);
                }
            }
        };
        pins(fb, false);
        for side in 0..4 {
            if near[side] > 0 {
                let (a, b) = (corners[side], corners[(side + 1) % 4]);
                for z in -4..=3 {
                    let (p, q) = (at(a.0, a.1, z), at(b.0, b.1, z));
                    fb.line(p.0, p.1, q.0, q.1, z == -4);
                    fb.set(p.0, p.1, true);
                    fb.set(q.0, q.1, true);
                }
            }
        }
        let glint = (self.now / 24) as i32 % 160 - 50;
        for py in 0..H {
            let v = ((py - 31) * 127 + 3 * cp) / sp;
            for px in 0..64 {
                let u = px - 32;
                let (x, y) = ((u * ct + v * st) / 127, (v * ct - u * st) / 127);
                if x.abs() <= E && y.abs() <= E {
                    let edge = x.abs() == E || y.abs() == E;
                    let hole = (x + 11) * (x + 11) + (y + 11) * (y + 11) < 7;
                    let shine = 34 - (px + py / 2 - glint - 20).abs() * 4;
                    fb.shade(px, py, if edge || hole { 64 } else { shine.max(7) })
                }
            }
        }
        pins(fb, true);
        fb.label(&BOLD, "open t962", 126, 10, Right);
        fb.label(&SMALL, format_args!("version {}", Dots(self.version)), 126, 21, Right);
        fb.label(&SMALL, "LPC2134", 126, 31, Right);
        fb.label(&SMALL, "55 MHz, 16 KB", 126, 41, Right);
        button(fb, "Back");
    }

    fn run(&self, fb: &mut Fb) {
        const TALL: i32 = 46;
        let c = self.run_curve();
        let secs = self.run_ms as i32 / 1000;
        let temp = self.temp();
        let cooling = secs > c.peak_time();
        let goal = ridge(c, 0, W, TALL);
        let n = self.hist_len.max(1) as i32 - 1;
        let (cx, cy) = (n, H - 1 - rise(temp, TALL));
        let heat = (temp - 30).clamp(0, 230);
        let pulse = sin((self.now / 9) as i32) / 64;
        stars(fb, self.now, 40, (26 - heat / 9).max(0) as u32);
        halo(fb, cx, cy, 10 + heat / 8 + pulse, 30 + heat / 9);
        hills(fb, H, 15, 6);
        for x in 0..W {
            let past = x <= n;
            let g = goal[x as usize] as i32;
            let v = if past {
                rise(self.hist[x as usize] as i32, TALL)
            } else {
                g
            };
            let top = H - 1 - v;
            for y in top..H {
                let depth = y - top;
                if past {
                    let near = 14 - (n - x).min(28) / 2;
                    fb.shade(x, y, (54 - depth * 3 / 2 + near).max(12))
                } else {
                    fb.shade(x, y, if depth == 0 { 64 } else { 4 - depth / 6 })
                }
            }
            if past && g < v - 1 {
                fb.set(x, H - 1 - g, false)
            } else if past && g > v + 1 {
                fb.glow(x, H - 1 - g, 32)
            }
        }
        let rays = if cooling { 0 } else { heat / 38 };
        sun(fb, cx, cy, 5, rays, self.now);
        if temp > 120 && !cooling {
            for i in 0..9u32 {
                let life = self.now / 11 + i * 29;
                let (h, up) = (hash(life / 96 * 16 + i), (life % 96) as i32 / 3);
                let x = cx + (h % 17) as i32 - 8 + sin(up * 9 + (h >> 8) as i32) * 3 / 127;
                fb.glow(x, cy - 8 - up, 80 - up * 2)
            }
        }
        fb.degrees(&NUM24, self.temp_shown(), self.letter(), 1, 25, 1);
        let goal_now = c.at(secs);
        let melt = self.run_melt();
        let phase = if cooling && goal_now < melt.max(60) {
            "Cooling"
        } else if melt == 0 {
            "Testing"
        } else if goal_now >= melt {
            "Reflow"
        } else if goal_now >= melt - 70 {
            "Soak"
        } else {
            "Preheat"
        };
        fb.label(&BOLD, phase, 2, 36, Left);
        fb.label(&BOLD, Clock(c.secs() - secs), 126, 9, Right);
        fb.label(&SMALL, format_args!("target {}{}", self.shown(goal_now), self.letter()), 126, 19, Right);
        button(fb, "Stop");
    }

    fn done(&self, fb: &mut Fb) {
        let temp = self.temp();
        let safe = temp <= SAFE;
        let lit = if safe {
            256
        } else {
            (256 - (temp - SAFE) * 240 / 200).clamp(24, 250)
        };
        stars(fb, self.now, 56, 34);
        halo(
            fb,
            97,
            25,
            25 + lit / 26 + sin((self.now / 16) as i32) / 80,
            4 + lit / 9,
        );
        fb.disc(97, 25, 21, false);
        moon(fb, 97, 25, 19, lit);
        hills(fb, H, 11, 9);
        fb.degrees(&NUM32, self.temp_shown(), self.letter(), 1, 34, 3);
        fb.label(
            &BOLD,
            if safe { "Cool now" } else { "Done, still hot" },
            2,
            47,
            Left,
        );
        if safe {
            fb.label(&SMALL, "Take your board", 2, 59, Left)
        } else if let Some(s) = self.cooldown.left() {
            fb.label(&SMALL, format_args!("{}{} in {}", self.shown(SAFE), self.letter(), Minutes(s)), 2, 59, Left)
        } else {
            fb.label(&SMALL, format_args!("Wait for {}{}", self.shown(SAFE), self.letter()), 2, 59, Left)
        };
        button(fb, "OK");
    }

    fn fault(&self, fb: &mut Fb) {
        let slide = (self.now / 60) as i32;
        for y in 0..5 {
            for x in 0..W {
                fb.set(x, y, (x + y + slide) & 15 < 8)
            }
        }
        let on = self.now / 500 % 2 == 0;
        for y in 0..34 {
            let w = y / 2 + 1;
            for x in -w..=w {
                fb.set(20 + x, 12 + y, on || y > 31 || x.abs() > w - 3)
            }
        }
        for y in 0..12 {
            fb.rect(19, 23 + y, 3, 1, !on)
        }
        fb.rect(19, 38, 3, 3, !on);
        let (a, b) = match self.fault {
            Fault::LeftSensor => ("Left sensor isn't", ["warming up.", "Is it plugged in?"]),
            Fault::RightSensor => ("Right sensor isn't", ["warming up.", "Is it plugged in?"]),
            Fault::TooHot => (
                "It got too hot.",
                ["Unplug the oven if", "it keeps climbing."],
            ),
        };
        fb.text(&BOLD, "Heater off", 43, 16, Left, true);
        fb.text(&SMALL, a, 43, 26, Left, true);
        fb.text(&SMALL, b[0], 43, 34, Left, true);
        fb.text(&SMALL, b[1], 43, 42, Left, true);
        fb.degrees(&BOLD, self.temp_shown(), self.letter(), 10, 62, 54);
        button(fb, "OK");
    }
}
