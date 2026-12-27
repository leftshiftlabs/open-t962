//! Text entry with four choices per press. Each press narrows a set of
//! characters to a quarter until one is left.

use t962_link::String;

const SETS: [&[u8]; 3] = [
    b"abcdefghijklmnopqrstuvwxyz",
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    b"0123456789.-_@!?#$%&*+=/\\:;,'\"()[]{}<>^~`| ",
];

pub struct Typing {
    pub text: String<64>,
    set: Option<u8>,
    range: (u8, u8),
}

impl Typing {
    pub const fn new() -> Self {
        Typing {
            text: String::new(),
            set: None,
            range: (0, 0),
        }
    }

    pub fn choosing(&self) -> bool {
        self.set.is_some()
    }

    /// The characters behind key `k`, 0 to 3.
    pub fn choice(&self, k: u8) -> &'static [u8] {
        let Some(set) = self.set else {
            return &[];
        };
        let (lo, n) = (self.range.0 as usize, (self.range.1 - self.range.0) as usize);
        let k = k as usize;
        let (a, b) = if n <= 4 {
            (k.min(n), (k + 1).min(n))
        } else {
            (n * k / 4, n * (k + 1) / 4)
        };
        &SETS[set as usize][lo + a..lo + b]
    }

    pub fn open(&mut self, set: u8) {
        self.set = Some(set);
        self.range = (0, SETS[set as usize].len() as u8);
    }

    pub fn choose(&mut self, k: u8) {
        let Some(set) = self.set else {
            return;
        };
        match *self.choice(k) {
            [] => {}
            [c] => {
                let _ = self.text.push(c as char);
                self.open(set);
            }
            ref many => {
                let at = many.as_ptr() as usize - SETS[set as usize].as_ptr() as usize;
                self.range = (at as u8, (at + many.len()) as u8);
            }
        }
    }

    /// Steps out one level.
    pub fn back(&mut self) {
        match self.set {
            Some(s) if (self.range.1 - self.range.0) as usize != SETS[s as usize].len() => {
                self.open(s)
            }
            _ => self.set = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_printable_character_takes_at_most_four_presses() {
        for want in 32..127u8 {
            let mut t = Typing::new();
            let set = SETS.iter().position(|s| s.contains(&want));
            t.open(set.unwrap_or_else(|| panic!("no {}", want as char)) as u8);
            let mut presses = 1;
            while t.text.is_empty() {
                t.choose((0..4).find(|&k| t.choice(k).contains(&want)).unwrap());
                presses += 1;
            }
            assert_eq!(t.text.as_bytes(), [want]);
            assert!(presses <= 4, "{} took {presses}", want as char);
        }
    }
}
