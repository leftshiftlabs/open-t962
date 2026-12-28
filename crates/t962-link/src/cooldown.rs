//! How long until a hot oven is cool enough to touch.

/// Cool enough, in tenths of a degree.
pub const SAFE10: i32 = 500;
/// What the oven cools towards in these minutes. Its walls are still warm by
/// then. Measured on a real oven, after a run to 230 °C.
const FLOOR10: i32 = 400;
const EVERY_MS: u32 = 5000;
const KEPT: usize = 9;
/// Nobody waits longer than this, so a longer estimate is a wrong one.
const LONGEST: i32 = 1800;

/// Watches the temperature fall. The air loses heat in proportion to how much
/// warmer it is than what is around it, so the last 40 seconds give the rest.
pub struct Cooldown {
    past: [i16; KEPT],
    count: usize,
    waited: u32,
    left: Option<u16>,
}

impl Cooldown {
    pub const fn new() -> Self {
        Cooldown { past: [0; KEPT], count: 0, waited: EVERY_MS, left: None }
    }

    /// Call often with the time since the last call, and only while the heater
    /// is off.
    pub fn add(&mut self, ms: u32, temp10: i32) {
        self.waited = self.waited.saturating_add(ms);
        if self.waited < EVERY_MS {
            return;
        }
        if self.waited >= 2 * EVERY_MS {
            self.count = 0
        }
        self.waited = if self.count == 0 { 0 } else { self.waited - EVERY_MS };
        self.past.rotate_right(1);
        self.past[0] = temp10 as i16;
        self.count = (self.count + 1).min(KEPT);
        // Counts down, and leans towards each new estimate, so it doesn't jump.
        let sooner = self.left.map(|s| s.saturating_sub(5).max(5) as i32);
        self.left = match (sooner, self.estimate(temp10)) {
            (Some(s), Some(new)) => Some(s + (new - s) / 4),
            (s, new) => new.or(s.filter(|_| temp10 > SAFE10 && self.fell() > 0)),
        }
        .map(|s| s as u16);
    }

    /// Since the oldest reading.
    fn fell(&self) -> i32 {
        self.past[self.count - 1] as i32 - self.past[0] as i32
    }

    fn estimate(&self, temp10: i32) -> Option<i32> {
        let (spans, fell) = (self.count - 1, self.fell());
        // The elements glow on for a while, and slower than this isn't cooling.
        if spans < 6 || temp10 <= SAFE10 || fell < spans as i32 {
            return None;
        }
        // In steps of 5 seconds, each taking off the same share.
        let mean = (self.past[spans] as i32 + temp10) / 2 - FLOOR10;
        let (mut above, mut secs) = ((temp10 - FLOOR10) * 256, 0);
        while above > (SAFE10 - FLOOR10) * 256 {
            above -= above / 4 * fell / (mean * spans as i32) * 4;
            secs += 5;
            if secs > LONGEST {
                return None;
            }
        }
        Some(secs)
    }

    /// Seconds left, once that can be told.
    pub fn left(&self) -> Option<u16> {
        self.left
    }
}

impl Default for Cooldown {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real oven every 5 seconds, from the end of a run to 230 °C.
    const REAL: [i32; 67] = [
        1097, 1069, 1048, 1027, 1012, 988, 974, 961, 950, 933, 916, 905, 890, 877, 862, 854, 837, 821, 808, 798,
        791, 780, 772, 755, 746, 734, 727, 720, 708, 696, 687, 683, 673, 668, 659, 648, 641, 633, 627, 620, 610,
        603, 599, 592, 588, 580, 576, 565, 563, 553, 544, 540, 537, 533, 531, 525, 522, 519, 516, 510, 507, 505,
        509, 520, 518, 510, 500,
    ];

    #[test]
    fn a_real_cooldown_is_foretold() {
        let mut c = Cooldown::new();
        for (i, t) in REAL.into_iter().enumerate() {
            c.add(5000, t);
            let really = (REAL.len() - 1 - i) as i32 * 5;
            println!("{t} {really} {:?}", c.left());
            match c.left() {
                None => assert!(i < 6 || really == 0),
                Some(s) => assert!((s as i32 - really).abs() <= 40, "{s} instead of {really}"),
            }
        }
    }

    #[test]
    fn says_nothing_while_it_isnt_cooling() {
        let mut c = Cooldown::new();
        for i in 0..100 {
            c.add(1000, 2000 + i);
            assert_eq!(c.left(), None);
        }
        for i in 0..400 {
            c.add(250, 400 - i / 10);
            assert_eq!(c.left(), None);
        }
    }
}
