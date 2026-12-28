use crate::World;
use std::cell::RefCell;
use t962_portal::{Body, Request};
use t962_ui::{Fault, Key};

thread_local! {
    static WORLD: RefCell<World> = RefCell::new(World::new(1));
    static BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn with<T>(f: impl FnOnce(&mut World) -> T) -> T {
    WORLD.with_borrow_mut(f)
}

#[unsafe(no_mangle)]
pub extern "C" fn step(ui_ms: u32, oven_ms: u32) -> *const u8 {
    with(|w| {
        w.step(ui_ms, oven_ms);
        w.px()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn key(k: u32) {
    let k = [Key::F1, Key::F2, Key::F3, Key::F4, Key::S][k as usize % 5];
    with(|w| w.key(k))
}

#[unsafe(no_mangle)]
pub extern "C" fn unplug_sensor() {
    with(|w| w.app.raise(Fault::LeftSensor))
}

#[unsafe(no_mangle)]
pub extern "C" fn restart(seed: u32, unix: f64) {
    with(|w| {
        *w = World::new(seed);
        w.set_clock(unix as u64);
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn online() -> bool {
    with(|w| w.hub.online())
}

/// Joins the pretend home network, as if set up earlier.
#[unsafe(no_mangle)]
pub extern "C" fn join() {
    with(|w| w.hub.join("Workshop", "correct horse"))
}

/// Presses the next key towards typing `c`. Gives 1 when that typed it.
#[unsafe(no_mangle)]
pub extern "C" fn type_char(c: u8) -> u32 {
    with(|w| {
        let k = w.app.typing.towards(c);
        w.key(k);
        (k == Key::S && w.app.typing.text.as_bytes().last() == Some(&c)) as u32
    })
}

/// Room for a request of `n` bytes.
#[unsafe(no_mangle)]
pub extern "C" fn buffer(n: usize) -> *mut u8 {
    BUF.with_borrow_mut(|b| {
        b.clear();
        b.resize(n, 0);
        b.as_mut_ptr()
    })
}

/// Answers the request in the buffer and returns the length of the reply left
/// there. Both start with lines of text: method, path, content type, cookie and
/// key going in, status, content type, cookie and asset coming out.
#[unsafe(no_mangle)]
pub extern "C" fn serve() -> usize {
    let ask = BUF.take();
    let mut p = ask.splitn(6, |&b| b == b'\n');
    let mut line = || p.next().unwrap_or(&[]);
    let text = |b| std::str::from_utf8(b).unwrap_or("");
    let r = Request {
        method: text(line()),
        path: text(line()),
        host: "192.168.1.42",
        origin: "",
        content_type: text(line()),
        cookie: text(line()),
        api_key: text(line()),
        body: line(),
        ..Default::default()
    };
    let reply = with(|w| w.serve(&r));
    let cookie = reply.headers.iter().find(|h| h.0 == "Set-Cookie");
    let cookie = cookie.map_or("", |c| &c.1);
    let asset = match reply.body {
        Body::Asset(a) => format!("{a:?}"),
        _ => String::new(),
    };
    let mut out = format!("{}\n{}\n{cookie}\n{asset}\n", reply.status, reply.kind).into_bytes();
    match reply.body {
        Body::Bytes(b) => out.extend(b),
        Body::Text(t) => out.extend(t.as_bytes()),
        Body::Asset(_) | Body::List(_) => {}
    }
    let n = out.len();
    BUF.set(out);
    n
}

#[unsafe(no_mangle)]
pub extern "C" fn reply() -> *const u8 {
    BUF.with_borrow(|b| b.as_ptr())
}
