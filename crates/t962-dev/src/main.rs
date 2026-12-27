//! Serves the oven's web page, API and docs from this computer, with a
//! simulated oven behind them.

use std::io::Read;
use std::time::{Duration, Instant, SystemTime};
use t962_link::image::Header as Image;
use t962_portal::{Asset, Body, Request as Ask};
use t962_sim::World;
use t962_ui::{Fault, Key};
use tiny_http::{Header, Method, Request, Response, Server};

const WEB: &[u8] = include_bytes!("../../../web/dist/index.html.gz");
const DOCS: &[u8] = include_bytes!("../../../web/dist/docs.html.gz");
const SCALAR: &[u8] = include_bytes!("../../../web/vendor/scalar-1.89.0.js.gz");
const PANEL: &str = include_str!("panel.html");

type Error = Box<dyn std::error::Error + Send + Sync>;

fn header(name: &str, value: &str) -> Option<Header> {
    Header::from_bytes(name, value).ok()
}

fn answer(w: &mut World, speed: &mut u32, mut r: Request) -> Result<(), Error> {
    let get = |name: &'static str| {
        let h = r.headers().iter().find(|h| h.field.equiv(name));
        h.map_or(String::new(), |h| h.value.to_string())
    };
    let (host, origin, kind) = (get("Host"), get("Origin"), get("Content-Type"));
    let (cookie, bearer) = (get("Cookie"), get("Authorization"));
    let key = match bearer.strip_prefix("Bearer ") {
        Some(k) => k.to_string(),
        None => get("X-Api-Key"),
    };
    let mcp = [get("MCP-Protocol-Version"), get("Mcp-Method"), get("Mcp-Name")];
    let path = r.url().split('?').next().unwrap_or("/").to_string();
    let method = r.method().to_string();
    let mut body = Vec::new();
    r.as_reader().take(8 << 20).read_to_end(&mut body)?;

    if let Some(dev) = path.strip_prefix("/dev/") {
        let (what, n) = dev.split_once('/').unwrap_or((dev, ""));
        let n: u32 = n.parse().unwrap_or(0);
        match what {
            "frame" => return Ok(r.respond(Response::from_data(w.fb.px.concat()))?),
            _ if *r.method() != Method::Post => {}
            "key" => w.key([Key::F1, Key::F2, Key::F3, Key::F4, Key::S][n as usize % 5]),
            "speed" => *speed = n.clamp(1, 300),
            "fault" => w.app.raise(Fault::LeftSensor),
            _ => {}
        }
        return Ok(r.respond(Response::empty(204))?);
    }
    if path == "/panel" {
        let page = Response::from_string(PANEL).with_header(header("Content-Type", "text/html").ok_or("header")?);
        return Ok(r.respond(page)?);
    }

    let reply = w.serve(&Ask {
        method: &method,
        path: &path,
        host: &host,
        origin: &origin,
        content_type: &kind,
        cookie: &cookie,
        api_key: &key,
        mcp_version: &mcp[0],
        mcp_method: &mcp[1],
        mcp_name: &mcp[2],
        body: &body,
    });
    let zipped = matches!(reply.body, Body::Asset(_));
    let data = match reply.body {
        Body::Bytes(b) => b,
        Body::Text(t) => t.into(),
        Body::Asset(Asset::Web) => WEB.into(),
        Body::Asset(Asset::Docs) => DOCS.into(),
        Body::Asset(Asset::Scalar) => SCALAR.into(),
    };
    let mut out = Response::from_data(data).with_status_code(reply.status);
    out.add_header(header("Content-Type", reply.kind).ok_or("header")?);
    if zipped {
        out.add_header(header("Content-Encoding", "gzip").ok_or("header")?);
    }
    for (k, v) in &reply.headers {
        out.add_header(header(k, v).ok_or("header")?);
    }
    Ok(r.respond(out)?)
}

fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [cmd, version, from, to] = &args[..]
        && cmd == "pack"
    {
        let v: Vec<u8> = version.split('.').map(str::parse).collect::<Result<_, _>>()?;
        let program = std::fs::read(from)?;
        let h = Image::new(v.try_into().map_err(|_| "the version needs three numbers")?, &program);
        h.check().map_err(|e| format!("{e:?}"))?;
        std::fs::write(to, [&h.to_bytes()[..], &program].concat())?;
        return Ok(println!("{to}: {} bytes for the oven", program.len()));
    }
    let port: u16 = args.first().map_or(Ok(8620), |p| p.parse())?;
    let server = Server::http(("127.0.0.1", port))?;
    println!("Web page   http://localhost:{port}\nAPI docs   http://localhost:{port}/docs\nOven panel http://localhost:{port}/panel");

    let clock = || SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut w = World::new(clock() as u32);
    w.set_clock(clock());
    w.hub.join("Workshop", "correct horse");
    let (mut last, mut speed) = (Instant::now(), 1);
    loop {
        let r = server.recv_timeout(Duration::from_millis(20))?;
        let ms = last.elapsed().as_millis() as u32;
        if ms >= 20 {
            last = Instant::now();
            let ms = ms.min(200);
            w.step(ms, ms * speed);
        }
        if let Some(r) = r
            && let Err(e) = answer(&mut w, &mut speed, r)
        {
            eprintln!("{e}");
        }
    }
}
