//! Bench tool for finding out what is on the oven's controller.
//!
//! It only listens until a key is pressed, and it has no command that erases or
//! writes the oven's flash. In ISP mode the oven's heater and fan lines float, so
//! everything that touches RESET or ISP needs `u` first.

#![no_std]
#![no_main]

use core::fmt::{self, Write as _};

use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Instant, Timer, with_deadline, with_timeout};
use embedded_io_async::Write as _;
use esp_hal::{
    Async,
    gpio::{AnyPin, DriveMode, Input, InputConfig, Level, Output, OutputConfig, Pull},
    peripherals::{GPIO1, GPIO2},
    timer::timg::TimerGroup,
    uart::{Config, Uart},
    usb::usb_serial_jtag::{UsbSerialJtag, UsbSerialJtagRx, UsbSerialJtagTx},
};
use t962_core::{
    buf::Buf,
    isp,
    session::{BAUDS, Error, Link, Result, Session},
};

esp_bootloader_esp_idf::esp_app_desc!();

const LISTEN_BAUDS: [u32; 5] = [115_200, 57_600, 38_400, 9_600, 2_000_000];
const BLOCK: usize = isp::MAX_LINE_BYTES * isp::LINES_PER_CHECKSUM;

const VISIT_BLOCKS: u32 = 18;
const VISIT_LIMIT: Duration = Duration::from_secs(12);
const COOLDOWN: Duration = Duration::from_secs(8);

const HELP: &str = "\
\r\nopen-t962 probe. Listening. Nothing here erases or writes the oven's flash.\r\n\
 b  next listening baud rate\r\n\
 u  confirm the 2-pin HEATER connector is unplugged (unlocks r, i, d, w, s, x, t, v)\r\n\
 r  restart the oven controller and show what it prints\r\n\
 i  identify the controller and test read protection\r\n\
 d  dump the oven flash (use tools/probe.py)\r\n\
 w  check the wiring, then restart the ESP\r\n\
 s  scan for the oven's TX wire, holds ISP mode for 1.5 s, then restart the ESP\r\n\
 x  test each oven wire on its own, then restart the ESP\r\n\
 v  show each step of reading the first 64 bytes\r\n\
 t  look for any reply with TX and RX both ways round, then restart the ESP\r\n\
 h  help\r\n";

// Reset releases both lines because the pins go high-impedance.
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    esp_hal::system::software_reset()
}

struct Usb<'d>(UsbSerialJtagTx<'d, Async>);

impl Usb<'_> {
    // The time limit matters: if the host goes away mid-dump, the session has to
    // end so the oven leaves ISP mode.
    async fn bytes(&mut self, data: &[u8]) -> Result<()> {
        let write = async {
            self.0.write_all(data).await.map_err(|_| Error::Link)?;
            self.0.flush_async().await.map_err(|_| Error::Link)
        };
        with_timeout(Duration::from_secs(1), write)
            .await
            .map_err(|_| Error::Link)?
    }

    async fn line(&mut self, args: fmt::Arguments<'_>) -> Result<()> {
        let mut buf = Buf::<200>::new();
        let _ = buf.write_fmt(args);
        let _ = buf.write_str("\r\n");
        self.bytes(buf.as_slice()).await
    }

    async fn oven_output(&mut self, data: &[u8]) -> Result<()> {
        for &b in data {
            if matches!(b, b'\r' | b'\n' | b'\t' | 32..=126) {
                self.bytes(&[b]).await?;
            } else {
                let mut buf = Buf::<8>::new();
                let _ = write!(buf, "\\x{b:02x}");
                self.bytes(buf.as_slice()).await?;
            }
        }
        Ok(())
    }
}

struct Oven<'d> {
    uart: Uart<'d, Async>,
    isp: Output<'d>,
    reset: Output<'d>,
}

impl Oven<'_> {
    async fn restart(&mut self, into_isp: bool) {
        if into_isp {
            self.isp.set_low();
        } else {
            self.isp.set_high();
        }
        Timer::after_millis(10).await;
        self.reset.set_low();
        Timer::after_millis(50).await;
        self.reset.set_high();
        if into_isp {
            Timer::after_millis(500).await;
            self.isp.set_high();
        }
    }
}

impl Link for Oven<'_> {
    fn set_baud(&mut self, baud: u32) -> Result<()> {
        self.uart
            .apply_config(&Config::default().with_baudrate(baud))
            .map_err(|_| Error::Link)
    }

    async fn restart_into_isp(&mut self) {
        self.restart(true).await;
    }

    async fn send(&mut self, data: &[u8]) -> Result<()> {
        self.uart.write_all(data).await.map_err(|_| Error::Link)?;
        self.uart.flush_async().await.map_err(|_| Error::Link)
    }

    async fn byte(&mut self) -> Option<u8> {
        self.byte_within(Duration::from_secs(1)).await
    }

    async fn drain(&mut self) {
        while self.byte_within(Duration::from_millis(20)).await.is_some() {}
    }

    async fn pause(&mut self) {
        Timer::after_millis(20).await;
    }
}

impl Oven<'_> {
    async fn byte_within(&mut self, limit: Duration) -> Option<u8> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            let mut b = [0];
            // An error is line noise from the reset. A damaged reply fails its checksum.
            match with_deadline(deadline, self.uart.read_async(&mut b)).await {
                Ok(Ok(1)) => return Some(b[0]),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    }
}

/// What drives a pin from outside: something high, something low, or nothing.
macro_rules! driven {
    ($pin:ident) => {{
        let read = async |pull| {
            // SAFETY: the ESP restarts right after the wiring check, so the UART
            // never uses the pin again.
            let pin = Input::new(
                unsafe { $pin::steal() },
                InputConfig::default().with_pull(pull),
            );
            Timer::after_micros(200).await;
            pin.is_high()
        };
        match (read(Pull::Down).await, read(Pull::Up).await) {
            (true, true) => "driven high",
            (false, false) => "driven low",
            (false, true) => "floating",
            (true, false) => "changing",
        }
    }};
}

async fn check_wiring(oven: &mut Oven<'_>, usb: &mut Usb<'_>) -> Result<()> {
    for baud in BAUDS {
        oven.set_baud(baud)?;
        oven.restart(true).await;
        oven.drain().await;
        oven.send(b"?").await?;
        let mut text = Buf::<150>::new();
        while let Some(b) = oven.byte_within(Duration::from_millis(300)).await {
            if write!(text, "{b:02x} ").is_err() {
                break;
            }
        }
        let text = core::str::from_utf8(text.as_slice()).unwrap_or_default();
        usb.line(format_args!("ISP at {baud}, reply to ?: [{text}]"))
            .await?;
    }

    oven.restart(false).await;
    Timer::after_millis(1500).await;
    let running = (driven!(GPIO1), driven!(GPIO2));
    oven.reset.set_low();
    Timer::after_millis(50).await;
    let in_reset = (driven!(GPIO1), driven!(GPIO2));
    oven.reset.set_high();
    oven.restart(true).await;
    let in_isp = (driven!(GPIO1), driven!(GPIO2));
    oven.restart(false).await;
    for (state, (rx, tx)) in [
        ("running", running),
        ("in reset", in_reset),
        ("in ISP", in_isp),
    ] {
        usb.line(format_args!("{state:8}: GPIO1 {rx}, GPIO2 {tx}"))
            .await?;
    }
    usb.line(format_args!("Wiring check done, restarting the ESP"))
        .await
}

/// Every pin except flash, USB and our own outputs. GPIO0, 3, 45 and 46 are straps
/// with resistors on some boards, so compare them between states.
const FREE_PINS: [u8; 32] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 21, 35, 36, 37, 38, 39, 40,
    43, 44, 45, 46, 47, 48,
];

/// Bit masks of the free pins that something outside drives high and low.
async fn scan_pins() -> (u64, u64) {
    let (mut high, mut low) = (0, 0);
    for n in FREE_PINS {
        let mut seen = [false; 2];
        for (level, pull) in seen.iter_mut().zip([Pull::Down, Pull::Up]) {
            // SAFETY: only reads the pin, and the ESP restarts after the scan.
            let pin = Input::new(
                unsafe { AnyPin::steal(n) },
                InputConfig::default().with_pull(pull),
            );
            Timer::after_micros(200).await;
            *level = pin.is_high();
        }
        match seen {
            [true, true] => high |= 1 << n,
            [false, false] => low |= 1 << n,
            _ => {}
        }
    }
    (high, low)
}

async fn scan(oven: &mut Oven<'_>, usb: &mut Usb<'_>) -> Result<()> {
    let normal = scan_pins().await;
    oven.reset.set_low();
    Timer::after_millis(30).await;
    let in_reset = scan_pins().await;
    oven.reset.set_high();
    usb.line(format_args!("Entering ISP mode for 1.5 s"))
        .await?;
    oven.restart(true).await;
    let isp = scan_pins().await;
    Timer::after_secs(1).await;
    let late = scan_pins().await;
    oven.restart(false).await;
    for (state, (high, low)) in [
        ("normal", normal),
        ("in reset", in_reset),
        ("ISP", isp),
        ("ISP +1s", late),
    ] {
        let mut text = Buf::<150>::new();
        for n in FREE_PINS {
            if high >> n & 1 == 1 {
                let _ = write!(text, " GPIO{n}=high");
            } else if low >> n & 1 == 1 {
                let _ = write!(text, " GPIO{n}=low");
            }
        }
        let text = core::str::from_utf8(text.as_slice()).unwrap_or_default();
        usb.line(format_args!("{state:8} driven pins:{text}"))
            .await?;
    }
    usb.line(format_args!("Scan done, restarting the ESP"))
        .await
}

const GPIO_ENABLE_CLEAR: *mut u32 = 0x6000_4028 as *mut u32;
const GPIO_OUT_CLEAR: *mut u32 = 0x6000_400c as *mut u32;
const GPIO_ENABLE_SET: *mut u32 = 0x6000_4024 as *mut u32;
const GPIO_IN: *const u32 = 0x6000_403c as *const u32;
const GPIO_IN1: *const u32 = 0x6000_4040 as *const u32;
const MUX_PULL_DOWN: u32 = 1 << 7;
const MUX_PULL_UP: u32 = 1 << 8;
const MUX_INPUT: u32 = 1 << 9;

fn io_mux(n: u8) -> *mut u32 {
    (0x6000_9004 + 4 * usize::from(n)) as *mut u32
}

/// CPU cycles, times 64, for a pin below 32 to fall after a weak pull-down replaces a
/// weak pull-up. More wire means more capacitance and a higher count.
fn discharge_cycles(n: u8) -> u32 {
    let mut total = 0;
    // SAFETY: weak pulls on one pin, and the ESP restarts after the test.
    unsafe {
        GPIO_ENABLE_CLEAR.write_volatile(1 << n);
        let base = io_mux(n).read_volatile() & !(MUX_PULL_DOWN | MUX_PULL_UP) | MUX_INPUT;
        for _ in 0..64 {
            io_mux(n).write_volatile(base | MUX_PULL_UP);
            esp_hal::delay::Delay::new().delay_micros(100);
            total += critical_section::with(|_| {
                io_mux(n).write_volatile(base | MUX_PULL_DOWN);
                let start = esp_hal::xtensa_lx::timer::get_cycle_count();
                loop {
                    let level = GPIO_IN.read_volatile() >> n & 1;
                    let cycles = esp_hal::xtensa_lx::timer::get_cycle_count().wrapping_sub(start);
                    if level == 0 || cycles > 20_000 {
                        break cycles;
                    }
                }
            });
        }
    }
    total
}

/// Percentage of samples in which GPIO2 is low while the UART sends NUL bytes.
/// A NUL frame is 9 low bits out of 10.
async fn own_tx_low_percent(oven: &mut Oven<'_>) -> Result<u32> {
    // SAFETY: enables the input buffer next to the UART output.
    unsafe {
        let mux = io_mux(2);
        mux.write_volatile(mux.read_volatile() | MUX_INPUT);
    }
    oven.uart
        .write_all(&[0; 60])
        .await
        .map_err(|_| Error::Link)?;
    let mut low = 0;
    for _ in 0..1000 {
        esp_hal::delay::Delay::new().delay_micros(20);
        low += u32::from(unsafe { GPIO_IN.read_volatile() } >> 2 & 1 == 0);
    }
    Ok(low / 10)
}

/// State of each oven line: held high or low by the oven, or nothing attached.
fn line_states() -> [&'static str; 4] {
    [42, 41, 1, 2].map(|n| {
        let mut seen = [0; 2];
        for (level, pull) in seen.iter_mut().zip([MUX_PULL_DOWN, MUX_PULL_UP]) {
            // SAFETY: weak pulls and a read, and the ESP restarts after the test.
            unsafe {
                let base = io_mux(n).read_volatile() & !(MUX_PULL_DOWN | MUX_PULL_UP);
                io_mux(n).write_volatile(base | pull | MUX_INPUT);
                esp_hal::delay::Delay::new().delay_micros(100);
                *level = level_of(n);
            }
        }
        match seen {
            [1, 1] => "high",
            [0, 0] => "low",
            [0, 1] => "open",
            _ => "?",
        }
    })
}

fn level_of(n: u8) -> u32 {
    // SAFETY: reads an input register.
    unsafe {
        if n < 32 {
            GPIO_IN.read_volatile() >> n & 1
        } else {
            GPIO_IN1.read_volatile() >> (n - 32) & 1
        }
    }
}

/// Time for a line to go high after we let go of it.
fn rise_micros(n: u8) -> u64 {
    let start = Instant::now();
    while level_of(n) == 0 && start.elapsed() < Duration::from_millis(500) {}
    start.elapsed().as_micros()
}

async fn test_wires(oven: &mut Oven<'_>, usb: &mut Usb<'_>) -> Result<()> {
    let low = own_tx_low_percent(oven).await?;
    usb.line(format_args!(
        "GPIO2 low {low}% while sending (expect about 90)"
    ))
    .await?;
    Timer::after_millis(100).await;
    // SAFETY: takes the UART off GPIO2 so the pin can be measured. 256 means plain
    // GPIO, bit 10 hands output enable to the GPIO register.
    unsafe {
        (0x6000_455c as *mut u32).write_volatile(256 | 1 << 10);
        GPIO_ENABLE_CLEAR.write_volatile(1 << 2);
    }

    usb.line(format_args!("                 ISP42 RESET41 TX1 RX2"))
        .await?;
    let idle = line_states();
    oven.isp.set_low();
    Timer::after_millis(1).await;
    let isp_low = line_states();
    oven.isp.set_high();
    let isp_rise = rise_micros(42);
    oven.reset.set_low();
    Timer::after_millis(20).await;
    let reset_low = line_states();
    oven.reset.set_high();
    let reset_rise = rise_micros(41);
    let mut after = [[""; 4]; 4];
    for row in &mut after {
        *row = line_states();
        Timer::after_millis(300).await;
    }
    let names = ["all released", "ISP pulled low", "RESET pulled low"];
    for (name, row) in names.into_iter().zip([idle, isp_low, reset_low]) {
        usb.line(format_args!("{name:16} {row:?}")).await?;
    }
    for (i, row) in after.into_iter().enumerate() {
        usb.line(format_args!("{:3} ms after      {row:?}", i * 300))
            .await?;
    }
    usb.line(format_args!(
        "rise time: ISP {isp_rise} us, RESET {reset_rise} us"
    ))
    .await?;
    for n in [2, 4, 5, 6] {
        usb.line(format_args!("GPIO{n} discharge {}", discharge_cycles(n)))
            .await?;
    }
    usb.line(format_args!("Test done, restarting the ESP"))
        .await
}

/// Sends one byte by hand. Only ever pulls the line low, with a weak pull-up for the
/// high level, so it cannot fight an oven output that turns out to be on this pin.
fn send_by_hand(pin: u8, byte: u8, baud: u32) {
    let delay = esp_hal::delay::Delay::new();
    let frame = u32::from(byte) << 1 | 1 << 9;
    critical_section::with(|_| {
        for bit in 0..10 {
            let reg = if frame >> bit & 1 == 1 {
                GPIO_ENABLE_CLEAR
            } else {
                GPIO_ENABLE_SET
            };
            // SAFETY: the output latch is 0, so enabling pulls low and disabling lets go.
            unsafe { reg.write_volatile(1 << pin) };
            delay.delay_micros(1_000_000 / baud);
        }
    });
}

/// Level changes on a pin over a period, whatever the baud rate.
fn count_edges(pin: u8, period: Duration) -> u32 {
    let start = Instant::now();
    let (mut last, mut edges) = (level_of(pin), 0);
    while start.elapsed() < period {
        let now = level_of(pin);
        edges += u32::from(now != last);
        last = now;
    }
    edges
}

async fn try_both_ways(oven: &mut Oven<'_>, usb: &mut Usb<'_>) -> Result<()> {
    for pin in [1, 2] {
        // SAFETY: detaches the UART and leaves plain open-drain style pins.
        unsafe {
            GPIO_ENABLE_CLEAR.write_volatile(1 << pin);
            GPIO_OUT_CLEAR.write_volatile(1 << pin);
            ((0x6000_4554 + 4 * usize::from(pin)) as *mut u32).write_volatile(256 | 1 << 10);
            let base = io_mux(pin).read_volatile() & !MUX_PULL_DOWN;
            io_mux(pin).write_volatile(base | MUX_PULL_UP | MUX_INPUT);
        }
    }
    oven.restart(false).await;
    let boot = [1, 2].map(|pin| count_edges(pin, Duration::from_millis(400)));
    usb.line(format_args!(
        "normal boot: edges on GPIO1 {}, GPIO2 {}",
        boot[0], boot[1]
    ))
    .await?;

    for (tx, rx) in [(2, 1), (1, 2)] {
        for baud in [9_600, 19_200] {
            oven.restart(true).await;
            let mut edges = [0; 4];
            for e in &mut edges {
                send_by_hand(tx, b'?', baud);
                *e = count_edges(rx, Duration::from_millis(40));
            }
            usb.line(format_args!(
                "send on GPIO{tx} at {baud}: edges on GPIO{rx} {edges:?}"
            ))
            .await?;
        }
    }
    oven.restart(false).await;
    usb.line(format_args!("Test done, restarting the ESP"))
        .await
}

async fn identify<L: Link>(isp: &mut Session<'_, L>, usb: &mut Usb<'_>) -> Result<isp::Part> {
    let baud = isp.connect().await?;
    usb.line(format_args!("ISP mode at {baud} baud")).await?;
    let part = isp.part().await?;
    usb.line(format_args!(
        "Part {} ({:#010x}), {} KB flash",
        part.name, part.id, part.flash_kb
    ))
    .await?;
    let (major, minor) = isp.boot_version().await?;
    usb.line(format_args!("Boot ROM {major}.{minor}")).await?;
    let readable = isp
        .read_flash_retrying(isp::REMAPPED_LEN as u32, &mut [0; 4])
        .await;
    match readable {
        Ok(()) => {
            usb.line(format_args!("Flash is readable. A backup is possible."))
                .await?
        }
        Err(Error::Refused(isp::CODE_READ_PROTECTED)) => {
            usb.line(format_args!(
                "Flash is READ PROTECTED. No backup is possible."
            ))
            .await?;
        }
        Err(_) => {}
    }
    readable.map(|()| part)
}

/// Reads the flash in short visits to ISP mode, because the heater line floats there.
/// Between visits the oven runs its own firmware with the heater under control.
async fn dump(oven: &mut Oven<'_>, usb: &mut Usb<'_>) -> Result<()> {
    let part = visit(oven, async |isp| {
        isp.connect().await?;
        isp.part().await
    })
    .await?;
    let size = part.flash_kb * 1024;
    usb.line(format_args!("DUMP {size}")).await?;

    Timer::after(COOLDOWN).await;
    let vectors = visit(oven, async |isp| {
        isp.connect().await?;
        isp.read_vectors().await
    })
    .await?;
    hex_rows(usb, 'V', 0, &vectors).await?;

    let mut start = 0;
    while start < size {
        Timer::after(COOLDOWN).await;
        let end = size.min(start + VISIT_BLOCKS * BLOCK as u32);
        visit(oven, async |isp| {
            isp.connect().await?;
            let mut block = [0; BLOCK];
            let mut addr = start;
            while addr < end {
                let n = BLOCK.min((end - addr) as usize);
                isp.read_flash_retrying(addr, &mut block[..n]).await?;
                hex_rows(usb, 'D', addr, &block[..n]).await?;
                addr += n as u32;
            }
            Ok(())
        })
        .await?;
        start = end;
        usb.line(format_args!("read {} of {} KB", start / 1024, size / 1024))
            .await?;
    }

    usb.line(format_args!("END")).await
}

async fn trace_vectors<L: Link>(isp: &mut Session<'_, L>, usb: &mut Usb<'_>) -> Result<()> {
    isp.connect().await?;
    let mut code = [0; isp::READ_VECTORS_STUB.len() * 4];
    for (dst, word) in code.chunks_mut(4).zip(isp::READ_VECTORS_STUB) {
        dst.copy_from_slice(&word.to_le_bytes());
    }
    let mut lines = [[0; isp::MAX_LINE_CHARS + 2]; 2];
    let mut lens = [0; 2];
    for (i, chunk) in code.chunks(isp::MAX_LINE_BYTES).enumerate() {
        let mut enc = [0; isp::MAX_LINE_CHARS];
        let n = isp::encode_line(chunk, &mut enc);
        lines[i][..n].copy_from_slice(&enc[..n]);
        lines[i][n..n + 2].copy_from_slice(b"\r\n");
        lens[i] = n + 2;
    }
    let mut sum = Buf::<16>::new();
    let _ = write!(sum, "{}\r\n", isp::checksum(&code));
    let mut write_cmd = Buf::<32>::new();
    let _ = write!(write_cmd, "W {} {}\r\n", isp::RAM_BASE, code.len());
    let steps: [(&str, &[u8]); 6] = [
        ("U", b"U 23130\r\n"),
        ("W", write_cmd.as_slice()),
        ("line 1", &lines[0][..lens[0]]),
        ("line 2", &lines[1][..lens[1]]),
        ("checksum", sum.as_slice()),
        ("G", b"G 1073742336 A\r\n"),
    ];
    for (name, data) in steps {
        isp.raw_send(data).await?;
        let mut reply = [0; 80];
        let mut n = 0;
        while n < reply.len() {
            let Some(b) = isp.raw_byte().await else { break };
            reply[n] = b;
            n += 1;
        }
        usb.line(format_args!("{name}: {n} bytes back")).await?;
        hex_rows(usb, 'B', 0, &reply[..n]).await?;
    }
    Ok(())
}

/// Runs one ISP session with a time limit and always restarts the oven afterwards.
async fn visit<T>(
    oven: &mut Oven<'_>,
    work: impl AsyncFnOnce(&mut Session<'_, Oven<'_>>) -> Result<T>,
) -> Result<T> {
    let result = {
        let mut isp = Session::new(oven);
        with_timeout(VISIT_LIMIT, work(&mut isp))
            .await
            .unwrap_or(Err(Error::NoReply))
    };
    oven.restart(false).await;
    result
}

async fn hex_rows(usb: &mut Usb<'_>, tag: char, addr: u32, data: &[u8]) -> Result<()> {
    for (i, row) in data.chunks(32).enumerate() {
        let mut text = Buf::<64>::new();
        for b in row {
            let _ = write!(text, "{b:02x}");
        }
        let text = core::str::from_utf8(text.as_slice()).unwrap_or_default();
        usb.line(format_args!("{tag} {:08x} {text}", addr + i as u32 * 32))
            .await?;
    }
    Ok(())
}

#[esp_rtos::main]
async fn main(_spawner: Spawner) -> ! {
    let p = esp_hal::init(esp_hal::Config::default());

    // Wired straight to the oven, so low asserts a line and high lets go of it. Never
    // push-pull: the oven pulls ISP up to 5 V.
    let released = OutputConfig::default().with_drive_mode(DriveMode::OpenDrain);
    let mut oven = Oven {
        isp: Output::new(p.GPIO42, Level::High, released),
        reset: Output::new(p.GPIO41, Level::High, released),
        uart: Uart::new(p.UART1, Config::default().with_baudrate(LISTEN_BAUDS[0]))
            .unwrap()
            .with_rx(p.GPIO1)
            .with_tx(p.GPIO2)
            .into_async(),
    };

    esp_rtos::start(TimerGroup::new(p.TIMG0).timer0);

    let (mut keys, tx): (UsbSerialJtagRx<'_, Async>, _) =
        UsbSerialJtag::new(p.USB_DEVICE, p.GPIO20, p.GPIO19, Default::default())
            .unwrap()
            .into_async()
            .split();
    let mut usb = Usb(tx);
    let mut baud = 0;
    let mut unlocked = false;
    let _ = usb.bytes(HELP.as_bytes()).await;

    loop {
        let mut key = [0];
        let mut data = [0; 64];
        match select(keys.read_async(&mut key), oven.uart.read_async(&mut data)).await {
            Either::First(Ok(1)) => {}
            Either::Second(Ok(n)) => {
                let _ = usb.oven_output(&data[..n]).await;
                continue;
            }
            _ => continue,
        }

        let result = match key[0] {
            b'b' => {
                baud = (baud + 1) % LISTEN_BAUDS.len();
                match oven.set_baud(LISTEN_BAUDS[baud]) {
                    Ok(()) => {
                        usb.line(format_args!("\r\nListening at {}", LISTEN_BAUDS[baud]))
                            .await
                    }
                    Err(e) => Err(e),
                }
            }
            b'u' => {
                unlocked = true;
                usb.line(format_args!("\r\nUnlocked until the next ESP reset"))
                    .await
            }
            b'r' | b'i' | b'd' | b'w' | b's' | b'x' | b't' | b'v' if !unlocked => {
                usb.line(format_args!(
                    "\r\nLocked. Unplug the 2-pin HEATER connector, then press u."
                ))
                .await
            }
            b'r' => {
                let said = usb
                    .line(format_args!("\r\nRestarting the oven controller"))
                    .await;
                oven.restart(false).await;
                said
            }
            b'w' | b's' | b'x' | b't' => {
                let result = if key[0] == b'w' {
                    check_wiring(&mut oven, &mut usb).await
                } else if key[0] == b's' {
                    scan(&mut oven, &mut usb).await
                } else if key[0] == b'x' {
                    test_wires(&mut oven, &mut usb).await
                } else {
                    try_both_ways(&mut oven, &mut usb).await
                };
                oven.restart(false).await;
                if let Err(e) = result {
                    let _ = usb.line(format_args!("FAILED {e:?}")).await;
                }
                Timer::after_millis(100).await;
                esp_hal::system::software_reset()
            }
            b'i' | b'd' | b'v' => {
                let result = if key[0] == b'i' {
                    visit(&mut oven, async |isp| {
                        identify(isp, &mut usb).await.map(|_| ())
                    })
                    .await
                } else if key[0] == b'v' {
                    visit(&mut oven, async |isp| trace_vectors(isp, &mut usb).await).await
                } else {
                    dump(&mut oven, &mut usb).await
                };
                let baud_result = oven.set_baud(LISTEN_BAUDS[baud]);
                let _ = usb
                    .line(format_args!("Left ISP mode, oven controller restarted"))
                    .await;
                result.and(baud_result)
            }
            b'h' | b'?' => usb.bytes(HELP.as_bytes()).await,
            _ => Ok(()),
        };
        if let Err(e) = result {
            let _ = usb.line(format_args!("FAILED {e:?}")).await;
        }
    }
}
