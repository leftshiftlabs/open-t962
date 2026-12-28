//! Which of the two firmware slots the bootloader starts. It reads two records
//! and starts the slot named by the highest counter. A slot marked `NEW` gets
//! one try: unless the firmware marks itself `VALID`, the next start goes back.

use t962_link::crc32;

pub const RECORD: usize = 32;
const NEW: u32 = 0;
const VALID: u32 = 2;
const INVALID: u32 = 3;
const ABORTED: u32 = 4;

/// The two records, one at the start of each sector.
pub type Records = [[u8; RECORD]; 2];

fn word(r: &[u8; RECORD], at: usize) -> u32 {
    u32::from_le_bytes([r[at], r[at + 1], r[at + 2], r[at + 3]])
}

fn record(count: u32, state: u32) -> [u8; RECORD] {
    let mut r = [0xff; RECORD];
    r[..4].copy_from_slice(&count.to_le_bytes());
    r[24..28].copy_from_slice(&state.to_le_bytes());
    r[28..].copy_from_slice(&crc32(u32::MAX, &count.to_le_bytes()).to_le_bytes());
    r
}

/// Counter of a record the bootloader would accept.
fn count(r: &[u8; RECORD]) -> Option<u32> {
    let n = word(r, 0);
    (n != 0 && n != u32::MAX && word(r, 28) == crc32(u32::MAX, &r[..4])).then_some(n)
}

fn slot(count: u32) -> u32 {
    (count - 1) % 2
}

/// Records to write, in order, to give the other slot its one try. The running
/// slot's record is never touched, so a power cut at any point leaves it to
/// start from.
pub fn try_other(now: &Records, running: u32) -> impl Iterator<Item = (usize, [u8; RECORD])> {
    let highest = now.iter().filter_map(count).max().unwrap_or(0);
    let usable = |r: &[u8; RECORD]| {
        count(r).is_some_and(|n| slot(n) == running) && !matches!(word(r, 24), INVALID | ABORTED)
    };
    let mine = now.iter().position(usable);
    let mut next = highest + 1;
    // After an install over USB there are no records. Slot 0 starts without one.
    let first = mine.is_none().then(|| {
        next += (slot(next) != running) as u32;
        let r = record(next, VALID);
        next += 1;
        (0, r)
    });
    next += (slot(next) == running) as u32;
    let second = (1 - mine.unwrap_or(0), record(next, NEW));
    first.into_iter().chain([second])
}

/// The running slot's record when it still has to prove itself, and what to
/// replace it with once it has.
pub fn on_trial(now: &Records, running: u32) -> Option<(usize, [u8; RECORD])> {
    let i = now.iter().position(|r| {
        count(r).is_some_and(|n| slot(n) == running) && !matches!(word(r, 24), VALID | INVALID | ABORTED | u32::MAX)
    })?;
    Some((i, record(word(&now[i], 0), VALID)))
}

/// Gives up on the running slot, so the bootloader starts the other one. If the
/// power fails while this is written, it starts the other one too.
pub fn go_back(now: &Records, running: u32) -> Option<(usize, [u8; RECORD])> {
    let i = now.iter().position(|r| count(r).is_some_and(|n| slot(n) == running))?;
    Some((i, record(word(&now[i], 0), ABORTED)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PENDING: u32 = 1;
    const EMPTY: [u8; RECORD] = [0xff; RECORD];

    /// What ESP-IDF's bootloader does with rollback on.
    fn start(r: &mut Records) -> u32 {
        for r in r.iter_mut() {
            if count(r).is_some() && word(r, 24) == PENDING {
                r[24..28].copy_from_slice(&ABORTED.to_le_bytes())
            }
        }
        let good = |r: &[u8; RECORD]| count(r).filter(|_| !matches!(word(r, 24), INVALID | ABORTED));
        let Some(i) = (0..2).filter(|&i| good(&r[i]).is_some()).max_by_key(|&i| good(&r[i])) else {
            return 0;
        };
        if word(&r[i], 24) == NEW {
            r[i][24..28].copy_from_slice(&PENDING.to_le_bytes())
        }
        slot(word(&r[i], 0))
    }

    fn update(r: &mut Records, running: u32) {
        for (i, new) in try_other(&r.clone(), running) {
            // Power can fail after the sector is erased.
            let mut cut = *r;
            cut[i] = EMPTY;
            assert_eq!(start(&mut cut), running);
            r[i] = new;
        }
    }

    #[test]
    fn records_match_what_the_bootloader_expects() {
        assert_eq!(word(&record(1, VALID), 28), 0x4743_989a);
    }

    #[test]
    fn a_slot_can_give_up_after_it_was_kept() {
        let mut r = [EMPTY; 2];
        let mut running = start(&mut r);
        for back in [true, false, true, true, false, false, true] {
            update(&mut r, running);
            let new = start(&mut r);
            let (i, valid) = on_trial(&r, new).expect("on trial");
            r[i] = valid;
            assert_eq!(start(&mut r), new);
            if back {
                let (i, gone) = go_back(&r, new).expect("a record");
                let mut cut = r;
                cut[i] = EMPTY;
                assert_eq!(start(&mut cut), running);
                r[i] = gone;
                assert_eq!(start(&mut r), running);
                assert_eq!(on_trial(&r, running), None, "the old one needs no trial");
            } else {
                running = new
            }
        }
    }

    #[test]
    fn a_new_slot_gets_one_try_and_updates_keep_working_after_a_bad_one() {
        let mut r = [EMPTY; 2];
        let mut running = start(&mut r);
        assert_eq!((running, on_trial(&r, 0)), (0, None));
        for good in [false, false, true, true, false, true, false, false, true] {
            update(&mut r, running);
            assert_eq!(start(&mut r), 1 - running);
            let (i, valid) = on_trial(&r, 1 - running).expect("on trial");
            if good {
                r[i] = valid;
                running = 1 - running;
                assert_eq!(on_trial(&r, running), None);
            }
            for _ in 0..3 {
                assert_eq!(start(&mut r), running);
            }
        }
    }
}
