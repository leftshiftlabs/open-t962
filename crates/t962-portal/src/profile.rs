use alloc::{format, string::String, vec, vec::Vec};
use serde::{Deserialize, Serialize};
use t962_link::{MAX_TEMP, MIN_TEMP, POINTS, STEP_SECS};

const STEP: f64 = STEP_SECS as f64;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Range {
    pub min: f64,
    pub max: f64,
}

/// What a solder paste's data sheet allows.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    /// Fastest heating, degrees per second.
    pub ramp: f64,
    /// The soak is the time spent between these two temperatures.
    pub soak_temps: Range,
    pub soak_secs: Range,
    /// Seconds above the melting point.
    pub liquid_secs: Range,
    pub peak: Range,
    /// Fastest cooling, degrees per second.
    pub cooling: f64,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Paste {
    #[serde(default)]
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub alloy: String,
    pub melts_at: f64,
    pub limits: Limits,
    #[serde(default)]
    pub notes: String,
}

/// The few numbers a curve is built from.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipe {
    pub ramp: f64,
    pub soak_temps: Range,
    pub soak_secs: f64,
    pub climb: f64,
    pub peak: f64,
    pub hold_secs: f64,
    pub cooling: f64,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    #[serde(default)]
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub paste: Option<u32>,
    /// Missing once the points have been edited by hand.
    #[serde(default)]
    pub recipe: Option<Recipe>,
    /// A temperature every 10 seconds.
    #[serde(default)]
    pub temps: Vec<u16>,
    /// Place in the oven's own list, when it has been copied there.
    #[serde(default)]
    pub slot: Option<u8>,
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: &'static str,
    pub unit: &'static str,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// 0 is the middle of the window and 100 is its edge.
    pub index: f64,
}

/// Process window index: how much of the paste's window a curve uses up.
#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub index: f64,
    pub within: bool,
    pub checks: Vec<Check>,
}

fn tidy(v: f64, scale: f64) -> f64 {
    let r = v * scale;
    (if r < 0.0 { r - 0.5 } else { r + 0.5 }) as i32 as f64 / scale
}

impl Range {
    fn ok(&self, lo: f64, hi: f64) -> bool {
        self.min >= lo && self.max <= hi && self.min < self.max
    }
}

fn named(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max
}

impl Paste {
    pub fn check(&self) -> Result<(), &'static str> {
        let l = &self.limits;
        if !named(&self.name, 40) || self.alloy.len() > 40 || self.notes.len() > 400 {
            Err("Give the paste a name of up to 40 letters.")
        } else if !(50.0..=300.0).contains(&self.melts_at) {
            Err("The melting point must be between 50 and 300 °C.")
        } else if !l.peak.ok(self.melts_at, MAX_TEMP as f64) {
            Err("The peak must be above the melting point and at most 300 °C.")
        } else if !l.soak_temps.ok(MIN_TEMP as f64, self.melts_at) {
            Err("The soak must be below the melting point.")
        } else if !l.soak_secs.ok(0.0, 600.0) || !l.liquid_secs.ok(0.0, 600.0) {
            Err("Times must be between 0 and 600 seconds, lowest first.")
        } else if !(0.1..=10.0).contains(&l.ramp) || !(0.1..=10.0).contains(&l.cooling) {
            Err("Heating and cooling limits must be between 0.1 and 10 °C per second.")
        } else {
            Ok(())
        }
    }
}

impl Recipe {
    pub fn compile(&self) -> Result<Vec<u16>, String> {
        const FROM: f64 = 25.0;
        const TO: f64 = 50.0;
        let s = self.soak_temps;
        for v in [self.ramp, self.climb, self.cooling] {
            if !(0.1..=5.0).contains(&v) {
                return Err("Heating and cooling rates must be between 0.1 and 5 °C per second.".into());
            }
        }
        if !(s.min >= FROM && s.min <= s.max && s.max <= self.peak && self.peak <= MAX_TEMP as f64) {
            return Err("Temperatures must rise from the soak to the peak, up to 300 °C.".into());
        }
        if !(0.0..=600.0).contains(&self.soak_secs) || !(0.0..=120.0).contains(&self.hold_secs) {
            return Err("The soak can last up to 600 seconds and the peak up to 120.".into());
        }
        let legs = [
            ((s.min - FROM) / self.ramp, s.min),
            (self.soak_secs, s.max),
            ((self.peak - s.max) / self.climb, self.peak),
            (self.hold_secs, self.peak),
            ((self.peak - TO) / self.cooling, TO),
        ];
        let total: f64 = legs.iter().map(|l| l.0).sum();
        let n = (total / STEP) as usize + 2;
        if n > POINTS {
            return Err(format!(
                "This takes {} seconds. The oven can follow up to {}.",
                total as u32,
                (POINTS as u16 - 1) * STEP_SECS
            ));
        }
        let mut temps: Vec<u16> = (0..n)
            .map(|i| {
                let mut t = i as f64 * STEP;
                let mut from = FROM;
                for (secs, to) in legs {
                    if t < secs {
                        return tidy(from + (to - from) * t / secs, 1.0) as u16;
                    }
                    t -= secs;
                    from = to;
                }
                TO as u16
            })
            .collect();
        let top = legs[..3].iter().map(|l| l.0).sum::<f64>() + self.hold_secs / 2.0;
        temps[(top / STEP + 0.5) as usize] = self.peak as u16;
        Ok(temps)
    }
}

impl Profile {
    /// Fills in the curve and checks everything.
    pub fn prepare(&mut self) -> Result<(), String> {
        if !named(&self.name, 16) || !self.name.bytes().all(|b| (32..127).contains(&b)) {
            return Err("Give the profile a name of up to 16 plain letters.".into());
        }
        if self.notes.len() > 400 {
            return Err("Notes can be up to 400 letters.".into());
        }
        if let Some(r) = &self.recipe {
            self.temps = r.compile()?;
        }
        if self.temps.len() < 2 || self.temps.len() > POINTS {
            return Err(format!("A curve needs 2 to {POINTS} points."));
        }
        if self.temps.iter().any(|t| !(MIN_TEMP..=MAX_TEMP).contains(t)) {
            return Err("Temperatures must be between 20 and 300 °C.".into());
        }
        Ok(())
    }
}

/// Measures a curve of `temps` taken every `step` seconds against a paste.
pub fn report(temps: &[f64], step: f64, paste: &Paste) -> Report {
    let l = &paste.limits;
    let last = temps.len().saturating_sub(1) as f64 * step;
    let at = |t: f64| {
        let p = (t / step).max(0.0);
        let i = (p as usize).min(temps.len() - 1);
        let j = (i + 1).min(temps.len() - 1);
        temps[i] + (temps[j] - temps[i]) * (p - i as f64)
    };
    let (mut peak, mut peak_at) = (0.0, 0.0);
    let (mut ramp, mut cooling, mut soak, mut liquid) = (0.0f64, 0.0f64, 0.0, 0.0);
    if !temps.is_empty() {
        for (i, &t) in temps.iter().enumerate() {
            if t > peak {
                (peak, peak_at) = (t, i as f64 * step);
            }
        }
        let mut t = 0.0;
        while t < last {
            let v = at(t + 0.5);
            if v >= paste.melts_at {
                liquid += 1.0
            }
            if t < peak_at && v >= l.soak_temps.min && v <= l.soak_temps.max {
                soak += 1.0
            }
            if t + STEP <= last {
                let rate = (at(t + STEP) - at(t)) / STEP;
                ramp = ramp.max(rate);
                cooling = cooling.max(-rate);
            }
            t += 1.0;
        }
    }
    let one = |name, unit, value: f64, min: f64, max: f64| Check {
        name,
        unit,
        value: tidy(value, 10.0),
        min,
        max,
        index: tidy((value - (min + max) / 2.0) / ((max - min) / 2.0) * 100.0, 1.0),
    };
    let checks = vec![
        one("Heating", "°C/s", ramp, 0.0, l.ramp),
        one("Soak", "s", soak, l.soak_secs.min, l.soak_secs.max),
        one("Above melting", "s", liquid, l.liquid_secs.min, l.liquid_secs.max),
        one("Peak", "°C", peak, l.peak.min, l.peak.max),
        one("Cooling", "°C/s", cooling, 0.0, l.cooling),
    ];
    let index = checks.iter().map(|c| c.index.abs()).fold(0.0, f64::max);
    Report {
        index,
        within: index <= 100.0,
        checks,
    }
}

pub fn plan(p: &Profile, paste: &Paste) -> Report {
    let t: Vec<f64> = p.temps.iter().map(|&t| t as f64).collect();
    report(&t, STEP, paste)
}

pub fn starter_pastes() -> Vec<Paste> {
    let r = |min, max| Range { min, max };
    let make = |id, name: &str, alloy: &str, melts_at, limits, notes: &str| Paste {
        id,
        name: name.into(),
        alloy: alloy.into(),
        melts_at,
        limits,
        notes: notes.into(),
    };
    vec![
        make(
            1,
            "Lead-free SAC305",
            "Sn96.5 Ag3.0 Cu0.5",
            217.0,
            Limits {
                ramp: 2.0,
                soak_temps: r(140.0, 200.0),
                soak_secs: r(60.0, 90.0),
                liquid_secs: r(30.0, 60.0),
                peak: r(230.0, 249.0),
                cooling: 4.0,
            },
            "Limits from an AMTECH SAC305 data sheet. Check the sheet for your own paste.",
        ),
        make(
            2,
            "Leaded 63/37",
            "Sn63 Pb37",
            183.0,
            Limits {
                ramp: 3.0,
                soak_temps: r(130.0, 160.0),
                soak_secs: r(30.0, 120.0),
                liquid_secs: r(45.0, 75.0),
                peak: r(205.0, 230.0),
                cooling: 4.0,
            },
            "Limits from the FCT NC676 data sheet, except cooling, which is a common default.",
        ),
        make(
            3,
            "Low temperature SnBi",
            "Sn42 Bi58",
            138.0,
            Limits {
                ramp: 2.0,
                soak_temps: r(90.0, 130.0),
                soak_secs: r(60.0, 120.0),
                liquid_secs: r(30.0, 90.0),
                peak: r(160.0, 180.0),
                cooling: 6.0,
            },
            "Typical values for bismuth pastes. Check the sheet for your own paste.",
        ),
    ]
}

pub fn starter_profiles() -> Vec<Profile> {
    let make = |id, name: &str, paste, ramp, soak: (f64, f64), secs, climb, peak, cooling| {
        let mut p = Profile {
            id,
            name: name.into(),
            paste: Some(paste),
            recipe: Some(Recipe {
                ramp,
                soak_temps: Range {
                    min: soak.0,
                    max: soak.1,
                },
                soak_secs: secs,
                climb,
                peak,
                hold_secs: 5.0,
                cooling,
            }),
            temps: vec![],
            slot: None,
            notes: String::new(),
        };
        let _ = p.prepare();
        p
    };
    vec![
        make(1, "SAC305", 1, 1.2, (150.0, 185.0), 50.0, 1.3, 240.0, 1.8),
        make(2, "Leaded 63/37", 2, 1.3, (130.0, 160.0), 75.0, 1.2, 216.0, 1.6),
        make(3, "Low temp SnBi", 3, 1.0, (90.0, 130.0), 90.0, 1.0, 170.0, 1.2),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_profiles_sit_inside_their_paste_windows() {
        for p in starter_profiles() {
            let paste = &starter_pastes()[p.paste.unwrap() as usize - 1];
            paste.check().unwrap();
            let r = plan(&p, paste);
            assert!(r.index < 85.0, "{} {r:#?}", p.name);
            assert_eq!(*p.temps.iter().max().unwrap() as f64, p.recipe.unwrap().peak);
        }
    }

    #[test]
    fn measures_a_known_triangle() {
        let mut paste = starter_pastes().remove(0);
        paste.melts_at = 150.0;
        paste.limits.soak_temps = Range { min: 100.0, max: 140.0 };
        paste.limits.peak = Range { min: 180.0, max: 220.0 };
        let up = (0..=100).map(|i| i as f64 * 2.0);
        let down = (1..=50).map(|i| 200.0 - i as f64 * 4.0);
        let r = report(&up.chain(down).collect::<Vec<_>>(), 1.0, &paste);
        let v: Vec<f64> = r.checks.iter().map(|c| c.value).collect();
        assert_eq!(v, [2.0, 20.0, 38.0, 200.0, 4.0]);
        assert_eq!(r.checks[3].index, 0.0);
        assert_eq!(r.checks[0].index, 100.0);
        assert!(!r.within);
    }

    #[test]
    fn impossible_recipes_are_refused() {
        let good = starter_profiles()[0].recipe.unwrap();
        assert!(good.compile().is_ok());
        for bad in [
            Recipe { peak: 301.0, ..good },
            Recipe { ramp: 0.0, ..good },
            Recipe { ramp: f64::NAN, ..good },
            Recipe { peak: f64::NAN, ..good },
            Recipe { soak_secs: 590.0, ..good },
            Recipe { peak: 160.0, ..good },
        ] {
            assert!(bad.compile().is_err(), "{bad:?}");
        }
    }
}
