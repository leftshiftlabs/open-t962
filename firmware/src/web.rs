//! The web server. Requests go to the hub, except firmware files, which are
//! too large for memory and go to flash as they arrive.

use alloc::{format, string::String, vec, vec::Vec};
use core::fmt::Write as _;

use embassy_net::{Stack, tcp::TcpSocket};
use embassy_time::{Duration, with_timeout};
use embedded_io_async::Write as _;
use t962_portal::{Asset, Body, Head, List, Package, Response, SNIFF, sniff};

use crate::{Board, disk::SECTOR, net::SETUP_IP};

/// How many requests are answered at once on each network.
pub const HOME: usize = 8;
pub const SETUP: usize = 3;

const WEB: &[u8] = include_bytes!("../../web/dist/index.html.gz");
const DOCS: &[u8] = include_bytes!("../../web/dist/docs.html.gz");
const SCALAR: &[u8] = include_bytes!("../../web/vendor/scalar-1.89.0.js.gz");

const MAX_HEAD: usize = 4096;
const MAX_BODY: usize = 16 * 1024;
const WAIT: Duration = Duration::from_secs(10);

type Refused = (u16, &'static str);

#[embassy_executor::task(pool_size = HOME + SETUP)]
pub async fn serve(board: &'static Board, stack: Stack<'static>, phone: bool) {
    let (mut rx, mut tx) = (vec![0; if phone { 2048 } else { 4096 }], vec![0; if phone { 2048 } else { 6144 }]);
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
        socket.set_timeout(Some(WAIT));
        if socket.accept(80).await.is_err() {
            continue;
        }
        socket.set_nagle_enabled(false);
        let restart = talk(board, &mut socket, phone).await == Some(true);
        socket.close();
        let _ = with_timeout(Duration::from_secs(2), socket.flush()).await;
        // Cutting it off before the browser has closed its end too can lose the answer.
        let gone = async { while socket.read(&mut [0; 64]).await.is_ok_and(|n| n > 0) {} };
        let _ = with_timeout(Duration::from_secs(1), gone).await;
        socket.abort();
        let _ = with_timeout(Duration::from_millis(200), socket.flush()).await;
        if restart {
            crate::restart(board).await
        }
    }
}

/// Handles one request. `Some(true)` means the board has to restart.
async fn talk(board: &Board, socket: &mut TcpSocket<'_>, phone: bool) -> Option<bool> {
    let mut buf = Vec::with_capacity(1024);
    // Browsers open spare connections and leave them idle.
    let mut wait = Duration::from_secs(3);
    let end = loop {
        let mut part = [0; 512];
        let n = with_timeout(wait, socket.read(&mut part)).await.ok()?.ok()?;
        if n == 0 {
            return None;
        }
        wait = WAIT;
        let from = buf.len().saturating_sub(3);
        buf.extend_from_slice(&part[..n]);
        if let Some(i) = buf[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            break from + i;
        }
        if buf.len() > MAX_HEAD {
            send(socket, &refuse((431, "That request is too long."))).await;
            return None;
        }
    };
    let mut body = buf.split_off(end + 4);
    let Some(head) = Head::parse(&buf[..end]) else {
        send(socket, &refuse((400, "That request makes no sense."))).await;
        return None;
    };
    let length = head.length.unwrap_or(0) as usize;
    if phone && !matches!(head.host, "192.168.4.1" | "t962.local") {
        // Phones check for internet by asking for a known page. Sending them
        // here instead makes them show it.
        let mut r = Response {
            status: 302,
            kind: "text/plain",
            body: Body::Text(""),
            headers: Vec::new(),
        };
        r.headers.push(("Location", format!("http://{SETUP_IP}/")));
        send(socket, &r).await;
        return None;
    }
    if head.expects && body.is_empty() {
        socket.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await.ok()?;
    }
    if (head.method, head.path) == ("POST", "/api/v1/updates") {
        let mut file = Upload {
            socket: &mut *socket,
            first: body,
            left: length,
        };
        let result = install(board, &head, &mut file).await;
        let unread = file.left;
        let (r, restart) = match result {
            Ok(what) => {
                let mut r = json(202, format!("{{\"installing\":\"{what}\"}}"));
                r.headers.push(("Cache-Control", "no-store".into()));
                (r, what == "board")
            }
            Err(e) => (refuse(e), false),
        };
        if unread > 0 {
            // A browser only reads the answer once it has sent everything.
            file.skip().await
        }
        send(socket, &r).await;
        return Some(restart);
    }
    if length > MAX_BODY {
        send(socket, &refuse((413, "That's too much data."))).await;
        return None;
    }
    while body.len() < length {
        let mut part = [0; 512];
        let n = with_timeout(WAIT, socket.read(&mut part)).await.ok()?.ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&part[..n]);
    }
    body.truncate(length);
    let reply = board.hub.borrow_mut().handle(&head.request(&body));
    send(socket, &reply).await;
    if let Body::List(l) = reply.body {
        send_list(board, socket, l).await
    }
    None
}

struct Upload<'a, 'b> {
    socket: &'a mut TcpSocket<'b>,
    first: Vec<u8>,
    /// Bytes of the file not handed out yet.
    left: usize,
}

impl Upload<'_, '_> {
    /// Fills `out` unless the file ends first.
    async fn fill(&mut self, out: &mut [u8]) -> Result<usize, Refused> {
        let want = out.len().min(self.left);
        let mut n = self.first.len().min(want);
        out[..n].copy_from_slice(&self.first[..n]);
        self.first.drain(..n);
        while n < want {
            match with_timeout(WAIT, self.socket.read(&mut out[n..want])).await {
                Ok(Ok(got)) if got > 0 => n += got,
                _ => {
                    self.left = 0;
                    return Err((400, "The file stopped arriving. Try again."));
                }
            }
        }
        self.left -= want;
        Ok(want)
    }

    async fn skip(&mut self) {
        let mut sink = vec![0; 1024];
        while self.left > 0 && self.fill(&mut sink).await.is_ok() {}
    }
}

/// Clears the flag however the upload ends.
pub struct Busy<'a>(pub &'a Board);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.updating.set(false)
    }
}

async fn install(
    board: &Board,
    head: &Head<'_>,
    file: &mut Upload<'_, '_>,
) -> Result<&'static str, Refused> {
    const DAMAGED: Refused = (422, "This firmware file is damaged. Download it again.");
    if let Err((status, _)) = board.hub.borrow().allow(&head.request(&[])) {
        return Err(match status {
            401 => (401, "Sign in with the password on the oven's Wi-Fi page."),
            403 => (403, "Requests from other websites aren't allowed."),
            _ => (status, "Open the oven by its address or t962.local."),
        });
    }
    if board.updating.replace(true) {
        return Err((409, "An update is being installed."));
    }
    let _busy = Busy(board);
    if board.hub.borrow().oven_update.is_some() {
        return Err((409, "An update is being installed."));
    }
    // Takes the oven's panel off its update screen.
    let failed = |e: Refused| {
        board.hub.borrow_mut().not_installed(e.1.into());
        e
    };
    let total = file.left;
    let mut sector = vec![0; SECTOR];
    let mut n = file.fill(&mut sector).await?;
    let package = sniff(&sector[..n.min(SNIFF)]).map_err(|e| (422, e))?;
    let for_board = package == Package::Board;
    if let Package::Oven(h) = package {
        if total != h.len as usize + t962_link::image::HEADER {
            return Err(DAMAGED);
        }
        idle(board)?;
    } else if board.hub.borrow().heating() {
        return Err((409, "The oven is already running."));
    }
    let (mut at, mut shown) = (0, 0);
    while n > 0 {
        board
            .disk
            .borrow_mut()
            .put(for_board, at as u32, &sector[..n])
            .map_err(|e| if for_board { failed((500, e)) } else { (500, e) })?;
        at += n;
        let percent = (at * 100 / total.max(1)) as u8;
        if for_board && percent >= shown + 3 {
            shown = percent;
            board.hub.borrow_mut().board_update(percent);
        }
        n = match file.fill(&mut sector).await {
            Ok(n) => n,
            Err(e) if for_board => return Err(failed(e)),
            Err(e) => return Err(e),
        };
    }
    if for_board {
        board.disk.borrow_mut().check_board().map_err(|e| failed(match e {
            "damaged" => DAMAGED,
            e => (500, e),
        }))?;
        board.hub.borrow_mut().start_trial(false);
        crate::save(board);
        board.disk.borrow_mut().start_other().map_err(|e| (500, e))?;
        return Ok("board");
    }
    let h = board.disk.borrow_mut().check_oven().map_err(|_| DAMAGED)?;
    idle(board)?;
    board.hub.borrow_mut().update_oven(h);
    Ok("oven")
}

fn idle(board: &Board) -> Result<(), Refused> {
    let hub = board.hub.borrow();
    hub.ready().map_err(|(status, _)| {
        if !hub.oven_alive() {
            (status, "The oven isn't answering. Is it switched on?")
        } else {
            (status, "The oven is busy. Try again once it's idle.")
        }
    })
}

fn json(status: u16, body: String) -> Response {
    Response {
        status,
        kind: "application/json",
        body: Body::Bytes(body.into_bytes()),
        headers: Vec::new(),
    }
}

fn refuse((status, why): Refused) -> Response {
    json(status, format!("{{\"error\":\"{why}\"}}"))
}

/// Makes each entry only once the one before it is on its way.
async fn send_list(board: &Board, socket: &mut TcpSocket<'_>, l: List) {
    let mut i = 0;
    loop {
        let item = board.hub.borrow().item(l, i);
        let Some(item) = item else { break };
        if socket.write_all(if i == 0 { b"[" } else { b"," }).await.is_err() || socket.write_all(&item).await.is_err() {
            return;
        }
        i += 1;
    }
    let _ = socket.write_all(if i == 0 { b"[]" } else { b"]" }).await;
}

async fn send(socket: &mut TcpSocket<'_>, r: &Response) {
    let (body, zipped): (&[u8], _) = match &r.body {
        Body::Bytes(b) => (b, false),
        Body::Text(t) => (t.as_bytes(), false),
        Body::List(_) => (&[], false),
        Body::Asset(Asset::Web) => (WEB, true),
        Body::Asset(Asset::Docs) => (DOCS, true),
        Body::Asset(Asset::Scalar) => (SCALAR, true),
    };
    let mut head = String::with_capacity(256);
    let _ = write!(
        head,
        "HTTP/1.1 {} -\r\nContent-Type: {}\r\nConnection: close\r\n\
         X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n",
        r.status,
        r.kind,
    );
    // The end of the connection ends a list.
    if !matches!(r.body, Body::List(_)) {
        let _ = write!(head, "Content-Length: {}\r\n", body.len());
    }
    if zipped {
        head.push_str("Content-Encoding: gzip\r\n");
    }
    head.push_str(match r.body {
        Body::Asset(Asset::Scalar) => "Cache-Control: max-age=604800\r\n",
        _ => "Cache-Control: no-cache\r\n",
    });
    for (k, v) in &r.headers {
        let _ = write!(head, "{k}: {v}\r\n");
    }
    head.push_str("\r\n");
    if socket.write_all(head.as_bytes()).await.is_ok() {
        let _ = socket.write_all(body).await;
    }
}
