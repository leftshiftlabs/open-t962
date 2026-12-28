//! Settings and curves in flash. Eight records take turns over two sectors, so
//! the last good one survives a power cut while the next is written.

use t962_link::{Curve, SETTINGS, SLOTS, UNIT, crc32};
use t962_oven::flash::{self, PAGE, Page};
use t962_ui::App;

const START: u32 = 0x2000;
const RECORDS: u32 = 8;
const SIZE: usize = 1024;
const HEAD: usize = 12;
const MAGIC: [u8; 4] = *b"SET1";

type Contents = ([i16; SETTINGS], (u16, u16), [Option<Curve>; SLOTS]);

pub struct Saved {
    place: u32,
    count: u32,
    crc: u32,
}

fn word(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

impl Saved {
    /// Finds the newest good record and gives it to the panel.
    #[inline(never)]
    pub fn load(app: &mut App) -> Self {
        let mut best = Saved { place: RECORDS - 1, count: 0, crc: 0 };
        for place in 0..RECORDS {
            let r = flash::read(START + place * SIZE as u32, SIZE);
            let (count, crc) = (word(r, 4), word(r, 8));
            if r[..4] == MAGIC && count > best.count && crc32(count, &r[HEAD..]) == crc {
                best = Saved { place, count, crc };
            }
        }
        if best.count > 0 {
            let r = flash::read(START + best.place * SIZE as u32, SIZE);
            if let Ok(((settings, bake, slots), rest)) = postcard::take_from_bytes::<Contents>(&r[HEAD..]) {
                app.settings[..SETTINGS].copy_from_slice(&settings.map(|v| v as i32));
                // Records from before 0.2 end here, with 0xFF.
                app.settings[UNIT] = (rest.first() == Some(&1)) as i32;
                (app.bake_temp, app.bake_secs) = (bake.0 as i32, bake.1 as i32);
                app.slots = slots.map(|c| c.filter(Curve::valid));
                // Records from before 0.2.6 have 0xFF here.
                app.choose(rest.get(1).copied().unwrap_or(0xFF));
            }
        }
        best
    }

    /// Writes a new record if anything changed. Takes up to half a second with
    /// interrupts off, so never call it during a run. Kept out of `main`, which
    /// would otherwise hold its buffer on the stack all the time.
    #[inline(never)]
    pub fn update(&mut self, app: &App) {
        let mut record = [const { Page([0xFF; PAGE]) }; SIZE / PAGE];
        let bytes = unsafe { &mut *record.as_mut_ptr().cast::<[u8; SIZE]>() };
        let bake = (app.bake_temp as u16, app.bake_secs as u16);
        let settings: [i16; SETTINGS] = core::array::from_fn(|i| app.settings[i] as i16);
        let contents = ((settings, bake, &app.slots), app.fahrenheit(), app.chosen());
        if postcard::to_slice(&contents, &mut bytes[HEAD..]).is_err() {
            return;
        }
        // `to_slice` leaves the rest as it was, so equal contents give equal bytes.
        if self.count > 0 && crc32(self.count, &bytes[HEAD..]) == self.crc {
            return;
        }
        let count = self.count + 1;
        let crc = crc32(count, &bytes[HEAD..]);
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4..8].copy_from_slice(&count.to_le_bytes());
        bytes[8..12].copy_from_slice(&crc.to_le_bytes());

        let place = (self.place + 1) % RECORDS;
        let at = START + place * SIZE as u32;
        if flash::starts_sector(at) && flash::erase(flash::sector(at), flash::sector(at)).is_err() {
            return;
        }
        for (i, page) in record.iter().enumerate().rev() {
            if flash::write(at + (i * PAGE) as u32, page).is_err() {
                break;
            }
        }
        // After a failed write the next try goes to the next place.
        *self = Saved { place, count, crc };
    }
}
