use heapless::{String, Vec};
use serde::{Deserialize, Serialize};

/// Seconds between the points of a curve.
pub const STEP_SECS: u16 = 10;
pub const POINTS: usize = 60;
pub const CHUNK: usize = 256;
pub const MIN_TEMP: u16 = 20;
pub const MAX_TEMP: u16 = 300;
/// Curves the oven keeps for use without Wi-Fi, besides the built-in ones.
pub const SLOTS: usize = 6;
pub const SETTINGS: usize = 6;

pub type Version = [u8; 3];

/// A named curve with a temperature every 10 seconds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Curve {
    pub name: String<16>,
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
}
