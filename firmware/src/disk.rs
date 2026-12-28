//! Everything kept in the board's flash: stored records, the spare firmware
//! slot, and the oven firmware waiting to go across.

use alloc::{string::String, vec, vec::Vec};
use core::cell::RefCell;
use core::ops::Range;

use embassy_futures::block_on;
use embedded_storage_async::nor_flash::{
    ErrorType, MultiwriteNorFlash, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};
use esp_bootloader_esp_idf::partitions::{PARTITION_TABLE_MAX_LEN, read_partition_table};
use esp_hal::{Blocking, flash::Flash};
use sequential_storage::cache::{Cache, Uncached};
use sequential_storage::map::{MapConfig, MapStorage};
use t962_link::{
    crc32,
    image::{HEADER, Header},
};
use t962_portal::{
    Change, Staging,
    slots::{self, Records},
};

pub const SECTOR: usize = 4096;
const BLOCK: u32 = 65536;
const NO_SPARE: &str = "The board can't tell which firmware it is running.";

pub struct Disk {
    flash: Flash<'static, Blocking>,
    store: Range<u32>,
    oven: Range<u32>,
    otadata: u32,
    /// Which of the two firmware slots is running.
    pub running: u32,
    /// The other one. `None` if the running one isn't known, so it's never overwritten.
    spare: Option<Range<u32>>,
    /// Header of the oven firmware in flash, once it has been checked.
    staged: Option<Header>,
}

type Map<'a> = MapStorage<String, Area<'a>, Cache<Uncached, Uncached, Uncached, String>>;
type Result<T, E = &'static str> = core::result::Result<T, E>;

impl Disk {
    pub fn new(mut flash: Flash<'static, Blocking>) -> Result<Self> {
        let mut buf = vec![0; PARTITION_TABLE_MAX_LEN];
        let table = read_partition_table(&mut flash, &mut buf).map_err(|_| "no partition table")?;
        let running = table.booted_partition().ok().flatten().map(|p| p.offset());
        let find = |want: &dyn Fn(&str, u32) -> bool| {
            let p = table.iter().find(|p| want(p.label_as_str(), p.offset()));
            p.map(|p| p.offset()..p.offset() + p.len())
        };
        let named = |n| find(&|label, _| label == n).ok_or("a partition is missing");
        let (store, oven) = (named("store")?, named("oven")?);
        let first = named("ota_0")?;
        let on_second = running == Some(named("ota_1")?.start);
        let spare = running.map(|_| if on_second { first } else { named("ota_1").unwrap_or_default() });
        let otadata = named("otadata")?.start;
        let mut disk = Disk {
            flash,
            store,
            oven,
            otadata,
            running: on_second as u32,
            spare,
            staged: None,
        };
        disk.staged = disk.check_oven().ok();
        Ok(disk)
    }

    fn read(&mut self, mut at: u32, mut out: &mut [u8]) -> Result<()> {
        let mut page = [0u32; 64];
        while !out.is_empty() {
            let skip = at as usize % 4;
            let n = out.len().min(256 - skip);
            let words = &mut page[..(skip + n).div_ceil(4)];
            self.flash
                .read(at - skip as u32, words)
                .map_err(|_| "flash read failed")?;
            for (i, b) in out[..n].iter_mut().enumerate() {
                *b = words[(skip + i) / 4].to_le_bytes()[(skip + i) % 4];
            }
            at += n as u32;
            out = &mut out[n..];
        }
        Ok(())
    }

    fn write(&mut self, at: u32, data: &[u8]) -> Result<()> {
        for (i, part) in data.chunks(256).enumerate() {
            let mut page = [u32::MAX; 64];
            for (w, b) in page.iter_mut().zip(part.chunks(4)) {
                let mut word = [0xff; 4];
                word[..b.len()].copy_from_slice(b);
                *w = u32::from_le_bytes(word);
            }
            // SAFETY: only partitions that hold no running code are written.
            unsafe {
                self.flash
                    .write(at + i as u32 * 256, &page[..part.len().div_ceil(4)])
            }
            .map_err(|_| "flash write failed")?;
        }
        Ok(())
    }

    fn erase(&mut self, from: u32, to: u32) -> Result<()> {
        // SAFETY: as in `write`.
        unsafe { self.flash.erase(from, to) }.map_err(|_| "flash erase failed")
    }

    /// Writes the next sector of a firmware file. Every file starts at 0.
    pub fn put(&mut self, board: bool, at: u32, data: &[u8]) -> Result<()> {
        if !board {
            self.staged = None;
        }
        let area = if board { self.spare.as_ref().ok_or(NO_SPARE)? } else { &self.oven };
        let start = area.start + at;
        if start + data.len() as u32 > area.end {
            return Err("the file is too large");
        }
        // Erasing a whole block takes little longer than one sector of it.
        if at.is_multiple_of(BLOCK) {
            self.erase(start, start + BLOCK)?;
        }
        self.write(start, data)
    }

    /// Checks the board firmware waiting in the spare slot.
    pub fn check_board(&mut self) -> Result<()> {
        let spare = self.spare.as_ref().ok_or(NO_SPARE)?.start;
        let mut buf = vec![0; PARTITION_TABLE_MAX_LEN];
        let table = read_partition_table(&mut self.flash, &mut buf).map_err(|_| "no partition table")?;
        let slot = table.iter().find(|p| p.offset() == spare).ok_or("a partition is missing")?;
        slot.sha256(&mut self.flash).map(|_| ()).map_err(|_| "damaged")
    }

    fn records(&mut self) -> Result<Records> {
        let mut r = Records::default();
        for (i, r) in r.iter_mut().enumerate() {
            self.read(self.otadata + (i * SECTOR) as u32, r)?
        }
        Ok(r)
    }

    fn write_record(&mut self, i: usize, r: &[u8]) -> Result<()> {
        let at = self.otadata + (i * SECTOR) as u32;
        self.erase(at, at + SECTOR as u32)?;
        self.write(at, r)
    }

    /// Lets the bootloader try the spare slot once.
    pub fn start_other(&mut self) -> Result<()> {
        let now = self.records()?;
        for (i, r) in slots::try_other(&now, self.running) {
            self.write_record(i, &r)?
        }
        Ok(())
    }

    /// Whether this firmware goes back to the old one unless it is confirmed.
    pub fn on_trial(&mut self) -> bool {
        self.records().is_ok_and(|r| slots::on_trial(&r, self.running).is_some())
    }

    /// Has the bootloader start the other slot from now on.
    pub fn go_back(&mut self) {
        if let Ok(now) = self.records()
            && let Some((i, r)) = slots::go_back(&now, self.running)
        {
            let _ = self.write_record(i, &r);
        }
    }

    /// This firmware works.
    pub fn confirm(&mut self) {
        if let Ok(now) = self.records()
            && let Some((i, r)) = slots::on_trial(&now, self.running)
        {
            let _ = self.write_record(i, &r);
        }
    }

    /// Checks the oven firmware in flash.
    pub fn check_oven(&mut self) -> Result<Header> {
        let mut buf = [0; 256];
        let start = self.oven.start;
        self.read(start, &mut buf[..HEADER])?;
        let h = Header::parse(&buf[..HEADER]).map_err(|_| "damaged")?;
        let (mut at, mut crc) = (0, 0);
        while at < h.len {
            let n = (h.len - at).min(256);
            self.read(start + HEADER as u32 + at, &mut buf[..n as usize])?;
            crc = crc32(crc, &buf[..n as usize]);
            at += n;
        }
        if crc != h.crc {
            return Err("damaged");
        }
        self.staged = Some(h);
        Ok(h)
    }

    fn map(&mut self) -> Map<'_> {
        let range = self.store.clone();
        MapStorage::new(Area(self), MapConfig::new(range), Cache::new_uncached())
    }

    /// Reads every stored record, oldest first.
    pub fn load(&mut self, mut each: impl FnMut(&str, &[u8])) {
        for tries in 1.. {
            let mut buf = vec![0; SECTOR];
            let ok = block_on(async {
                let mut map = self.map();
                let mut items = map.fetch_all_items(&mut buf).await?;
                let mut buf = vec![0; SECTOR];
                while let Some((k, v)) = items.next::<&[u8]>(&mut buf).await? {
                    each(&k, v.get(1..).unwrap_or(&[]));
                }
                Ok(())
            });
            let Err(e) = ok else { return };
            esp_println::println!("Stored records can't be read: {e:?}");
            if tries == 3 {
                // The Wi-Fi password is in there too, so only what is beyond repair goes.
                if matches!(e, sequential_storage::Error::Corrupted { .. }) {
                    let _ = block_on(self.map().erase_all());
                }
                return;
            }
        }
    }

    /// Reads one stored record.
    pub fn fetch(&mut self, key: &str) -> Option<Vec<u8>> {
        let mut buf = vec![0; SECTOR];
        let mut map = self.map();
        let v = block_on(map.fetch_item::<&[u8]>(&mut buf, &key.into())).ok()??;
        Some(v.get(1..)?.to_vec())
    }

    pub fn save(&mut self, c: Change) {
        let mut buf = vec![0; SECTOR];
        let ok = block_on(async {
            let mut map = self.map();
            let Some(v) = c.value else {
                return map.remove_item(&mut buf, &c.key).await;
            };
            // The length can't be 0, so each record starts with a spare byte.
            let v: Vec<u8> = core::iter::once(1).chain(v).collect();
            if map.fetch_item::<&[u8]>(&mut buf, &c.key).await? == Some(&v[..]) {
                return Ok(());
            }
            map.store_item(&mut buf, &c.key, &&v[..]).await
        });
        if let Err(e) = ok {
            esp_println::println!("Couldn't store {}: {e:?}", c.key);
        }
    }
}

/// The oven firmware waiting in flash.
pub struct Staged<'a>(pub &'a RefCell<Disk>);

impl Staging for Staged<'_> {
    fn read(&mut self, at: u32, buf: &mut [u8]) {
        let mut d = self.0.borrow_mut();
        let start = d.oven.start + HEADER as u32;
        // The oven checks the whole program, so a failed read can't go unnoticed.
        let _ = d.read(start + at, buf);
    }

    fn header(&self) -> Option<Header> {
        self.0.borrow().staged
    }
}

struct Area<'a>(&'a mut Disk);

#[derive(Debug)]
struct Failed;

impl NorFlashError for Failed {
    fn kind(&self) -> NorFlashErrorKind {
        NorFlashErrorKind::Other
    }
}

impl ErrorType for Area<'_> {
    type Error = Failed;
}

impl ReadNorFlash for Area<'_> {
    const READ_SIZE: usize = 1;

    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Failed> {
        self.0.read(offset, bytes).map_err(|_| Failed)
    }

    fn capacity(&self) -> usize {
        self.0.flash.capacity()
    }
}

impl NorFlash for Area<'_> {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Failed> {
        self.0.erase(from, to).map_err(|_| Failed)
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Failed> {
        self.0.write(offset, bytes).map_err(|_| Failed)
    }
}

impl MultiwriteNorFlash for Area<'_> {}
