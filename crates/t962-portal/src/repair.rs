//! Puts the bootloader back on an oven chip that can't start, through the boot
//! ROM that every LPC2134 has. Needs the wires to the oven's RESET and ISP pins.
//!
//! In the boot ROM the heater's pin floats, so the heater may be on. That ends
//! when `oven/src/bin/loader.rs` runs, about two seconds later.

use alloc::{format, string::String, vec::Vec};
use t962_link::crc32;

const RAM: u32 = 0x4000_0200;
const PAGE: usize = 256;
pub const ROM_BAUD: u32 = 57_600;
/// The bootloader has the first two sectors to itself.
pub const BOOT: usize = 8192;

/// The serial line to the oven, and its RESET and ISP pins.
#[allow(async_fn_in_trait)]
pub trait Wires {
    /// Restarts the chip, into its boot ROM or as usual.
    async fn restart(&mut self, boot_rom: bool, baud: u32);
    /// Changes speed once everything is sent.
    async fn speed(&mut self, baud: u32);
    async fn send(&mut self, bytes: &[u8]);
    /// The next byte, unless none comes for `ms`.
    async fn byte(&mut self, ms: u32) -> Option<u8>;
    async fn wait(&mut self, ms: u32);
}

type Result<T> = core::result::Result<T, &'static str>;

struct Oven<'a, W>(&'a mut W);

impl<W: Wires> Oven<'_, W> {
    async fn line(&mut self) -> Result<String> {
        let mut line = String::new();
        // More than the longest line with some noise in front.
        for _ in 0..200 {
            match self.0.byte(2000).await.ok_or("no answer from the boot ROM")? {
                b'\n' if !line.trim().is_empty() => return Ok(line.trim().into()),
                b'\n' => line.clear(),
                b => line.push(b as char),
            }
        }
        Err("garbled answers from the boot ROM")
    }

    /// Sends a line and waits for the answer. The ROM repeats the line first.
    async fn say(&mut self, text: &str, answer: &str) -> Result<()> {
        self.0.send(format!("{text}\r\n").as_bytes()).await;
        for _ in 0..3 {
            let got = self.line().await?;
            if got == answer {
                return Ok(());
            } else if got != text {
                break;
            }
        }
        Err("the boot ROM refused")
    }

    async fn quiet(&mut self) {
        while self.0.byte(50).await.is_some() {}
    }

    async fn greet(&mut self) -> Result<()> {
        self.0.restart(true, ROM_BAUD).await;
        self.0.send(b"?").await;
        if !self.line().await?.ends_with("Synchronized") {
            return Err("garbled answers from the boot ROM");
        }
        self.say("Synchronized", "OK").await?;
        // The crystal, in kHz.
        self.say("11059", "OK").await
    }

    async fn load(&mut self, loader: &[u8]) -> Result<()> {
        let mut loader = loader.to_vec();
        loader.resize(loader.len().next_multiple_of(4), 0);
        self.say("A 0", "0").await?;
        self.say("U 23130", "0").await?;
        self.say(&format!("W {RAM} {}", loader.len()), "0").await?;
        self.0.wait(20).await;
        for block in loader.chunks(900) {
            for part in block.chunks(45) {
                self.0.send(&uuencode(part)).await;
                self.0.wait(25).await;
            }
            let sum: u32 = block.iter().map(|b| *b as u32).sum();
            self.say(&format!("{sum}"), "OK").await?;
        }
        self.0.send(format!("G {RAM} A\r\n").as_bytes()).await;
        self.0.wait(50).await;
        self.0.speed(t962_link::BAUD).await;
        self.0.wait(200).await;
        self.quiet().await;
        let mut name = [0; 4];
        self.0.send(b"?").await;
        self.fill(&mut name).await?;
        if &name == b"T962" { Ok(()) } else { Err("the loader didn't start") }
    }

    async fn fill(&mut self, to: &mut [u8]) -> Result<()> {
        for b in to {
            *b = self.0.byte(1500).await.ok_or("the loader stopped answering")?
        }
        Ok(())
    }

    /// Repeats an order until the loader has carried it out.
    async fn order(&mut self, order: &[u8]) -> Result<()> {
        let mut why = "";
        for _ in 0..4 {
            self.0.send(order).await;
            let mut code = [0; 4];
            match self.fill(&mut code).await {
                Ok(()) if code == [0; 4] => return Ok(()),
                Ok(()) => why = "the oven's flash can't be written",
                Err(e) => why = e,
            }
            // The loader forgets half an order after this long.
            self.0.wait(600).await;
            self.quiet().await;
        }
        Err(why)
    }

    /// Page 0 goes last. Without it the chip starts its boot ROM, so this can
    /// be done again.
    async fn write(&mut self, boot: &[u8]) -> Result<()> {
        self.order(&words(b'E', 0, 1)).await?;
        for (i, page) in boot.chunks(PAGE).enumerate().rev() {
            let mut order = [b"W", &((i * PAGE) as u32).to_le_bytes()[..], page].concat();
            order.extend(crc32(0, page).to_le_bytes());
            self.order(&order).await?;
        }
        for _ in 0..4 {
            let (mut back, mut crc) = (Vec::new(), [0; 4]);
            back.resize(BOOT, 0);
            self.0.send(&words(b'R', 0, BOOT as u32)).await;
            if self.fill(&mut back).await.is_ok() && self.fill(&mut crc).await.is_ok() && back == boot {
                return Ok(());
            }
            self.0.wait(600).await;
            self.quiet().await;
        }
        Err("the bootloader reads back differently")
    }
}

fn words(letter: u8, a: u32, b: u32) -> [u8; 9] {
    let mut o = [letter; 9];
    o[1..5].copy_from_slice(&a.to_le_bytes());
    o[5..].copy_from_slice(&b.to_le_bytes());
    o
}

fn uuencode(part: &[u8]) -> Vec<u8> {
    let letter = |v: u8| if v == 0 { b'`' } else { v + 32 };
    let mut line = Vec::from([letter(part.len() as u8)]);
    for t in part.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|i| t.get(i).copied().unwrap_or(0));
        line.extend([a >> 2, a << 4 & 48 | b >> 4, b << 2 & 60 | c >> 6, c & 63].map(letter));
    }
    line.extend(b"\r\n");
    line
}

/// Writes `boot` and starts the oven again. If the flash can't be written, the
/// loader keeps running, because it holds the heater off.
pub async fn repair(wires: &mut impl Wires, loader: &[u8], boot: &[u8]) -> Result<()> {
    assert_eq!(boot.len(), BOOT);
    let mut oven = Oven(wires);
    let mut met = oven.greet().await;
    for _ in 0..3 {
        if met.is_err() {
            met = oven.greet().await
        }
    }
    let loaded = match met {
        Ok(()) => oven.load(loader).await,
        Err(why) => Err(why),
    };
    let done = match loaded {
        Ok(()) => oven.write(boot).await,
        Err(why) => Err(why),
    };
    if done.is_ok() || loaded.is_err() {
        wires.restart(false, t962_link::BAUD).await
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_as_uuencode_does() {
        assert_eq!(uuencode(b"Cat"), b"#0V%T\r\n");
        assert_eq!(uuencode(&[0; 4]), b"$````````\r\n");
        assert_eq!(uuencode(&[0xFF; 45]).len(), 63);
    }
}
