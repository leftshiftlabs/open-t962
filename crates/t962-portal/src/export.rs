//! Sends readings to an OpenTelemetry collector as OTLP metrics in JSON.
//!
//! Runs are sent from their records, in order, so whatever a collector misses
//! while it is away goes to it later. Between runs there is a reading a minute.

use crate::api::{plan_of, planned, sides};
use crate::hub::{Kept, Run};
use crate::{Change, Hub, VERSION};
use alloc::{borrow::Cow, format, string::String, vec::Vec};
use core::fmt::Write;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const PATH: &str = "/v1/metrics";
/// The most samples of a run in one request.
const BATCH: usize = 10;
/// Seconds of a run in progress to collect before sending them.
const GATHER: usize = 10;
const IDLE: u32 = 60_000;
const RETRY: u32 = 10_000;
const RETRY_MAX: u32 = 300_000;
/// Seconds of a run between writes of how far it has been sent.
const KEEP: u32 = 30;

/// A request for the caller to make. Answer with [`Hub::sent`].
#[derive(Clone, PartialEq, Debug)]
pub struct Post {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    path: String,
    header: String,
    pub body: String,
}

impl Post {
    fn to(url: &str) -> Option<Self> {
        let (secure, rest) = match url.split_once("://")? {
            ("http", r) => (false, r),
            ("https", r) => (true, r),
            _ => return None,
        };
        let (place, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (host, port) = match place.split_once(':') {
            Some((h, p)) => (h, p.parse().ok().filter(|&p| p > 0)?),
            None => (place, if secure { 443 } else { 80 }),
        };
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._".contains(&b);
        (!host.is_empty() && host.bytes().all(plain)).then(|| Post {
            secure,
            host: host.into(),
            port,
            path: path.into(),
            header: String::new(),
            body: String::new(),
        })
    }

    /// Everything before the body.
    pub fn head(&self) -> String {
        let Post { host, port, path, header, body, .. } = self;
        let end = if header.is_empty() { "" } else { "\r\n" };
        format!(
            "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUser-Agent: open-t962\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{header}{end}\r\n",
            body.len()
        )
    }
}

/// A collector's answer, read as it arrives.
#[derive(Default)]
pub struct Reply {
    text: Vec<u8>,
}

impl Reply {
    /// Enough for the headers and the start of an error message.
    const MOST: usize = 3072;

    /// Returns whether that was all of it, or all that matters.
    pub fn read(&mut self, b: &[u8]) -> bool {
        self.text.extend_from_slice(&b[..b.len().min(Self::MOST - self.text.len())]);
        let whole = self.parts().is_some_and(|(head, body)| {
            field(head, "content-length").and_then(|n| n.parse().ok()).is_some_and(|n: usize| body.len() >= n)
        });
        whole || self.text.len() == Self::MOST
    }

    /// Whether enough arrived to know what happened.
    pub fn complete(&self) -> bool {
        self.parts().is_some()
    }

    fn parts(&self) -> Option<(&str, &[u8])> {
        let at = self.text.windows(4).position(|w| w == b"\r\n\r\n")?;
        Some((core::str::from_utf8(&self.text[..at]).ok()?, &self.text[at + 4..]))
    }
}

fn field<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
struct Target {
    /// Empty when nothing is sent.
    url: String,
    /// Sent with every request, as `Name: value`.
    header: String,
    /// Tells this oven's readings from another's.
    id: String,
}

/// The next second of a run to send.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
struct Cursor {
    run: u32,
    from: u32,
}

#[derive(Default)]
pub struct Export {
    to: Target,
    at: Cursor,
    /// What is on its way: where the cursor goes once it arrives, or a reading.
    going: Option<Option<Cursor>>,
    /// Someone is waiting to see whether it works.
    asked: bool,
    next: u32,
    reading: u32,
    wait: u32,
    sent: Option<u64>,
    problem: Option<String>,
    /// The problem was with readings that won't be sent again.
    refused: bool,
}

/// One moment. The columns are those of `METRICS`.
struct Point {
    at: u64,
    values: [Option<f32>; 8],
}

type Metric = (&'static str, &'static str, &'static str, &'static [(usize, &'static str)]);

const METRICS: [Metric; 7] = [
    ("t962.temperature.measured", "Cel", "Average of both sensors", &[(0, "")]),
    ("t962.temperature.target", "Cel", "What the oven is aiming for", &[(1, "")]),
    ("t962.temperature.sensor", "Cel", "What each sensor reads", &[(2, "left"), (3, "right")]),
    ("t962.heater.power", "1", "Share of full power", &[(4, "")]),
    ("t962.fan.speed", "1", "Share of full speed", &[(5, "")]),
    ("t962.board.uptime", "s", "Time since the Wi-Fi board started", &[(6, "")]),
    ("t962.board.memory.free", "By", "Memory the Wi-Fi board has left", &[(7, "")]),
];

fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn text(key: &str, value: &str) -> String {
    format!(r#"{{"key":"{key}","value":{{"stringValue":{}}}}}"#, quoted(value))
}

/// Written out by hand, because a tree of it would take several times the memory.
fn otlp(id: &str, run: Option<&Run>, points: &[Point]) -> String {
    let mut o = String::with_capacity(1024 + points.len() * 1100);
    let [a, b, c] = VERSION;
    let version = format!("{a}.{b}.{c}");
    let _ = write!(
        o,
        r#"{{"resourceMetrics":[{{"resource":{{"attributes":[{},{},{}]}},"scopeMetrics":[{{"scope":{{"name":"open-t962","version":"{version}"}},"metrics":["#,
        text("service.name", "t962"),
        text("service.instance.id", id),
        text("service.version", &version),
    );
    let about = run.map_or(String::new(), |r| {
        format!(r#"{{"key":"t962.run.id","value":{{"intValue":"{}"}}}},{}"#, r.id, text("t962.run.name", &r.name))
    });
    let mut comma = "";
    for (name, unit, what, columns) in METRICS {
        if !points.iter().any(|p| columns.iter().any(|c| p.values[c.0].is_some())) {
            continue;
        }
        let _ = write!(o, r#"{comma}{{"name":"{name}","unit":"{unit}","description":"{what}","gauge":{{"dataPoints":["#);
        comma = "";
        for (column, sensor) in columns {
            for p in points {
                let Some(v) = p.values[*column] else { continue };
                let _ = write!(o, r#"{comma}{{"timeUnixNano":"{}000000000","asDouble":{v},"attributes":[{about}"#, p.at);
                if !sensor.is_empty() {
                    let _ = write!(o, "{}{}", if about.is_empty() { "" } else { "," }, text("t962.sensor", sensor));
                }
                o.push_str("]}");
                comma = ",";
            }
        }
        o.push_str("]}}");
        comma = ",";
    }
    o.push_str("]}]}]}");
    o
}

fn tenths(t: i16) -> f32 {
    t as f32 / 10.0
}

fn points(r: &Run, from: usize, n: usize) -> Vec<Point> {
    let (plan, [left, right]) = (plan_of(r), sides(r));
    let share = |v: &[u8], i: usize| v.get(i).map(|&p| p as f32 / 100.0);
    (from..from + n)
        .map(|i| {
            let secs = i * r.step as usize;
            let target = planned(&plan, secs).map(|t| (t * 10.0 + 0.5) as i32 as f32 / 10.0);
            let side = |v: &[i16]| v.get(i).map(|&t| tenths(t));
            Point {
                at: r.started + secs as u64,
                values: [Some(tenths(r.samples[i])), target, side(&left), side(&right), share(&r.heat, i), share(&r.fan, i), None, None],
            }
        })
        .collect()
}

/// Makes an address of what someone typed. A collector's usual port is filled in.
fn tidy(typed: &str) -> Result<String, &'static str> {
    let typed = typed.trim().trim_end_matches('/');
    let mut url = if typed.contains("://") { typed.into() } else { format!("http://{typed}") };
    if let Some(rest) = url.strip_prefix("http://") {
        let place = rest.len() - rest.find('/').map_or(0, |i| rest.len() - i);
        if !rest[..place].contains(':') {
            url.insert_str("http://".len() + place, ":4318")
        }
    }
    if !url.ends_with(PATH) {
        url.push_str(PATH)
    }
    if url.len() > 300 || !url.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("That isn't an address.");
    }
    let p = Post::to(&url).ok_or("Give an address like http://192.168.1.10:4318.")?;
    if p.host.ends_with(".local") {
        return Err("The oven can't look up .local names. Use the collector's IP address.");
    }
    Ok(url)
}

fn fits(header: &str) -> bool {
    let Some((name, value)) = header.split_once(':') else { return false };
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_".contains(&b);
    let ours = ["host", "content-length", "content-type", "connection", "transfer-encoding"];
    !name.is_empty()
        && name.bytes().all(plain)
        && !ours.iter().any(|o| name.eq_ignore_ascii_case(o))
        && !value.trim().is_empty()
        && value.bytes().all(|b| (b' '..=b'~').contains(&b))
        && header.len() <= 1024
}

impl Hub {
    pub(crate) fn load_export(&mut self, key: &str, value: &[u8]) {
        match key {
            "export" => self.export.to = serde_json::from_slice(value).unwrap_or_default(),
            _ => self.export.at = serde_json::from_slice(value).unwrap_or_default(),
        }
    }

    fn keep_cursor(&mut self) {
        let value = serde_json::to_vec(&self.export.at).ok();
        self.changes.push(Change { key: "exported".into(), value });
    }

    /// An empty address turns it off, and none leaves it as it is. Without a header, the one there was stays
    /// if it would go to the same place.
    pub(crate) fn set_export(&mut self, url: Option<&str>, header: Option<&str>) -> Result<(), &'static str> {
        let url = match url {
            None => self.export.to.url.clone(),
            Some(u) if u.trim().is_empty() => String::new(),
            Some(u) => tidy(u)?,
        };
        let place = |u: &str| Post::to(u).map(|p| (p.secure, p.host, p.port));
        let old = &self.export.to;
        let header = match header.map(str::trim) {
            Some("") => String::new(),
            Some(h) if fits(h) => h.into(),
            Some(_) => return Err("Give the header as a name, a colon and a value."),
            None if place(&url) == place(&old.url) => old.header.clone(),
            None => String::new(),
        };
        let id = if old.id.is_empty() { self.random_text(8) } else { old.id.clone() };
        // Starts with the run in progress. Older ones have to be asked for.
        let at = if old.url.is_empty() { Cursor { run: self.next_run(), from: 0 } } else { self.export.at };
        let to = Target { header: if url.is_empty() { String::new() } else { header }, url, id };
        self.changes.push(Change { key: "export".into(), value: serde_json::to_vec(&to).ok() });
        self.export = Export { to, at, next: self.now, reading: self.now, ..Default::default() };
        self.export.asked = !self.export.to.url.is_empty();
        self.keep_cursor();
        Ok(())
    }

    /// Sends a reading now, whatever went wrong before.
    pub(crate) fn test_export(&mut self) {
        let e = &mut self.export;
        (e.next, e.reading, e.wait) = (self.now, self.now, 0);
        (e.asked, e.problem, e.refused) = (true, None, false);
    }

    /// Goes back to the oldest run on record. Returns how many there are.
    pub(crate) fn export_again(&mut self) -> usize {
        self.export.at = Cursor::default();
        self.keep_cursor();
        self.test_export();
        self.runs.iter().filter(|r| r.started > 0).count()
    }

    /// A new run may take the number of one that was deleted.
    pub(crate) fn export_from(&mut self, run: u32) {
        if self.export.at.run >= run {
            self.export.at = Cursor { run, from: 0 }
        }
    }

    pub(crate) fn export_json(&self) -> Value {
        let e = &self.export;
        let on = !e.to.url.is_empty();
        json!({
            "url": on.then_some(&e.to.url),
            "header": e.to.header.split_once(':').map(|h| h.0),
            "sending": on && e.asked,
            "sent": e.sent,
            "problem": e.problem,
        })
    }

    /// The next samples of a run to send, and where that leaves the cursor.
    fn batch(&self) -> Option<(Cow<'_, Run>, usize, usize, Cursor)> {
        let at = self.export.at;
        let live = self.current.as_ref();
        let runs = self.runs.iter().copied().chain(live.map(Kept::from));
        runs.filter(|r| r.id >= at.run && r.started > 0).find_map(|r| {
            let step = r.step as usize;
            let first = if r.id == at.run { (at.from as usize).div_ceil(step) } else { 0 };
            let ready = (r.samples as usize).saturating_sub(first);
            let n = ready.min(BATCH);
            let live = live.filter(|l| l.id == r.id);
            if n == 0 || live.is_some() && ready * step < GATHER {
                return None;
            }
            let run = match live {
                Some(l) => Cow::Borrowed(l),
                None => Cow::Owned(self.run(r.id)?),
            };
            let from = ((first + n) * step + 1).saturating_sub(step) as u32;
            Some((run, first, n, Cursor { run: r.id, from }))
        })
    }

    /// The next request to make. Call often.
    pub fn to_send(&mut self) -> Option<Post> {
        let past = |t: u32| self.now.wrapping_sub(t) as i32 >= 0;
        let e = &self.export;
        if e.to.url.is_empty() || e.going.is_some() || !past(e.next) || !self.online() {
            return None;
        }
        if self.unix() == 0 {
            if e.asked {
                self.export.problem = Some("The oven doesn't know the time yet. It asks pool.ntp.org for it.".into());
                self.export.asked = false;
            }
            return None;
        }
        let mut post = Post::to(&e.to.url)?;
        post.header.clone_from(&e.to.header);
        let going = if let Some((run, first, n, then)) = self.batch() {
            post.body = otlp(&e.to.id, Some(&run), &points(&run, first, n));
            Some(then)
        } else if past(e.reading) {
            let mut values = [None; 8];
            values[6] = Some((self.now / 1000) as f32);
            values[7] = Some(self.free as f32);
            if self.oven_alive() {
                let s = &self.status;
                values[..6].copy_from_slice(&[
                    Some(tenths(s.temp10)),
                    s.aim.map(|t| t as f32),
                    Some(tenths(s.left10)),
                    Some(tenths(s.right10)),
                    Some(s.heat as f32 / 100.0),
                    Some(s.fan as f32 / 100.0),
                ]);
            }
            post.body = otlp(&e.to.id, None, &[Point { at: self.unix(), values }]);
            None
        } else {
            return None;
        };
        self.export.going = Some(going);
        Some(post)
    }

    /// What came of the last request.
    pub fn sent(&mut self, answer: Result<Reply, &str>) {
        let (now, unix) = (self.now, self.unix());
        let e = &mut self.export;
        // The address changed meanwhile.
        let Some(going) = e.going.take() else { return };
        e.asked = false;
        let mut pause = None;
        let (status, why) = match &answer {
            Err(why) => (0, String::from(*why)),
            Ok(r) => {
                let (head, body) = r.parts().unwrap_or(("", b""));
                pause = field(head, "retry-after").and_then(|s| s.parse::<u32>().ok()).map(|s| s.min(3600) * 1000);
                (head.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0), String::from_utf8_lossy(body).into_owned())
            }
        };
        let v: Value = serde_json::from_str(&why).unwrap_or_default();
        let fine = (200..300).contains(&status);
        let problem = if fine {
            let lost = &v["partialSuccess"]["rejectedDataPoints"];
            let lost = lost.as_u64().or_else(|| lost.as_str()?.parse().ok()).unwrap_or(0);
            let said = v["partialSuccess"]["errorMessage"].as_str().unwrap_or("");
            (lost > 0).then(|| format!("The collector turned down {lost} readings. {said}"))
        } else if status == 0 {
            Some(if why.is_empty() { "The collector's answer makes no sense.".into() } else { why })
        } else {
            let said: String = v["message"].as_str().unwrap_or(&why).chars().filter(|c| !c.is_control()).take(160).collect();
            Some(match status {
                401 | 403 => "The collector wants a different header to sign in.".into(),
                404 | 405 => "There's no collector at that address, only something else.".into(),
                _ => format!("The collector answered {status}. {said}"),
            })
        };
        if fine {
            e.sent = Some(unix)
        }
        // The same request can work later if the collector was away or busy, or
        // once its address or header is put right. Others never will.
        let again = matches!(status, 0 | 401 | 403 | 404 | 405 | 408 | 429 | 502..=504);
        if problem.is_some() || !e.refused || going.is_none() {
            e.refused = problem.is_some() && !again;
            e.problem = problem;
        }
        if e.refused {
            // Leaves the message up for a while.
            e.reading = now.wrapping_add(IDLE)
        }
        if again {
            e.wait = (e.wait * 2).clamp(RETRY, RETRY_MAX);
            e.next = now.wrapping_add(pause.unwrap_or(e.wait));
            return;
        }
        (e.wait, e.next) = (0, now);
        let Some(then) = going else {
            e.reading = now.wrapping_add(IDLE);
            return;
        };
        let was = core::mem::replace(&mut e.at, then);
        let over = self.runs.iter().any(|r| r.id == then.run);
        if over || was.run != then.run || was.from / KEEP < then.from / KEEP {
            self.keep_cursor()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_filled_in_and_nonsense_is_refused() {
        for (typed, url) in [
            ("192.168.1.10", "http://192.168.1.10:4318/v1/metrics"),
            ("http://box:9090/api/v1/otlp/", "http://box:9090/api/v1/otlp/v1/metrics"),
            ("http://box/otlp", "http://box:4318/otlp/v1/metrics"),
            ("http://box:80/v1/metrics", "http://box:80/v1/metrics"),
            ("https://a.example.com/otlp", "https://a.example.com/otlp/v1/metrics"),
        ] {
            assert_eq!(tidy(typed).as_deref(), Ok(url));
        }
        for bad in ["ftp://box", "http://", "http://a b", "http://me:pw@box", "http://box:0", "http://box:99999", "http://t.local", "http://a\r\nX: y"] {
            assert!(tidy(bad).is_err(), "{bad:?}");
        }
        assert!(fits("Authorization: Basic YTpi") && fits("x-honeycomb-team: k"));
        for bad in ["", "nothing", ": x", "A:", "A: b\r\nC: d", "Host: x", "content-length: 1", "a b: c"] {
            assert!(!fits(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_request_has_the_header_only_when_there_is_one() {
        let mut p = Post::to("https://a.example.com/otlp/v1/metrics").unwrap();
        p.body = "{}".into();
        assert!(p.head().starts_with("POST /otlp/v1/metrics HTTP/1.1\r\nHost: a.example.com:443\r\n"));
        assert!(p.head().ends_with("Content-Length: 2\r\nConnection: close\r\n\r\n"));
        p.header = "A: b".into();
        assert!(p.head().ends_with("close\r\nA: b\r\n\r\n"));
    }

    #[test]
    fn answers_end_where_they_say_whatever_pieces_they_come_in() {
        let all = b"HTTP/1.1 200 OK\r\ncontent-LENGTH: 2\r\n\r\n{}";
        for n in 1..all.len() {
            let mut r = Reply::default();
            let ends: Vec<bool> = all.chunks(n).map(|c| r.read(c)).collect();
            assert!(ends.iter().rev().skip(1).all(|e| !e) && ends.last() == Some(&true));
            assert!(r.complete());
        }
        let mut r = Reply::default();
        assert!(!r.read(b"HTTP/1.1 200 OK\r\n") && !r.complete());
        assert!(r.read(&[b'x'; 5000]));
    }
}
