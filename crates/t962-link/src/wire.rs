use heapless::Deque;
use serde::{Serialize, de::DeserializeOwned};

const DATA: u8 = 0;
const SURE: u8 = 1;
const ACK: u8 = 2;
/// Says only that this side is alive.
const BEAT: u8 = 3;
const BEAT_MS: u32 = 1000;
const HEAD: usize = 4;
const BODY: usize = 288;
const RAW: usize = HEAD + BODY + 2;
const RETRY_MS: u32 = 120;
/// About a second of silence, after which everything queued is dropped so
/// that an old command can never arrive late.
const TRIES: u8 = 9;
const LOST_MS: u32 = 3000;

pub fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0xffff, |mut c, &b| {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { c << 1 ^ 0x1021 } else { c << 1 };
        }
        c
    })
}

pub fn crc32(crc: u32, data: &[u8]) -> u32 {
    !data.iter().fold(!crc, |mut c, &b| {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 };
        }
        c
    })
}

/// One end of the serial line. Sends `Out`, receives `In`.
///
/// Frames are `kind, seq, boot, boot, body, crc16`, packed with COBS and ended
/// by a zero byte. Sure messages repeat until the other side confirms them and
/// arrive once and in order. `boot` differs on every power-up, so a restart on
/// either side can't be mistaken for a repeat.
pub struct Link<Out, In, const N: usize> {
    boot: [u8; 2],
    seq: u8,
    waiting: Deque<Out, N>,
    sent: Option<u32>,
    tries: u8,
    peer: Option<([u8; 2], u8)>,
    ack: Option<[u8; 3]>,
    heard: Option<u32>,
    beat: Option<u32>,
    now: u32,
    rx: [u8; RAW + 4],
    rx_len: usize,
    pub bad_frames: u32,
    inbox: core::marker::PhantomData<In>,
}

impl<Out: Serialize, In: DeserializeOwned, const N: usize> Link<Out, In, N> {
    pub const fn new(boot: u16) -> Self {
        Link {
            boot: boot.to_le_bytes(),
            seq: 0,
            waiting: Deque::new(),
            sent: None,
            tries: 0,
            peer: None,
            ack: None,
            heard: None,
            beat: None,
            now: 0,
            rx: [0; RAW + 4],
            rx_len: 0,
            bad_frames: 0,
            inbox: core::marker::PhantomData,
        }
    }

    /// Queues a message that must arrive. Gives it back when the queue is full.
    pub fn send(&mut self, m: Out) -> Result<(), Out> {
        self.waiting.push_back(m)
    }

    /// Queues a message ahead of everything not yet on the wire.
    pub fn send_first(&mut self, m: Out) -> Result<(), Out> {
        if self.sent.is_none() {
            return self.waiting.push_front(m);
        }
        let Some(first) = self.waiting.pop_front() else {
            return self.waiting.push_front(m);
        };
        let r = self.waiting.push_front(m);
        let _ = self.waiting.push_front(first);
        r
    }

    pub fn room(&self) -> usize {
        N - self.waiting.len()
    }

    /// Sends a message once, for readings that go stale anyway.
    pub fn tell(&self, m: &Out, out: &mut impl FnMut(&[u8])) {
        self.frame([DATA, 0, self.boot[0], self.boot[1]], Some(m), out)
    }

    /// Call often. Sends whatever is due.
    pub fn poll(&mut self, now: u32, out: &mut impl FnMut(&[u8])) {
        self.now = now;
        if let Some([seq, a, b]) = self.ack.take() {
            self.frame([ACK, seq, a, b], None, out)
        }
        if self.beat.is_none_or(|t| now.wrapping_sub(t) >= BEAT_MS) {
            self.beat = Some(now);
            self.frame([BEAT, 0, 0, 0], None, out)
        }
        if self.tries >= TRIES && self.sent.is_some_and(|t| now.wrapping_sub(t) >= RETRY_MS) {
            self.waiting.clear();
            self.sent = None;
            self.tries = 0;
        }
        if self.sent.is_none_or(|t| now.wrapping_sub(t) >= RETRY_MS)
            && let Some(m) = self.waiting.front()
        {
            if self.sent.is_none() {
                self.seq = self.seq.wrapping_add(1);
            }
            self.sent = Some(now);
            self.tries += 1;
            self.frame([SURE, self.seq, self.boot[0], self.boot[1]], Some(m), out)
        }
    }

    /// Whether the other side has been heard from in the last three seconds.
    pub fn alive(&self) -> bool {
        self.heard
            .is_some_and(|t| self.now.wrapping_sub(t) < LOST_MS)
    }

    pub fn receive(&mut self, byte: u8) -> Option<In> {
        if byte != 0 {
            if self.rx_len < self.rx.len() {
                self.rx[self.rx_len] = byte;
            }
            self.rx_len = (self.rx_len + 1).min(self.rx.len() + 1);
            return None;
        }
        let n = core::mem::take(&mut self.rx_len);
        if n == 0 {
            return None;
        }
        let m = self.take(n);
        if m.is_err() {
            self.bad_frames = self.bad_frames.wrapping_add(1);
        }
        m.unwrap_or(None)
    }

    fn take(&mut self, n: usize) -> Result<Option<In>, ()> {
        if n > self.rx.len() {
            return Err(());
        }
        let n = unpack(&mut self.rx[..n])?;
        if n < HEAD + 2 {
            return Err(());
        }
        let (f, crc) = self.rx[..n].split_at(n - 2);
        if crc != crc16(f).to_le_bytes() {
            return Err(());
        }
        let (kind, seq, boot) = (f[0], f[1], [f[2], f[3]]);
        if kind == BEAT {
            self.heard = Some(self.now);
            return Ok(None);
        }
        if kind == ACK {
            if boot == self.boot && seq == self.seq && self.sent.take().is_some() {
                self.tries = 0;
                self.waiting.pop_front();
            }
            self.heard = Some(self.now);
            return Ok(None);
        }
        self.heard = Some(self.now);
        if kind == SURE {
            self.ack = Some([seq, boot[0], boot[1]]);
            if self.peer.replace((boot, seq)) == Some((boot, seq)) {
                return Ok(None);
            }
        }
        postcard::from_bytes(&f[HEAD..]).map(Some).map_err(|_| ())
    }

    fn frame(&self, head: [u8; HEAD], m: Option<&Out>, out: &mut impl FnMut(&[u8])) {
        let mut raw = [0; RAW];
        raw[..HEAD].copy_from_slice(&head);
        let mut n = HEAD;
        if let Some(m) = m {
            match postcard::to_slice(m, &mut raw[HEAD..HEAD + BODY]) {
                Ok(b) => n += b.len(),
                Err(_) => return,
            }
        }
        let crc = crc16(&raw[..n]).to_le_bytes();
        raw[n..n + 2].copy_from_slice(&crc);
        let mut rest = &raw[..n + 2];
        loop {
            let run = rest.iter().take(254).position(|&b| b == 0);
            match run {
                Some(i) => {
                    out(&[i as u8 + 1]);
                    out(&rest[..i]);
                    rest = &rest[i + 1..];
                }
                None => {
                    let i = rest.len().min(254);
                    out(&[i as u8 + 1]);
                    out(&rest[..i]);
                    rest = &rest[i..];
                    if rest.is_empty() {
                        break;
                    }
                }
            }
        }
        out(&[0]);
    }
}

fn unpack(b: &mut [u8]) -> Result<usize, ()> {
    let (mut from, mut to) = (0, 0);
    while from < b.len() {
        let code = b[from] as usize;
        let end = from + code;
        if code == 0 || end > b.len() {
            return Err(());
        }
        b.copy_within(from + 1..end, to);
        to += code - 1;
        from = end;
        if code < 255 && from < b.len() {
            b[to] = 0;
            to += 1;
        }
    }
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FromOven, Status, ToOven};

    type Oven = Link<FromOven, ToOven, 4>;
    type Board = Link<ToOven, FromOven, 8>;

    fn chunk(i: u32) -> ToOven {
        let data = (0..256).map(|j| (i * 31 + j * (i % 3)) as u8).collect();
        ToOven::UpdateChunk { at: i, data }
    }

    fn rng(s: &mut u32) -> u32 {
        *s ^= *s << 13;
        *s ^= *s >> 17;
        *s ^= *s << 5;
        *s
    }

    #[test]
    fn a_noisy_line_loses_and_repeats_nothing() {
        let (mut oven, mut board) = (Oven::new(7), Board::new(9));
        let (mut seed, mut next, mut got) = (0x1234_5678, 0, 0);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for now in (0..).step_by(5) {
            while next < 300 && board.send(chunk(next)).is_ok() {
                next += 1
            }
            board.poll(now, &mut |x| a.extend_from_slice(x));
            oven.poll(now, &mut |x| b.extend_from_slice(x));
            oven.tell(&FromOven::Status(Status::default()), &mut |x| b.extend_from_slice(x));
            for mut x in a.drain(..) {
                match rng(&mut seed) % 4000 {
                    0 => continue,
                    1 => x ^= 1 << (seed >> 20 & 7),
                    _ => {}
                }
                if let Some(m) = oven.receive(x) {
                    assert_eq!(m, chunk(got));
                    got += 1;
                }
            }
            for x in b.drain(..) {
                if rng(&mut seed) % 400 != 0
                    && let Some(m) = board.receive(x)
                {
                    assert!(matches!(m, FromOven::Status(_)));
                }
            }
            if got == 300 {
                break;
            }
            assert!(now < 300_000);
        }
        assert!(oven.bad_frames > 5 && board.bad_frames > 5);
    }

    #[test]
    fn a_command_to_a_silent_oven_is_dropped_not_delivered_late() {
        let mut board = Board::new(1);
        board.send(ToOven::Bake { temp: 100, secs: 60 }).unwrap();
        for now in (0..3000).step_by(10) {
            board.poll(now, &mut |_| {});
        }
        let mut oven = Oven::new(2);
        for now in (3000..9000).step_by(10) {
            board.poll(now, &mut |x| {
                for &b in x {
                    assert_eq!(oven.receive(b), None)
                }
            });
        }
        assert!(!board.alive());
    }

    #[test]
    fn a_quiet_line_stays_alive() {
        let (mut oven, mut board) = (Oven::new(1), Board::new(2));
        for now in (0..60_000).step_by(10) {
            let mut wire = Vec::new();
            board.poll(now, &mut |x| wire.extend_from_slice(x));
            oven.poll(now, &mut |_| {});
            for b in wire {
                assert_eq!(oven.receive(b), None)
            }
            assert!(oven.alive() && !board.alive());
        }
    }

    #[test]
    fn stop_goes_ahead_of_queued_messages() {
        let mut board = Board::new(1);
        let mut oven = Oven::new(2);
        for i in 0..3 {
            board.send(chunk(i)).unwrap()
        }
        board.poll(0, &mut |_| {});
        board.send_first(ToOven::Stop).unwrap();
        let mut got = Vec::new();
        for now in (120..2000).step_by(10) {
            let mut wire = Vec::new();
            board.poll(now, &mut |x| wire.extend_from_slice(x));
            got.extend(wire.iter().filter_map(|&b| oven.receive(b)));
            oven.poll(now, &mut |x| {
                for &b in x {
                    board.receive(b);
                }
            });
        }
        assert_eq!(got, [chunk(0), ToOven::Stop, chunk(1), chunk(2)]);
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut oven = Oven::new(1);
        let mut seed = 99;
        for _ in 0..400_000 {
            let r = rng(&mut seed);
            assert!(oven.receive(if r % 40 == 0 { 0 } else { (r >> 8) as u8 }).is_none());
        }
    }
}
