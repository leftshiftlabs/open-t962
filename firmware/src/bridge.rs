//! Connects USB to the oven's serial line, so `tools/oven.py` can read and
//! write the oven's flash.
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
use core::fmt::Write;

use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Timer, with_timeout};
use embedded_io_async::Write as _;
use esp_hal::{
    Async,
    gpio::{DriveMode, Level, Output, OutputConfig},
    peripherals::{GPIO41, GPIO42, TIMG1},
    timer::timg::Wdt,
    uart::{Config, Uart},
    usb::usb_serial_jtag::UsbSerialJtag,
};
use esp_println::println;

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
        let set = |oven: &mut Uart<'static, Async>, baud| {
            let _ = oven.apply_config(&Config::default().with_baudrate(baud));
        };
        match order.take() {
            Some(Order::End) => break,
            Some(Order::Baud(b)) => {
                let _ = oven.flush_async().await;
                set(oven, b)
            }
            Some(Order::Send(bytes)) => drop(oven.write_all(&bytes).await),
            Some(Order::Restart { boot_rom, baud }) => {
                set(oven, baud);
                if boot_rom {
                    pins.isp.set_low()
                }
                Timer::after_millis(10).await;
                pins.reset.set_low();
                Timer::after_millis(20).await;
                pins.reset.set_high();
                Timer::after_millis(200).await;
                pins.isp.set_high();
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
    let _ = oven.apply_config(&Config::default().with_baudrate(t962_link::BAUD));
    println!("@ended");
}
