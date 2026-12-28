//! The oven's Wi-Fi board: `t962-portal` with a radio, a web server, flash and
//! the serial line to the oven around it.
//!
//! GPIO41 and GPIO42 go to the oven's RESET and ISP pins. Only `bridge.rs` uses
//! them, on a command over USB or when the oven can't start by itself: the heater
//! may switch on while the oven is reset.

#![no_std]
#![no_main]

extern crate alloc;

mod bridge;
mod console;
mod disk;
mod export;
mod net;
mod radio;
mod update;
mod web;

use alloc::{boxed::Box, format, string::String, vec::Vec};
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
    tsens::TemperatureSensor,
    uart::Uart,
    usb::usb_serial_jtag::UsbSerialJtag,
};
use esp_println::println;
use static_cell::StaticCell;
use t962_portal::{DIPPED, Hub, NetCommand};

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
/// then any restart makes it go back, unless the power failed.
const PROVEN: Instant = Instant::from_secs(30);
const GIVE_UP: Instant = Instant::from_secs(180);

pub fn now() -> u32 {
    Instant::now().as_millis() as u32
}

/// Writes what changed to flash.
pub fn save(board: &Board) {
    let mut hub = board.hub.borrow_mut();
    hub.free = esp_alloc::HEAP.free() as u32;
    let changes = hub.changes();
    drop(hub);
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

/// Where the last panic was, kept through the restart it causes.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut PANIC: [u8; 128] = [0; 128];
const PANICKED: u8 = 0xA5;

/// Why the board started.
fn why() -> String {
    use esp_hal::rtc_cntl::SocResetReason::*;
    let kept = &raw mut PANIC;
    // SAFETY: nothing else uses it until there is a panic.
    let was = unsafe { core::mem::replace(&mut *kept, [0; 128]) };
    let text = was.get(2..2 + was[1] as usize).and_then(|t| core::str::from_utf8(t).ok());
    match (esp_hal::system::reset_reason(), text) {
        (Some(ChipPowerOn), _) => "power".into(),
        (_, Some(t)) if was[0] == PANICKED => format!("panic at {t}"),
        (Some(SysBrownOut | CorePwrGlitch), _) => DIPPED.into(),
        (Some(CoreSw | CpuSw), _) => "restarted itself".into(),
        (Some(r), _) => format!("{r:?}"),
        (None, _) => "unknown".into(),
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("{info}");
    if let Some(l) = info.location() {
        let kept = &raw mut PANIC;
        // SAFETY: the board restarts right after this.
        let kept = unsafe { &mut *kept };
        let file = l.file().as_bytes();
        let file = &file[file.len().saturating_sub(100)..];
        let mut line = [0; 11];
        let (mut n, mut at) = (l.line(), line.len());
        while n > 0 {
            at -= 1;
            line[at] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        at -= 1;
        line[at] = b':';
        kept[2..2 + file.len()].copy_from_slice(file);
        kept[2 + file.len()..][..line.len() - at].copy_from_slice(&line[at..]);
        kept[1] = (file.len() + line.len() - at) as u8;
        kept[0] = PANICKED;
    }
    esp_hal::delay::Delay::new().delay_millis(200);
    esp_hal::system::software_reset()
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let p = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::_80MHz));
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
    hub.reset = why();
    if on_trial && hub.on_trial() {
        // The bootloader goes back after any restart. From here on this firmware
        // decides instead, so that weak power can't undo an update.
        disk.confirm();
    } else if hub.on_trial() {
        on_trial = true;
        let fine = hub.may_go_on();
        for c in hub.changes() {
            disk.save(c)
        }
        if !fine {
            println!("The new firmware doesn't work, going back to the old one");
            disk.go_back();
            esp_hal::system::software_reset()
        }
    }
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
    board.hub.borrow_mut().stored = Some(Box::new(|key| board.disk.borrow_mut().fetch(key)));

    net::start(spawner, board, p.WIFI);
    let usb = UsbSerialJtag::new(p.USB_DEVICE, p.GPIO20, p.GPIO19, Default::default())
        .expect("usb")
        .into_async();
    spawner.spawn(console::run(board, usb).expect("task"));

    let mut oven = Uart::new(p.UART1, bridge::config(t962_link::BAUD))
        .expect("serial")
        .with_rx(p.GPIO1)
        .with_tx(p.GPIO2)
        .into_async();
    let mut pins = bridge::Pins::new(p.GPIO41, p.GPIO42);
    let mut warmth = TemperatureSensor::new(p.TSENS, Default::default()).ok();
    let mut felt = None;
    loop {
        dog.feed();
        if let Some(s) = &mut warmth
            && felt.is_none_or(|t| now().wrapping_sub(t) > 2000)
        {
            felt = Some(now());
            let t = s.get_temperature();
            let t = t.to_celsius().unwrap_or(t.to_uncalibrated_celsius());
            board.hub.borrow_mut().chip10 = Some((t * 10.0) as i16)
        }
        if let Ok(order) = board.bridge.try_receive() {
            bridge::run(board, &mut oven, &mut pins, &mut dog, order).await
        }
        if board.hub.borrow().needs_repair() {
            bridge::repair(board, &mut oven, &mut pins, &mut dog).await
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
                board.disk.borrow_mut().go_back();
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
