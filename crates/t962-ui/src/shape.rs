//! A curve as the few things people change about it. Changes stretch or scale
//! the curve as it is, so whatever else is in its shape stays.

use crate::profile::Curve;
use t962_link::{MAX_TEMP, POINTS, Vec};

pub const NAMES: [&str; 5] = ["Peak", "Melted", "Soak", "Heat up", "Cool down"];
/// The parts in `by` as they follow each other in time.
const IN_TIME: [usize; 4] = [2, 1, 0, 3];
/// The soak, in degrees below the melting point.
const SOAK: (i32, i32) = (60, 15);

pub type Temps = Vec<u16, POINTS>;
/// Steps of 10 s added to the time melted, the soak, the heat up and the cool down.
pub type By = [i8; 4];

pub struct Shape<'a> {
    c: &'a [u16],
    top: i32,
    /// Only what is above this moves with the peak.
    pub floor: i32,
    /// Where each part of `By` starts and ends, in tenths of a second.
    parts: Option<[(i32, i32); 4]>,
}

/// When the curve first rises to `t`, or last falls below it.
fn cross(c: &[u16], t: i32, falling: bool) -> Option<i32> {
    let hit = |i: usize| {
        let (a, b) = (c[i] as i32, c[i + 1] as i32);
        let here = if falling { a >= t && b < t } else { a < t && b >= t };
        here.then(|| i as i32 * 100 + (t - a) * 100 / (b - a))
    };
    let mut all = 0..c.len() - 1;
    if falling { all.rev().find_map(hit) } else { all.find_map(hit) }
}

fn at(c: &[u16], ds: i32) -> i32 {
    let i = (ds / 100).clamp(0, c.len() as i32 - 1) as usize;
    let (a, b) = (c[i] as i32, c[(i + 1).min(c.len() - 1)] as i32);
    a + ((b - a) * (ds % 100) + 50 * (b - a).signum()) / 100
}

impl<'a> Shape<'a> {
    /// `None` for a flat curve. One that doesn't rise through the soak, melt
    /// and come back down has only a peak to change.
    pub fn new(c: Curve<'a>, melt: i32) -> Option<Self> {
        let (c, top) = (c.0, c.peak());
        let low = c.iter().copied().min()? as i32;
        let parts = || {
            let soak = (cross(c, melt - SOAK.0, false)?, cross(c, melt - SOAK.1, false)?);
            let melted = (cross(c, melt, false)?, cross(c, melt, true)?);
            Some([melted, soak, (0, soak.0), (melted.1, (c.len() as i32 - 1) * 100)])
        };
        let parts = if top > melt { parts() } else { None };
        let floor = if parts.is_some() { melt } else { low };
        (top > floor).then_some(Shape { c, top, floor, parts })
    }

    pub fn count(&self) -> usize {
        if self.parts.is_some() { NAMES.len() } else { 1 }
    }

    /// How long a part of `By` lasts, in seconds.
    pub fn secs(&self, part: usize, by: &By) -> i32 {
        self.parts.map_or(0, |p| (p[part].1 - p[part].0 + 5) / 10 + by[part] as i32 * 10)
    }

    /// Where a part of `By` is after the changes, in tenths of a second.
    pub fn span(&self, part: usize, by: &By) -> (i32, i32) {
        let Some(parts) = self.parts else {
            return (0, i32::MAX);
        };
        let before: i32 = IN_TIME.iter().take_while(|&&k| k != part).map(|&k| by[k] as i32 * 100).sum();
        (parts[part].0 + before, parts[part].1 + before + by[part] as i32 * 100)
    }

    /// The changed curve, or `None` if a part would vanish or the curve is too long or hot.
    pub fn build(&self, by: &By, peak: i32) -> Option<Temps> {
        let n = self.c.len() as i32 + by.iter().map(|b| *b as i32).sum::<i32>();
        let gone = |k: usize| by[k] < 0 && self.secs(k, by) < 10;
        if !(3..=POINTS as i32).contains(&n)
            || !(self.floor + 5..=MAX_TEMP as i32).contains(&peak)
            || (0..4).any(gone)
        {
            return None;
        }
        // Where the old curve was at each new moment.
        let old = |t: i32| {
            let mut later = 0;
            for (k, (a, b)) in IN_TIME.iter().filter_map(|&k| Some((k, self.parts?[k]))) {
                let more = by[k] as i32 * 100;
                if t < a + later {
                    break;
                }
                if t < b + later + more {
                    return a + (t - a - later) * (b - a) / (b - a + more);
                }
                later += more;
            }
            t - later
        };
        let mut out: Temps = (0..n)
            .map(|i| {
                let v = at(self.c, old(i * 100));
                let up = (v - self.floor).max(0);
                let span = self.top - self.floor;
                (v.min(self.floor) + (up * (peak - self.floor) + span / 2) / span) as u16
            })
            .collect();
        // The highest moment can fall between two points.
        let most = out.iter().copied().max()?;
        let i = out.iter().position(|&t| t == most)?;
        out[i] = peak as u16;
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::BUILTIN;

    fn solder() -> impl Iterator<Item = (Curve<'static>, i32)> {
        BUILTIN.iter().filter(|b| b.melt > 0).map(|b| (Curve(b.temps), b.melt))
    }

    #[test]
    fn no_change_changes_nothing() {
        for b in &BUILTIN {
            let c = Curve(b.temps);
            let s = Shape::new(c, b.melt).unwrap();
            assert_eq!(s.build(&[0; 4], c.peak()).unwrap()[..], *b.temps, "{}", b.name);
        }
    }

    #[test]
    fn each_part_changes_by_what_was_asked_and_the_rest_stays() {
        for (c, melt) in solder() {
            let s = Shape::new(c, melt).unwrap();
            assert_eq!(s.count(), 5);
            for part in 0..4 {
                for steps in [-2, 1, 3] {
                    let mut by = [0; 4];
                    by[part] = steps;
                    let new = s.build(&by, c.peak() + 5).unwrap();
                    assert_eq!(new.iter().copied().max(), Some(c.peak() as u16 + 5));
                    assert_eq!(new.len() as i32, c.0.len() as i32 + steps as i32);
                    let after = Shape::new(Curve(&new), melt).unwrap();
                    for k in 0..4 {
                        let (want, got) = (s.secs(k, &by), after.secs(k, &[0; 4]));
                        assert!((want - got).abs() <= 6, "{} by {by:?}: {want} {got}", NAMES[k + 1]);
                    }
                }
            }
        }
    }

    #[test]
    fn impossible_shapes_are_refused() {
        let (c, melt) = solder().next().unwrap();
        let s = Shape::new(c, melt).unwrap();
        assert!(s.build(&[0; 4], melt).is_none() && s.build(&[0; 4], 305).is_none());
        assert!(s.build(&[-6, 0, 0, 0], c.peak()).is_none());
        assert!(s.build(&[21, 0, 0, 0], c.peak()).is_none());
    }

    #[test]
    fn curves_without_solder_have_only_a_peak() {
        for (temps, count) in [(BUILTIN[3].temps, 1), (&[50, 200, 230][..], 1), (&[100, 100], 0)] {
            assert_eq!(Shape::new(Curve(temps), 217).map_or(0, |s| s.count()), if temps == BUILTIN[3].temps { 5 } else { count });
            assert_eq!(Shape::new(Curve(temps), 0).map_or(0, |s| s.count()), count);
        }
    }
}
