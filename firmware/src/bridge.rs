//! The oven's RESET and ISP pins. They connect USB to the oven's serial line, so
//! `tools/oven.py` can read and write the oven's flash, and let the board repair
//! the oven's bootloader.
//!
//! The computer sends a letter, a two byte length and that many bytes. Whatever
//! the oven says comes back as lines of `@` and hex, apart from other messages.
//!
//! | Order | Bytes |
//! |---|---|
//! | `I` restart the oven into its boot ROM | speed, 4 bytes |
//! | `R` restart the oven | speed, 4 bytes |
//! | `B` change speed | speed, 4 bytes |
//! | `T` send | up to 512 bytes |
//! | `Q` end | |

use alloc::{string::String, vec, vec::Vec};
use core::{fmt::Write, ops::Range};

use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Instant, Timer, with_deadline, with_timeout};
use embedded_io_async::Write as _;
use esp_hal::{
    Async,
    gpio::{DriveMode, Level, Output, OutputConfig},
    peripherals::{GPIO41, GPIO42, TIMG1},
    timer::timg::Wdt,
    uart::{Config, RxConfig, Uart},
    usb::usb_serial_jtag::UsbSerialJtag,
};
use esp_println::println;
use t962_portal::Wires;

use crate::Board;

pub enum Order {
    Restart { boot_rom: bool, baud: u32 },
    Baud(u32),
    Send(Vec<u8>),
    End,
}

/// Both lines have to be pulled low or left alone, never driven high.
pub struct Pins {
    reset: Output<'static>,
    isp: Output<'static>,
}

impl Pins {
    pub fn new(reset: GPIO41<'static>, isp: GPIO42<'static>) -> Self {
        let open = OutputConfig::default().with_drive_mode(DriveMode::OpenDrain);
        Pins {
            reset: Output::new(reset, Level::High, open),
            isp: Output::new(isp, Level::High, open),
        }
    }

    async fn restart(&mut self, boot_rom: bool) {
        if boot_rom {
            self.isp.set_low()
        }
        Timer::after_millis(10).await;
        self.reset.set_low();
        Timer::after_millis(20).await;
        self.reset.set_high();
        Timer::after_millis(200).await;
        self.isp.set_high();
    }
}

pub fn config(baud: u32) -> Config {
    // Leaves room for what arrives while a request is answered.
    Config::default().with_baudrate(baud).with_rx(RxConfig::default().with_fifo_full_threshold(32))
}

fn speed(oven: &mut Uart<'static, Async>, baud: u32) {
    let _ = oven.apply_config(&config(baud));
}

/// For repairing the oven's bootloader without a computer.
struct Line<'a> {
    oven: &'a mut Uart<'static, Async>,
    pins: &'a mut Pins,
    dog: &'a mut Wdt<TIMG1<'static>>,
    got: [u8; 128],
    /// What of `got` is still unread.
    left: Range<usize>,
}

impl Wires for Line<'_> {
    async fn restart(&mut self, boot_rom: bool, baud: u32) {
        speed(self.oven, baud);
        self.pins.restart(boot_rom).await;
        while self.byte(1).await.is_some() {}
    }

    async fn speed(&mut self, baud: u32) {
        let _ = self.oven.flush_async().await;
        speed(self.oven, baud)
    }

    async fn send(&mut self, bytes: &[u8]) {
        self.dog.feed();
        let _ = self.oven.write_all(bytes).await;
        let _ = self.oven.flush_async().await;
    }

    async fn byte(&mut self, ms: u32) -> Option<u8> {
        self.dog.feed();
        let end = Instant::now() + Duration::from_millis(ms as u64);
        while self.left.is_empty() {
            // Line noise is an error, and what follows may still be good.
            if let Ok(n) = with_deadline(end, self.oven.read_async(&mut self.got)).await.ok()? {
                self.left = 0..n
            }
        }
        self.left.next().map(|i| self.got[i])
    }

    async fn wait(&mut self, ms: u32) {
        self.dog.feed();
        Timer::after_millis(ms as u64).await
    }
}

static LOADER: &[u8] = include_bytes!("../../oven/target/loader.bin");
static BOOT: &[u8; t962_portal::BOOT] = include_bytes!("../../oven/target/boot.bin");

/// Writes the oven's bootloader again, after the oven was cut off doing it.
pub async fn repair(board: &Board, oven: &mut Uart<'static, Async>, pins: &mut Pins, dog: &mut Wdt<TIMG1<'static>>) {
    println!("Repairing the oven's bootloader");
    let mut line = Line { oven, pins, dog, got: [0; 128], left: 0..0 };
    let how = t962_portal::repair(&mut line, LOADER, BOOT).await;
    println!("Repair: {how:?}");
    board.hub.borrow_mut().repaired(crate::now(), how)
}

/// Reads orders from USB until the computer ends or goes quiet for 20 seconds.
pub async fn listen(board: &Board, usb: &mut UsbSerialJtag<'static, Async>) {
    println!("@ready");
    loop {
        let next = with_timeout(Duration::from_secs(20), order(usb)).await;
        let order = next.ok().flatten().unwrap_or(Order::End);
        let done = matches!(order, Order::End);
        board.bridge.send(order).await;
        if done {
            return;
        }
    }
}

async fn order(usb: &mut UsbSerialJtag<'static, Async>) -> Option<Order> {
    let mut head = [0; 3];
    fill(usb, &mut head).await;
    let len = u16::from_le_bytes([head[1], head[2]]) as usize;
    if len > 512 {
        return None;
    }
    let mut body = vec![0; len];
    fill(usb, &mut body).await;
    let baud = || Some(u32::from_le_bytes(body[..].try_into().ok()?)).filter(|b| (1200..=230_400).contains(b));
    Some(match head[0] {
        b'I' => Order::Restart { boot_rom: true, baud: baud()? },
        b'R' => Order::Restart { boot_rom: false, baud: baud()? },
        b'B' => Order::Baud(baud()?),
        b'T' => Order::Send(body),
        _ => return None,
    })
}

async fn fill(usb: &mut UsbSerialJtag<'static, Async>, mut to: &mut [u8]) {
    while !to.is_empty() {
        let n = usb.read_async(to).await.unwrap_or(0);
        to = &mut to[n..];
    }
}

/// Carries out orders. The conversation with the oven's own firmware waits.
pub async fn run(board: &Board, oven: &mut Uart<'static, Async>, pins: &mut Pins, dog: &mut Wdt<TIMG1<'static>>, first: Order) {
    let mut order = Some(first);
    let mut buf = [0; 128];
    loop {
        dog.feed();
        match order.take() {
            Some(Order::End) => break,
            Some(Order::Baud(b)) => {
                let _ = oven.flush_async().await;
                speed(oven, b)
            }
            Some(Order::Send(bytes)) => drop(oven.write_all(&bytes).await),
            Some(Order::Restart { boot_rom, baud }) => {
                speed(oven, baud);
                pins.restart(boot_rom).await;
                println!("@restarted");
            }
            None => {}
        }
        let wait = select(board.bridge.receive(), oven.read_async(&mut buf));
        match with_timeout(Duration::from_secs(5), wait).await {
            Ok(Either::First(o)) => order = Some(o),
            Ok(Either::Second(Ok(n))) => {
                let mut line = String::with_capacity(2 * n);
                for b in &buf[..n] {
                    let _ = write!(line, "{b:02x}");
                }
                println!("@{line}");
            }
            _ => {}
        }
    }
    pins.isp.set_high();
    pins.reset.set_high();
    speed(oven, t962_link::BAUD);
    println!("@ended");
}
