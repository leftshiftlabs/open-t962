//! The part of the boot ROM that talks over the serial port, as the LPC213x
//! manual describes it. All pins float while it runs.

use crate::{Bus, RAM};

#[derive(Default)]
pub struct Isp {
    line: Vec<u8>,
    greeting: usize,
    /// Where `W` is writing, how much is left, and what the lines so far add up to.
    writing: Option<(usize, usize)>,
    sum: u32,
    lines: usize,
}

impl Bus {
    /// Takes in what has arrived. Returns where to go on after a `G`.
    pub(crate) fn boot_rom(&mut self) -> Option<u32> {
        while let Some(b) = self.rx.pop_front() {
            let mut isp = self.isp_mode.take()?;
            let start = self.take(&mut isp, b);
            self.isp_mode = Some(isp);
            if start.is_some() {
                self.rx.clear();
                return start;
            }
        }
        None
    }

    fn take(&mut self, isp: &mut Isp, b: u8) -> Option<u32> {
        if isp.greeting == 0 {
            // It measures the speed on this letter, and on nothing else.
            if b == b'?' {
                isp.greeting = 1;
                self.tx.extend(b"Synchronized\r\n")
            }
            return None;
        }
        isp.line.push(b);
        if !isp.line.ends_with(b"\r\n") {
            return None;
        }
        let line = std::mem::take(&mut isp.line);
        let text = String::from_utf8_lossy(&line[..line.len() - 2]).into_owned();
        if let Some((at, left)) = isp.writing {
            self.data(isp, &text, at, left);
            return None;
        }
        self.tx.extend(&line);
        let words: Vec<&str> = text.split(' ').collect();
        let number = |i: usize| words.get(i).and_then(|w| w.parse::<u32>().ok()).unwrap_or(u32::MAX);
        let answer = match (isp.greeting, words[0]) {
            (1, "Synchronized") => {
                isp.greeting = 2;
                "OK"
            }
            (2, "11059") => {
                isp.greeting = 3;
                "OK"
            }
            (3, "A") if number(1) < 2 => "0",
            (3, "U") if number(1) == 23130 => {
                isp.greeting = 4;
                "0"
            }
            (4, "W") => {
                let (at, len) = (number(1), number(2));
                // The ROM keeps its own variables below this and its stack at the top.
                assert!(at >= RAM + 0x200 && at % 4 == 0 && len % 4 == 0 && at + len <= RAM + 0x3F00 - 0x120);
                isp.writing = Some(((at - RAM) as usize, len as usize));
                (isp.sum, isp.lines) = (0, 0);
                "0"
            }
            (4, "G") if number(1) == RAM + 0x200 && words.get(2) == Some(&"A") => {
                self.tx.extend(b"0\r\n");
                for i in (0..0x200).chain(0x3EE0..0x4000) {
                    self.ram[i] = self.noise()
                }
                return Some(number(1));
            }
            _ => "1",
        };
        self.tx.extend(format!("{answer}\r\n").bytes());
        None
    }

    fn data(&mut self, isp: &mut Isp, text: &str, at: usize, left: usize) {
        if isp.lines == 20 || left == 0 {
            let ok = text.parse() == Ok(isp.sum);
            assert!(ok, "the sum of a block is wrong");
            self.tx.extend(b"OK\r\n");
            (isp.sum, isp.lines) = (0, 0);
            if left == 0 {
                isp.writing = None
            }
            return;
        }
        let v: Vec<u8> = text.bytes().map(|b| b.wrapping_sub(32) & 63).collect();
        let len = v[0] as usize;
        assert!(len <= 45 && len <= left && v.len() == 1 + len.div_ceil(3) * 4, "{text}");
        let bytes = v[1..].chunks(4).flat_map(|c| [c[0] << 2 | c[1] >> 4, c[1] << 4 | c[2] >> 2, c[2] << 6 | c[3]]);
        for (i, b) in bytes.take(len).enumerate() {
            self.ram[at + i] = b;
            isp.sum += b as u32
        }
        isp.lines += 1;
        isp.writing = Some((at + len, left - len));
    }
}
