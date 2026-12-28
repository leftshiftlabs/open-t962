//! The oven's LPC2134: start-up, clock, pins, serial port, flash and display.

#![no_std]

use core::ptr::{addr_of_mut, read_volatile, write_volatile};

pub mod flash;
pub mod lcd;

pub const CLOCK: u32 = 55_296_000;

pub const FAN: u32 = 1 << 8;
/// Active low, like the fan.
pub const HEATER: u32 = 1 << 9;
const LIGHT: u32 = 1 << 11;
pub const BEEPER: u32 = 1 << 21;
const LED: u32 = 1 << 31;

pub const F1: u32 = 1 << 23;
pub const F2: u32 = 1 << 15;
pub const F3: u32 = 1 << 16;
pub const F4: u32 = 1 << 4;
pub const S: u32 = 1 << 20;

macro_rules! registers {
    ($($(#[$doc:meta])* $name:ident = $at:literal;)*) => { $($(#[$doc])* pub const $name: *mut u32 = $at as *mut u32;)* };
}

registers! {
    WDMOD = 0xE000_0000; WDTC = 0xE000_0004; WDFEED = 0xE000_0008;
    T0IR = 0xE000_4000; T0TCR = 0xE000_4004; T0TC = 0xE000_4008; T0PR = 0xE000_400C;
    T0MCR = 0xE000_4014; T0MR0 = 0xE000_4018;
    UDATA = 0xE000_C000; UIER = 0xE000_C004; UFCR = 0xE000_C008; ULCR = 0xE000_C00C; ULSR = 0xE000_C014;
    PIN0 = 0xE002_8000; SET0 = 0xE002_8004; DIR0 = 0xE002_8008; CLR0 = 0xE002_800C;
    PIN1 = 0xE002_8010; DIR1 = 0xE002_8018;
    PINSEL0 = 0xE002_C000; PINSEL1 = 0xE002_C004;
    ADCR = 0xE003_4000; ADGDR = 0xE003_4004;
    MAMCR = 0xE01F_C000; MAMTIM = 0xE01F_C004; MEMMAP = 0xE01F_C040;
    PLLCON = 0xE01F_C080; PLLCFG = 0xE01F_C084; PLLSTAT = 0xE01F_C088; PLLFEED = 0xE01F_C08C;
    VPBDIV = 0xE01F_C100; RSIR = 0xE01F_C180;
    VICSTATUS = 0xFFFF_F000; VICSELECT = 0xFFFF_F00C; VICENABLE = 0xFFFF_F010; VICCLEAR = 0xFFFF_F014;
    VICADDR = 0xFFFF_F030;
}

#[inline(always)]
pub fn get(r: *mut u32) -> u32 {
    unsafe { read_volatile(r) }
}

#[inline(always)]
pub fn put(r: *mut u32, v: u32) {
    unsafe { write_volatile(r, v) }
}

// The first instructions switch the heater and fan off. Until a pin is set as an
// output it floats, and the heater may be on.
core::arch::global_asm!(
    ".section .start, \"ax\", %progbits",
    ".arm",
    ".global _start",
    "_vectors:",
    "ldr pc, 1f",
    "ldr pc, 2f",
    "ldr pc, 2f",
    "ldr pc, 2f",
    "ldr pc, 2f",
    // The boot ROM wants the first eight words to add up to zero. The packer fills this in.
    ".word 0",
    "ldr pc, 3f",
    "ldr pc, 2f",
    "1: .word _start",
    "2: .word _crash",
    "3: .word _irq",
    "_start:",
    "ldr r0, =0xE0028000",
    "mov r1, #0x300",
    "str r1, [r0, #4]",
    "ldr r2, [r0, #8]",
    "orr r2, r2, r1",
    "str r2, [r0, #8]",
    "msr cpsr_c, #0xD2",
    "ldr sp, =_irq_stack",
    "msr cpsr_c, #0xDF",
    "ldr sp, =_stack",
    "ldr r0, =_data_from",
    "ldr r1, =_data",
    "ldr r2, =_data_end",
    "4: cmp r1, r2",
    "ldrlo r3, [r0], #4",
    "strlo r3, [r1], #4",
    "blo 4b",
    "ldr r1, =_bss",
    "ldr r2, =_bss_end",
    "mov r3, #0",
    "5: cmp r1, r2",
    "strlo r3, [r1], #4",
    "blo 5b",
    // Paints the unused stack, so its deepest point can be read back.
    "ldr r3, =0xA5A5A5A5",
    "6: cmp r1, sp",
    "strlo r3, [r1], #4",
    "blo 6b",
    "ldr r0, =main",
    "mov lr, pc",
    "bx r0",
    "_crash:",
    "ldr r0, =0xE0028000",
    "mov r1, #0x300",
    "str r1, [r0, #4]",
    "b _crash",
    "_irq:",
    "sub lr, lr, #4",
    "stmfd sp!, {{r0-r3, r12, lr}}",
    "ldr r0, =interrupt",
    "mov lr, pc",
    "bx r0",
    "ldmfd sp!, {{r0-r3, r12, pc}}^",
    ".global _mask",
    ".type _mask, %function",
    "_mask:",
    "mrs r1, cpsr",
    "bic r2, r1, #0x80",
    "orr r2, r2, r0",
    "msr cpsr_c, r2",
    "and r0, r1, #0x80",
    "bx lr",
    ".global _jump",
    ".type _jump, %function",
    "_jump:",
    "bx r0",
    ".ltorg",
    ".thumb",
    ".text",
);

unsafe extern "C" {
    fn _mask(bits: u32) -> u32;
    fn _jump(to: u32) -> !;
    static mut _bss_end: u32;
}

/// The compiler asks for this where a processor with several cores needs a barrier.
#[unsafe(no_mangle)]
pub extern "C" fn __sync_synchronize() {}

/// Runs `f` with interrupts off.
pub fn quiet<T>(f: impl FnOnce() -> T) -> T {
    let was = unsafe { _mask(0x80) };
    let r = f();
    unsafe { _mask(was) };
    r
}

pub fn interrupts_on() {
    unsafe { _mask(0) };
}

pub fn heat_off() {
    put(SET0, HEATER | FAN)
}

/// Switches everything off and waits for the watchdog to restart the chip.
pub fn crash() -> ! {
    quiet(|| {
        heat_off();
        put(CLR0, BEEPER);
        loop {
            heat_off()
        }
    })
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    crash()
}

// Words that outlive a restart, unless the power was off. The bootloader and the
// app both know these addresses.
registers! {
    /// Holds [`ASKED`] when the bootloader should wait for a program.
    STAY = 0x4000_0200;
    /// How often in a row the app has crashed, plus [`NO_CRASHES`].
    CRASHES = 0x4000_0204;
    STARTS = 0x4000_0208;
}
pub const ASKED: u32 = 0x5741_4954;
pub const NO_CRASHES: u32 = 0x4352_4100;

/// The bootloader has the first two sectors. Its last word is its number.
pub const BOOT: usize = 0x2000;
pub const APP_PAGE: u32 = 0x4000;
pub const APP: u32 = 0x4100;

/// A number that differs from start to start.
pub fn count_start() -> u16 {
    let n = get(STARTS).wrapping_add(1);
    put(STARTS, n);
    n as u16
}

/// Hands over to other code without a reset, so the heater pin never floats.
pub fn jump(vectors: u32) -> ! {
    quiet(|| {
        heat_off();
        put(VICCLEAR, !0);
        put(T0MCR, 0);
        put(UIER, 0);
        put(MEMMAP, 1);
    });
    // The reset vector loads its target from the word after the vectors.
    unsafe {
        let start = read_volatile((vectors + 32) as *const u32);
        quiet(|| _jump(start))
    }
}

/// Runs the chip at 55.296 MHz and sets up the pins, a millisecond clock, the
/// serial port and the watchdog.
pub fn init() {
    put(WDTC, CLOCK / 4 * 2);
    put(WDMOD, 3);
    feed();
    if get(PLLSTAT) & 0x37F != 0x324 {
        let pll = |con| {
            put(PLLCON, con);
            put(PLLFEED, 0xAA);
            put(PLLFEED, 0x55);
        };
        pll(0);
        put(PLLCFG, 0x24);
        pll(1);
        while get(PLLSTAT) & 1 << 10 == 0 {}
        pll(3);
    }
    put(VPBDIV, 1);
    put(MAMCR, 0);
    put(MAMTIM, 3);
    put(MAMCR, 2);

    put(PINSEL0, 0b0101);
    put(PINSEL1, 0x0500_0000);
    put(CLR0, BEEPER | LED);
    put(SET0, HEATER | FAN | LIGHT);
    put(DIR0, HEATER | FAN | LIGHT | BEEPER | LED | lcd::PINS);

    put(T0TCR, 2);
    put(T0PR, CLOCK / 1000 - 1);
    put(T0MCR, 0);
    put(T0TCR, 1);

    put(ULCR, 0x83);
    put(UDATA, CLOCK / 16 / t962_link::BAUD);
    put(UIER, 0);
    put(ULCR, 0x03);
    put(UFCR, 0x47);
}

/// Milliseconds since start.
pub fn now() -> u32 {
    get(T0TC)
}

pub fn feed() {
    quiet(|| {
        put(WDFEED, 0xAA);
        put(WDFEED, 0x55);
    })
}

pub fn send(bytes: &[u8]) {
    for &b in bytes {
        while get(ULSR) & 0x20 == 0 {}
        put(UDATA, b as u32);
    }
}

pub fn receive() -> Option<u8> {
    (get(ULSR) & 1 != 0).then(|| get(UDATA) as u8)
}

pub fn sent() {
    while get(ULSR) & 0x40 == 0 {}
}

/// Whether the stack has never reached the variables below it.
pub fn stack_whole() -> bool {
    get(addr_of_mut!(_bss_end)) == 0xA5A5_A5A5
}
