//! An on-screen keyboard. Keys move a highlight over it and type what is under it.

use crate::Key;
use t962_link::String;

pub const COLUMNS: u8 = 10;
/// The row below the characters.
pub const ACTIONS: u8 = 3;
/// Small letters, capitals, numbers, then the rarer symbols.
const PAGES: [[&[u8; COLUMNS as usize]; ACTIONS as usize]; 4] = [
    [b"qwertyuiop", b"asdfghjkl-", b"zxcvbnm._@"],
    [b"QWERTYUIOP", b"ASDFGHJKL-", b"ZXCVBNM._@"],
    [b"1234567890", b"!#$%&*+=/?", b":;,'\"()\\~^"],
    [b"[]{}<>|`~^", b"!#$%&*+=/?", b":;,'\"()\\-_"],
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cell {
    Char(u8),
    Letters,
    Numbers,
    Space,
    Back,
    Done,
}

pub struct Typing {
    pub text: String<64>,
    page: u8,
    row: u8,
    col: u8,
    /// A name, not a password.
    pub name: bool,
}

impl Typing {
    pub const fn new() -> Self {
        Typing {
            text: String::new(),
            page: 0,
            row: 0,
            col: 0,
            name: false,
        }
    }

    pub fn name(text: &str) -> Self {
        let mut t = Self::new();
        t.name = true;
        let _ = t.text.push_str(text);
        t
    }

    pub fn place(&self) -> (u8, u8) {
        (self.row, self.col)
    }

    pub fn cell(&self, row: u8, col: u8) -> Cell {
        if row < ACTIONS {
            return Cell::Char(PAGES[self.page as usize][row as usize][col as usize]);
        }
        [Cell::Letters, Cell::Numbers, Cell::Space, Cell::Back, Cell::Done][col as usize / 2]
    }

    pub fn chosen(&self) -> Cell {
        self.cell(self.row, self.col)
    }

    pub fn word(&self, c: Cell) -> &'static str {
        match c {
            Cell::Letters if self.page == 0 => "ABC",
            Cell::Letters => "abc",
            Cell::Numbers if self.page == 2 => "[ ]",
            Cell::Numbers => "123",
            Cell::Space => "space",
            Cell::Back => "Back",
            Cell::Done if self.name => "Save",
            Cell::Done => "Join",
            Cell::Char(_) => "Type",
        }
    }

    pub fn ready(&self) -> bool {
        if self.name { !self.text.trim().is_empty() } else { self.text.len() >= 8 }
    }

    /// Gives [`Cell::Back`] or [`Cell::Done`] when typing is over.
    pub fn key(&mut self, k: Key) -> Option<Cell> {
        let step = if self.row == ACTIONS { 2 } else { 1 };
        match k {
            Key::F1 => self.col = (self.col / step * step + COLUMNS - step) % COLUMNS,
            Key::F2 => self.col = (self.col / step * step + step) % COLUMNS,
            Key::F3 => self.row = (self.row + 1) % (ACTIONS + 1),
            Key::F4 => return self.text.pop().is_none().then_some(Cell::Back),
            Key::S => match self.chosen() {
                Cell::Char(c) => self.add(c),
                Cell::Space => self.add(b' '),
                Cell::Letters => self.page = (self.page == 0) as u8,
                Cell::Numbers => self.page = if self.page == 2 { 3 } else { 2 },
                Cell::Back => return Some(Cell::Back),
                Cell::Done => return self.ready().then_some(Cell::Done),
            },
        }
        None
    }

    fn add(&mut self, c: u8) {
        if !self.name || self.text.len() < t962_link::NAME {
            let _ = self.text.push(c as char);
        }
    }

    /// The next key a person would press to type `c`.
    pub fn towards(&self, c: u8) -> Key {
        let on = |page: usize| PAGES[page].iter().enumerate().find_map(|(r, l)| Some((r as u8, l.iter().position(|x| *x == c)? as u8)));
        let (row, col) = match on(self.page as usize) {
            _ if c == b' ' => (ACTIONS, 4),
            Some(p) => p,
            None if on(0).is_some() || self.page == 0 && on(1).is_some() => (ACTIONS, 0),
            None if on(1).is_some() => (ACTIONS, 0),
            None => (ACTIONS, 2),
        };
        let at = if self.row == ACTIONS { self.col / 2 * 2 } else { self.col };
        if self.row != row {
            Key::F3
        } else if at == col {
            Key::S
        } else if (col + COLUMNS - at) % COLUMNS <= COLUMNS / 2 {
            Key::F2
        } else {
            Key::F1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_printable_character_can_be_typed_from_anywhere() {
        let mut t = Typing::new();
        let mut presses = 0;
        for c in (32..127u8).chain((32..127).rev()) {
            t.text.clear();
            let from = presses;
            while t.text.is_empty() {
                assert_eq!(t.key(t.towards(c)), None);
                presses += 1;
                assert!(presses - from < 30, "{}", c as char);
            }
            assert_eq!(t.text.as_bytes(), [c]);
        }
    }

    #[test]
    fn names_and_passwords_end_when_long_enough() {
        let mut t = Typing::new();
        (t.row, t.col) = (ACTIONS, 8);
        assert_eq!(t.key(Key::S), None);
        t.text.push_str("12345678").unwrap();
        assert_eq!(t.key(Key::S), Some(Cell::Done));

        let mut t = Typing::name("Sixteen letters.");
        t.key(Key::S);
        assert_eq!(t.text.len(), 16);
        for _ in 0..16 {
            assert_eq!(t.key(Key::F4), None)
        }
        (t.row, t.col) = (ACTIONS, 8);
        assert_eq!((t.key(Key::S), t.key(Key::F4)), (None, Some(Cell::Back)));
    }
}
