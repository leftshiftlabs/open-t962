use crate::{FromOven, Vec, crc16};

pub const PAGES: usize = 8;
pub const PAGE: usize = 128;
const TILE: usize = 16;
const TILES: usize = PAGE / TILE;
/// The board repeats its request while someone looks.
const WATCH_MS: u32 = 2500;

/// Sends the oven's screen to the board while someone looks at it there: only
/// the parts that changed, a little at a time, because the line is slow.
pub struct Mirror {
    /// Checksum of each tile as last sent, 0 for one to send whatever it holds.
    /// A copy of the picture would take too much of the oven's memory.
    sums: [[u16; TILES]; PAGES],
    asked: Option<u32>,
    page: usize,
    stale: usize,
}

impl Mirror {
    pub const fn new() -> Self {
        Mirror { sums: [[0; TILES]; PAGES], asked: None, page: 0, stale: 0 }
    }

    /// The board wants the screen, or all of it again.
    pub fn watch(&mut self, all: bool, now: u32) {
        self.asked = Some(now);
        if all {
            self.sums = [[0; TILES]; PAGES];
        } else {
            // Nothing says whether a part arrived, so each is sent again now and then.
            self.sums[self.stale] = [0; TILES];
            self.stale = (self.stale + 1) % PAGES;
        }
    }

    /// The next part to send, if anything changed.
    pub fn next(&mut self, px: &[[u8; PAGE]; PAGES], now: u32) -> Option<FromOven> {
        if self.asked.is_none_or(|t| now.wrapping_sub(t) >= WATCH_MS) {
            self.asked = None;
            return None;
        }
        for _ in 0..PAGES {
            let page = self.page;
            self.page = (page + 1) % PAGES;
            let (mut tiles, mut data) = (0, Vec::new());
            for (i, t) in px[page].chunks_exact(TILE).enumerate() {
                let sum = crc16(t) | 1;
                if self.sums[page][i] != sum {
                    self.sums[page][i] = sum;
                    tiles |= 1 << i;
                    let _ = data.extend_from_slice(t);
                }
            }
            if tiles != 0 {
                return Some(FromOven::Screen { page: page as u8, tiles, data });
            }
        }
        None
    }
}

impl Default for Mirror {
    fn default() -> Self {
        Self::new()
    }
}

/// Puts a part that arrived into `px`. Gives whether it was the whole page.
pub fn place(px: &mut [u8], page: u8, tiles: u8, data: &[u8]) -> bool {
    let Some(row) = px.chunks_exact_mut(PAGE).nth(page as usize) else {
        return false;
    };
    let wanted = row.chunks_exact_mut(TILE).enumerate().filter(|(i, _)| tiles >> i & 1 != 0);
    for ((_, to), from) in wanted.zip(data.chunks_exact(TILE)) {
        to.copy_from_slice(from)
    }
    tiles == 0xff && data.len() == PAGE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(m: &mut Mirror, px: &[[u8; PAGE]; PAGES], out: &mut [u8], now: u32) -> (usize, usize) {
        let (mut parts, mut bytes) = (0, 0);
        while let Some(FromOven::Screen { page, tiles, data }) = m.next(px, now) {
            place(out, page, tiles, &data);
            parts += 1;
            bytes += data.len();
        }
        (parts, bytes)
    }

    #[test]
    fn only_what_changed_is_sent_and_only_while_watched() {
        let (mut m, mut px, mut out) = (Mirror::new(), [[0; PAGE]; PAGES], [9; PAGE * PAGES]);
        assert_eq!(m.next(&px, 0), None);
        m.watch(true, 0);
        assert_eq!(take(&mut m, &px, &mut out, 10), (8, 1024));
        assert_eq!(take(&mut m, &px, &mut out, 20), (0, 0));
        (px[3][0], px[3][127], px[7][40]) = (1, 2, 3);
        assert_eq!(take(&mut m, &px, &mut out, 30), (2, 48));
        assert_eq!(out[..], px.concat()[..]);
        px[0][0] = 1;
        assert_eq!(m.next(&px, 3000), None);
    }

    #[test]
    fn a_lost_part_comes_again() {
        let (mut m, px, mut out) = (Mirror::new(), [[5; PAGE]; PAGES], [0; PAGE * PAGES]);
        m.watch(true, 0);
        while m.next(&px, 0).is_some() {}
        for i in 1..=PAGES as u32 {
            m.watch(false, i * 500);
            assert_eq!(take(&mut m, &px, &mut out, i * 500), (1, 128));
        }
        assert_eq!(out[..], px.concat()[..]);
        assert!(!place(&mut out, 8, 255, &[0; 128]));
    }
}
