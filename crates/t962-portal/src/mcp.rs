//! A Model Context Protocol server at `/mcp`, so AI assistants can use the oven.
//!
//! Every tool goes through the same route as the HTTP API, with the same
//! checks. Clients from before 2026-07-28 open with `initialize`, newer ones
//! describe themselves in each request. Nothing is remembered in between.

use crate::api::{Body, List, Request, Response, version};
use crate::hub::Hub;
use crate::{OPENAPI, VERSION};
use alloc::{format, string::String, string::ToString, vec::Vec};
use serde_json::{Map, Value, json};

const NEW: &str = "2026-07-28";
const OLD: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const TOOLS: &str = include_str!("../tools.json");
const META: &str = "io.modelcontextprotocol/";

const GUIDE: &str = "Controls a T-962 reflow oven: solder pastes, reflow profiles, runs and their records. \
Temperatures are always in °C and times in seconds. If `fahrenheit` is true in the status, the person reads °F, so \
convert what you tell them. A profile is built for a paste from a recipe, and its report scores it \
against the paste's data sheet. The oven has a mains heater. Never start it unless the person has just said they are \
next to it and ready. `stop` is always safe.";

const RESOURCES: [(&str, &str, &str); 6] = [
    ("status", "Oven status", "What the oven is doing right now"),
    ("profiles", "Profiles", "Every reflow profile"),
    ("pastes", "Pastes", "Solder pastes and their data sheet limits"),
    ("runs", "Runs", "The last 30 runs"),
    ("settings", "Settings", "Calibration and other settings on the oven"),
    ("openapi", "HTTP API", "OpenAPI description of the oven's API"),
];

const TEMPLATES: [(&str, &str, &str); 3] = [
    ("profiles/{id}", "Profile", "One profile with its curve"),
    ("runs/{id}", "Run", "One run with its measured curve"),
    ("runs/{id}.csv", "Run as CSV", "One run for a spreadsheet"),
];

struct Fail {
    status: u16,
    code: i32,
    why: String,
    data: Value,
}

fn fail<T>(status: u16, code: i32, why: impl Into<String>) -> Result<T, Fail> {
    Err(Fail {
        status,
        code,
        why: why.into(),
        data: Value::Null,
    })
}

fn respond(status: u16, body: String) -> Response {
    Response {
        status,
        kind: "application/json",
        body: Body::Bytes(body.into_bytes()),
        headers: Vec::new(),
    }
}

/// Undoes the encoding clients use for header values that aren't plain ASCII.
fn plain(v: &str) -> Option<String> {
    let Some(b) = v.strip_prefix("=?base64?").and_then(|v| v.strip_suffix("?=")) else {
        return Some(v.into());
    };
    let (mut out, mut bits, mut n) = (Vec::new(), 0u32, 0);
    for c in b.trim_end_matches('=').bytes() {
        let six = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | six as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    String::from_utf8(out).ok()
}

fn quote(s: &str) -> String {
    Value::from(s).to_string()
}

impl Hub {
    pub(crate) fn mcp(&mut self, r: &Request) -> Response {
        if r.method != "POST" {
            let mut out = respond(405, r#"{"error":"Send MCP messages with POST."}"#.into());
            out.headers.push(("Allow", "POST".into()));
            return out;
        }
        if !r.content_type.starts_with("application/json") {
            return respond(415, r#"{"error":"Send JSON, with Content-Type: application/json."}"#.into());
        }
        let message: Value = serde_json::from_slice(r.body).unwrap_or(Value::Null);
        let id = &message["id"];
        let reply = match message["method"].as_str() {
            _ if message.is_null() => fail(400, -32700, "That isn't JSON"),
            Some(m) if message["jsonrpc"] == "2.0" => {
                if message.get("id").is_none() {
                    return respond(202, String::new());
                }
                if id.is_string() || id.is_number() {
                    self.answer(r, m, &message["params"])
                } else {
                    fail(400, -32600, "The id must be a string or a number")
                }
            }
            _ => fail(400, -32600, "Send one JSON-RPC request at a time"),
        };
        match reply {
            Ok(result) => respond(200, format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{{result}}}}}"#)),
            Err(e) => {
                let mut error = json!({ "code": e.code, "message": e.why });
                if !e.data.is_null() {
                    error["data"] = e.data;
                }
                respond(e.status, format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{error}}}"#))
            }
        }
    }

    /// Returns the members of the result object.
    fn answer(&mut self, r: &Request, method: &str, params: &Value) -> Result<String, Fail> {
        let meta = |k: &str| params["_meta"].get(format!("{META}{k}"));
        let asked = meta("protocolVersion").and_then(Value::as_str);
        if method == "initialize" && asked.is_none() {
            let v = params["protocolVersion"].as_str();
            let v = v.filter(|v| OLD.contains(v)).unwrap_or(OLD[0]);
            return Ok(format!(
                r#""protocolVersion":"{v}","serverInfo":{},{}"#,
                server(),
                abilities()
            ));
        }
        let new = asked.is_some() || r.mcp_version == NEW;
        let want = asked.unwrap_or(r.mcp_version);
        if want != NEW && !(asked.is_none() && (want.is_empty() || OLD.contains(&want))) {
            return Err(Fail {
                status: 400,
                code: -32022,
                why: "Unsupported protocol version".into(),
                data: json!({ "supported": [NEW, OLD[0], OLD[1], OLD[2]], "requested": want }),
            });
        }
        if new {
            if asked.is_none() || !meta("clientCapabilities").is_some_and(Value::is_object) {
                return fail(400, -32602, "The request's _meta needs a protocolVersion and clientCapabilities");
            }
            let name = match method {
                "tools/call" | "prompts/get" => params["name"].as_str(),
                "resources/read" => params["uri"].as_str(),
                _ => None,
            };
            let wrong = if r.mcp_version != want {
                Some("MCP-Protocol-Version")
            } else if r.mcp_method != method {
                Some("Mcp-Method")
            } else if name.is_some() && plain(r.mcp_name).as_deref() != name {
                Some("Mcp-Name")
            } else {
                None
            };
            if let Some(h) = wrong {
                return fail(400, -32020, format!("Header mismatch: {h} is missing or doesn't match the body"));
            }
        }
        let (mut out, keep) = match method {
            "server/discover" if new => (
                format!(
                    r#""supportedVersions":["{NEW}","{}","{}","{}"],{}"#,
                    OLD[0], OLD[1], OLD[2],
                    abilities()
                ),
                Some(3_600_000),
            ),
            "ping" if !new => (String::new(), None),
            "tools/list" => (format!(r#""tools":{TOOLS}"#), Some(3_600_000)),
            "tools/call" => (self.tool(r, params)?, None),
            "resources/list" => (format!(r#""resources":{}"#, listed(&RESOURCES, "uri")), Some(3_600_000)),
            "resources/templates/list" => (
                format!(r#""resourceTemplates":{}"#, listed(&TEMPLATES, "uriTemplate")),
                Some(3_600_000),
            ),
            "resources/read" => (self.resource(r, params)?, Some(0)),
            "prompts/list" => (format!(r#""prompts":{}"#, prompts()), Some(3_600_000)),
            "prompts/get" => (prompt(params)?, None),
            _ => {
                let status = if new { 404 } else { 200 };
                return fail(status, -32601, format!("Method not found: {}", quote(method)));
            }
        };
        if new {
            out += &format!(r#","resultType":"complete","_meta":{{"{META}serverInfo":{}}}"#, server());
            if let Some(ms) = keep {
                out += &format!(r#","ttlMs":{ms},"cacheScope":"private""#);
            }
        }
        Ok(out)
    }

    fn call(&mut self, r: &Request, method: &str, path: &str, body: &Value) -> (bool, &'static str, String) {
        let path = format!("/api/v1/{path}");
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let reply = self.handle(&Request {
            method,
            path: &path,
            content_type: "application/json",
            body: body.as_bytes(),
            ..*r
        });
        let text = match reply.body {
            Body::Bytes(b) => String::from_utf8(b).unwrap_or_default(),
            Body::Text(t) => t.into(),
            Body::List(l) => String::from_utf8(self.whole(l)).unwrap_or_default(),
            Body::Asset(_) => String::new(),
        };
        (reply.status < 400, reply.kind, text)
    }

    fn tool(&mut self, r: &Request, params: &Value) -> Result<String, Fail> {
        let empty = Value::Object(Map::new());
        let mut args = match params.get("arguments") {
            None => empty,
            Some(a) if a.is_object() => a.clone(),
            Some(_) => return fail(200, -32602, "The arguments must be an object"),
        };
        let name = params["name"].as_str().unwrap_or("");
        // Only plain ids go into a path, so an argument can't pick another route.
        let id = match args.as_object_mut().and_then(|a| a.remove("id")) {
            Some(Value::String(s)) if s == "current" || s.parse::<u32>().is_ok() => Some(s),
            Some(Value::Number(n)) if n.is_u64() => Some(n.to_string()),
            None | Some(Value::Null) => None,
            Some(_) => return Ok(said(false, "The id must be a number from the list.")),
        };
        let needs_id = matches!(
            name,
            "get_profile" | "delete_profile" | "keep_on_oven" | "delete_paste" | "get_run" | "note_run" | "delete_run"
        );
        if needs_id && id.is_none() {
            return Ok(said(false, "Give the id of the one you mean."));
        }
        let at = |kind: &str| match &id {
            Some(id) => format!("{kind}/{id}"),
            None => kind.into(),
        };
        let save = if id.is_some() { "PUT" } else { "POST" };
        let none = Value::Null;
        let (method, path, body) = match name {
            "get_status" => ("GET", "status".into(), &none),
            "start_profile" => ("POST", "start".into(), &args),
            "start_bake" => ("POST", "bake".into(), &args),
            "stop" => ("POST", "stop".into(), &none),
            "list_profiles" => ("GET", "profiles".into(), &none),
            "get_profile" => ("GET", at("profiles"), &none),
            "preview_profile" => ("POST", "preview".into(), &args),
            "save_profile" => (save, at("profiles"), &args),
            "delete_profile" => ("DELETE", at("profiles"), &none),
            "keep_on_oven" => match args["keep"].as_bool() {
                Some(true) => ("PUT", at("profiles") + "/oven", &none),
                Some(false) => ("DELETE", at("profiles") + "/oven", &none),
                None => return Ok(said(false, "Say whether to keep it, true or false.")),
            },
            "list_pastes" => ("GET", "pastes".into(), &none),
            "save_paste" => (save, at("pastes"), &args),
            "delete_paste" => ("DELETE", at("pastes"), &none),
            "list_runs" => ("GET", "runs".into(), &none),
            "get_run" => ("GET", at("runs"), &none),
            "note_run" => ("PATCH", at("runs"), &args),
            "delete_run" => ("DELETE", at("runs"), &none),
            "get_settings" => ("GET", "settings".into(), &none),
            "change_settings" => ("PATCH", "settings".into(), &args),
            "set_time_zone" => ("PATCH", "clock".into(), &args),
            "get_wifi" => ("GET", "wifi".into(), &none),
            "find_networks" => ("POST", "wifi/scan".into(), &none),
            "join_network" => ("POST", "wifi/join".into(), &args),
            "get_versions" => ("GET", "updates".into(), &none),
            "check_for_update" => ("POST", "updates/check".into(), &none),
            "install_update" => ("POST", "updates/install".into(), &none),
            _ => return fail(200, -32602, format!("Unknown tool: {}", quote(name))),
        };
        if name == "list_runs" {
            // Without the small curves, which get_run has in full.
            return Ok(said(true, &String::from_utf8(self.whole(List::BareRuns)).unwrap_or_default()));
        }
        let (ok, _, mut text) = self.call(r, method, &path, body);
        if ok && name == "list_profiles" {
            // The curves would fill an assistant's memory, and get_profile has them.
            let mut list: Value = serde_json::from_str(&text).unwrap_or_default();
            for p in list.as_array_mut().into_iter().flatten() {
                p.as_object_mut().map(|p| p.remove("temps"));
            }
            text = list.to_string();
        }
        if !ok {
            let e: Value = serde_json::from_str(&text).unwrap_or_default();
            text = e["error"].as_str().unwrap_or("That didn't work.").into();
        }
        Ok(said(ok, &text))
    }

    fn resource(&mut self, r: &Request, params: &Value) -> Result<String, Fail> {
        let uri = params["uri"].as_str().unwrap_or("");
        let path = uri.strip_prefix("t962://").unwrap_or("");
        let known = RESOURCES.iter().any(|k| k.0 == path)
            || ["profiles/", "runs/"].iter().any(|k| {
                path.strip_prefix(k).is_some_and(|id| {
                    id.strip_suffix(".csv").unwrap_or(id).parse::<u32>().is_ok()
                })
            });
        let (ok, kind, text) = match path {
            "openapi" => (true, "application/json", OPENAPI.to_string()),
            _ if known => self.call(r, "GET", path, &Value::Null),
            _ => (false, "", String::new()),
        };
        if !ok {
            return fail(200, -32602, format!("Resource not found: {}", quote(uri)));
        }
        Ok(format!(
            r#""contents":[{{"uri":{},"mimeType":"{kind}","text":{}}}]"#,
            quote(uri),
            quote(&text)
        ))
    }
}

fn server() -> String {
    format!(r#"{{"name":"open-t962","title":"T-962 reflow oven","version":"{}"}}"#, version(VERSION))
}

fn abilities() -> String {
    format!(
        r#""capabilities":{{"tools":{{}},"resources":{{}},"prompts":{{}}}},"instructions":{}"#,
        quote(GUIDE)
    )
}

fn said(ok: bool, text: &str) -> String {
    format!(r#""content":[{{"type":"text","text":{}}}],"isError":{}"#, quote(text), !ok)
}

fn listed(list: &[(&str, &str, &str)], key: &str) -> Value {
    list.iter()
        .map(|(path, title, about)| {
            let kind = if path.ends_with("csv") { "text/csv" } else { "application/json" };
            json!({
                key: format!("t962://{path}"), "name": path, "title": title,
                "description": about, "mimeType": kind,
            })
        })
        .collect()
}

fn prompts() -> Value {
    json!([
        {
            "name": "design_profile", "title": "Design a profile for a paste",
            "description": "Turns a solder paste's data sheet into a paste and a tuned profile",
            "arguments": [{ "name": "paste", "description": "Paste name, or the limits from its data sheet", "required": true }],
        },
        {
            "name": "review_run", "title": "Review a run",
            "description": "Explains how a run compares with its paste and what to change",
            "arguments": [{ "name": "run", "description": "Run id. The latest one if left out", "required": false }],
        },
    ])
}

fn prompt(params: &Value) -> Result<String, Fail> {
    let arg = |k: &str| params["arguments"][k].as_str().filter(|v| !v.trim().is_empty());
    let text = match params["name"].as_str().unwrap_or("") {
        "design_profile" => {
            let Some(paste) = arg("paste") else {
                return fail(200, -32602, "This prompt needs a paste");
            };
            format!(
                "Design a reflow profile for this solder paste: {paste}\n\n\
                 1. Look in list_pastes. If it isn't there, get its limits from the data sheet, show me where each number came from, and add it with save_paste.\n\
                 2. Build a recipe and check it with preview_profile. Adjust it until every check is within its window and the index is as low as you can get it.\n\
                 3. Show me the recipe and the checks, and ask before save_profile.\n\n\
                 Don't start the oven."
            )
        }
        "review_run" => format!(
            "Review {} on the reflow oven. Read it with list_runs and get_run. Tell me which checks passed, which didn't and why, \
             comparing the measured curve with the plan. Look at `tracking`, `heat` and `fan` to tell a plan that asks too much of the oven \
             (heater at 100 and still behind) from one that is simply wrong for the paste, and at `left` and `right` for uneven heating. \
             If there are earlier runs of the same profile, compare them. Suggest specific changes to the recipe, and test them with preview_profile. \
             Ask before saving anything, and don't start the oven.",
            arg("run").map_or("the latest run".into(), |r| format!("run {r}"))
        ),
        n => return fail(200, -32602, format!("Unknown prompt: {}", quote(n))),
    };
    let text = quote(&text);
    Ok(format!(r#""messages":[{{"role":"user","content":{{"type":"text","text":{text}}}}}]"#))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_values_are_decoded() {
        assert_eq!(plain("stop").as_deref(), Some("stop"));
        assert_eq!(plain("=?base64?SGVsbG8=?=").as_deref(), Some("Hello"));
        assert_eq!(plain("=?base64?wrC0?=").as_deref(), None);
        assert_eq!(plain("=?base64?*?="), None);
    }
}
