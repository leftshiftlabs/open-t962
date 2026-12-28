//! Heater and fan control, and the rules that switch the heater off.
//!
//! Call [`Heat::step`] every [`STEP_MS`]. Temperatures are tenths of a degree
//! Celsius, heat and fan are percent.

#![cfg_attr(not(test), no_std)]

pub use t962_link::Fault;

pub const STEP_MS: u32 = 250;
const PER_SEC: i32 = 1000 / STEP_MS as i32;
/// No plan may take the oven past this.
const CEILING: i32 = 3200;
/// How far past the hottest point of a plan is a fault.
const MARGIN: i32 = 250;
/// A sensor that is cut off reads the top of its range.
const CUT_OFF: i32 = 9000;
const SAFE: i32 = 500;
/// Percent. The fan is a mains motor that gets whole bursts of power, and jerks
/// when they are further apart than this makes them.
const LEAST_FAN: i32 = 40;
/// Percent. A slower fan than this was asked for means none.
const NO_FAN: i32 = 10;
/// Steps of full power that get the fan turning, and the fewest it runs for.
const KICK: u32 = 4;
const FAN_RUN: u32 = 12;
/// Percent. On the way down, less heat than this would only fight the fan.
const LEAST_HEAT: i32 = 25;

/// What a run wants from the oven now.
#[derive(Clone, Copy)]
pub struct Plan {
    pub aim: i32,
    /// Ten seconds from now. The oven is slow, so it heats towards this.
    pub next: i32,
    /// The hottest point of the whole run.
    pub peak: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Drive {
    pub heat: u8,
    pub fan: u8,
}

pub struct Heat {
    past: [i32; 2 * PER_SEC as usize],
    at: usize,
    /// Learned heat needed to stay level, in thousandths of a percent.
    hold: i32,
    /// Steps since the fan was switched on, 0 when it's off.
    fanning: u32,
    full: Option<(i32, [i32; 2])>,
    apart: i32,
    hot: i32,
    cooling: bool,
    running: bool,
}

impl Heat {
    pub const fn new() -> Self {
        Heat {
            past: [0; 2 * PER_SEC as usize],
            at: 0,
            hold: 0,
            fanning: 0,
            full: None,
            apart: 0,
            hot: 0,
            cooling: false,
            running: false,
        }
    }

    /// `sides` are the left and right sensors. After a fault, stop asking for heat.
    pub fn step(&mut self, sides: [i32; 2], plan: Option<Plan>, fan_min: u8) -> Result<Drive, Fault> {
        let temp = (sides[0] + sides[1]) / 2;
        if !self.running {
            self.past = [temp; _];
        }
        let slope = (temp - self.past[self.at]) / 2;
        self.past[self.at] = temp;
        self.at = (self.at + 1) % self.past.len();
        self.running = plan.is_some();

        let Some(plan) = plan else {
            self.hold = 0;
            self.fanning = 0;
            self.full = None;
            self.apart = 0;
            self.hot = 0;
            // The walls are warmer and would heat it up again if the fan stopped right there.
            self.cooling = temp > SAFE + if self.cooling { -30 } else { 20 };
            return Ok(Drive { heat: 0, fan: if self.cooling { 100 } else { 0 } });
        };

        // The elements go on heating for half a minute after they are switched
        // off, so what counts is where the oven is going.
        let error = plan.aim - temp;
        let falling = plan.next < plan.aim - 20;
        let hold = if falling { 0 } else { self.hold };
        let out = (plan.next.max(plan.aim) - temp) * 800 + hold - slope * 6000;
        let useful = if error > 0 { out < 100_000 } else { out > 0 };
        if error.abs() < 150 && useful && !falling {
            self.hold = (self.hold + error * 7 / 2).clamp(0, 60_000);
        }
        let heat = (out / 1000).clamp(0, 100);
        let heat = if falling && (error < 0 || heat < LEAST_HEAT) { 0 } else { heat };

        let want = if heat > 0 { 0 } else { (slope * 2500 - error * 1200) / 1000 };
        let on = if self.fanning == 0 { want >= LEAST_FAN } else { want > 5 || heat == 0 && self.fanning < FAN_RUN };
        let always = if fan_min as i32 >= NO_FAN { fan_min as i32 } else { 0 };
        self.fanning = if on || always > 0 { self.fanning.saturating_add(1) } else { 0 };
        let fan = match self.fanning {
            0 => 0,
            1..=KICK => 100,
            _ => want.max(always).clamp(LEAST_FAN, 100),
        };
        let drive = Drive { heat: heat as u8, fan: fan as u8 };
        self.check(sides, temp, &plan, drive.heat)?;
        Ok(drive)
    }

    fn check(&mut self, sides: [i32; 2], temp: i32, plan: &Plan, heat: u8) -> Result<(), Fault> {
        let colder = if sides[0] <= sides[1] { Fault::LeftSensor } else { Fault::RightSensor };
        let hotter = if sides[0] > sides[1] { Fault::LeftSensor } else { Fault::RightSensor };
        let hottest = sides[0].max(sides[1]);

        self.hot = if hottest > (plan.peak + MARGIN).min(CEILING) { self.hot + 1 } else { 0 };
        if self.hot > 2 {
            return Err(if hottest > CUT_OFF { hotter } else { Fault::TooHot });
        }

        self.apart = if (sides[0] - sides[1]).abs() > 400 { self.apart + 1 } else { 0 };
        if self.apart > 10 * PER_SEC {
            return Err(colder);
        }

        if heat < 95 {
            self.full = None;
            return Ok(());
        }
        let (steps, from) = self.full.get_or_insert((0, sides));
        *steps += 1;
        if *steps >= 60 * PER_SEC {
            let rise = [sides[0] - from[0], sides[1] - from[1]];
            let least = if temp < 1500 { 50 } else { -100 };
            if rise[0].min(rise[1]) < least {
                return Err(if rise[0] <= rise[1] { Fault::LeftSensor } else { Fault::RightSensor });
            }
            self.full = None;
        }
        Ok(())
    }
}

impl Default for Heat {
    fn default() -> Self {
        Self::new()
    }
}

/// An oven for tests and the simulator. Its numbers come from logged runs of
/// real ones (UnifiedEngineering/T-962-improvements, issues 46 and 181).
#[derive(Clone)]
pub struct Model {
    pub temp: f32,
    /// How warm the elements are, 0 to 1. They keep heating for a while.
    pub glow: f32,
    /// Power on its way to the elements.
    lead: f32,
    walls: f32,
    /// Degrees per second from elements at full heat.
    pub power: f32,
    /// Seconds the elements take to warm up.
    pub lag: f32,
}

impl Model {
    pub const ROOM: f32 = 24.0;

    pub fn new() -> Self {
        Model { temp: Self::ROOM, glow: 0.0, lead: 0.0, walls: Self::ROOM, power: 3.2, lag: 27.0 }
    }

    pub fn step(&mut self, d: Drive, secs: f32) {
        self.lead += (d.heat as f32 / 100.0 - self.lead) * secs / 3.0;
        self.glow += (self.lead - self.glow) * secs / self.lag;
        let wind = 0.018 * d.fan as f32 / 100.0 * (self.temp - Self::ROOM);
        let through = self.temp - self.walls;
        self.temp += (self.power * self.glow - 0.02 * through - wind) * secs;
        self.walls += (0.009 * through - 0.0003 * (self.walls - Self::ROOM)) * secs;
    }
}

impl Default for Model {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAC305: [i32; 40] = [
        50, 50, 50, 60, 73, 86, 100, 113, 126, 140, 143, 147, 150, 154, 157, 161, 164, 168, 171, 175, 179,
        195, 211, 227, 243, 245, 245, 229, 213, 197, 181, 165, 149, 133, 117, 101, 85, 69, 57, 57,
    ];

    fn curve(s: usize) -> i32 {
        let (i, f) = (s / 10, (s % 10) as i32);
        let at = |i: usize| SAC305[i.min(39)] * 10;
        at(i) + (at(i + 1) - at(i)) * f / 10
    }

    struct Rig {
        heat: Heat,
        oven: Model,
        drive: Drive,
        skew: i32,
        left: Option<i32>,
    }

    impl Rig {
        fn new() -> Self {
            Rig { heat: Heat::new(), oven: Model::new(), drive: Drive::default(), skew: 8, left: None }
        }
        fn step(&mut self, p: Option<Plan>) -> Result<i32, Fault> {
            self.oven.step(self.drive, 0.25);
            let t = (self.oven.temp * 10.0) as i32;
            self.drive = Drive::default();
            self.drive = self.heat.step([self.left.unwrap_or(t + self.skew), t - self.skew], p, 3)?;
            Ok(t)
        }
        fn bake(&mut self, to: i32, secs: u32) -> Result<(i32, i32), Fault> {
            let p = Plan { aim: to, next: to, peak: to };
            let (mut top, mut t) = (0, 0);
            for _ in 0..secs * 4 {
                t = self.step(Some(p))?;
                top = top.max(t);
            }
            Ok((top, t))
        }
    }

    /// The peak, how far it was off before then, how often the fan started and
    /// the slowest it turned.
    fn solder(r: &mut Rig) -> (i32, i32, i32, u8) {
        let (mut worst, mut top, mut starts, mut slowest) = (0, 0, 0, 100);
        for i in 0..390 * 4 {
            let s = i / 4;
            let p = Plan { aim: curve(s), next: curve(s + 10), peak: 2450 };
            let was = r.drive.fan;
            let t = r.step(Some(p)).unwrap();
            top = top.max(t);
            if (60..260).contains(&s) {
                worst = worst.max((t - curve(s)).abs());
                assert!(r.drive.fan == 0 || s >= 250, "at {s} s");
            }
            starts += (was == 0 && r.drive.fan > 0) as i32;
            if r.drive.fan > 0 {
                slowest = slowest.min(r.drive.fan);
                assert_eq!(r.drive.heat, 0);
            }
        }
        (top, worst, starts, slowest)
    }

    #[test]
    fn follows_a_solder_curve_on_ovens_strong_and_weak() {
        // The first two are at full heat for the whole climb to the peak.
        for (power, lag, most) in [(3.2, 27.0, 200), (3.8, 38.0, 180), (4.5, 27.0, 60), (4.0, 10.0, 60)] {
            let mut r = Rig::new();
            (r.oven.power, r.oven.lag) = (power, lag);
            let (top, worst, starts, slowest) = solder(&mut r);
            assert!((2350..2510).contains(&top), "{power} {lag}: peak {top}");
            assert!(worst < most, "{power} {lag}: off by {worst}");
            assert!((1..8).contains(&starts) && slowest >= 40, "{power} {lag}: {starts} starts, {slowest}%");
        }
    }

    #[test]
    fn the_fan_rests_or_turns_properly() {
        let plan = |aim| Some(Plan { aim, next: aim, peak: 1000 });
        let fan = |temp, min| {
            let mut h = Heat::new();
            [(); 6].map(|_| h.step([temp, temp], plan(1000), min).unwrap().fan)
        };
        assert_eq!((fan(900, 3), fan(1030, 3)), ([0; 6], [0; 6]));
        assert_eq!(fan(1060, 3), [100, 100, 100, 100, 72, 72]);
        assert_eq!(fan(1200, 0), [100; 6]);
        assert_eq!((fan(900, 20)[5], fan(900, 60)[5]), (40, 60));
    }

    #[test]
    fn bakes_hold_level() {
        for to in [500, 800, 1200, 2000] {
            let (top, end) = Rig::new().bake(to, 1500).unwrap();
            assert!(top < to + 60 && (end - to).abs() < 15, "{to}: top {top}, end {end}");
        }
    }

    #[test]
    fn no_plan_means_no_heat_and_cools_down() {
        let mut r = Rig::new();
        r.bake(1200, 600).unwrap();
        for _ in 0..4 * 1200 {
            r.step(None).unwrap();
            assert_eq!(r.drive.heat, 0);
        }
        assert_eq!(r.drive.fan, 0);
        assert!(r.oven.temp < 51.0);
    }

    #[test]
    fn a_sensor_that_never_warms_up_is_a_fault() {
        let mut r = Rig::new();
        r.left = Some(240);
        assert_eq!(r.bake(1000, 90), Err(Fault::LeftSensor));
        assert_eq!(r.drive, Drive::default());
        assert!(r.oven.temp < 130.0, "{}", r.oven.temp);
    }

    #[test]
    fn a_dead_heater_is_a_fault() {
        let mut heat = Heat::new();
        let p = Plan { aim: 1000, next: 1000, peak: 1000 };
        let n = (0..1000).position(|_| heat.step([240, 240], Some(p), 3).is_err());
        assert_eq!(n, Some(239));
    }

    #[test]
    fn a_cut_off_sensor_is_a_fault_at_once() {
        let mut r = Rig::new();
        r.bake(1000, 200).unwrap();
        r.left = Some(10_200);
        assert_eq!(r.bake(1000, 1), Err(Fault::LeftSensor));
    }

    #[test]
    fn too_hot_is_a_fault() {
        let mut r = Rig::new();
        r.oven.temp = 180.0;
        assert_eq!(r.bake(1500, 1), Err(Fault::TooHot));
        r.oven.temp = 330.0;
        assert_eq!(r.bake(3000, 1), Err(Fault::TooHot));
    }
}
