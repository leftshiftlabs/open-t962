//! Bootloader session over any serial link. It has no erase or flash-write command.

use core::fmt::{self, Write as _};

use crate::{buf::Buf, isp};

pub const BAUDS: [u32; 3] = [57_600, 14_400, 9_600];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Link,
    NoReply,
    NoSync,
    Refused(u32),
    BadData,
    UnknownPart(u32),
    BadVectors,
}

pub type Result<T> = core::result::Result<T, Error>;

#[allow(async_fn_in_trait)]
pub trait Link {
    fn set_baud(&mut self, baud: u32) -> Result<()>;
    async fn restart_into_isp(&mut self);
    async fn send(&mut self, data: &[u8]) -> Result<()>;
    /// Next byte, or `None` after about a second of silence.
    async fn byte(&mut self) -> Option<u8>;
    /// Discards input until the line is quiet.
    async fn drain(&mut self);
    /// Waits about 20 ms. The boot ROM drops input that arrives while it is storing data.
    async fn pause(&mut self);
}

pub struct Session<'l, L> {
    link: &'l mut L,
}

impl<'l, L: Link> Session<'l, L> {
    pub fn new(link: &'l mut L) -> Self {
        Self { link }
    }

    /// Next non-empty line, without its line ending.
    async fn line<'b>(&mut self, buf: &'b mut [u8; 80]) -> Result<&'b [u8]> {
        let mut n = 0;
        loop {
            match self.link.byte().await.ok_or(Error::NoReply)? {
                b'\r' | b'\n' if n == 0 => {}
                b'\r' | b'\n' => return Ok(&buf[..n]),
                b => {
                    *buf.get_mut(n).ok_or(Error::BadData)? = b;
                    n += 1;
                }
            }
        }
    }

    pub async fn number(&mut self) -> Result<u32> {
        let mut buf = [0; 80];
        isp::parse_u32(self.line(&mut buf).await?).ok_or(Error::BadData)
    }

    async fn wait_ok(&mut self) -> Result<()> {
        let mut buf = [0; 80];
        while self.line(&mut buf).await? != b"OK" {}
        Ok(())
    }

    pub async fn command(&mut self, args: fmt::Arguments<'_>) -> Result<()> {
        let mut cmd = Buf::<48>::new();
        let _ = cmd.write_fmt(args);
        let _ = cmd.write_str("\r\n");
        self.link.send(cmd.as_slice()).await?;
        match self.number().await? {
            0 => Ok(()),
            code => Err(Error::Refused(code)),
        }
    }

    pub async fn connect(&mut self) -> Result<u32> {
        for baud in BAUDS {
            self.link.set_baud(baud)?;
            self.link.restart_into_isp().await;
            self.link.drain().await;
            if self.handshake().await.is_ok() {
                return Ok(baud);
            }
        }
        Err(Error::NoSync)
    }

    async fn handshake(&mut self) -> Result<()> {
        let mut buf = [0; 80];
        self.link.send(b"?").await?;
        if !self.line(&mut buf).await?.ends_with(b"Synchronized") {
            return Err(Error::NoSync);
        }
        self.link.send(b"Synchronized\r\n").await?;
        self.wait_ok().await?;
        self.link.send(isp::CRYSTAL_KHZ.as_bytes()).await?;
        self.link.send(b"\r\n").await?;
        self.wait_ok().await?;
        // Echo off. The echo of this command comes back before its result.
        self.link.send(b"A 0\r\n").await?;
        while isp::parse_u32(self.line(&mut buf).await?) != Some(0) {}
        Ok(())
    }

    pub async fn read_flash(&mut self, addr: u32, out: &mut [u8]) -> Result<()> {
        self.command(format_args!("R {addr} {}", out.len())).await?;
        let mut line = [0; 80];
        let mut raw = [0; isp::MAX_LINE_BYTES];
        let mut damaged = false;
        for chunk in out.chunks_mut(isp::MAX_LINE_BYTES) {
            let text = self.line(&mut line).await?;
            match isp::decode_line(text, &mut raw) {
                Some(n) if n == chunk.len() => chunk.copy_from_slice(&raw[..n]),
                _ => damaged = true,
            }
        }
        let sum = self.number().await?;
        self.link.send(b"OK\r\n").await?;
        if damaged || sum != isp::checksum(out) {
            return Err(Error::BadData);
        }
        Ok(())
    }

    /// Reads the first 64 bytes, which the bootloader hides, with a stub in RAM.
    /// The bootloader is gone afterwards, so this has to come last.
    pub async fn read_vectors(&mut self) -> Result<[u8; isp::REMAPPED_LEN]> {
        self.load_stub().await?;
        self.start_stub().await?;
        // The reply is "0\r\n", then the stub's raw bytes. `line` stops at '\r', so
        // the '\n' of the previous reply may still be waiting.
        let mut b = b'\n';
        while b == b'\n' {
            b = self.link.byte().await.ok_or(Error::NoReply)?;
        }
        for expected in *b"0\r\n" {
            if b != expected {
                return Err(Error::BadData);
            }
            if expected != b'\n' {
                b = self.link.byte().await.ok_or(Error::NoReply)?;
            }
        }
        let mut vectors = [0; isp::REMAPPED_LEN];
        for b in &mut vectors {
            *b = self.link.byte().await.ok_or(Error::NoReply)?;
        }
        if !isp::vectors_valid(&vectors) {
            return Err(Error::BadVectors);
        }
        Ok(vectors)
    }

    pub async fn load_stub(&mut self) -> Result<()> {
        let mut code = [0; isp::READ_VECTORS_STUB.len() * 4];
        for (dst, word) in code.chunks_mut(4).zip(isp::READ_VECTORS_STUB) {
            dst.copy_from_slice(&word.to_le_bytes());
        }
        self.command(format_args!("U 23130")).await?;
        self.command(format_args!("W {} {}", isp::RAM_BASE, code.len()))
            .await?;
        self.link.pause().await;
        for chunk in code.chunks(isp::MAX_LINE_BYTES) {
            let mut line = [0; isp::MAX_LINE_CHARS];
            let n = isp::encode_line(chunk, &mut line);
            self.link.send(&line[..n]).await?;
            self.link.send(b"\r\n").await?;
            self.link.pause().await;
        }
        let mut sum = Buf::<16>::new();
        let _ = write!(sum, "{}\r\n", isp::checksum(&code));
        self.link.send(sum.as_slice()).await?;
        self.wait_ok().await?;

        Ok(())
    }

    pub async fn start_stub(&mut self) -> Result<()> {
        let mut go = Buf::<24>::new();
        let _ = write!(go, "G {} A\r\n", isp::RAM_BASE);
        self.link.send(go.as_slice()).await
    }

    pub async fn raw_send(&mut self, data: &[u8]) -> Result<()> {
        self.link.send(data).await
    }

    pub async fn raw_byte(&mut self) -> Option<u8> {
        self.link.byte().await
    }

    pub async fn part(&mut self) -> Result<isp::Part> {
        self.command(format_args!("J")).await?;
        let id = self.number().await?;
        isp::part(id).ok_or(Error::UnknownPart(id))
    }

    /// Boot ROM version as (major, minor).
    pub async fn boot_version(&mut self) -> Result<(u32, u32)> {
        self.command(format_args!("K")).await?;
        let minor = self.number().await?;
        Ok((self.number().await?, minor))
    }

    pub async fn read_flash_retrying(&mut self, addr: u32, out: &mut [u8]) -> Result<()> {
        for _ in 0..2 {
            match self.read_flash(addr, out).await {
                Err(Error::BadData | Error::NoReply) => self.link.drain().await,
                done => return done,
            }
        }
        self.read_flash(addr, out).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::*;

    fn run<T>(f: impl Future<Output = T>) -> T {
        match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(v) => v,
            Poll::Pending => panic!("the fake link never waits"),
        }
    }

    #[derive(PartialEq)]
    enum Mode {
        Off,
        Autobaud,
        Sync,
        Crystal,
        Commands,
        ReadAck,
        Ram { left: usize, data: Vec<u8> },
        Running,
    }

    /// LPC2134 bootloader as described in UM10120.
    struct Lpc {
        flash: Vec<u8>,
        mode: Mode,
        echo: bool,
        unlocked: bool,
        protected: bool,
        works_at: u32,
        baud: u32,
        corrupt_reads: usize,
        ram: Vec<u8>,
        input: Vec<u8>,
        output: VecDeque<u8>,
        commands: Vec<String>,
        paused: bool,
    }

    impl Lpc {
        fn new() -> Self {
            let mut flash: Vec<u8> = (0..131072u32)
                .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
                .collect();
            flash[0x14..0x18].fill(0);
            let sum = flash[..32].chunks(4).fold(0u32, |s, w| {
                s.wrapping_add(u32::from_le_bytes(w.try_into().unwrap()))
            });
            flash[0x14..0x18].copy_from_slice(&sum.wrapping_neg().to_le_bytes());
            Self {
                flash,
                mode: Mode::Off,
                echo: true,
                unlocked: false,
                protected: false,
                works_at: 57_600,
                baud: 0,
                corrupt_reads: 0,
                ram: vec![],
                input: vec![],
                output: VecDeque::new(),
                commands: vec![],
                paused: false,
            }
        }

        fn say(&mut self, s: &str) {
            self.output.extend(s.bytes());
        }

        fn line(&mut self, line: &str) {
            if self.echo {
                self.say(&format!("{line}\r\n"));
            }
            match &mut self.mode {
                Mode::Sync => {
                    assert_eq!(line, "Synchronized");
                    self.say("OK\r\n");
                    self.mode = Mode::Crystal;
                }
                Mode::Crystal => {
                    assert_eq!(line, "11059");
                    self.say("OK\r\n");
                    self.mode = Mode::Commands;
                }
                Mode::ReadAck => {
                    assert_eq!(line, "OK");
                    self.mode = Mode::Commands;
                }
                Mode::Ram { .. } if !std::mem::take(&mut self.paused) => {}
                Mode::Ram { left, data } if *left > 0 => {
                    let mut raw = [0; isp::MAX_LINE_BYTES];
                    let n = isp::decode_line(line.as_bytes(), &mut raw).unwrap();
                    data.extend(&raw[..n]);
                    *left -= n;
                }
                Mode::Ram { data, .. } => {
                    assert_eq!(line.parse::<u32>().unwrap(), isp::checksum(data));
                    self.ram = std::mem::take(data);
                    self.mode = Mode::Commands;
                    self.say("OK\r\n");
                }
                Mode::Commands => self.command(line),
                _ => panic!("unexpected line {line}"),
            }
        }

        fn command(&mut self, line: &str) {
            self.commands.push(line.into());
            let w: Vec<&str> = line.split(' ').collect();
            match w[0] {
                "A" => {
                    self.echo = w[1] == "1";
                    self.say("0\r\n");
                }
                "J" => self.say("0\r\n196370\r\n"),
                "K" => self.say("0\r\n12\r\n2\r\n"),
                "R" if self.protected => self.say("19\r\n"),
                "R" => {
                    let (addr, len): (usize, usize) =
                        (w[1].parse().unwrap(), w[2].parse().unwrap());
                    assert!(addr % 4 == 0 && len % 4 == 0 && len <= 900);
                    let mut seen = self.flash.clone();
                    seen[..64].fill(0xaa);
                    let data = seen[addr..addr + len].to_vec();
                    let mut text = String::from("0\r\n");
                    for chunk in data.chunks(45) {
                        let mut enc = [0; isp::MAX_LINE_CHARS];
                        let n = isp::encode_line(chunk, &mut enc);
                        text += core::str::from_utf8(&enc[..n]).unwrap();
                        text += "\r\n";
                    }
                    text += &format!("{}\r\n", isp::checksum(&data));
                    let mut text = text.into_bytes();
                    if self.corrupt_reads > 0 {
                        self.corrupt_reads -= 1;
                        text[5] = if text[5] == b'A' { b'B' } else { b'A' };
                    }
                    self.output.extend(text);
                    self.mode = Mode::ReadAck;
                }
                "U" => {
                    assert_eq!(w[1], "23130");
                    self.unlocked = true;
                    self.say("0\r\n");
                }
                "W" => {
                    assert!(self.unlocked);
                    assert_eq!(w[1].parse::<u32>().unwrap(), isp::RAM_BASE);
                    self.mode = Mode::Ram {
                        left: w[2].parse().unwrap(),
                        data: vec![],
                    };
                    self.say("0\r\n");
                }
                "G" => {
                    assert_eq!(w[1..], [isp::RAM_BASE.to_string().as_str(), "A"]);
                    let stub: Vec<u8> = isp::READ_VECTORS_STUB
                        .iter()
                        .flat_map(|w| w.to_le_bytes())
                        .collect();
                    assert_eq!(self.ram, stub);
                    self.say("0\r\n");
                    self.output.extend(&self.flash[..64]);
                    self.mode = Mode::Running;
                }
                other => panic!("unknown command {other}"),
            }
        }
    }

    impl Link for Lpc {
        fn set_baud(&mut self, baud: u32) -> Result<()> {
            self.baud = baud;
            Ok(())
        }

        async fn restart_into_isp(&mut self) {
            self.mode = Mode::Autobaud;
            self.echo = true;
            self.unlocked = false;
            self.input.clear();
            self.output = VecDeque::from([0xff, 0x00]);
        }

        async fn send(&mut self, data: &[u8]) -> Result<()> {
            for &b in data {
                if self.baud != self.works_at {
                    continue;
                }
                if self.mode == Mode::Autobaud {
                    assert_eq!(b, b'?');
                    self.say("Synchronized\r\n");
                    self.mode = Mode::Sync;
                } else if b == b'\n' {
                    let line = String::from_utf8(std::mem::take(&mut self.input)).unwrap();
                    self.line(line.trim_end_matches('\r'));
                } else {
                    self.input.push(b);
                }
            }
            Ok(())
        }

        async fn byte(&mut self) -> Option<u8> {
            self.output.pop_front()
        }

        async fn drain(&mut self) {
            self.output.clear();
        }

        async fn pause(&mut self) {
            self.paused = true;
        }
    }

    fn dump(lpc: &mut Lpc) -> Result<Vec<u8>> {
        run(async {
            let mut s = Session::new(lpc);
            s.connect().await?;
            let part = s.part().await?;
            let mut image = vec![0; part.flash_kb as usize * 1024];
            for (i, block) in image.chunks_mut(900).enumerate() {
                s.read_flash_retrying(i as u32 * 900, block).await?;
            }
            let vectors = s.read_vectors().await?;
            image[..64].copy_from_slice(&vectors);
            Ok(image)
        })
    }

    #[test]
    fn dumps_the_whole_flash_including_hidden_vectors() {
        let mut lpc = Lpc::new();
        assert!(dump(&mut lpc).unwrap() == lpc.flash);
    }

    #[test]
    fn sends_nothing_that_can_change_flash() {
        let mut lpc = Lpc::new();
        dump(&mut lpc).unwrap();
        assert!(
            lpc.commands.iter().all(|c| "AJKRUWG".contains(&c[..1])),
            "{:?}",
            lpc.commands
        );
    }

    #[test]
    fn falls_back_to_a_slower_baud_rate() {
        let mut lpc = Lpc::new();
        lpc.works_at = 14_400;
        assert_eq!(run(Session::new(&mut lpc).connect()), Ok(14_400));
        lpc.works_at = 1;
        assert_eq!(run(Session::new(&mut lpc).connect()), Err(Error::NoSync));
    }

    #[test]
    fn retries_damaged_reads_then_gives_up() {
        let mut lpc = Lpc::new();
        lpc.corrupt_reads = 2;
        assert!(dump(&mut lpc).unwrap() == lpc.flash);
        lpc.corrupt_reads = 3;
        assert_eq!(dump(&mut lpc), Err(Error::BadData));
    }

    #[test]
    fn reports_read_protection() {
        let mut lpc = Lpc::new();
        lpc.protected = true;
        assert_eq!(
            dump(&mut lpc),
            Err(Error::Refused(isp::CODE_READ_PROTECTED))
        );
    }

    #[test]
    fn reads_boot_version_in_order() {
        let mut lpc = Lpc::new();
        run(async {
            let mut s = Session::new(&mut lpc);
            s.connect().await.unwrap();
            assert_eq!(s.boot_version().await, Ok((2, 12)));
        });
    }
}
