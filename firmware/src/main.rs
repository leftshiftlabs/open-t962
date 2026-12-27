//! The oven's Wi-Fi board: `t962-portal` with a radio, a web server, flash and
//! the serial line to the oven around it.
//!
//! GPIO41 and GPIO42 go to the oven's RESET and ISP pins. Only `bridge.rs` uses
//! them, on a command over USB: the heater may switch on while the oven is reset.

#![no_std]
#![no_main]

extern crate alloc;

mod bridge;
mod console;
mod disk;
mod net;
mod radio;
mod update;
mod web;

use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use embassy_executor::Spawner;
use embassy_futures::select::select;
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use embedded_io_async::Write as _;
use esp_hal::{
    Async,
    clock::CpuClock,
    flash::Flash,
    rng::{Rng, TrngSource},
    timer::timg::{MwdtStage, TimerGroup},
    uart::{Config, Uart},
    usb::usb_serial_jtag::UsbSerialJtag,
};
use esp_println::println;
use static_cell::StaticCell;
use t962_portal::{Hub, NetCommand};

use disk::{Disk, Staged};

esp_bootloader_esp_idf::esp_app_desc!();

/// Shared by every task. They all run on one core and never hold a borrow
/// across an `await`.
pub struct Board {
    pub hub: RefCell<Hub>,
    pub disk: RefCell<Disk>,
    pub radio: Channel<NoopRawMutex, NetCommand, 8>,
    /// A firmware file is coming in.
    pub updating: Cell<bool>,
    pub bridge: Channel<NoopRawMutex, bridge::Order, 4>,
}

/// New firmware has to run this long and be on Wi-Fi before it is kept. Until
/// then any restart, whatever the reason, makes the bootloader go back.
const PROVEN: Instant = Instant::from_secs(30);
const GIVE_UP: Instant = Instant::from_secs(180);

pub fn now() -> u32 {
    Instant::now().as_millis() as u32
}

/// Writes what changed to flash.
pub fn save(board: &Board) {
    let changes = board.hub.borrow_mut().changes();
    for c in changes {
        board.disk.borrow_mut().save(c)
    }
}

/// Restarts once the oven is idle, so a run keeps its record.
pub async fn restart(board: &Board) -> ! {
    Timer::after_millis(800).await;
    while board.hub.borrow().heating() {
        Timer::after_secs(1).await
    }
    println!("Restarting");
    Timer::after_millis(50).await;
    esp_hal::system::software_reset()
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("{info}");
    esp_hal::delay::Delay::new().delay_millis(200);
    esp_hal::system::software_reset()
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let p = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 160 * 1024);
    esp_rtos::start(TimerGroup::new(p.TIMG0).timer0);
    println!("open-t962 {}", env!("CARGO_PKG_VERSION"));
    let mut dog = TimerGroup::new(p.TIMG1).wdt;
    dog.set_timeout(MwdtStage::Stage0, esp_hal::time::Duration::from_secs(15));
    dog.enable();

    let flash = Flash::new(p.FLASH, Default::default()).expect("flash");
    let mut disk = Disk::new(flash).expect("disk");
    let mut on_trial = disk.on_trial();

    // Until the radio is on, only this makes the random numbers random.
    let entropy = TrngSource::new(p.RNG, p.ADC1);
    let mut hub = Hub::new(|| Rng::new().random());
    disk.load(|k, v| hub.load(k, v));
    hub.updates.running = disk.running;
    hub.start();
    drop(entropy);

    static BOARD: StaticCell<Board> = StaticCell::new();
    let board = &*BOARD.init(Board {
        hub: RefCell::new(hub),
        disk: RefCell::new(disk),
        radio: Channel::new(),
        updating: Cell::new(false),
        bridge: Channel::new(),
    });

    net::start(spawner, board, p.WIFI);
    let usb = UsbSerialJtag::new(p.USB_DEVICE, p.GPIO20, p.GPIO19, Default::default())
        .expect("usb")
        .into_async();
    spawner.spawn(console::run(board, usb).expect("task"));

    let mut oven = Uart::new(p.UART1, Config::default().with_baudrate(t962_link::BAUD))
        .expect("serial")
        .with_rx(p.GPIO1)
        .with_tx(p.GPIO2)
        .into_async();
    let mut pins = bridge::Pins::new(p.GPIO41, p.GPIO42);
    loop {
        dog.feed();
        if let Ok(order) = board.bridge.try_receive() {
            bridge::run(board, &mut oven, &mut pins, &mut dog, order).await
        }
        oven_line(board, &mut oven).await;
        save(board);
        let commands = board.hub.borrow_mut().commands();
        for c in commands {
            let _ = board.radio.try_send(c);
        }
        if on_trial && Instant::now() > PROVEN {
            if board.hub.borrow().settled() {
                on_trial = false;
                board.disk.borrow_mut().confirm();
                board.hub.borrow_mut().trusted();
                println!("The new firmware works, keeping it")
            } else if Instant::now() > GIVE_UP && !board.hub.borrow().heating() {
                println!("The new firmware can't get on Wi-Fi, going back to the old one");
                esp_hal::system::software_reset()
            }
        }
    }
}

async fn oven_line(board: &Board, oven: &mut Uart<'static, Async>) {
    let mut buf = [0; 128];
    let mut out = Vec::new();
    {
        // Line noise shows up as an error. The link repeats whatever it damages.
        let n = {
            let mut n = 0;
            let read = async { n = oven.read_async(&mut buf).await.unwrap_or(0) };
            select(read, Timer::after(Duration::from_millis(10))).await;
            n
        };
        let mut staged = Staged(&board.disk);
        let mut hub = board.hub.borrow_mut();
        for b in &buf[..n] {
            hub.receive(*b, &staged)
        }
        hub.poll(now(), &mut staged, &mut |b| out.extend_from_slice(b));
    }
    let _ = oven.write_all(&out).await;
}
