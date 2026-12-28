use crate::hub::{Hub, Run};
use crate::{Paste, Profile, plan, report, zone};
use alloc::{format, string::String, vec, vec::Vec};
use core::fmt::Write;
use serde_json::{Value, json};
use t962_link::{Activity, Fault, NetState, Refusal, ToOven, UNIT};

/// The parts of an HTTP request that matter here. Missing headers are empty.
#[derive(Clone, Copy, Default)]
pub struct Request<'a> {
    pub method: &'a str,
    /// Without the query.
    pub path: &'a str,
    pub host: &'a str,
    pub origin: &'a str,
    pub content_type: &'a str,
    pub cookie: &'a str,
    pub api_key: &'a str,
    pub mcp_version: &'a str,
    pub mcp_method: &'a str,
    pub mcp_name: &'a str,
    pub body: &'a [u8],
}

/// Files too large to pass through memory. The caller sends them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Asset {
    Web,
    Docs,
    Scalar,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Body {
    Bytes(Vec<u8>),
    Text(&'static str),
    Asset(Asset),
    /// Get it with [`Hub::item`], one at a time, because the board has little memory.
    List(List),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum List {
    Pastes,
    Profiles,
    Runs,
    /// Without the points for a small picture.
    BareRuns,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Response {
    pub status: u16,
    pub kind: &'static str,
    pub body: Body,
    pub headers: Vec<(&'static str, String)>,
}

type Reply = Result<Response, (u16, String)>;

const JSON: &str = "application/json";

fn ok(v: impl serde::Serialize) -> Reply {
    with(200, v)
}

fn with(status: u16, v: impl serde::Serialize) -> Reply {
    Ok(Response {
        status,
        kind: JSON,
        body: Body::Bytes(serde_json::to_vec(&v).unwrap_or_default()),
        headers: Vec::new(),
    })
}

fn list(l: List) -> Reply {
    Ok(Response {
        status: 200,
        kind: JSON,
        body: Body::List(l),
        headers: Vec::new(),
    })
}

fn asset(a: Asset) -> Reply {
    Ok(Response {
        status: 200,
        kind: if a == Asset::Scalar {
            "text/javascript"
        } else {
            "text/html; charset=utf-8"
        },
        body: Body::Asset(a),
        headers: Vec::new(),
    })
}

fn no<T>(status: u16, why: impl Into<String>) -> Result<T, (u16, String)> {
    Err((status, why.into()))
}

fn parse<T: serde::de::DeserializeOwned>(r: &Request) -> Result<T, (u16, String)> {
    if !r.content_type.starts_with(JSON) {
        return no(415, "Send JSON, with Content-Type: application/json.");
    }
    serde_json::from_slice(r.body).map_err(|e| (400, format!("That JSON doesn't fit: {e}")))
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | x ^ y) == 0
}

/// Forgives lower case, dashes and spaces in a typed password.
fn tidy(p: &str) -> String {
    p.bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|b| b.to_ascii_uppercase() as char)
        .collect()
}

/// Only plain addresses and our own name, so another site can't point its name
/// at the oven and read the page.
fn our_host(h: &str) -> bool {
    let name = h.rsplit_once(':').map_or(h, |(n, _)| n);
    name == "localhost"
        || name.eq_ignore_ascii_case("t962.local")
        || name.parse::<core::net::Ipv4Addr>().is_ok()
}

fn word<T: serde::Serialize>(v: T) -> Value {
    let mut s = serde_json::to_value(v).unwrap_or_default();
    if let Value::String(t) = &mut s
        && let Some(c) = t.get_mut(..1)
    {
        c.make_ascii_lowercase()
    }
    s
}

pub(crate) fn version(v: [u8; 3]) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

const KEYS: [&str; 5] = ["F1", "F2", "F3", "F4", "S"];

const SETTINGS: [(&str, f32, f32); 6] = [
    ("fanMinimum", 1.0, 0.0),
    ("finishBeep", 0.1, 0.0),
    ("leftGain", 0.01, 0.0),
    ("leftOffset", 0.25, -100.0),
    ("rightGain", 0.01, 0.0),
    ("rightOffset", 0.25, -100.0),
];

impl Hub {
    fn signed_in(&self, r: &Request) -> bool {
        let Some(p) = &self.password else {
            return true;
        };
        // Only phones that read the one-time password off the panel can reach us then.
        if self.net.state == NetState::PhoneSetup {
            return true;
        }
        if !r.api_key.is_empty() && same(p, &tidy(r.api_key)) {
            return true;
        }
        r.cookie
            .split(';')
            .filter_map(|c| c.trim().strip_prefix("t962="))
            .any(|c| self.sessions.iter().any(|s| same(s, c)))
    }

    fn sign_in(&mut self, password: &str) -> Option<String> {
        if !same(self.password.as_deref()?, &tidy(password)) {
            return None;
        }
        let s = self.random_text(26);
        if self.sessions.len() == 8 {
            self.sessions.remove(0);
        }
        self.sessions.push(s.clone());
        self.keep_sessions();
        Some(format!("t962={s}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000"))
    }

    /// Checks everything about a request except what it asks for.
    pub fn allow(&self, r: &Request) -> Result<(), (u16, String)> {
        if !our_host(r.host) {
            return no(421, "Open the oven by its address or t962.local.");
        }
        if !matches!(r.method, "GET" | "HEAD")
            && !r.origin.is_empty()
            && r.origin.strip_prefix("http://") != Some(r.host)
        {
            return no(403, "Requests from other websites aren't allowed.");
        }
        let open = matches!(
            r.path,
            "/" | "/docs" | "/docs/scalar.js" | "/openapi.json" | "/api/v1/login" | "/api/v1/stop" | "/api/v1/access"
        ) || r.path.starts_with("/K/");
        if open || self.signed_in(r) {
            Ok(())
        } else {
            no(401, "Sign in with the password on the oven's Wi-Fi page.")
        }
    }

    pub fn handle(&mut self, r: &Request) -> Response {
        let reply = self.allow(r).and_then(|()| match r.path {
            "/mcp" => Ok(self.mcp(r)),
            _ => self.route(r),
        });
        reply.unwrap_or_else(|(status, error)| Response {
            status,
            kind: JSON,
            body: Body::Bytes(serde_json::to_vec(&json!({ "error": error })).unwrap_or_default()),
            headers: Vec::new(),
        })
    }

    fn oven(&self) -> Result<(), (u16, String)> {
        if self.mismatch {
            no(409, "The oven's firmware doesn't match this board's. Update both.")
        } else if !self.oven_alive() {
            no(503, "The oven isn't answering. Is it switched on?")
        } else {
            Ok(())
        }
    }

    /// Whether the oven can start something new, or be updated.
    pub fn ready(&self) -> Result<(), (u16, String)> {
        self.oven()?;
        if self.status.activity == Activity::Updating {
            return no(409, "An update is being installed.");
        }
        self.unoccupied()
    }

    /// The same, but the oven may be showing an update that is under way.
    pub(crate) fn unoccupied(&self) -> Result<(), (u16, String)> {
        self.oven()?;
        if self.oven_update.is_some() || self.busy_updating() {
            no(409, "An update is being installed.")
        } else if self.heating() || self.starting() {
            no(409, "The oven is already running.")
        } else if self.status.activity == Activity::Fault {
            no(409, "The oven has a fault. Check it, then press S on the oven.")
        } else {
            Ok(())
        }
    }

    fn tell(&mut self, m: ToOven) -> Result<(), (u16, String)> {
        self.link
            .send(m)
            .or_else(|_| no(503, "The oven is busy. Try again."))
    }

    fn route(&mut self, r: &Request) -> Reply {
        let missing = || no(404, "There's nothing here.");
        let Some(path) = r.path.strip_prefix("/api/v1/") else {
            return match (r.method, r.path) {
                ("GET", "/") => asset(Asset::Web),
                ("GET", "/docs") => asset(Asset::Docs),
                ("GET", "/docs/scalar.js") => asset(Asset::Scalar),
                ("GET", "/openapi.json") => Ok(Response {
                    status: 200,
                    kind: JSON,
                    body: Body::Text(crate::OPENAPI),
                    headers: Vec::new(),
                }),
                ("GET", p) if p.starts_with("/K/") => {
                    let cookie = self.sign_in(&p[3..]);
                    let mut headers = Vec::from([("Location", "/".into())]);
                    headers.extend(cookie.map(|c| ("Set-Cookie", c)));
                    Ok(Response {
                        status: 303,
                        kind: JSON,
                        body: Body::Text(""),
                        headers,
                    })
                }
                _ => missing(),
            };
        };
        let mut parts = path.split('/');
        let (a, b, c) = (parts.next().unwrap_or(""), parts.next(), parts.next());
        if parts.next().is_some() {
            return missing();
        }
        let id = b.and_then(|b| b.parse::<u32>().ok());
        match (r.method, a, b, c) {
            ("GET", "status", None, _) => ok(self.status_json()),
            ("POST", "start", None, _) => {
                let v: Value = parse(r)?;
                self.ready()?;
                let id = v["profile"].as_u64().unwrap_or(0) as u32;
                let Some(p) = self.profiles.iter().find(|p| p.id == id).cloned() else {
                    return no(404, "There's no profile with that id.");
                };
                if !self.ask_start(&p) {
                    return no(503, "The oven is busy. Try again.");
                }
                with(202, json!({ "starting": p.name }))
            }
            ("POST", "bake", None, _) => {
                #[derive(serde::Deserialize)]
                struct Bake {
                    temp: u16,
                    minutes: u16,
                }
                let b: Bake = parse(r)?;
                self.ready()?;
                if !(30..=300).contains(&b.temp) || !(1..=95).contains(&b.minutes) {
                    return no(422, "Bake at 30 to 300 °C for 1 to 95 minutes.");
                }
                self.refusal = None;
                self.tell(ToOven::Bake {
                    temp: b.temp,
                    secs: b.minutes * 60,
                })?;
                with(202, json!({ "starting": format!("Bake at {} °C", b.temp) }))
            }
            ("POST", "stop", None, _) => {
                self.oven()?;
                let _ = self.link.send_first(ToOven::Stop);
                with(202, json!({ "stopping": true }))
            }
            ("GET", "screen", None, _) => {
                self.oven()?;
                match self.look() {
                    Ok(px) => Ok(Response {
                        status: 200,
                        kind: "application/octet-stream",
                        body: Body::Bytes(px.into()),
                        headers: Vec::new(),
                    }),
                    Err(waited) if waited > 2500 => no(409, "The oven's firmware is too old to show its screen here. Update it in Settings."),
                    Err(_) => with(202, json!({ "waiting": true })),
                }
            }
            ("POST", "key", None, _) => {
                let v: Value = parse(r)?;
                let Some(k) = KEYS.iter().position(|k| v["key"] == *k) else {
                    return no(422, "The keys are F1, F2, F3, F4 and S.");
                };
                self.oven()?;
                if self.status.activity == Activity::Fault {
                    return no(409, "The oven has a fault. Check it, then press S on the oven.");
                }
                self.tell(ToOven::Key(k as u8))?;
                with(202, json!({ "pressed": KEYS[k] }))
            }
            ("GET", "pastes", None, _) => list(List::Pastes),
            ("POST", "pastes", None, _) => {
                let mut p: Paste = parse(r)?;
                p.check().map_err(|e| (422, e.into()))?;
                p.id = self.pastes.iter().map(|p| p.id).max().unwrap_or(0).max(99) + 1;
                self.keep("paste", p.id, Some(&p));
                self.pastes.push(p.clone());
                with(201, json!(p))
            }
            (_, "pastes", Some(_), None) => {
                let Some(i) = self.pastes.iter().position(|p| Some(p.id) == id) else {
                    return no(404, "There's no paste with that id.");
                };
                match r.method {
                    "GET" => ok(json!(self.pastes[i])),
                    "PUT" => {
                        let mut p: Paste = parse(r)?;
                        p.check().map_err(|e| (422, e.into()))?;
                        p.id = self.pastes[i].id;
                        self.keep("paste", p.id, Some(&p));
                        self.pastes[i] = p.clone();
                        ok(json!(p))
                    }
                    "DELETE" => {
                        if self.profiles.iter().any(|p| p.paste == id) {
                            return no(409, "A profile still uses this paste.");
                        }
                        let p = self.pastes.remove(i);
                        self.keep::<Paste>("paste", p.id, None);
                        ok(json!({ "deleted": p.id }))
                    }
                    _ => no(405, "That isn't possible here."),
                }
            }
            ("GET", "profiles", None, _) => {
                list(List::Profiles)
            }
            ("POST", "preview", None, _) => {
                let mut p: Profile = parse(r)?;
                if p.name.is_empty() {
                    p.name = "Preview".into();
                }
                p.prepare().map_err(|e| (422, e))?;
                ok(self.profile_json(&p))
            }
            ("POST", "profiles", None, _) => {
                let mut p = self.profile(r)?;
                p.id = self.next_profile();
                p.slot = None;
                self.profiles.push(p.clone());
                self.keep_profile(self.profiles.len() - 1);
                with(201, self.profile_json(&p))
            }
            (_, "profiles", Some(_), _) => {
                let Some(i) = self.profiles.iter().position(|p| Some(p.id) == id) else {
                    return no(404, "There's no profile with that id.");
                };
                match (r.method, c) {
                    ("GET", None) => {}
                    ("PUT", None) => {
                        let mut p = self.profile(r)?;
                        (p.id, p.slot) = (self.profiles[i].id, self.profiles[i].slot);
                        if let Some(slot) = p.slot {
                            self.ready()?;
                            let curve = Some(self.curve(&p));
                            self.tell(ToOven::Slot { slot, curve })?;
                        }
                        self.profiles[i] = p;
                        self.keep_profile(i);
                    }
                    ("DELETE", None) => {
                        if let Some(slot) = self.profiles[i].slot {
                            self.ready()?;
                            self.tell(ToOven::Slot { slot, curve: None })?;
                        }
                        let p = self.profiles.remove(i);
                        self.keep::<Profile>("profile", p.id, None);
                        return ok(json!({ "deleted": p.id }));
                    }
                    ("PUT", Some("oven")) if self.profiles[i].slot.is_none() => {
                        self.ready()?;
                        let Some(slot) = self.free_slot() else {
                            return no(409, "The oven's list is full. Take a profile off it first.");
                        };
                        let curve = Some(self.curve(&self.profiles[i]));
                        self.tell(ToOven::Slot { slot, curve })?;
                        self.profiles[i].slot = Some(slot);
                        self.keep_profile(i);
                    }
                    ("DELETE", Some("oven")) => {
                        if let Some(slot) = self.profiles[i].slot {
                            self.ready()?;
                            self.tell(ToOven::Slot { slot, curve: None })?;
                            self.profiles[i].slot = None;
                            self.keep_profile(i);
                        }
                    }
                    ("PUT", Some("oven")) => {}
                    (_, None | Some("oven")) => return no(405, "That isn't possible here."),
                    _ => return missing(),
                }
                ok(self.profile_json(&self.profiles[i]))
            }
            ("GET", "runs", None, _) => list(List::Runs),
            (_, "runs", Some(b), None) => {
                let csv = b.strip_suffix(".csv");
                let id = csv.unwrap_or(b).parse::<u32>().ok();
                let run = if b == "current" {
                    self.current.as_ref()
                } else {
                    self.runs.iter().find(|r| Some(r.id) == id)
                };
                let Some(run) = run else {
                    return no(404, "There's no run with that id.");
                };
                match r.method {
                    "GET" if csv.is_some() => {
                        let mut t = String::from("seconds,planned,measured,left,right,heat,fan\n");
                        let plan = plan_of(run);
                        let [left, right] = sides(run);
                        for (i, s) in run.samples.iter().enumerate() {
                            let secs = i * run.step as usize;
                            let _ = write!(t, "{secs},");
                            if let Some(p) = planned(&plan, secs) {
                                let _ = write!(t, "{p:.1}");
                            }
                            let _ = write!(t, ",{:.1}", *s as f32 / 10.0);
                            let _ = match (left.get(i), right.get(i), run.heat.get(i), run.fan.get(i)) {
                                (Some(l), Some(r), Some(h), Some(f)) => {
                                    writeln!(t, ",{:.1},{:.1},{h},{f}", *l as f32 / 10.0, *r as f32 / 10.0)
                                }
                                _ => writeln!(t, ",,,,"),
                            };
                        }
                        Ok(Response {
                            status: 200,
                            kind: "text/csv",
                            body: Body::Bytes(t.into_bytes()),
                            headers: Vec::from([(
                                "Content-Disposition",
                                format!("attachment; filename=\"run-{}.csv\"", run.id),
                            )]),
                        })
                    }
                    "GET" => {
                        // Straight to text, because the board has little memory.
                        let [left, right] = sides(run);
                        let v = RunView {
                            id: run.id,
                            name: &run.name,
                            profile: run.profile,
                            paste: run.paste.as_ref(),
                            started: run.started,
                            started_local: self.local(run.started),
                            result: &run.result,
                            notes: &run.notes,
                            report: run.paste.as_ref().map(|p| run_report(run, p)),
                            tracking: tracking(run),
                            planned: plan_of(run),
                            step: run.step,
                            samples: &run.samples,
                            left,
                            right,
                            heat: &run.heat,
                            fan: &run.fan,
                        };
                        Ok(Response {
                            status: 200,
                            kind: JSON,
                            body: Body::Bytes(serde_json::to_vec(&v).unwrap_or_default()),
                            headers: Vec::new(),
                        })
                    }
                    "PATCH" => {
                        let v: Value = parse(r)?;
                        let Some(n) = v["notes"].as_str().filter(|n| n.len() <= 400) else {
                            return no(422, "Notes can be up to 400 letters.");
                        };
                        let Some(run) = self.runs.iter_mut().find(|r| Some(r.id) == id) else {
                            return no(409, "Wait for this run to end.");
                        };
                        run.notes = n.into();
                        let run = run.clone();
                        self.keep_run(&run);
                        ok(json!({ "notes": run.notes }))
                    }
                    "DELETE" => {
                        let Some(i) = self.runs.iter().position(|r| Some(r.id) == id) else {
                            return no(409, "Wait for this run to end.");
                        };
                        let run = self.runs.remove(i);
                        self.keep::<Run>("run", run.id, None);
                        ok(json!({ "deleted": run.id }))
                    }
                    _ => no(405, "That isn't possible here."),
                }
            }
            ("GET", "settings", None, _) => {
                self.oven()?;
                ok(self.settings_json())
            }
            ("PATCH", "settings", None, _) => {
                let v: Value = parse(r)?;
                self.oven()?;
                let Some(v) = v.as_object() else {
                    return no(400, "Send an object of settings.");
                };
                for (k, v) in v {
                    if k == "fahrenheit" {
                        let Some(f) = v.as_bool() else {
                            return no(422, "fahrenheit is true or false.");
                        };
                        if self.fahrenheit.is_none() {
                            return no(409, "Update the oven's firmware to use Fahrenheit.");
                        }
                        self.tell(ToOven::Setting {
                            index: UNIT as u8,
                            value: f as i16,
                        })?;
                        self.fahrenheit = Some(f);
                        continue;
                    }
                    let i = SETTINGS.iter().position(|s| s.0 == k);
                    let (Some(i), Some(v)) = (i, v.as_f64()) else {
                        return no(422, format!("There's no setting called {k}."));
                    };
                    let (_, scale, from) = SETTINGS[i];
                    let raw = v as f32 / scale - from;
                    if !(0.0..=254.0).contains(&raw) {
                        return no(422, format!("That's out of range for {k}."));
                    }
                    let value = (raw + 0.5) as i16;
                    self.tell(ToOven::Setting {
                        index: i as u8,
                        value,
                    })?;
                    self.settings[i] = value;
                }
                ok(self.settings_json())
            }
            ("GET", "clock", None, _) => ok(self.clock_json()),
            ("PATCH", "clock", None, _) => {
                let v: Value = parse(r)?;
                match v["zone"].as_str() {
                    Some("") => self.set_zone(None),
                    Some(z) if zone::known(z) => self.set_zone(Some(z)),
                    _ => return no(422, "That isn't a time zone. Use a name such as America/New_York."),
                }
                ok(self.clock_json())
            }
            ("GET", "wifi", None, _) => ok(self.wifi_json()),
            ("POST", "wifi", Some("scan"), None) => {
                self.scan();
                with(202, json!({ "scanning": true }))
            }
            ("POST", "wifi", Some("join"), None) => {
                #[derive(serde::Deserialize)]
                struct Join {
                    ssid: String,
                    #[serde(default)]
                    password: String,
                }
                let j: Join = parse(r)?;
                let n = j.password.len();
                if j.ssid.is_empty() || j.ssid.len() > 32 || n > 63 || (1..8).contains(&n) {
                    return no(422, "Wi-Fi passwords have 8 to 63 letters.");
                }
                self.join(&j.ssid, &j.password);
                with(202, json!({ "joining": j.ssid }))
            }
            ("GET", "access", None, _) => ok(json!({
                "password": self.password.is_some(), "signedIn": self.signed_in(r),
            })),
            ("POST", "login", None, _) => {
                let v: Value = parse(r)?;
                if self.password.is_none() {
                    return ok(json!({ "signedIn": true }));
                }
                let Some(c) = self.sign_in(v["password"].as_str().unwrap_or("")) else {
                    return no(401, "That isn't the password on the oven's Wi-Fi page.");
                };
                let mut out = ok(json!({ "signedIn": true }))?;
                out.headers.push(("Set-Cookie", c));
                Ok(out)
            }
            ("POST", "logout", None, _) => {
                let mine = |s: &String| r.cookie.contains(s.as_str());
                self.sessions.retain(|s| !mine(s));
                self.keep_sessions();
                let mut out = ok(json!({ "signedIn": false }))?;
                out.headers
                    .push(("Set-Cookie", "t962=; Path=/; Max-Age=0".into()));
                Ok(out)
            }
            ("GET", "password", None, _) => ok(json!({ "password": self.password })),
            ("GET", "export", None, _) => ok(self.export_json()),
            ("PATCH", "export", None, _) => {
                #[derive(serde::Deserialize)]
                struct To {
                    url: Option<String>,
                    header: Option<String>,
                }
                let t: To = parse(r)?;
                self.set_export(t.url.as_deref(), t.header.as_deref()).map_err(|e| (422, e.into()))?;
                ok(self.export_json())
            }
            ("POST", "export", Some(what @ ("test" | "runs")), None) => {
                if self.export_json()["url"].is_null() {
                    return no(409, "Give the collector's address first.");
                }
                if !self.online() {
                    return no(503, "The oven isn't on a network.");
                }
                with(202, if what == "runs" {
                    json!({ "sending": self.export_again() })
                } else {
                    self.test_export();
                    json!({ "sending": true })
                })
            }
            ("GET", "updates", None, _) => ok(self.updates_json()),
            ("PATCH", "updates", None, _) => {
                let v: Value = parse(r)?;
                let Some(on) = v["automatic"].as_bool() else {
                    return no(422, "Say whether to check for new versions, true or false.");
                };
                self.set_automatic(on);
                ok(self.updates_json())
            }
            ("POST", "updates", Some("check"), None) => {
                if !self.online() {
                    return no(503, "The oven isn't on a network with internet.");
                }
                self.check_updates();
                with(202, json!({ "checking": true }))
            }
            ("POST", "updates", Some("install"), None) => {
                self.install_update()?;
                with(202, json!({ "installing": "release" }))
            }
            (_, "updates", None, _) => no(405, "Send the firmware file with POST."),
            _ => missing(),
        }
    }

    fn profile(&self, r: &Request) -> Result<Profile, (u16, String)> {
        let mut p: Profile = parse(r)?;
        p.prepare().map_err(|e| (422, e))?;
        if p.paste.is_some() && !self.pastes.iter().any(|q| Some(q.id) == p.paste) {
            return no(422, "There's no paste with that id.");
        }
        Ok(p)
    }

    fn profile_json<'a>(&self, p: &'a Profile) -> ProfileView<'a> {
        let paste = self.pastes.iter().find(|q| Some(q.id) == p.paste);
        ProfileView { profile: p, on_oven: p.slot.is_some(), report: paste.map(|q| plan(p, q)) }
    }

    /// One entry of a list as JSON, or nothing after the last.
    pub fn item(&self, l: List, i: usize) -> Option<Vec<u8>> {
        match l {
            List::Pastes => serde_json::to_vec(self.pastes.get(i)?).ok(),
            List::Profiles => serde_json::to_vec(&self.profile_json(self.profiles.get(i)?)).ok(),
            // Newest first.
            List::Runs | List::BareRuns => {
                let r = self.runs.iter().rev().nth(i)?;
                serde_json::to_vec(&self.run_row(r, l == List::Runs)).ok()
            }
        }
    }

    /// A whole list at once, for where there is memory enough.
    pub fn whole(&self, l: List) -> Vec<u8> {
        let mut out = Vec::from([b'[']);
        for item in (0..).map_while(|i| self.item(l, i)) {
            if out.len() > 1 {
                out.push(b',')
            }
            out.extend(item)
        }
        out.push(b']');
        out
    }

    fn settings_json(&self) -> Value {
        let mut v = json!({});
        for ((name, scale, from), raw) in SETTINGS.iter().zip(self.settings) {
            let x = (raw as f32 + from) * scale * 100.0;
            v[*name] = json!((x + if x < 0.0 { -0.5 } else { 0.5 }) as i32 as f64 / 100.0);
        }
        v["fahrenheit"] = json!(self.fahrenheit);
        v
    }

    fn clock_json(&self) -> Value {
        json!({ "time": self.local(self.unix()), "zone": self.zone })
    }

    /// `None` for a time from before the clock was set.
    fn local(&self, unix: u64) -> Option<String> {
        (unix > 0).then(|| zone::local(self.zone.as_deref(), unix))
    }

    fn run_row<'a>(&self, r: &'a Run, curve: bool) -> RunRow<'a> {
        let melts = r.paste.as_ref().map(|p| p.melts_at as f32 * 10.0);
        RunRow {
            id: r.id,
            name: &r.name,
            profile: r.profile,
            paste: r.paste.as_ref().map(|p| p.name.as_str()),
            bake: r.bake,
            started: r.started,
            started_local: self.local(r.started),
            result: &r.result,
            seconds: r.samples.len().saturating_sub(1) * r.step as usize,
            peak: r.samples.iter().max().map(|&t| t as f32 / 10.0),
            melted: melts.map(|m| r.samples.iter().filter(|&&t| t as f32 >= m).count() * r.step as usize),
            report: r.paste.as_ref().map(|p| run_report(r, p)),
            notes: &r.notes,
            curve: curve.then(|| curve_of(r)),
        }
    }

    fn wifi_json(&self) -> Value {
        let n = &self.net;
        let [a, b, c, d] = n.ip;
        json!({
            "state": word(n.state),
            "ssid": n.ssid,
            "address": (n.state == NetState::Online).then(|| format!("{a}.{b}.{c}.{d}")),
            "bars": n.bars,
            "networks": self.found,
        })
    }

    fn status_json(&self) -> Value {
        let s = &self.status;
        let tenth = |t: i16| t as f64 / 10.0;
        let on = self.oven_alive();
        let problem = match self.refusal {
            _ if self.mismatch => Some("The oven's firmware doesn't match this board's. Update both."),
            None => None,
            Some(Refusal::Busy) => Some("The oven was busy."),
            Some(Refusal::BadCurve) => Some("The oven didn't accept that curve."),
            Some(Refusal::BadSlot) => Some("The oven couldn't change its list during a run."),
            Some(Refusal::BadImage) => Some("The oven didn't accept that firmware."),
            Some(Refusal::Fault) => Some("The oven has a fault. Press S on the oven first."),
        };
        let mending = self.mend.problem.map(|p| format!("The oven's start-up program isn't repaired yet: {p}. Trying again."));
        let problem = mending.as_deref().or(problem);
        json!({
            "online": on,
            "activity": if on {
                word(s.activity)
            } else {
                json!(if self.mend.open { "repairing" } else { "offline" })
            },
            "fault": s.fault.map(|f| match f {
                Fault::LeftSensor => "The left sensor isn't warming up. Is it plugged in?",
                Fault::RightSensor => "The right sensor isn't warming up. Is it plugged in?",
                Fault::TooHot => "It got too hot. Unplug the oven if it keeps climbing.",
            }),
            "problem": problem,
            "starting": self.starting(),
            "temp": tenth(s.temp10),
            "sensors": [tenth(s.left10), tenth(s.right10)],
            "aim": s.aim,
            "coolIn": self.cool_in(),
            "fahrenheit": self.fahrenheit,
            "zone": self.zone,
            "elapsed": s.elapsed,
            "total": s.total,
            "heat": s.heat,
            "fan": s.fan,
            "board": { "up": self.now / 1000, "started": self.reset, "free": self.free, "temp": self.chip10.map(tenth) },
            "run": self.current.as_ref().map(|r| json!({
                "id": r.id, "name": r.name, "profile": r.profile,
            })),
        })
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfileView<'a> {
    #[serde(flatten)]
    profile: &'a Profile,
    on_oven: bool,
    report: Option<crate::Report>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RunRow<'a> {
    id: u32,
    name: &'a str,
    profile: Option<u32>,
    paste: Option<&'a str>,
    bake: Option<u16>,
    started: u64,
    started_local: Option<String>,
    result: &'a str,
    seconds: usize,
    peak: Option<f32>,
    melted: Option<usize>,
    report: Option<crate::Report>,
    notes: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    curve: Option<Small>,
}

/// A run in few enough points for a small picture.
#[derive(serde::Serialize)]
struct Small {
    step: usize,
    planned: Vec<u16>,
    measured: Vec<u16>,
}

fn curve_of(r: &Run) -> Small {
    let plan = plan_of(r);
    let secs = ((r.samples.len().max(1) - 1) * r.step as usize).max((plan.len().max(1) - 1) * 10);
    let step = secs.div_ceil(23).max(1);
    Small {
        step,
        planned: (0..24).map_while(|i| planned(&plan, i * step)).map(|t| t as u16).collect(),
        measured: (0..24).map_while(|i| r.samples.get(i * step / r.step as usize)).map(|&t| (t.max(0) as u16 + 5) / 10).collect(),
    }
}

#[derive(serde::Serialize)]
struct RunView<'a> {
    id: u32,
    name: &'a str,
    profile: Option<u32>,
    paste: Option<&'a Paste>,
    started: u64,
    #[serde(rename = "startedLocal")]
    started_local: Option<String>,
    result: &'a str,
    notes: &'a str,
    report: Option<crate::Report>,
    tracking: Option<Tracking>,
    planned: Vec<u16>,
    step: u16,
    samples: &'a [i16],
    left: Vec<i16>,
    right: Vec<i16>,
    heat: &'a [u8],
    fan: &'a [u8],
}

/// How far the oven was from the plan, in degrees.
#[derive(serde::Serialize)]
struct Tracking {
    average: f32,
    worst: f32,
    at: usize,
}

/// A bake counts from when it first gets close. A profile counts until its plan
/// is below melting again, or past its peak when there's no paste, because how
/// the oven cools after that doesn't matter to the joints.
fn tracking(r: &Run) -> Option<Tracking> {
    let mut plan = plan_of(r);
    if r.bake.is_none() {
        let peak = *plan.iter().max()?;
        let set = r.paste.as_ref().map_or(peak, |p| (p.melts_at as u16).min(peak));
        plan.truncate(plan.iter().rposition(|&t| t >= set)? + 1);
    }
    let off = r.samples.iter().enumerate().filter_map(|(i, &t)| {
        let secs = i * r.step as usize;
        planned(&plan, secs).map(|p| (secs, t as f32 / 10.0 - p))
    });
    let (mut n, mut sum, mut worst) = (0, 0.0, (0, 0.0));
    for (secs, d) in off.skip_while(|(_, d)| r.bake.is_some() && *d < -2.0) {
        let size = if d < 0.0 { -d } else { d };
        n += 1;
        sum += size;
        if size > if worst.1 < 0.0 { -worst.1 } else { worst.1 } {
            worst = (secs, d)
        }
    }
    let tenth = |v: f32| (v * 10.0 + if v < 0.0 { -0.5 } else { 0.5 }) as i32 as f32 / 10.0;
    (n > 0).then(|| Tracking { average: tenth(sum / n as f32), worst: tenth(worst.1), at: worst.0 })
}

pub(crate) fn plan_of(r: &Run) -> Vec<u16> {
    match r.bake {
        Some(t) => vec![t; (r.samples.len() * r.step as usize).div_ceil(10) + 1],
        None => r.planned.clone(),
    }
}

pub(crate) fn sides(r: &Run) -> [Vec<i16>; 2] {
    [2, -2].map(|k| r.samples.iter().zip(&r.apart).map(|(&t, &a)| t + a as i16 * k).collect())
}

pub(crate) fn planned(temps: &[u16], secs: usize) -> Option<f32> {
    let i = secs / 10;
    let a = *temps.get(i)? as f32;
    let b = temps.get(i + 1).map_or(a, |&b| b as f32);
    Some(a + (b - a) * (secs % 10) as f32 / 10.0)
}

fn run_report(r: &Run, paste: &Paste) -> crate::Report {
    let t: Vec<f64> = r.samples.iter().map(|&t| t as f64 / 10.0).collect();
    report(&t, r.step as f64, paste)
}
