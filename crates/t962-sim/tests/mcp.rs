use serde_json::{Value, json};
use t962_portal::{Body, Request};
use t962_sim::{World, request};
use t962_ui::Screen;

const NEW: &str = "2026-07-28";

fn world() -> World {
    let mut w = World::new(9);
    run(&mut w, 1000);
    w.hub.join("Workshop", "correct horse");
    run(&mut w, 3000);
    w
}

fn run(w: &mut World, ms: u32) {
    for _ in 0..ms / 20 {
        w.step(20, 0)
    }
}

struct Ask<'a> {
    version: &'a str,
    method: &'a str,
    name: &'a str,
}

fn post(w: &mut World, a: &Ask, body: &Value) -> (u16, Value) {
    let key = w.hub.password.clone().unwrap_or_default();
    let body = body.to_string();
    let r = w.serve(&Request {
        api_key: &key,
        mcp_version: a.version,
        mcp_method: a.method,
        mcp_name: a.name,
        ..request("POST", "/mcp", body.as_bytes())
    });
    let Body::Bytes(b) = r.body else { panic!() };
    (r.status, if b.is_empty() { Value::Null } else { serde_json::from_slice(&b).unwrap() })
}

/// Asks the way a client from 2026-07-28 does.
fn new(w: &mut World, method: &str, mut params: Value) -> (u16, Value) {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": NEW,
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let name = params["name"].as_str().or(params["uri"].as_str()).unwrap_or("").to_string();
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    post(w, &Ask { version: NEW, method, name: &name }, &body)
}

/// Asks the way a client from before then does.
fn old(w: &mut World, method: &str, params: Value) -> (u16, Value) {
    let body = json!({"jsonrpc": "2.0", "id": "a", "method": method, "params": params});
    post(w, &Ask { version: "2025-11-25", method: "", name: "" }, &body)
}

fn tool(w: &mut World, name: &str, args: Value) -> (bool, Value) {
    let (status, v) = new(w, "tools/call", json!({"name": name, "arguments": args}));
    assert_eq!(status, 200, "{v}");
    let r = &v["result"];
    let text = r["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{name}: {v}"));
    let data = serde_json::from_str(text).unwrap_or(json!(text));
    (r["isError"] == false, data)
}

#[test]
fn an_older_client_connects_and_reads_the_oven() {
    let mut w = world();
    let hello = json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}});
    let (status, v) = old(&mut w, "initialize", hello);
    assert_eq!((status, &v["id"]), (200, &json!("a")));
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let ask = Ask { version: "2025-06-18", method: "", name: "" };
    assert_eq!(post(&mut w, &ask, &note), (202, Value::Null));
    assert_eq!(old(&mut w, "ping", json!({})).1["result"], json!({}));
    let (_, v) = old(&mut w, "tools/call", json!({"name": "get_status"}));
    assert!(v["result"]["content"][0]["text"].as_str().unwrap().contains(r#""activity":"idle""#));
    assert!(v["result"].get("resultType").is_none());
}

#[test]
fn a_new_client_needs_no_handshake() {
    let mut w = world();
    let (_, v) = new(&mut w, "server/discover", json!({}));
    let r = &v["result"];
    assert_eq!((&r["supportedVersions"][0], &r["resultType"]), (&json!(NEW), &json!("complete")));
    assert!(r["ttlMs"].is_u64() && r["cacheScope"].is_string() && r["capabilities"]["tools"].is_object());
    assert_eq!(r["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "open-t962");
    for (method, key, n) in [("tools/list", "tools", 25), ("resources/list", "resources", 6), ("resources/templates/list", "resourceTemplates", 3), ("prompts/list", "prompts", 2)] {
        let (_, v) = new(&mut w, method, json!({}));
        assert_eq!(v["result"][key].as_array().unwrap().len(), n, "{method}");
        assert!(v["result"]["ttlMs"].is_u64(), "{method}");
    }
}

#[test]
fn bad_requests_get_the_errors_the_protocol_names() {
    let mut w = world();
    let meta = |v: &str| json!({"io.modelcontextprotocol/protocolVersion": v, "io.modelcontextprotocol/clientCapabilities": {}});
    let body = |v: &str| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "stop", "_meta": meta(v)}});
    let mut check = |version, method, name, body: &Value, status, code| {
        let (s, v) = post(&mut w, &Ask { version, method, name }, body);
        assert_eq!((s, &v["error"]["code"]), (status, &json!(code)), "{v}");
        v
    };
    let v = check("1900-01-01", "tools/call", "stop", &body("1900-01-01"), 400, -32022);
    assert_eq!(v["error"]["data"]["supported"][0], NEW);
    check("", "tools/call", "stop", &body(NEW), 400, -32020);
    check(NEW, "tools/list", "stop", &body(NEW), 400, -32020);
    check(NEW, "tools/call", "get_status", &body(NEW), 400, -32020);
    check(NEW, "tools/list", "", &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), 400, -32602);
    check("", "", "", &json!([]), 400, -32600);
    check("", "", "", &json!(null), 400, -32700);
    let missing = json!({"jsonrpc": "2.0", "id": 1, "method": "nothing", "params": {"_meta": meta(NEW)}});
    check(NEW, "nothing", "", &missing, 404, -32601);
    check("", "", "", &json!({"jsonrpc": "2.0", "id": 1, "method": "nothing"}), 200, -32601);
}

#[test]
fn every_tool_reaches_a_route() {
    let mut w = world();
    let (_, v) = new(&mut w, "tools/list", json!({}));
    for t in v["result"]["tools"].as_array().unwrap() {
        let name = t["name"].as_str().unwrap();
        assert!(t["annotations"].is_object() && t["description"].as_str().unwrap().len() > 10);
        assert_eq!(t["inputSchema"]["type"], "object");
        let (_, said) = tool(&mut w, name, json!({"id": 1, "keep": true}));
        assert_ne!(said, "There's nothing here.", "{name}");
        assert_ne!(said, "That isn't possible here.", "{name}");
    }
}

#[test]
fn an_assistant_designs_a_profile_and_runs_it() {
    let mut w = world();
    let recipe = json!({"ramp": 1.2, "soakTemps": {"min": 150, "max": 185}, "soakSecs": 50, "climb": 1.3, "peak": 240, "holdSecs": 5, "cooling": 1.8});
    let (ok, p) = tool(&mut w, "preview_profile", json!({"name": "Try", "paste": 1, "recipe": recipe}));
    assert!(ok && p["report"]["within"] == true, "{p}");
    let (ok, p) = tool(&mut w, "save_profile", json!({"name": "By AI", "paste": 1, "recipe": recipe}));
    assert!(ok);
    let id = p["id"].clone();
    let (_, list) = tool(&mut w, "list_profiles", json!({}));
    assert!(list.as_array().unwrap().iter().any(|p| p["name"] == "By AI" && p.get("temps").is_none()));
    assert!(tool(&mut w, "start_profile", json!({"profile": id})).0);
    run(&mut w, 500);
    assert_eq!(w.app.screen, Screen::Run);
    let (ok, why) = tool(&mut w, "delete_profile", json!({"id": "../stop"}));
    assert!(!ok, "{why}");
    let (ok, why) = tool(&mut w, "start_bake", json!({"temp": 100, "minutes": 5}));
    assert_eq!((ok, why), (false, json!("The oven is already running.")));
    assert!(tool(&mut w, "stop", json!({})).0);
    run(&mut w, 500);
    assert!(!w.hub.heating());
    let (_, v) = new(&mut w, "resources/read", json!({"uri": "t962://runs/1.csv"}));
    assert!(v["result"]["contents"][0]["text"].as_str().unwrap().starts_with("seconds,"));
    let (_, v) = new(&mut w, "resources/read", json!({"uri": "t962://login"}));
    assert_eq!(v["error"]["code"], -32602);
}

#[test]
fn assistants_need_the_password_too() {
    let mut w = world();
    let r = w.serve(&request("POST", "/mcp", br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#));
    assert_eq!(r.status, 401);
    let evil = Request { origin: "http://evil.example", ..request("POST", "/mcp", b"{}") };
    assert_eq!(w.serve(&evil).status, 403);
}

#[test]
fn only_someone_signed_in_can_read_the_password() {
    let mut w = world();
    assert_eq!(w.serve(&request("GET", "/api/v1/password", b"")).status, 401);
    let key = w.hub.password.clone().unwrap();
    let r = w.serve(&Request { api_key: &key, ..request("GET", "/api/v1/password", b"") });
    let Body::Bytes(b) = r.body else { panic!() };
    assert_eq!((r.status, serde_json::from_slice::<Value>(&b).unwrap()), (200, json!({ "password": key })));
}
