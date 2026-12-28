use crate::app::{App, Key, Screen};
use crate::gfx::{Align::*, *};
use crate::scenes::*;
use core::fmt::Write;
use qrcodegen_no_heap::{Mask, QrCode, QrCodeEcc, Version};
use crate::typing::{ACTIONS, COLUMNS, Cell};
use t962_link::{Doing, FromOven, NetState, PasswordKey, String, climb};

struct Ip([u8; 4]);
impl core::fmt::Display for Ip {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "{a}.{b}.{c}.{d}")
    }
}

const SHOWN: usize = 4;

/// Turns what is in a box around, with its corners off.
fn lift(fb: &mut Fb, x: i32, y: i32, w: i32, h: i32) {
    for i in 0..w * h {
        let (dx, dy) = (i % w, i / w);
        if !((dx == 0 || dx == w - 1) && (dy == 0 || dy == h - 1)) {
            fb.flip(x + dx, y + dy)
        }
    }
}

impl App {
    fn is_current(&self, i: usize) -> bool {
        self.net.state == NetState::Online
            && self.found.get(i).is_some_and(|f| f.ssid == self.net.ssid)
    }

    pub(crate) fn wifi_key(&mut self, k: Key, asked: Option<u32>) {
        use Key::*;
        use Screen::*;
        let on = self.net.state != NetState::Off;
        match (self.screen, k) {
            (Wifi, S) => self.go(self.wifi_from),
            (Wifi, _) if !self.board || self.wish.is_some() => {}
            (Wifi, F1) => self.set_wifi(!on),
            (Wifi, F2) if on => {
                self.look();
                self.go(Networks)
            }
            (Wifi, F3) if on => {
                if self.net.state != NetState::Online {
                    self.tell(FromOven::PhoneSetup(true))
                }
                self.go(Scan)
            }
            (Wifi, F4) if self.net.state == NetState::Online => self.go(Password),
            (Wifi, F4) if on && self.can_rejoin() => self.set_wifi(true),
            (Scan, S) => {
                if self.net.state != NetState::Online {
                    self.tell(FromOven::PhoneSetup(false))
                }
                self.go(Wifi)
            }
            (Networks, F1) => {
                self.typing = crate::typing::Typing::new();
                self.net_row = self.net_row.saturating_sub(1)
            }
            (Networks, F2) => {
                self.typing = crate::typing::Typing::new();
                self.net_row = (self.net_row + 1).min(self.found.len().saturating_sub(1))
            }
            (Networks, F3) => self.look(),
            (Networks, F4) if self.is_current(self.net_row) => {
                self.tell(FromOven::Forget);
                self.go(Wifi)
            }
            (Networks, F4) => {
                let Some(f) = self.found.get(self.net_row) else {
                    return;
                };
                if f.locked {
                    self.go(Typing)
                } else {
                    self.join()
                }
            }
            (Networks, S) => self.go(Wifi),
            (Typing, _) => match self.typing.key(k) {
                Some(Cell::Done) => self.join(),
                Some(_) => self.go(Networks),
                None => {}
            },
            // Asked for a new password, every key but Yes takes the question back.
            (Password, F1 | S) if asked.is_some() => {}
            (Password, F1) => self.tell_password(if self.password.is_some() {
                PasswordKey::Off
            } else {
                PasswordKey::On
            }),
            (Password, F2) if self.password.is_some() => match asked {
                Some(_) => self.tell_password(PasswordKey::Rotate),
                None => self.rotate_asked = Some(self.now),
            },
            (Password, S) => self.go(Wifi),
            _ => {}
        }
    }

    fn look(&mut self) {
        self.found.clear();
        self.typing = crate::typing::Typing::new();
        self.net_row = 0;
        self.scanning = true;
        self.scan_at = self.now;
        self.tell(FromOven::Scan);
    }

    fn join(&mut self) {
        if let Some(f) = self.found.get(self.net_row) {
            let m = FromOven::Join {
                ssid: f.ssid.clone(),
                password: self.typing.text.clone(),
            };
            self.tell(m);
        }
        self.typing = crate::typing::Typing::new();
        self.go(Screen::Wifi)
    }

    pub(crate) fn wifi_word(&self) -> &str {
        match self.net.state {
            _ if self.wish.is_some_and(|w| w.0) => "Turning on",
            _ if self.wish.is_some() => "Turning off",
            _ if !self.board => "No board",
            NetState::Off => "Off",
            NetState::Unset => "Set up",
            NetState::Joining => "Joining",
            NetState::Online => {
                // As much of the name as the menu has room for.
                let mut name = self.net.ssid.as_str();
                while width(&SMALL, name) > 72 {
                    name = &name[..name.char_indices().next_back().map_or(0, |c| c.0)]
                }
                name
            }
            NetState::WrongPassword => "Wrong password",
            NetState::NotFound => "Not found",
            NetState::PhoneSetup => "Phone setup",
        }
    }

    /// Small Wi-Fi fan with its foot at `x`, `y`.
    pub(crate) fn signal(&self, fb: &mut Fb, x: i32, y: i32) {
        let bars = match self.net.state {
            NetState::Online => self.net.bars as i32,
            NetState::Joining => (self.now / 250 % 5) as i32,
            _ => 0,
        };
        fb.set(x, y, true);
        for r in 1..=3 {
            let lit = bars > r;
            for dx in -r * 2..=r * 2 {
                let dy = ((r * r * 6 - dx * dx) as u32).isqrt() as i32;
                fb.set(x + dx, y - dy, lit || (dx + r) & 1 == 0 && dx.abs() > r)
            }
        }
        if self.net.state == NetState::Off {
            fb.line(x - 5, y - 7, x + 3, y + 1, true)
        }
    }

    pub(crate) fn wifi(&self, fb: &mut Fb, age: i32) {
        const X: i32 = 107;
        const TOP: i32 = 21;
        let state = self.net.state;
        let since = self.now.wrapping_sub(self.net_at) as i32;
        let on = self.board && state != NetState::Off;
        let online = on && state == NetState::Online;
        stars(fb, self.now, 40, if online { 30 } else { 14 });
        fb.rect(0, 3, 88, 38, false);
        if online {
            halo(fb, X, TOP, 20 + sin((self.now / 14) as i32) * 2 / 127, 30);
        }
        hills(fb, FOOT, 11, 9);
        for y in TOP..FOOT {
            let w = (y - TOP) / 6;
            fb.set(X - w, y, true);
            fb.set(X + w, y, true);
            for x in X - w + 1..X + w {
                fb.set(x, y, (y - TOP) % 6 == 0)
            }
            if (y - TOP) % 12 == 3 {
                fb.line(X - w, y, X + w, y - 3, true)
            }
        }
        fb.disc(X, TOP, 2, true);
        if on && matches!(state, NetState::Online | NetState::Joining) {
            let burst = if online { (900 - since).max(0) / 18 } else { 0 };
            for ring in 0..3 {
                let r = if online {
                    8 + ring * 6
                } else {
                    4 + ((self.now / 40) as i32 + ring * 8) % 24
                } + burst;
                let level = if online { 64 - ring * 14 } else { 70 - r * 2 };
                for a in -30..=30 {
                    for side in [0, 128] {
                        let (c, s) = (cos(a + side), sin(a + side));
                        fb.glow(X + (c * r + 64) / 127, TOP + (s * r + 64) / 127, level)
                    }
                }
            }
        }
        let small = |fb: &mut Fb, a: &str, b: &str| {
            fb.label(&SMALL, a, 2, 26, Left);
            fb.label(&SMALL, b, 2, 36, Left);
        };
        let (title, k): (&str, [&str; 4]) = match state {
            _ if self.wish.is_some() => {
                if self.board {
                    small(fb, "One moment.", "")
                } else {
                    small(fb, "Waiting for the", "Wi-Fi board.")
                }
                (self.wifi_word(), ["", "", "", ""])
            }
            _ if !self.board => {
                small(fb, "The board is silent.", "Check its power.");
                ("No Wi-Fi", ["", "", "", ""])
            }
            NetState::Off => {
                small(fb, "Turn it on to use", "the oven's web page.");
                ("Wi-Fi is off", ["On", "", "", ""])
            }
            NetState::Unset | NetState::PhoneSetup => {
                small(fb, "Scan for networks,", "or use your phone.");
                ("Set up Wi-Fi", ["Off", "Scan", "Phone", ""])
            }
            NetState::Joining => {
                let dots = &"..."[..(age / 400 % 4) as usize];
                fb.label(&SMALL, format_args!("Joining{dots}"), 2, 26, Left);
                (&self.net.ssid, ["Off", "Scan", "Phone", ""])
            }
            NetState::WrongPassword => {
                small(fb, "Wrong password.", "Scan to change it.");
                (&self.net.ssid, ["Off", "Scan", "Phone", "Join"])
            }
            NetState::NotFound => {
                small(fb, "Out of range.", "Still trying.");
                (&self.net.ssid, ["Off", "Scan", "Phone", "Join"])
            }
            NetState::Online => {
                fb.label(&BOLD, Ip(self.net.ip), 2, 27, Left);
                let lock = if self.password.is_some() {
                    "Password on"
                } else {
                    "Password off"
                };
                fb.label(&SMALL, lock, 2, 38, Left);
                (&self.net.ssid, ["Off", "Scan", "QR", "Pass"])
            }
        };
        let end = title.char_indices().nth(15).map_or(title.len(), |c| c.0);
        fb.label(&BOLD, &title[..end], 2, 13, Left);
        keys(fb, k, "Back");
    }

    pub(crate) fn networks(&self, fb: &mut Fb) {
        let n = self.found.len();
        let scroll = (self.net_pos - 256).clamp(0, (n.max(SHOWN) - SHOWN) as i32 * 256) * ROW / 256;
        for (i, f) in self.found.iter().enumerate() {
            let y = i as i32 * ROW - scroll;
            if !(-ROW..FOOT).contains(&y) {
                continue;
            }
            let end = f.ssid.char_indices().nth(17).map_or(f.ssid.len(), |c| c.0);
            let font = if self.is_current(i) { &BOLD } else { &SMALL };
            fb.text(font, &f.ssid[..end], 5, y + 9, Left, true);
            for b in 0..4 {
                let h = 2 + b * 2;
                let lit = b < f.bars as i32;
                fb.rect(108 + b * 3, y + 9 - h, 2, h, lit);
                fb.set(108 + b * 3, y + 8, true);
            }
            if f.locked {
                fb.rect(97, y + 4, 7, 5, true);
                fb.rect(98, y + 1, 5, 3, true);
                fb.rect(99, y + 2, 3, 2, false);
            }
        }
        if n > 0 {
            let bar = self.net_pos * ROW / 256 - scroll;
            for y in bar..bar + ROW - 1 {
                for x in 1..122 {
                    if !((x == 1 || x == 121) && (y == bar || y == bar + ROW - 2)) {
                        fb.flip(x, y)
                    }
                }
            }
        } else if self.scanning {
            for i in 0..5 {
                let r = ((self.now / 30) as i32 + i * 12) % 60;
                for a in 0..64 {
                    let (c, s) = (cos(a + 128), sin(a + 128));
                    fb.glow(64 + c * r / 127, 47 + s * r / 127, 66 - r);
                    fb.glow(64 - c * r / 127, 47 + s * r / 127, 66 - r)
                }
            }
            fb.label(&BOLD, "Scanning", 64, 26, Center);
        } else {
            fb.text(&BOLD, "No networks found", 64, 24, Center, true);
            fb.text(&SMALL, "Move the oven closer to your router.", 64, 36, Center, true);
        }
        let last = if self.is_current(self.net_row) {
            "Forget"
        } else if n > 0 {
            "Join"
        } else {
            ""
        };
        keys(fb, ["Up", "Down", "Scan", last], "Back");
    }

    pub(crate) fn typing(&self, fb: &mut Fb) {
        let t = &self.typing;
        let from = t.text.len().saturating_sub(17);
        let mut end = 0;
        if !t.text.is_empty() {
            end = fb.text(&MONO, &t.text[from..], 2, 9, Left, true)
        } else if t.name {
            fb.text(&SMALL, "Name", 5, 9, Left, true);
        } else {
            let ssid = self.found.get(self.net_row).map_or("", |f| &f.ssid);
            fb.text(&SMALL, format_args!("Password for {ssid}"), 5, 9, Left, true);
        }
        if self.now / 400 % 2 == 0 {
            fb.rect(end + 1, 1, 2, 9, true)
        }
        for x in 0..W {
            fb.set(x, 11, x & 1 == 0)
        }
        let (row, col) = t.place();
        for r in 0..ACTIONS {
            for c in 0..COLUMNS {
                if let Cell::Char(ch) = t.cell(r, c) {
                    let (x, y) = (10 + c as i32 * 12, 20 + r as i32 * 8);
                    fb.text(&TINY, ch as char, x - 2, y, Left, true);
                    if (r, c) == (row, col) {
                        lift(fb, x - 5, y - 8, 11, 10)
                    }
                }
            }
        }
        for i in 0..COLUMNS / 2 {
            let cell = t.cell(ACTIONS, i * 2);
            let (x, word) = (12 + i as i32 * 26, t.word(cell));
            fb.text(&SMALL, word, x, 44, Center, true);
            let half = width(&SMALL, word) / 2 + 2;
            if cell == Cell::Done && !t.ready() {
                for k in 0..200 {
                    let (dx, dy) = (k % 25, k / 25);
                    if (dx + dy) % 2 == 0 {
                        fb.set(x - 12 + dx, 37 + dy, false)
                    }
                }
            }
            if row == ACTIONS && i == col / 2 {
                lift(fb, x - half, 36, half * 2 + 1, 10)
            }
        }
        let main = match t.chosen() {
            Cell::Done if !t.ready() => "",
            Cell::Letters | Cell::Numbers => "OK",
            Cell::Space => "Type",
            c => t.word(c),
        };
        keys(fb, ["<", ">", "Down", if t.text.is_empty() { "Back" } else { "Del" }], main);
    }

    pub(crate) fn scan(&self, fb: &mut Fb) {
        let mut text = String::<48>::new();
        let online = self.net.state == NetState::Online;
        let ready = online || self.net.state == NetState::PhoneSetup;
        let _ = if online {
            let _ = write!(text, "HTTP://{}", Ip(self.net.ip));
            self.password.as_ref().map_or(Ok(()), |p| write!(text, "/K/{p}"))
        } else {
            let n = &self.net;
            write!(text, "WIFI:T:WPA;S:{};P:{};;", n.ssid, n.setup_password)
        };
        fb.rect(0, 0, 64, 64, true);
        let v = Version::new(2);
        let (mut a, mut b) = ([0; Version::new(2).buffer_len()], [0; Version::new(2).buffer_len()]);
        if ready && let Ok(q) = QrCode::encode_text(&text, &mut a, &mut b, QrCodeEcc::Low, v, v, Some(Mask::new(2)), true)
        {
            for y in 0..q.size() {
                for x in 0..q.size() {
                    if q.get_module(x, y) {
                        fb.rect(7 + x * 2, 7 + y * 2, 2, 2, false)
                    }
                }
            }
        } else {
            fb.text(&BOLD, "One moment", 32, 35, Center, false);
        }
        let lines: [&str; 4] = if online {
            ["Scan to", "open the", "oven's page.", ""]
        } else {
            ["Scan to join", "the oven, then", "pick your", "Wi-Fi."]
        };
        for (i, l) in lines.into_iter().enumerate() {
            let f = if i == 0 { &BOLD } else { &SMALL };
            fb.text(f, l, 67, 10 + i as i32 * 10, Left, true);
        }
        button(fb, "Back");
    }

    pub(crate) fn password(&self, fb: &mut Fb) {


        let Some(p) = &self.password else {
            fb.label(&BOLD, "Password mode is off", 64, 12, Center);
            fb.label(&SMALL, "Anyone on your Wi-Fi can", 64, 27, Center);
            fb.label(&SMALL, "open and run this oven.", 64, 38, Center);
            keys(fb, ["On", "", "", ""], "Back");
            return;
        };
        fb.label(&BOLD, "Web password", 64, 11, Center);
        let age = self.now.wrapping_sub(self.password_at) as i32;
        let mut mask = Fb::new();
        for (i, c) in p.chars().enumerate() {
            let i = i as i32;
            let x = 2 + i * 9 + i / 4 * 8;
            let c = if age < 300 + i * 90 {
                b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ"
                    [(hash(self.now / 50 * 13 + i as u32) & 31) as usize] as char
            } else {
                c
            };
            mask.text(&CODE, c, x, 32, Left, true);
        }
        fb.stamp(&mask);
        let hint = if self.rotate_asked.is_some() {
            "This signs everyone out."
        } else {
            "For the web page and the API"
        };
        fb.label(&SMALL, hint, 64, 43, Center);
        let (off, new) = if self.rotate_asked.is_some() { ("", "Yes") } else { ("Off", "New") };
        keys(fb, [off, new, "", ""], "Back");
    }

    pub(crate) fn updating(&self, fb: &mut Fb) {
        let (done, oven) = self.update;
        let doing = self.step.map(|s| s.2);
        let sun = if doing == Some(Doing::Restart) {
            // Nobody knows how far a restart is, so the sun walks to and fro.
            let t = self.now / 64 % 238;
            climb::place(t.min(238 - t), 119)
        } else {
            climb::place(done as u32, 100)
        };
        climbing(fb, sun);
        if !oven {
            stars(fb, self.now, 24, 9);
            fb.rect(0, 0, 84, 24, false)
        }
        fb.label(&SMALL, "Leave it plugged in", 2, 21, Left);
        if let Some((step, steps, _)) = self.step {
            fb.label(&SMALL, format_args!("{step} of {steps}"), 126, 21, Right);
        }
        if oven {
            // The bootloader takes over from here and adds how far it is.
            fb.label(&BOLD, "Updating oven", 2, 10, Left);
        } else {
            let title = match doing {
                Some(Doing::Download(_)) => "Downloading",
                Some(_) => "Starting Wi-Fi",
                None => "Updating Wi-Fi",
            };
            fb.label(&BOLD, title, 2, 10, Left);
            if doing != Some(Doing::Restart) {
                fb.label(&BOLD, format_args!("{done}%"), 126, 10, Right);
            }
        }
    }
}
