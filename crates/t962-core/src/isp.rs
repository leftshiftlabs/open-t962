//! NXP LPC213x/LPC214x ROM bootloader protocol (UM10120, "Flash memory system and programming").

pub const CRYSTAL_KHZ: &str = "11059";
pub const CODE_READ_PROTECTED: u32 = 19;

/// First RAM address the bootloader leaves free.
pub const RAM_BASE: u32 = 0x4000_0200;

/// The bootloader maps its own vectors over this many bytes at address 0.
pub const REMAPPED_LEN: usize = 64;

pub const MAX_LINE_BYTES: usize = 45;
pub const LINES_PER_CHECKSUM: usize = 20;

/// Longest encoded line, without the line ending.
pub const MAX_LINE_CHARS: usize = 1 + MAX_LINE_BYTES / 3 * 4;

/// Position-independent ARM code. Maps user flash back to address 0, sends the
/// first 64 bytes out of UART0 as raw binary, then spins until reset.
/// Source: `tools/read_vectors.s`.
pub const READ_VECTORS_STUB: [u32; 15] = include!("read_vectors.in");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub id: u32,
    pub name: &'static str,
    pub flash_kb: u32,
}

const PARTS: &[Part] = &[
    Part {
        id: 0x0002_ff01,
        name: "LPC2131",
        flash_kb: 32,
    },
    Part {
        id: 0x0002_ff11,
        name: "LPC2132",
        flash_kb: 64,
    },
    Part {
        id: 0x0002_ff12,
        name: "LPC2134",
        flash_kb: 128,
    },
    Part {
        id: 0x0002_ff23,
        name: "LPC2136",
        flash_kb: 256,
    },
    Part {
        id: 0x0002_ff25,
        name: "LPC2138",
        flash_kb: 512,
    },
    Part {
        id: 0x0402_ff01,
        name: "LPC2141",
        flash_kb: 32,
    },
    Part {
        id: 0x0402_ff11,
        name: "LPC2142",
        flash_kb: 64,
    },
    Part {
        id: 0x0402_ff12,
        name: "LPC2144",
        flash_kb: 128,
    },
    Part {
        id: 0x0402_ff23,
        name: "LPC2146",
        flash_kb: 256,
    },
    Part {
        id: 0x0402_ff25,
        name: "LPC2148",
        flash_kb: 512,
    },
];

pub fn part(id: u32) -> Option<Part> {
    PARTS.iter().copied().find(|p| p.id == id)
}

pub fn checksum(data: &[u8]) -> u32 {
    data.iter()
        .fold(0, |sum, b| sum.wrapping_add(u32::from(*b)))
}

fn encode_sextet(v: u8) -> u8 {
    if v == 0 { b'`' } else { v + 32 }
}

fn decode_char(c: u8) -> Option<u8> {
    (32..=96).contains(&c).then(|| (c - 32) & 0x3f)
}

/// Encodes up to 45 bytes and returns the number of characters written.
pub fn encode_line(data: &[u8], out: &mut [u8; MAX_LINE_CHARS]) -> usize {
    assert!(data.len() <= MAX_LINE_BYTES);
    out[0] = encode_sextet(data.len() as u8);
    let mut n = 1;
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        out[n] = encode_sextet(b[0] >> 2);
        out[n + 1] = encode_sextet((b[0] & 0x03) << 4 | b[1] >> 4);
        out[n + 2] = encode_sextet((b[1] & 0x0f) << 2 | b[2] >> 6);
        out[n + 3] = encode_sextet(b[2] & 0x3f);
        n += 4;
    }
    n
}

/// Decodes one line without its line ending. Returns the byte count, or `None` if malformed.
pub fn decode_line(line: &[u8], out: &mut [u8; MAX_LINE_BYTES]) -> Option<usize> {
    let (&first, body) = line.split_first()?;
    let len = usize::from(decode_char(first)?);
    if len == 0 || len > MAX_LINE_BYTES || body.len() != len.div_ceil(3) * 4 {
        return None;
    }
    let mut n = 0;
    for quad in body.chunks(4) {
        let s = [
            decode_char(quad[0])?,
            decode_char(quad[1])?,
            decode_char(quad[2])?,
            decode_char(quad[3])?,
        ];
        for b in [
            s[0] << 2 | s[1] >> 4,
            s[1] << 4 | s[2] >> 2,
            s[2] << 6 | s[3],
        ] {
            if n < len {
                out[n] = b;
                n += 1;
            }
        }
    }
    Some(len)
}

pub fn parse_u32(line: &[u8]) -> Option<u32> {
    core::str::from_utf8(line).ok()?.trim().parse().ok()
}

/// True when the vector table carries the checksum the boot ROM requires:
/// the eight words must sum to zero.
pub fn vectors_valid(vectors: &[u8]) -> bool {
    vectors.len() >= 32
        && vectors[..32].chunks(4).fold(0u32, |sum, w| {
            sum.wrapping_add(u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
        }) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_the_reference_line() {
        let mut out = [0; MAX_LINE_CHARS];
        let n = encode_line(b"Cat", &mut out);
        assert_eq!(&out[..n], b"#0V%T");
    }

    #[test]
    fn zero_bytes_use_backtick_not_space() {
        let mut out = [0; MAX_LINE_CHARS];
        let n = encode_line(&[0, 0, 0], &mut out);
        assert_eq!(&out[..n], b"#````");
    }

    #[test]
    fn round_trips_every_length_and_byte_value() {
        for len in 1..=MAX_LINE_BYTES {
            for seed in 0..=255u8 {
                let data: Vec<u8> = (0..len)
                    .map(|i| seed.wrapping_add((i as u8).wrapping_mul(37)))
                    .collect();
                let mut enc = [0; MAX_LINE_CHARS];
                let n = encode_line(&data, &mut enc);
                let mut dec = [0; MAX_LINE_BYTES];
                assert_eq!(decode_line(&enc[..n], &mut dec), Some(len));
                assert_eq!(&dec[..len], &data[..]);
            }
        }
    }

    #[test]
    fn rejects_damaged_lines() {
        let mut dec = [0; MAX_LINE_BYTES];
        assert_eq!(decode_line(b"", &mut dec), None);
        assert_eq!(decode_line(b"#0V%", &mut dec), None);
        assert_eq!(decode_line(b"#0V%TT", &mut dec), None);
        assert_eq!(decode_line(b"#0V\x07T", &mut dec), None);
        assert_eq!(decode_line(b"`", &mut dec), None);
    }

    #[test]
    fn identifies_the_oven_part() {
        assert_eq!(part(196370).unwrap().name, "LPC2134");
        assert_eq!(part(0), None);
    }

    #[test]
    fn checks_vector_table() {
        let mut v = [0u8; 64];
        v[..4].copy_from_slice(&0xe59f_f018u32.to_le_bytes());
        assert!(!vectors_valid(&v));
        v[0x14..0x18].copy_from_slice(&0xe59f_f018u32.wrapping_neg().to_le_bytes());
        assert!(vectors_valid(&v));
    }

    #[test]
    fn parses_replies() {
        assert_eq!(parse_u32(b"196370\r"), Some(196370));
        assert_eq!(parse_u32(b"OK"), None);
    }
}
