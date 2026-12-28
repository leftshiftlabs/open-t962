//! Runs every 10 ms from the timer interrupt, and for every serial byte: heater
//! and fan switching, keys, sensors and the beeper.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use t962_oven::*;

pub const MS: u32 = 10;
/// Half a second. The heater is on for part of each.
const WINDOW: u32 = 50;
/// The fan is on or off for a tenth of a second at a time. That is a whole
/// number of mains cycles, at 50 or 60 Hz, and long enough to turn it.
const FAN_TURN: u32 = 10;
/// The heater goes off when the main loop hasn't asked for heat for this long.
const PATIENCE: u32 = 60;
const KEYS: u32 = F1 | F2 | F3 | F4 | S;
const RING: usize = 440;

#[repr(C)]
struct Ring {
    from: AtomicU32,
    to: AtomicU32,
    bytes: [u8; RING],
}

#[unsafe(link_section = ".low")]
static mut IN: Ring = Ring { from: AtomicU32::new(0), to: AtomicU32::new(0), bytes: [0; RING] };

static HEAT: AtomicU32 = AtomicU32::new(0);
/// Ticks of this window that the heater is on for, and what rounding left over.
static HEAT_ON: AtomicU32 = AtomicU32::new(0);
static HEAT_OWED: AtomicU32 = AtomicU32::new(0);
static FAN_ON: AtomicU32 = AtomicU32::new(0);
static FAN_OWED: AtomicU32 = AtomicU32::new(0);
static LEFT: AtomicU32 = AtomicU32::new(0);
static PHASE: AtomicU32 = AtomicU32::new(0);
static LAST: AtomicU32 = AtomicU32::new(0);
static HELD: AtomicU32 = AtomicU32::new(0);
static PRESSED: AtomicU32 = AtomicU32::new(0);
static SUMS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static COUNT: AtomicU32 = AtomicU32::new(0);
static BEEP: AtomicU32 = AtomicU32::new(0);

pub fn start() {
    let ring = &raw mut IN;
    unsafe {
        (*ring).from.store(0, Relaxed);
        (*ring).to.store(0, Relaxed);
    }
    put(T0MR0, now() + MS);
    put(T0MCR, 1);
    put(UIER, 1);
    put(VICSELECT, 0);
    put(VICENABLE, 1 << 4 | 1 << 6);
    interrupts_on();
}

/// Percent on. Has to be repeated to stay on.
pub fn drive(heat: u8, fan: u8) {
    quiet(|| {
        HEAT.store(heat as u32, Relaxed);
        FAN_ON.store(fan as u32, Relaxed);
        LEFT.store(PATIENCE, Relaxed);
    })
}

/// Average sensor readings since the last call, in tenths of a step.
pub fn sensors() -> Option<[u32; 2]> {
    quiet(|| {
        let n = COUNT.load(Relaxed);
        COUNT.store(0, Relaxed);
        let sums = [&SUMS[0], &SUMS[1]].map(|s| {
            let v = s.load(Relaxed);
            s.store(0, Relaxed);
            v
        });
        (n > 0).then(|| sums.map(|s| s * 10 / n))
    })
}

/// Keys pressed since the last call, and keys held down now.
pub fn keys() -> (u32, u32) {
    quiet(|| {
        let p = PRESSED.load(Relaxed);
        PRESSED.store(0, Relaxed);
        (p, HELD.load(Relaxed))
    })
}

/// Beeps once for each group of set bits, 100 ms a bit, lowest first.
pub fn beep(pattern: u32) {
    quiet(|| BEEP.store(pattern, Relaxed))
}

pub fn read() -> Option<u8> {
    let ring = &raw mut IN;
    unsafe {
        let from = (*ring).from.load(Relaxed);
        if from == (*ring).to.load(Relaxed) {
            return None;
        }
        let b = (&raw const (*ring).bytes[from as usize]).read_volatile();
        (*ring).from.store((from + 1) % RING as u32, Relaxed);
        Some(b)
    }
}

#[unsafe(no_mangle)]
extern "C" fn interrupt() {
    let ring = &raw mut IN;
    while let Some(b) = receive() {
        unsafe {
            let to = (*ring).to.load(Relaxed);
            let next = (to + 1) % RING as u32;
            // A full ring drops the byte, and the link sends the message again.
            if next != (*ring).from.load(Relaxed) {
                (&raw mut (*ring).bytes[to as usize]).write_volatile(b);
                (*ring).to.store(next, Relaxed);
            }
        }
    }
    if get(T0IR) & 1 != 0 {
        put(T0MR0, now() + MS);
        put(T0IR, 1);
        tick()
    }
    put(VICADDR, 0);
}

fn tick() {
    let phase = (PHASE.load(Relaxed) + 1) % WINDOW;
    PHASE.store(phase, Relaxed);
    let left = LEFT.load(Relaxed);
    LEFT.store(left.saturating_sub(1), Relaxed);
    let heat = HEAT.load(Relaxed);
    if phase == 0 {
        let owed = HEAT_OWED.load(Relaxed) + heat * WINDOW;
        HEAT_ON.store(owed / 100, Relaxed);
        HEAT_OWED.store(owed % 100, Relaxed);
    }
    let on = left > 0 && heat > 0 && phase < HEAT_ON.load(Relaxed);
    put(if on { CLR0 } else { SET0 }, HEATER);
    if left == 0 {
        put(SET0, FAN)
    } else if phase % FAN_TURN == 0 {
        // Spreads the turns out evenly.
        let owed = FAN_OWED.load(Relaxed) + FAN_ON.load(Relaxed);
        put(if owed >= 100 { CLR0 } else { SET0 }, FAN);
        FAN_OWED.store(if owed >= 100 { owed - 100 } else { owed }, Relaxed);
    }

    let down = !get(PIN0) & KEYS;
    let steady = down & LAST.load(Relaxed);
    LAST.store(down, Relaxed);
    let held = HELD.load(Relaxed);
    // A key counts as let go only after two readings, like a press.
    let now_held = steady | held & down;
    PRESSED.store(PRESSED.load(Relaxed) | now_held & !held, Relaxed);
    HELD.store(now_held, Relaxed);

    for (i, sum) in SUMS.iter().enumerate() {
        put(ADCR, 1 << 24 | 1 << 21 | 55 << 8 | 2 << i);
        let mut v = 0;
        for _ in 0..200 {
            v = get(ADGDR);
            if v >> 31 != 0 {
                break;
            }
        }
        sum.store(sum.load(Relaxed) + (v >> 6 & 0x3FF), Relaxed);
    }
    COUNT.store(COUNT.load(Relaxed) + 1, Relaxed);

    if phase % 10 == 0 {
        let b = BEEP.load(Relaxed);
        put(if b & 1 != 0 { SET0 } else { CLR0 }, BEEPER);
        BEEP.store(b >> 1, Relaxed);
    }
}
