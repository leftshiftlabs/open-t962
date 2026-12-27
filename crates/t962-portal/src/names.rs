//! Answers name lookups: `t962.local` on the home network, and every name on
//! the phone setup network, so phones open the setup page by themselves.

use alloc::vec::Vec;

const A: u16 = 1;
const ANY: u16 = 255;

fn word(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

/// Walks one name. Returns where it ends and whether it is `want`.
fn name(b: &[u8], start: usize, want: &str) -> Option<(usize, bool)> {
    let (mut at, mut end) = (start, None);
    let mut labels = want.split('.');
    let mut same = true;
    // A name has at most 127 labels, so more means the pointers go in circles.
    for _ in 0..128 {
        let n = *b.get(at)? as usize;
        match n {
            0 => return Some((end.unwrap_or(at + 1), same && labels.next().is_none())),
            0xc0.. => {
                end.get_or_insert(at + 2);
                at = (n & 0x3f) << 8 | *b.get(at + 1)? as usize;
            }
            64.. => return None,
            _ => {
                let label = b.get(at + 1..at + 1 + n)?;
                same &= labels.next().is_some_and(|l| l.as_bytes().eq_ignore_ascii_case(label));
                at += 1 + n;
            }
        }
    }
    None
}

fn is_query(b: &[u8]) -> Option<()> {
    (word(b, 2)? & 0xf800 == 0 && word(b, 4)? > 0).then_some(())
}

/// Replies to a plain DNS query with our own address, whatever the name.
pub fn everything(query: &[u8], ip: [u8; 4]) -> Option<Vec<u8>> {
    is_query(query)?;
    let (end, _) = name(query, 12, "")?;
    let kind = word(query, end)?;
    let mut out = query.get(..end + 4)?.to_vec();
    out[2..12].copy_from_slice(&[0x81, 0x80, 0, 1, 0, (kind == A) as u8, 0, 0, 0, 0]);
    if kind == A {
        out.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4]);
        out.extend(ip);
    }
    Some(out)
}

/// Replies to a multicast query if one of its questions is for `host.local`.
pub fn local(query: &[u8], host: &str, ip: [u8; 4]) -> Option<Vec<u8>> {
    is_query(query)?;
    let mut at = 12;
    for _ in 0..word(query, 4)? {
        let full = alloc::format!("{host}.local");
        let (end, ours) = name(query, at, &full)?;
        if ours {
            return Some(match word(query, end)? {
                A | ANY => announce(host, ip),
                _ => only_a(host),
            });
        }
        at = end + 4;
    }
    None
}

/// Says that `host.local` is us.
pub fn announce(host: &str, ip: [u8; 4]) -> Vec<u8> {
    let mut out = opening(host);
    out.extend([0, 1, 0x80, 1, 0, 0, 0, 120, 0, 4]);
    out.extend(ip);
    out
}

/// Says that `host.local` has an IPv4 address and nothing else. Without this,
/// a computer waits 5 seconds for an IPv6 address before it connects.
fn only_a(host: &str) -> Vec<u8> {
    let mut out = opening(host);
    out.extend([0, 47, 0x80, 1, 0, 0, 0, 120, 0, 5, 0xc0, 12, 0, 1, 0x40]);
    out
}

fn opening(host: &str) -> Vec<u8> {
    let mut out = alloc::vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    for label in [host, "local"] {
        out.push(label.len() as u8);
        out.extend(label.as_bytes());
    }
    out.push(0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const IP: [u8; 4] = [192, 168, 4, 1];

    fn query(id: u8, names: &[(&str, u16)]) -> Vec<u8> {
        let mut q = vec![0, id, 0, 0, 0, names.len() as u8, 0, 0, 0, 0, 0, 0];
        for (n, kind) in names {
            for l in n.split('.') {
                q.push(l.len() as u8);
                q.extend(l.as_bytes());
            }
            q.push(0);
            q.extend(kind.to_be_bytes());
            q.extend([0, 1]);
        }
        q
    }

    #[test]
    fn phones_are_sent_here_for_any_name() {
        let q = query(7, &[("captive.apple.com", A)]);
        let r = everything(&q, IP).unwrap();
        assert_eq!((r[1], r[7]), (7, 1));
        assert!(r.ends_with(&[0, 4, 192, 168, 4, 1]));
        let six = everything(&query(7, &[("captive.apple.com", 28)]), IP).unwrap();
        assert_eq!(six[7], 0);
    }

    #[test]
    fn only_our_own_local_name_is_answered() {
        assert!(local(&query(0, &[("printer.local", A), ("T962.local", A)]), "t962", IP).is_some());
        for other in ["printer.local", "t962.local.example", "t962", "xt962.local"] {
            assert!(local(&query(0, &[(other, A)]), "t962", IP).is_none(), "{other}");
        }
        assert!(local(&announce("t962", IP), "t962", IP).is_none());
        let six = local(&query(0, &[("t962.local", 28)]), "t962", IP).unwrap();
        assert_eq!(six[24..26], [0, 47]);
    }

    #[test]
    fn broken_packets_are_ignored() {
        let q = query(0, &[("t962.local", A)]);
        for n in 0..q.len() - 4 {
            assert!(local(&q[..n], "t962", IP).is_none());
            assert!(everything(&q[..n], IP).is_none());
        }
        let mut circle = query(0, &[("t962.local", A)]);
        circle[12..14].copy_from_slice(&[0xc0, 12]);
        assert!(local(&circle, "t962", IP).is_none());
    }
}
