//! Carries readings to a collector.

use alloc::vec;

use embassy_net::{IpEndpoint, Stack, dns::DnsQueryType, tcp::TcpSocket};
use embassy_time::with_timeout;
use embedded_io_async::{Read, Write};
use t962_portal::{Post, Reply};

use crate::update::{RECORD, ROOM, Result, WAIT, secure};

const SILENT: &str = "The collector doesn't answer.";

pub async fn send(home: Stack<'static>, p: &Post) -> Result<Reply> {
    if p.secure && esp_alloc::HEAP.free() < ROOM {
        return Err("The Wi-Fi board is short of memory. It will try again.");
    }
    let (mut rx, mut tx) = (vec![0; if p.secure { 8192 } else { 1024 }], vec![0; 2048]);
    let mut socket = TcpSocket::new(home, &mut rx, &mut tx);
    socket.set_timeout(Some(WAIT));
    let ip = with_timeout(WAIT, home.dns_query(&p.host, DnsQueryType::A)).await;
    let ip = *ip.ok().and_then(|r| r.ok()).as_ref().and_then(|r| r.first()).ok_or("The collector's name can't be found.")?;
    with_timeout(WAIT, socket.connect(IpEndpoint::new(ip, p.port))).await.map_err(|_| SILENT)?.map_err(|_| SILENT)?;
    let talk = async {
        if p.secure {
            let (mut records, mut out) = (vec![0; RECORD], vec![0; 4096]);
            let mut tls = secure(&mut socket, &mut records, &mut out, &p.host).await.ok_or("No secure connection to the collector.")?;
            exchange(&mut tls, p).await
        } else {
            exchange(&mut socket, p).await
        }
    };
    with_timeout(WAIT, talk).await.unwrap_or(Err(SILENT))
}

async fn exchange<S: Read + Write>(s: &mut S, p: &Post) -> Result<Reply> {
    for part in [p.head().as_bytes(), p.body.as_bytes()] {
        s.write_all(part).await.map_err(|_| SILENT)?
    }
    s.flush().await.map_err(|_| SILENT)?;
    let mut reply = Reply::default();
    let mut buf = [0; 256];
    // Some servers hang up instead of saying how long their answer is.
    while let Ok(n @ 1..) = s.read(&mut buf).await {
        if reply.read(&buf[..n]) {
            break;
        }
    }
    if reply.complete() { Ok(reply) } else { Err(SILENT) }
}
