//! Gets new releases from GitHub.
//!
//! The connection is encrypted because GitHub insists on it, but the server's
//! certificate isn't checked. What counts is the signature on the release, which
//! covers every file in it. A false server can only make an update fail.

use alloc::{format, string::String, vec, vec::Vec};

use embassy_net::{IpEndpoint, Stack, dns::DnsQueryType, tcp::TcpSocket};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_io_async::Write as _;
use embedded_tls::{Aes128GcmSha256, CryptoProvider, TlsConfig, TlsConnection, TlsContext};
use esp_hal::rng::Rng;
use esp_println::println;
use rand_core::{CryptoRng, CryptoRngCore, RngCore};
use sha2::{Digest, Sha256};
use t962_portal::{
    Fetch, Package,
    release::{File, MANIFEST_MAX, Release},
    sniff,
};

use crate::{Board, disk::SECTOR, export, web::Busy};

pub const WAIT: Duration = Duration::from_secs(15);
/// The largest record a server may send, and room to unpack it.
pub const RECORD: usize = 16640;
pub const ROOM: usize = 48 * 1024;

pub type Result<T, E = &'static str> = core::result::Result<T, E>;

/// The hardware's random numbers. True random while the radio is on.
struct Dice(Rng);

impl RngCore for Dice {
    fn next_u32(&mut self) -> u32 {
        self.0.random()
    }

    fn next_u64(&mut self) -> u64 {
        (self.next_u32() as u64) << 32 | self.next_u32() as u64
    }

    fn fill_bytes(&mut self, out: &mut [u8]) {
        for part in out.chunks_mut(4) {
            part.copy_from_slice(&self.next_u32().to_le_bytes()[..part.len()])
        }
    }

    fn try_fill_bytes(&mut self, out: &mut [u8]) -> core::result::Result<(), rand_core::Error> {
        self.fill_bytes(out);
        Ok(())
    }
}

impl CryptoRng for Dice {}

impl CryptoProvider for Dice {
    type CipherSuite = Aes128GcmSha256;
    type Signature = [u8; 0];

    fn rng(&mut self) -> impl CryptoRngCore {
        self
    }
}

#[embassy_executor::task]
pub async fn run(board: &'static Board, home: Stack<'static>) {
    loop {
        Timer::after_millis(250).await;
        let wanted = board.hub.borrow_mut().to_fetch();
        match wanted {
            Some(Fetch::Check(url)) => {
                let found = check(home, &url).await;
                match &found {
                    Ok(r) => println!("Latest release: {:?}", r.version),
                    Err(e) => println!("Checking for a release failed: {e}"),
                }
                board.hub.borrow_mut().checked(found)
            }
            Some(Fetch::Install { release, board: ours, oven }) => {
                match install(board, home, &release, ours, oven).await {
                    Ok(()) if ours => crate::restart(board).await,
                    Ok(()) => {}
                    Err(e) => {
                        println!("Update failed: {e}");
                        board.hub.borrow_mut().not_installed(format!("The update wasn't installed. {e}"))
                    }
                }
            }
            None => {}
        }
        // Here, so it never needs memory for a secure connection while a
        // download has one.
        let readings = board.hub.borrow_mut().to_send();
        if let Some(p) = readings {
            let answer = export::send(home, &p).await;
            drop(p);
            board.hub.borrow_mut().sent(answer)
        }
    }
}

async fn check(home: Stack<'static>, url: &str) -> Result<Release> {
    let mut text = Vec::new();
    get(home, url, &mut |b| {
        text.extend_from_slice(b);
        if text.len() > MANIFEST_MAX { Err("The release is described in a way this version doesn't know.") } else { Ok(()) }
    })
    .await?;
    Release::open(&text).ok_or("The release isn't signed by this project.")
}

async fn install(board: &Board, home: Stack<'static>, r: &Release, ours: bool, oven: bool) -> Result<()> {
    if board.updating.replace(true) {
        return Err("Another update is being installed.");
    }
    let _busy = Busy(board);
    let total = ours as u32 * r.board.size + oven as u32 * r.oven.size;
    let mut before = 0;
    for (f, for_board) in [(&r.oven, false), (&r.board, true)] {
        if !(if for_board { ours } else { oven }) {
            continue;
        }
        let mut tries = 0;
        while let Err(e) = download(board, home, r, f, for_board, before, total).await {
            println!("{}: {e}", f.name);
            tries += 1;
            if tries == 3 {
                return Err(e);
            }
            Timer::after_secs(2).await;
        }
        before += f.size;
    }
    if oven {
        let h = board.disk.borrow_mut().check_oven()?;
        if h.version != r.version {
            return Err("The oven's file has the wrong version.");
        }
    }
    if ours {
        board.disk.borrow_mut().check_board()?;
    }
    // Saved before the switch, so the new firmware knows it is on trial.
    board.hub.borrow_mut().downloaded(ours, oven);
    crate::save(board);
    if ours {
        board.disk.borrow_mut().start_other()?;
    }
    Ok(())
}

async fn download(
    board: &Board,
    home: Stack<'static>,
    r: &Release,
    f: &File,
    for_board: bool,
    before: u32,
    total: u32,
) -> Result<()> {
    let begun = Instant::now();
    let mut hash = Sha256::new();
    let mut sector = Vec::with_capacity(SECTOR);
    let mut at = 0u32;
    let mut store = |sector: &mut Vec<u8>| {
        if at == 0 && matches!(sniff(sector)?, Package::Board) != for_board {
            return Err("The release has its files mixed up.");
        }
        board.disk.borrow_mut().put(for_board, at, sector)?;
        at += sector.len() as u32;
        sector.clear();
        let done = (before + at) as u64 * 100 / total.max(1) as u64;
        board.hub.borrow_mut().downloading(done.min(100) as u8);
        Ok(())
    };
    let mut size = 0;
    get(home, &r.url(f), &mut |mut b| {
        size += b.len() as u32;
        if size > f.size {
            return Err("The file is longer than it should be.");
        }
        hash.update(b);
        while !b.is_empty() {
            let n = b.len().min(SECTOR - sector.len());
            sector.extend_from_slice(&b[..n]);
            b = &b[n..];
            if sector.len() == SECTOR {
                store(&mut sector)?
            }
        }
        Ok(())
    })
    .await?;
    if !sector.is_empty() {
        store(&mut sector)?
    }
    if size != f.size || hash.finalize()[..] != f.sha256 {
        return Err("The file arrived damaged.");
    }
    println!("{}: {} KB in {} ms", f.name, size / 1024, begun.elapsed().as_millis());
    Ok(())
}

/// Hands the file at `url` to `each`, a piece at a time.
async fn get(home: Stack<'static>, url: &str, each: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    if esp_alloc::HEAP.free() < ROOM {
        return Err("The Wi-Fi board is short of memory. Restart it and try again.");
    }
    let mut url = String::from(url);
    let (mut records, mut out) = (vec![0; RECORD], vec![0; 4096]);
    let (mut rx, mut tx) = (vec![0; 8192], vec![0; 2048]);
    // GitHub answers with another address twice before it sends a file.
    for _ in 0..5 {
        let mut socket = TcpSocket::new(home, &mut rx, &mut tx);
        socket.set_timeout(Some(WAIT));
        match ask(home, &mut socket, &mut records, &mut out, &url, each).await? {
            Some(next) => url = next,
            None => return Ok(()),
        }
    }
    Err("GitHub sent the board in circles.")
}

/// Encrypts a connection. The server's certificate isn't checked.
pub async fn secure<'a, 'b>(
    socket: &'a mut TcpSocket<'b>,
    records: &'a mut [u8],
    out: &'a mut [u8],
    host: &str,
) -> Option<TlsConnection<'a, &'a mut TcpSocket<'b>, Aes128GcmSha256>> {
    let config = TlsConfig::new().with_server_name(host).enable_rsa_signatures();
    let mut tls = TlsConnection::new(socket, records, out);
    match with_timeout(WAIT, tls.open(TlsContext::new(&config, Dice(Rng::new())))).await {
        Ok(Ok(())) => Some(tls),
        other => {
            println!("TLS: {other:?}");
            None
        }
    }
}

/// One request. Returns the address to try next, if the server gives one.
async fn ask(
    home: Stack<'static>,
    socket: &mut TcpSocket<'_>,
    records: &mut [u8],
    out: &mut [u8],
    url: &str,
    each: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<Option<String>> {
    const LOST: &str = "The connection to GitHub was lost.";
    let (host, path) = url
        .strip_prefix("https://")
        .and_then(|u| u.split_once('/'))
        .ok_or("GitHub sent an address that makes no sense.")?;
    let ip = with_timeout(WAIT, home.dns_query(host, DnsQueryType::A)).await;
    let ip = *ip.ok().and_then(|r| r.ok()).as_ref().and_then(|r| r.first()).ok_or("GitHub can't be found. Is there internet?")?;
    socket.connect(IpEndpoint::new(ip, 443)).await.map_err(|_| "GitHub doesn't answer.")?;
    let mut tls = secure(socket, records, out, host).await.ok_or("No secure connection to GitHub.")?;
    let ask = async {
        for part in ["GET /", path, " HTTP/1.1\r\nHost: ", host, "\r\nUser-Agent: open-t962\r\nConnection: close\r\n\r\n"] {
            tls.write_all(part.as_bytes()).await?
        }
        tls.flush().await
    };
    with_timeout(WAIT, ask).await.map_err(|_| LOST)?.map_err(|_| LOST)?;

    let mut head = t962_portal::release::Answer::default();
    let mut left = None;
    loop {
        let mut got = match with_timeout(WAIT, tls.read_buffered()).await.map_err(|_| LOST)? {
            Ok(b) => b,
            Err(_) if left.is_none() => return Err(LOST),
            Err(_) => break,
        };
        let mut b = got.pop_all();
        if left.is_none() {
            match head.read(b)? {
                Some(rest) => {
                    b = rest;
                    if head.next.is_some() {
                        return Ok(head.next.take());
                    }
                    left = Some(head.length)
                }
                None => continue,
            }
        }
        if let Some(n) = &mut left {
            *n = n.saturating_sub(b.len() as u32);
            each(b)?;
            if *n == 0 {
                break;
            }
        }
    }
    if left == Some(0) { Ok(None) } else { Err(LOST) }
}
