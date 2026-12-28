//! Changing a curve: its shape, its dots, its name, or removing it. Work goes
//! into a draft, so leaving without saving changes nothing.

use crate::app::{App, DOT_MIN, Key, Screen};
use crate::gfx::{Align::*, *};
use crate::profile::{BUILTIN, Curve};
use crate::scenes::*;
use crate::shape::{NAMES, Shape};
use crate::typing::{self, Cell};
use t962_link::{self as link, FromOven, SLOTS, String};

impl App {
    fn shape(&self) -> Option<Shape<'_>> {
        Shape::new(self.curve(self.sel), self.melt(self.sel))
    }

    /// Built-in curves are saved as a copy, which needs a place.
    fn can_save(&self) -> bool {
        self.slot(self.sel).is_some() || self.slots.iter().any(Option::is_none)
    }

    pub(crate) fn editing(&self) -> bool {
        matches!(self.screen, Screen::Change | Screen::Shape | Screen::Dots | Screen::Naming)
    }

    pub(crate) fn start_draft(&mut self) {
        self.draft = self.curve(self.sel).0.iter().copied().collect();
        self.by = [0; 4];
        self.peak = self.curve(self.sel).peak();
        self.point = self.point.min(self.draft.len() - 1);
    }

    #[inline(never)]
    pub(crate) fn edit_key(&mut self, k: Key) {
        use Key::*;
        use Screen::*;
        match (self.screen, k) {
            (Change, F1) if self.delete_asked => self.delete_asked = false,
            (Change, F2) if self.delete_asked => self.delete(),
            (Change, _) if self.delete_asked => {}
            (Change, F1) => self.go(Pick),
            (Change, F4) => self.delete_asked = self.slot(self.sel).is_some(),
            (Change, _) if !self.can_save() => {}
            (Change, F2) => {
                self.start_draft();
                self.typing = typing::Typing::name(self.name(self.sel));
                self.go(Naming)
            }
            (Change, F3) => {
                self.point = 0;
                self.start_draft();
                self.go(Dots)
            }
            (Change, S) => {
                if self.shape().is_some() {
                    self.part = 0;
                    self.start_draft();
                    self.go(Shape)
                }
            }
            (Shape, F1) => self.go(Change),
            (Shape, F2) => self.part = (self.part + 1) % self.shape().map_or(1, |s| s.count()),
            (Shape, F3 | F4) => self.reshape(k == F4),
            (Dots, F1) if self.point == 0 => self.go(Change),
            (Dots, F1) => self.point -= 1,
            (Dots, F2) => self.point = (self.point + 1).min(self.draft.len() - 1),
            (Dots, F3 | F4) => {
                self.draft[self.point] = self.step(self.draft[self.point] as i32, k == F4, DOT_MIN) as u16
            }
            (Shape | Dots, S) => self.save(None),
            (Naming, _) => match self.typing.key(k) {
                Some(Cell::Done) => {
                    let name = self.typing.text.trim().try_into().unwrap_or_default();
                    self.save(Some(name))
                }
                Some(_) => self.go(Change),
                None => {}
            },
            _ => {}
        }
    }

    fn reshape(&mut self, up: bool) {
        let (mut by, mut peak) = (self.by, self.peak);
        match self.part {
            0 => peak = self.step(peak, up, DOT_MIN),
            n => by[n - 1] += if up { 1 } else { -1 },
        }
        if let Some(new) = self.shape().and_then(|s| s.build(&by, peak)) {
            (self.draft, self.by, self.peak) = (new, by, peak);
        }
    }

    fn save(&mut self, name: Option<String<{ link::NAME }>>) {
        let own = self.slot(self.sel);
        let Some(s) = own.or_else(|| self.slots.iter().position(Option::is_none)) else {
            return self.go(Screen::Change);
        };
        let name = name.unwrap_or_else(|| {
            let mut n = String::new();
            let _ = match own {
                Some(_) => n.push_str(self.name(self.sel)),
                None => n.push_str("Mine ").and_then(|_| n.push((b'1' + s as u8) as char)),
            };
            n
        });
        let melt = self.melt(self.sel) as u16;
        self.slots[s] = Some(link::Curve { name, melt, temps: self.draft.clone() });
        // The saved curve is the chosen one, however the list is left.
        self.was = BUILTIN.len() + s;
        self.sel = self.place(self.was);
        self.tell_slot(s);
        self.go(Screen::Pick)
    }

    fn delete(&mut self) {
        if let Some(s) = self.slot(self.sel) {
            self.slots[s] = None;
            self.sel = self.sel.min(self.count() - 1);
            self.tell_slot(s);
        }
        self.go(Screen::Pick)
    }

    fn tell_slot(&mut self, slot: usize) {
        self.tell(FromOven::Slot { slot: slot as u8, curve: self.slots[slot].clone() })
    }

    pub(crate) fn change(&self, fb: &mut Fb) {
        let c = self.curve(self.sel);
        mountain(fb, &ridge(c, 1, 126, 24), 45);
        if self.delete_asked {
            fb.label(&BOLD, format_args!("Delete {}?", self.name(self.sel)), 1, 9, Left);
            let kept = if self.board { "The web page keeps a copy." } else { "This is the only copy." };
            fb.label(&SMALL, kept, 1, 19, Left);
            return keys(fb, ["Back", "Yes", "", ""], "");
        }
        self.heading(fb);
        if !self.can_save() {
            fb.label(&SMALL, format_args!("All {SLOTS} places are full."), 1, 19, Left);
            return keys(fb, ["Back", "", "", ""], "");
        }
        let delete = if self.slot(self.sel).is_some() { "Delete" } else { "" };
        let shape = if self.shape().is_some() { "Shape" } else { "" };
        keys(fb, ["Back", "Name", "Dots", delete], shape);
    }

    pub(crate) fn dots(&self, fb: &mut Fb) {
        let c = Curve(&self.draft);
        let r = ridge(c, 0, W, 23);
        stars(fb, self.now, 30, 14);
        mountain(fb, &r, FOOT);
        let x = self.point as i32 * 10 * 127 / c.secs();
        let y = FOOT - r[x as usize] as i32;
        fb.rect(x - 1, y - 14, 3, 15, false);
        fb.line(x, y - 13, x, y, true);
        let side = if x > 112 { -1 } else { 1 };
        for i in 1..12 {
            let wave = sin((self.now / 5) as i32 - i * 26) * i / 700;
            for j in 0..6 {
                fb.set(x + i * side, y - 13 + j + wave, i < 11 || j % 3 != 1)
            }
        }
        fb.disc(x, y, 2, true);
        fb.label(&BOLD, self.name(self.sel), 1, 9, Left);
        fb.label(
            &BOLD,
            format_args!("{}  {}{}", Clock(self.point as i32 * 10), self.shown(c.0[self.point] as i32), self.letter()),
            127,
            9,
            Right,
        );
        let (less, more) = if self.fahrenheit() { ("-10", "+10") } else { ("-5", "+5") };
        let left = if self.point == 0 { "Back" } else { "<" };
        keys(fb, [left, ">", less, more], "Save");
    }

    pub(crate) fn reshaping(&self, fb: &mut Fb) {
        const TALL: i32 = 24;
        let Some(s) = self.shape() else {
            return;
        };
        let (new, old) = (Curve(&self.draft), self.curve(self.sel));
        let secs = new.secs().max(old.secs());
        let wide = |c: Curve| c.secs() * 127 / secs + 1;
        let r = ridge(new, 0, wide(new), TALL);
        mountain(fb, &r, FOOT);
        // What the value stands for is lit. For the peak that is the part that moves.
        let (a, b) = s.span(self.part.saturating_sub(1), &self.by);
        let floor = if self.part == 0 { FOOT - rise(s.floor, TALL) } else { FOOT };
        for x in 0..wide(new) {
            let t = x * new.secs() / (wide(new) - 1) * 10;
            for y in FOOT - r[x as usize] as i32 + 1..FOOT {
                let lit = (a..=b).contains(&t) && y < floor;
                fb.set(x, y, lit);
                if !lit {
                    fb.shade(x, y, 7)
                }
            }
        }
        // Dots show where the curve was.
        let was = ridge(old, 0, wide(old), TALL);
        for x in (0..wide(old)).step_by(3) {
            if (was[x as usize] - r[x as usize]).abs() > 1 {
                fb.flip(x, FOOT - was[x as usize] as i32)
            }
        }
        fb.text(&BOLD, NAMES[self.part], 1, 9, Left, true);
        fb.text(&SMALL, self.name(self.sel), 1, 19, Left, true);
        let f = self.fahrenheit();
        let (value, unit, less, more) = match (self.part, f) {
            (0, false) => (self.peak, 'C', "-5C", "+5C"),
            (0, true) => (self.shown(self.peak), 'F', "-10F", "+10F"),
            (n, _) => (s.secs(n - 1, &self.by), 's', "-10s", "+10s"),
        };
        let x = 119 - width(&NUM18, value);
        fb.rect(x - 2, 0, W - x + 2, 22, false);
        let end = fb.text(&NUM18, value, x, 19, Left, true);
        fb.text(&SMALL, unit, end + 1, 9, Left, true);
        for y in 0..22 {
            for x in x - 2..W {
                fb.flip(x, y)
            }
        }
        keys(fb, ["Back", "Next", less, more], "Save");
    }
}
