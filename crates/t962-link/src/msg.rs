use heapless::{String, Vec};
use serde::{Deserialize, Serialize};

/// Seconds between the points of a curve.
pub const STEP_SECS: u16 = 10;
pub const POINTS: usize = 60;
/// Letters in a curve's name.
pub const NAME: usize = 16;
pub const CHUNK: usize = 256;
pub const MIN_TEMP: u16 = 20;
pub const MAX_TEMP: u16 = 300;
/// Curves the oven keeps for use without Wi-Fi, besides the built-in ones.
pub const SLOTS: usize = 6;
pub const SETTINGS: usize = 6;
/// Index in [`ToOven::Setting`] of the unit on show, 0 for °C and 1 for °F.
pub const UNIT: usize = SETTINGS;

pub type Version = [u8; 3];

/// A named curve with a temperature every 10 seconds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Curve {
    pub name: String<NAME>,
    /// Solder melting point, 0 when there is no solder.
    pub melt: u16,
    pub temps: Vec<u16, POINTS>,
}

impl Curve {
    pub fn valid(&self) -> bool {
        self.temps.len() >= 2
            && !self.name.is_empty()
            && self.name.bytes().all(|b| (32..127).contains(&b))
            && self.melt <= MAX_TEMP
            && self.temps.iter().all(|t| (MIN_TEMP..=MAX_TEMP).contains(t))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Activity {
    #[default]
    Idle,
    Reflow,
    Bake,
    /// Finished or stopped, still too hot to touch.
    Cooling,
    Fault,
    Updating,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Fault {
    LeftSensor,
    RightSensor,
    TooHot,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Status {
    pub activity: Activity,
    pub fault: Option<Fault>,
    /// Tenths of a degree Celsius.
    pub temp10: i16,
    pub left10: i16,
    pub right10: i16,
    /// What the oven is aiming for, or `None` with the heater off.
    pub aim: Option<u16>,
    /// Seconds since the run or bake was started.
    pub ran: u16,
    /// Seconds into the curve, or of the bake time once hot.
    pub elapsed: u16,
    pub total: u16,
    /// Percent.
    pub heat: u8,
    pub fan: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum End {
    Finished,
    Stopped,
    Fault,
}

/// Why the oven turned a request down.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Refusal {
    Busy,
    BadCurve,
    BadSlot,
    BadImage,
    Fault,
}

/// Oven chip to Wi-Fi board.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum FromOven {
    Hello { protocol: u8, version: Version },
    Status(Status),
    Started(Curve),
    BakeStarted { temp: u16, secs: u16 },
    Ended(End),
    Refused(Refusal),
    Slot { slot: u8, curve: Option<Curve> },
    Settings([i16; SETTINGS]),
    Wifi(bool),
    Scan,
    Join { ssid: String<32>, password: String<64> },
    Forget,
    /// Open or close the network a phone uses for setup.
    PhoneSetup(bool),
    Password(PasswordKey),
    /// The bootloader is running and waits for a program.
    Bootloader,
    /// Check for a new release.
    CheckUpdate,
    /// Install the release that was found, on both chips.
    InstallUpdate,
    /// Whether the panel shows °F. Every temperature in a message is in °C.
    Fahrenheit(bool),
    /// Part of the screen: 128 columns of 8 pixels, cut into 8 tiles. `data` has
    /// the ones whose bit is set in `tiles`.
    Screen { page: u8, tiles: u8, data: Vec<u8, { crate::mirror::PAGE }> },
    /// The oven wants to replace its bootloader. If the power fails halfway, only
    /// the board can bring it back, so the board has to agree first.
    Replace,
}

/// What the Wi-Fi board knows about new releases.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum News {
    #[default]
    Unknown,
    Checking,
    /// Both chips have the latest.
    Current,
    New(Version),
    NoAnswer,
    NotInstalled,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum PasswordKey {
    On,
    Off,
    Rotate,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum NetState {
    #[default]
    Off,
    /// On, with no network saved.
    Unset,
    Joining,
    Online,
    WrongPassword,
    NotFound,
    /// The setup network is open for a phone.
    PhoneSetup,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Net {
    pub state: NetState,
    /// The home network, or the setup network while that is open.
    pub ssid: String<32>,
    pub ip: [u8; 4],
    /// 0 to 4.
    pub bars: u8,
    /// Password of the setup network.
    pub setup_password: String<8>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Found {
    pub ssid: String<32>,
    pub bars: u8,
    pub locked: bool,
}

/// Wi-Fi board to oven chip.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ToOven {
    Hello { protocol: u8, version: Version },
    Net(Net),
    /// One line of a scan. `None` ends the list.
    Found { index: u8, network: Option<Found> },
    /// The web password, or `None` with password mode off.
    Password(Option<String<12>>),
    Start(Curve),
    Bake { temp: u16, secs: u16 },
    Stop,
    Slot { slot: u8, curve: Option<Curve> },
    Setting { index: u8, value: i16 },
    /// Progress of the Wi-Fi board's own update, for the panel.
    BoardUpdate(u8),
    UpdateBegin(crate::image::Header),
    UpdateChunk { at: u32, data: Vec<u8, CHUNK> },
    News(News),
    /// Send the screen for the next few seconds, all of it again if true.
    Watch(bool),
    /// A key pressed on the web page: F1 to F4, then S.
    Key(u8),
    /// The board's version, in answer to the oven's `Hello`. Its own `Hello` is
    /// lost when the oven starts later.
    Version(Version),
    /// How far an update of several steps is. It stays on the panel from the
    /// first step to the last, through the board's restart.
    Step { step: u8, steps: u8, doing: Doing },
    /// Answers [`FromOven::Replace`]: go ahead, a repair is prepared.
    Replace,
    /// The update someone asked for is in. If it brought a newer bootloader, that
    /// goes in too.
    Renew,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Doing {
    /// Percent done.
    Download(u8),
    /// The board is starting its new firmware.
    Restart,
    /// The oven's own firmware comes in.
    Oven,
}

/// [`FromOven`] as the bootloader sends it. It has 8 KB to fit in, so it leaves
/// out the code for messages it never uses. The numbering has to match.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum FromBoot {
    Hello,
    Status,
    Started,
    BakeStarted,
    Ended,
    Refused,
    Slot,
    Settings,
    Wifi,
    Scan,
    Join,
    Forget,
    PhoneSetup,
    Password,
    Bootloader,
}

/// [`ToOven`] as the bootloader reads it. The contents of the others are ignored.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ToBoot {
    Hello,
    Net,
    Found,
    Password,
    Start,
    Bake,
    Stop,
    Slot,
    Setting,
    BoardUpdate,
    UpdateBegin(crate::image::Header),
    UpdateChunk { at: u32, data: Vec<u8, CHUNK> },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::Header;

    #[test]
    fn the_bootloader_speaks_the_same_language() {
        let mut a = [0; 300];
        let mut b = [0; 300];
        let boot = postcard::to_slice(&FromBoot::Bootloader, &mut a).unwrap();
        assert_eq!(boot, postcard::to_slice(&FromOven::Bootloader, &mut b).unwrap());

        let h = Header::new([1, 2, 3], &[7; 90_000]);
        let begin = postcard::to_slice(&ToOven::UpdateBegin(h), &mut a).unwrap();
        assert_eq!(postcard::from_bytes(begin), Ok(ToBoot::UpdateBegin(h)));

        let data: Vec<u8, CHUNK> = (0..=255).collect();
        let chunk = ToOven::UpdateChunk { at: 70_000, data: data.clone() };
        let chunk = postcard::to_slice(&chunk, &mut a).unwrap();
        assert_eq!(postcard::from_bytes(chunk), Ok(ToBoot::UpdateChunk { at: 70_000, data }));

        let other = ToOven::Net(Net { ssid: "Workshop".try_into().unwrap(), ..Default::default() });
        let other = postcard::to_slice(&other, &mut a).unwrap();
        assert_eq!(postcard::from_bytes(other), Ok(ToBoot::Net));
    }
}
