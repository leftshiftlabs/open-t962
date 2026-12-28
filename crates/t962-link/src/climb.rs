//! The picture during an update: a small sun climbs a mountain shaped like a
//! solder curve and lights it on the way. The app and the bootloader both draw
//! it, so one can take over from the other unseen.

/// Rows above this one don't change as the sun moves.
pub const SKY: usize = 24;
/// How far the sun and its rays reach to either side.
pub const REACH: i32 = 8;

const STARS: [(u8, u8); 15] = [
    (92, 5), (97, 18), (124, 21), (116, 17), (107, 25), (121, 32), (88, 29), (101, 34),
    (5, 33), (17, 27), (29, 36), (44, 28), (36, 44), (14, 46), (58, 26),
];

/// Where the sun stands, as a column.
pub fn place(done: u32, of: u32) -> i32 {
    4 + (done * 119 / of.max(1)) as i32
}

/// How many of 64 steps of brightness it takes to light a pixel, by row and column.
pub const BAYER: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Column `x` from top to bottom, lowest bit first. `tops` has the first row of
/// the mountain in each column.
pub fn column(tops: &[u8; 128], x: i32, sun: i32) -> u64 {
    let top = |x: i32| tops[x.clamp(0, 127) as usize] as i32;
    let here = top(x);
    // The ridge, without gaps where it's steep.
    let ridge = top(x - 1).max(here + 1);
    let mut c = 0;
    for y in here..64 {
        let level = 58 - (y - here) * 2;
        if y < ridge || x <= sun && level > BAYER[y as usize & 7][x as usize & 7] as i32 {
            c |= 1 << y
        }
    }
    for (sx, y) in STARS {
        if sx as i32 == x && (y as i32) < here - 3 {
            c |= 1 << y
        }
    }
    // The sun by distance from its middle column, with a dark ring around it.
    const RING: [u16; 8] = [0x1FFC, 0x1FFC, 0x1FFC, 0x0FF8, 0x07F0, 0x03E0, 0, 0];
    const SUN: [u16; 8] = [0x07F3, 0x07F0, 0x03E0, 0x01C0, 1 << 3, 1 << 2, 1 << 7, 1 << 7];
    let dx = (x - sun).unsigned_abs() as usize;
    if let (Some(&ring), Some(&light)) = (RING.get(dx), SUN.get(dx)) {
        let up = (top(sun) - 13).max(0);
        c = c & !((ring as u64) << up) | (light as u64) << up
    }
    c
}
