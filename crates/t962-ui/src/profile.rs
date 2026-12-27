pub struct Builtin {
    pub name: &'static str,
    /// Solder melting point, 0 for the two test curves.
    pub melt: i32,
    pub temps: &'static [u16],
}

pub const BUILTIN: [Builtin; 5] = [
    Builtin {
        name: "SynTECH-LF",
        melt: 217,
        temps: &[
            50, 50, 50, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 149, 158, 166, 175, 184, 193,
            201, 210, 219, 230, 240, 245, 240, 230, 219, 212, 205, 198, 191, 184, 177, 157, 137,
            117, 97, 77, 57,
        ],
    },
    Builtin {
        name: "NC-31 low temp",
        melt: 138,
        temps: &[
            50, 50, 50, 50, 55, 70, 85, 90, 95, 100, 102, 105, 107, 110, 112, 115, 117, 120, 122,
            127, 132, 138, 148, 158, 160, 158, 148, 138, 130, 122, 114, 106, 98, 90, 82, 74, 66,
            58,
        ],
    },
    Builtin {
        name: "4300 63/37",
        melt: 183,
        temps: &[
            50, 50, 50, 60, 73, 86, 100, 113, 126, 140, 143, 147, 150, 154, 157, 161, 164, 168,
            171, 175, 179, 183, 195, 207, 215, 207, 195, 183, 168, 154, 140, 125, 111, 97, 82, 68,
            54,
        ],
    },
    Builtin {
        name: "Ramp test",
        melt: 0,
        temps: &[
            50, 50, 50, 50, 245, 245, 245, 245, 245, 245, 245, 245, 245, 245, 245, 245, 245, 245,
            245, 245, 245, 245, 245, 245, 245, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50,
            50, 50,
        ],
    },
    Builtin {
        name: "PID test",
        melt: 0,
        temps: &[
            171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 180,
            180, 180, 180, 180, 180, 180, 180, 171, 171, 171, 171, 171, 171, 171, 171,
        ],
    },
];
/// Temperatures every 10 s, ending before the first zero.
#[derive(Clone, Copy)]
pub struct Curve<'a>(pub &'a [u16]);

impl Curve<'_> {
    pub fn secs(self) -> i32 {
        (self.0.len() as i32 - 1) * 10
    }
    pub fn at(self, s: i32) -> i32 {
        let s = s.clamp(0, self.secs());
        let i = (s / 10) as usize;
        let a = self.0[i] as i32;
        let b = self.0[(i + 1).min(self.0.len() - 1)] as i32;
        a + (b - a) * (s % 10) / 10
    }
    pub fn peak(self) -> i32 {
        self.0.iter().copied().max().unwrap_or(0) as i32
    }
    pub fn peak_time(self) -> i32 {
        let p = self.peak();
        self.0.iter().position(|&t| t as i32 == p).unwrap_or(0) as i32 * 10
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_between_points() {
        let c = Curve(BUILTIN[0].temps);
        assert_eq!(
            (c.at(0), c.at(45), c.at(240), c.at(9999)),
            (50, 65, 245, 57)
        );
        assert_eq!((c.secs(), c.peak(), c.peak_time()), (390, 245, 240));
    }
}
