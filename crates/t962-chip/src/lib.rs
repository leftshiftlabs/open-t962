//! An LPC2134 with an oven around it, close enough to run the real firmware.
//!
//! Where the chip's behaviour isn't known it takes the worse case: a heater pin
//! that isn't an output counts as heater on, and RAM starts as noise.

mod isp;

use armv4t_emu::{Cpu, Exception, Memory, Mode, reg};
use std::collections::VecDeque;
use t962_heat::{Drive, Model};

const CYCLES_PER_MS: u32 = 55_296;
const RAM: u32 = 0x4000_0000;
const ROM: u32 = 0x7FFF_FFF0;
pub const FLASH: usize = 128 * 1024;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    F1 = 23,
    F2 = 15,
    F3 = 16,
    F4 = 4,
    S = 20,
}

pub struct Bus {
    pub flash: Vec<u8>,
    pub ram: Vec<u8>,
    pub now: u32,
    pub down: Vec<Key>,
    pub oven: Model,
    /// Sensors read this instead of the oven's temperature.
    pub sensors: [Option<u32>; 2],
    pub display: [[u8; 512]; 2],
    pub tx: Vec<u8>,
    rx: VecDeque<u8>,
    pub faults: Vec<String>,
    pub heater_ms: u32,
    /// How long the fan was on, each time.
    pub fan_turns: Vec<u32>,
    fan_was: bool,
    pub floating_ms: u32,
    pub beeper_ms: u32,
    pub watchdog_resets: u32,
    pub erases: u32,
    /// The power fails after this many more page writes.
    pub cut_after: Option<u32>,
    /// Until then the supply is too weak to read the program right.
    pub weak_until: u32,
    pub off: bool,
    cycles: u32,
    fetched: u32,
    out: [u32; 2],
    dir: [u32; 2],
    page: [usize; 2],
    col: [usize; 2],
    memmap: u32,
    enabled: u32,
    uier: u32,
    ulcr: u32,
    pll: u32,
    rsir: u32,
    timer_from: u32,
    mr0: u32,
    mcr: u32,
    t0ir: u32,
    dog_on: bool,
    dog_ms: u32,
    fed: u32,
    channel: usize,
    prepared: Option<(u32, u32)>,
    seed: u32,
    /// The pin that keeps the chip in its boot ROM is held low.
    pub isp: bool,
    /// Speed of the serial port. 0 while the boot ROM waits to measure it.
    pub baud: u32,
    /// The boot ROM is running instead of a program in flash.
    pub isp_mode: Option<isp::Isp>,
}

pub struct Chip {
    pub cpu: Cpu,
    pub bus: Bus,
}

impl Bus {
    fn noise(&mut self) -> u8 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed as u8
    }

    fn restart(&mut self) {
        self.out = [0; 2];
        self.dir = [0; 2];
        self.memmap = 1;
        self.enabled = 0;
        self.uier = 0;
        self.ulcr = 0;
        self.pll = 0;
        self.rx.clear();
        self.timer_from = self.now;
        self.mr0 = 0;
        self.mcr = 0;
        self.t0ir = 0;
        self.dog_on = false;
        self.fed = self.now;
        self.prepared = None;
        self.baud = 0;
        self.isp_mode = (self.isp || !self.startable()).then(isp::Isp::default);
    }

    /// The boot ROM starts a program only if its first eight words add up to zero.
    fn startable(&self) -> bool {
        let words = self.flash[..32].as_chunks::<4>().0.iter();
        words.fold(0u32, |sum, w| sum.wrapping_add(u32::from_le_bytes(*w))) == 0
    }

    fn pins(&self, port: usize) -> u32 {
        let mut seen = !0;
        if port == 0 {
            for k in &self.down {
                seen &= !(1 << *k as u32)
            }
        } else {
            // The display is never busy.
            seen &= !0xFF_0000
        }
        self.out[port] & self.dir[port] | seen & !self.dir[port]
    }

    fn low(&self, pin: u32) -> bool {
        self.dir[0] & self.out[0] >> pin << pin & 1 << pin == 0 && self.dir[0] >> pin & 1 != 0
    }

    fn count(&self, i: usize) -> u32 {
        let own = self.oven.temp - 20.0 + if i == 0 { 1.0 } else { -1.0 };
        self.sensors[i].unwrap_or(own.round().clamp(0.0, 1023.0) as u32)
    }

    fn load(&mut self, at: u32) -> u32 {
        self.cycles += 5;
        match at {
            0xE000_4000 => self.t0ir,
            0xE000_4008 => self.now - self.timer_from,
            0xE000_C000 => self.rx.pop_front().unwrap_or(0) as u32,
            0xE000_C014 => 0x60 | !self.rx.is_empty() as u32,
            0xE002_8000 => self.pins(0),
            0xE002_8008 => self.dir[0],
            0xE002_8010 => self.pins(1),
            0xE003_4004 => 1 << 31 | self.count(self.channel) << 6,
            0xE01F_C088 => self.pll,
            0xE01F_C180 => self.rsir,
            _ => {
                self.faults.push(format!("read of {at:#x}"));
                0
            }
        }
    }

    fn store(&mut self, at: u32, v: u32) {
        self.cycles += 5;
        match at {
            0xE002_8000..0xE002_8020 => {
                let port = (at >> 4 & 1) as usize;
                let was = self.out[0];
                match at & 15 {
                    0 => self.out[port] = v,
                    4 => self.out[port] |= v,
                    8 => self.dir[port] = v,
                    _ => self.out[port] &= !v,
                }
                if was & !self.out[0] & 1 << 18 != 0 {
                    self.show()
                }
            }
            0xE000_C000 if self.ulcr & 0x80 == 0 => self.tx.push(v as u8),
            0xE000_C004 if self.ulcr & 0x80 == 0 => self.uier = v,
            // Every program of ours runs at this speed.
            0xE000_C000 => self.baud = CYCLES_PER_MS * 1000 / 16 / v,
            0xE000_C00C => self.ulcr = v,
            0xE000_4000 => self.t0ir &= !v,
            0xE000_4004 if v & 2 != 0 => self.timer_from = self.now,
            0xE000_4014 => self.mcr = v,
            0xE000_4018 => self.mr0 = v,
            0xE003_4000 => self.channel = ((v & 0xFF).trailing_zeros() as usize).saturating_sub(1).min(1),
            0xE000_0000 => self.dog_on |= v & 3 == 3,
            0xE000_0004 => self.dog_ms = (v as u64 * 4 / CYCLES_PER_MS as u64) as u32,
            0xE000_0008 => self.fed = self.now,
            0xE01F_C040 => self.memmap = v,
            0xE01F_C080 => self.pll = if v == 0 { 0 } else { v << 8 | 0x424 },
            0xE01F_C180 => self.rsir &= !v,
            0xFFFF_F010 => self.enabled |= v,
            0xFFFF_F014 => self.enabled &= !v,
            _ => {}
        }
    }

    /// The display takes a byte in when its enable pin falls.
    fn show(&mut self) {
        let o = self.out[0];
        if o & 1 << 19 != 0 {
            return;
        }
        let b = (self.out[1] >> 16) as u8;
        for (c, select) in [(0, 13), (1, 12)] {
            if o & 1 << select == 0 {
                continue;
            }
            if o & 1 << 22 != 0 {
                self.display[c][self.page[c] * 64 + self.col[c]] = b;
                self.col[c] = (self.col[c] + 1) % 64;
            } else if b >> 3 == 0b10111 {
                self.page[c] = b as usize & 7
            } else if b >> 6 == 1 {
                self.col[c] = b as usize & 63
            }
        }
    }

    fn pass_ms(&mut self) {
        self.now += 1;
        let floating = self.dir[0] & 1 << 9 == 0;
        let on = floating || self.low(9);
        self.heater_ms += on as u32;
        self.floating_ms += floating as u32;
        self.beeper_ms += (self.out[0] & self.dir[0] & 1 << 21 != 0) as u32;
        let fan = self.dir[0] & 1 << 8 != 0 && self.low(8);
        if fan && !self.fan_was {
            self.fan_turns.push(0)
        }
        if let Some(n) = self.fan_turns.last_mut().filter(|_| fan) {
            *n += 1
        }
        self.fan_was = fan;
        let d = Drive { heat: on as u8 * 100, fan: fan as u8 * 100 };
        self.oven.step(d, 0.001);
        if self.mcr & 1 != 0 && self.now - self.timer_from >= self.mr0 {
            self.t0ir |= 1
        }
    }

    /// The flash routines in the boot ROM, as the LPC213x manual describes them.
    fn rom(&mut self, command: u32, result: u32) {
        let c: Vec<u32> = (0..5).map(|i| self.r32(command + i * 4)).collect();
        let sector = |a: u32| if a < 0x8000 { a >> 12 } else { 7 + (a >> 15) };
        let prepared = self.prepared.take();
        let code = match c[0] {
            50 => {
                self.prepared = Some((c[1], c[2]));
                0
            }
            52 if prepared != Some((c[1], c[2])) || c[3] != 55_296 => 9,
            52 => {
                for s in c[1]..=c[2] {
                    let (at, len) = if s < 8 { (s << 12, 0x1000) } else { (s - 7 << 15, 0x8000) };
                    self.flash[at as usize..][..len].fill(0xFF);
                    self.erases += 1;
                }
                (0..400).for_each(|_| self.pass_ms());
                0
            }
            51 if c[1] % 256 != 0 || c[2] % 4 != 0 || ![256, 512, 1024, 4096].contains(&c[3]) || c[4] != 55_296 => 2,
            51 if prepared != Some((sector(c[1]), sector(c[1]))) => 9,
            51 if self.cut_after == Some(0) => {
                self.cut_after = None;
                self.off = true;
                0
            }
            51 => {
                self.cut_after = self.cut_after.map(|n| n - 1);
                for i in 0..c[3] {
                    let b = self.r8(c[2] + i);
                    self.flash[(c[1] + i) as usize] &= b
                }
                self.pass_ms();
                0
            }
            _ => 1,
        };
        for i in 0x3FE0..0x4000 {
            self.ram[i] = self.noise()
        }
        self.w32(result, code);
    }

    fn bytes<const N: usize>(&mut self, at: u32) -> [u8; N] {
        let at = if at < 64 && self.memmap == 2 { RAM + at } else { at };
        let from = match at {
            RAM..0x4000_4000 => &self.ram[(at - RAM) as usize..],
            0..0x2_0000 => &self.flash[at as usize..],
            _ => {
                self.faults.push(format!("bad address {at:#x}"));
                self.off = true;
                return [0; N];
            }
        };
        std::array::from_fn(|i| from.get(i).copied().unwrap_or(0))
    }

    fn keep(&mut self, at: u32, v: &[u8]) {
        self.cycles += 1;
        match at.checked_sub(RAM) {
            Some(i) if (i as usize) < self.ram.len() => self.ram[i as usize..][..v.len()].copy_from_slice(v),
            _ => {
                self.faults.push(format!("write to {at:#x} near {:#x}", self.fetched));
                self.off = true
            }
        }
    }

    fn fetch(&mut self, at: u32, len: u32) {
        self.cycles += if at == self.fetched { 1 } else { 3 };
        self.fetched = at + len;
    }
}

impl Memory for Bus {
    fn r8(&mut self, at: u32) -> u8 {
        self.cycles += 2;
        self.bytes::<1>(at)[0] ^ (self.now < self.weak_until && (0x4000..0x2_0000).contains(&at)) as u8
    }
    fn r16(&mut self, at: u32) -> u16 {
        self.cycles += 2;
        u16::from_le_bytes(self.bytes(at))
    }
    fn r32(&mut self, at: u32) -> u32 {
        self.cycles += 2;
        if at >= 0xE000_0000 { self.load(at) } else { u32::from_le_bytes(self.bytes(at)) }
    }
    fn w8(&mut self, at: u32, v: u8) {
        self.keep(at, &[v])
    }
    fn w16(&mut self, at: u32, v: u16) {
        self.keep(at, &v.to_le_bytes())
    }
    fn w32(&mut self, at: u32, v: u32) {
        if at >= 0xE000_0000 { self.store(at, v) } else { self.keep(at, &v.to_le_bytes()) }
    }
    fn x16(&mut self, at: u32) -> u16 {
        self.fetch(at, 2);
        u16::from_le_bytes(self.bytes(at))
    }
    fn x32(&mut self, at: u32) -> u32 {
        self.fetch(at, 4);
        u32::from_le_bytes(self.bytes(at))
    }
}

impl Chip {
    pub fn new(flash: &[u8]) -> Self {
        let mut all = flash.to_vec();
        all.resize(FLASH, 0xFF);
        let bus = Bus {
            flash: all,
            ram: vec![0; 0x4000],
            now: 0,
            down: Vec::new(),
            oven: Model::new(),
            sensors: [None; 2],
            display: [[0x55; 512]; 2],
            tx: Vec::new(),
            rx: VecDeque::new(),
            faults: Vec::new(),
            heater_ms: 0,
            fan_turns: Vec::new(),
            fan_was: false,
            floating_ms: 0,
            beeper_ms: 0,
            watchdog_resets: 0,
            erases: 0,
            cut_after: None,
            weak_until: 0,
            off: false,
            cycles: 0,
            fetched: 0,
            out: [0; 2],
            dir: [0; 2],
            page: [0; 2],
            col: [0; 2],
            memmap: 1,
            enabled: 0,
            uier: 0,
            ulcr: 0,
            pll: 0,
            rsir: 1,
            timer_from: 0,
            mr0: 0,
            mcr: 0,
            t0ir: 0,
            dog_on: false,
            dog_ms: 0,
            fed: 0,
            channel: 0,
            prepared: None,
            seed: 0x1234_5678,
            isp: false,
            baud: 0,
            isp_mode: None,
        };
        let mut c = Chip { cpu: Cpu::new(), bus };
        c.power_cycle();
        c
    }

    pub fn power_cycle(&mut self) {
        for i in 0..self.bus.ram.len() {
            self.bus.ram[i] = self.bus.noise()
        }
        self.bus.rsir = 1;
        self.bus.off = false;
        self.bus.restart();
        self.cpu = Cpu::new();
    }

    /// Starts a program in RAM, as the boot ROM's `G` command does.
    pub fn run_in_ram(&mut self, program: &[u8]) {
        self.bus.ram[0x200..][..program.len()].copy_from_slice(program);
        self.bus.isp_mode = None;
        self.bus.memmap = 0;
        self.cpu.reg_set(Mode::User, reg::PC, RAM + 0x200);
    }

    /// The reset pin was pulled low for a moment.
    pub fn reset(&mut self) {
        self.bus.restart();
        self.cpu = Cpu::new();
    }

    /// Bytes that don't fit in the serial port's 16 byte buffer are lost.
    pub fn incoming(&mut self, bytes: impl IntoIterator<Item = u8>) {
        for b in bytes {
            if self.bus.rx.len() < 16 {
                self.bus.rx.push_back(b)
            }
        }
    }

    pub fn ms(&mut self) {
        let b = &mut self.bus;
        if b.off {
            return b.pass_ms();
        }
        b.pass_ms();
        if b.isp_mode.is_some() {
            if let Some(start) = b.boot_rom() {
                b.isp_mode = None;
                b.memmap = 0;
                self.cpu.reg_set(Mode::User, reg::PC, start);
            }
            return;
        }
        if b.dog_on && b.now - b.fed > b.dog_ms {
            b.watchdog_resets += 1;
            b.rsir |= 4;
            b.restart();
            self.cpu = Cpu::new();
        }
        while self.bus.cycles < CYCLES_PER_MS && !self.bus.off {
            let b = &self.bus;
            let lines = (b.t0ir & 1) << 4 | (!b.rx.is_empty() as u32 & b.uier) << 6;
            if lines & b.enabled != 0 && self.cpu.irq_enable() {
                self.cpu.exception(Exception::Interrupt)
            }
            let pc = self.cpu.reg_get(Mode::User, reg::PC);
            if pc & !1 == ROM {
                assert!(!self.cpu.irq_enable(), "flash routine with interrupts on");
                let mode = self.cpu.mode();
                let [c, r, back] = [0, 1, reg::LR].map(|n| self.cpu.reg_get(mode, n));
                self.bus.rom(c, r);
                self.cpu.reg_set(Mode::User, reg::PC, back & !1);
                let psr = self.cpu.reg_get(Mode::User, reg::CPSR);
                self.cpu.reg_set(Mode::User, reg::CPSR, psr & !0x20 | (back & 1) << 5);
            } else if self.cpu.thumb_mode() && u16::from_le_bytes(self.bus.bytes(pc)) & 0xFF87 == 0x4487 {
                // `add pc, reg`. armv4t_emu 0.1.3 lands 2 bytes short of where the ARM manual says.
                let r = self.bus.x16(pc) as u8 >> 3 & 15;
                let by = self.cpu.reg_get(self.cpu.mode(), r);
                self.cpu.reg_set(Mode::User, reg::PC, pc.wrapping_add(4).wrapping_add(by) & !1);
            } else if !self.cpu.step(&mut self.bus) {
                self.bus.faults.push(format!("undefined instruction at {pc:#x}"));
                self.bus.off = true
            }
        }
        self.bus.cycles = self.bus.cycles.saturating_sub(CYCLES_PER_MS);
    }

    pub fn lit(&self, x: usize, y: usize) -> bool {
        self.bus.display[x / 64][y / 8 * 64 + x % 64] >> (y % 8) & 1 != 0
    }

    /// The display as a PGM picture.
    pub fn picture(&self) -> Vec<u8> {
        let mut out = b"P5 512 256 255\n".to_vec();
        for y in 0..256 {
            out.extend((0..512).map(|x| if self.lit(x / 4, y / 4) { 235 } else { 60 }));
        }
        out
    }
}
