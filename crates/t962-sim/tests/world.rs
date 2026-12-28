use serde_json::{Value, json};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use t962_link::{Net, NetState, News, image::Header};
use t962_portal::{Body, DIPPED, Hub, OPENAPI, Request, Response};
use t962_sim::{World, request};
use t962_ui::{Fault, Key, Screen};

fn world() -> World {
    let mut w = locked();
    for k in [Key::F4, Key::F4, Key::F1, Key::S, Key::S] {
        w.key(k)
    }
    run(&mut w, 500);
    assert!(w.hub.password.is_none());
    w
}

/// As it comes, with a password.
fn locked() -> World {
    let mut w = World::new(5);
    run(&mut w, 1000);
    w.key(Key::S);
    w.hub.join("Workshop", "correct horse");
    run(&mut w, 3000);
    assert!(w.hub.online() && w.hub.oven_alive());
    w
}

/// Lets real time pass with the oven standing still.
fn run(w: &mut World, ms: u32) {
    for _ in 0..ms / 20 {
        w.step(20, 0)
    }
}

/// Lets the oven run fast.
fn heat(w: &mut World, secs: u32) {
    for _ in 0..secs {
        w.step(20, 1000)
    }
}

fn read(r: Response) -> (u16, Value) {
    let Body::Bytes(b) = &r.body else {
        return (r.status, Value::Null);
    };
    (r.status, serde_json::from_slice(b).unwrap_or(Value::Null))
}

fn call(w: &mut World, method: &str, path: &str, body: Value) -> (u16, Value) {
    let path = format!("/api/v1{path}");
    let body = if body.is_null() { vec![] } else { body.to_string().into_bytes() };
    read(w.serve(&request(method, &path, &body)))
}

fn get(w: &mut World, path: &str) -> Value {
    let (status, v) = call(w, "GET", path, Value::Null);
    assert_eq!(status, 200, "{path} {v}");
    v
}

#[test]
fn a_profile_started_from_the_web_runs_and_leaves_a_record() {
    let mut w = world();
    assert_eq!(call(&mut w, "POST", "/start", json!({"profile": 1})).0, 202);
    run(&mut w, 500);
    assert_eq!(w.app.screen, Screen::Run);
    let s = get(&mut w, "/status");
    assert_eq!((&s["activity"], &s["run"]["name"]), (&json!("reflow"), &json!("SAC305")));
    assert_eq!(call(&mut w, "POST", "/start", json!({"profile": 2})).0, 409);
    heat(&mut w, 60);
    assert!(get(&mut w, "/runs/current")["samples"].as_array().unwrap().len() > 25);
    heat(&mut w, 400);
    let r = &get(&mut w, "/runs")[0];
    assert_eq!(r["result"], "finished");
    assert_eq!(r["report"]["checks"].as_array().unwrap().len(), 5);
    let peak = r["report"]["checks"][3]["value"].as_f64().unwrap();
    assert!((230.0..249.0).contains(&peak), "{r}");
    let csv = w.serve(&request("GET", "/api/v1/runs/1.csv", b""));
    let Body::Bytes(b) = csv.body else { panic!() };
    assert!(String::from_utf8(b).unwrap().starts_with("seconds,planned,measured,left,right,heat,fan\n0,25.0,"));
    let r = get(&mut w, "/runs/1");
    let n = r["samples"].as_array().unwrap().len();
    for k in ["left", "right", "heat", "fan"] {
        assert_eq!(r[k].as_array().unwrap().len(), n, "{k}");
    }
    assert!(r["heat"].as_array().unwrap().iter().any(|h| h.as_u64() > Some(50)));
    assert!(r["tracking"]["average"].as_f64().unwrap() < 20.0, "{}", r["tracking"]);
}

#[test]
fn a_bake_records_its_target_and_every_run_can_go() {
    let mut w = world();
    assert_eq!(call(&mut w, "POST", "/bake", json!({"temp": 100, "minutes": 3})).0, 202);
    run(&mut w, 1000);
    for _ in 0..2000 {
        w.step(20, 100)
    }
    assert_eq!(call(&mut w, "DELETE", "/runs/current", Value::Null).0, 409);
    call(&mut w, "POST", "/stop", Value::Null);
    run(&mut w, 1000);
    let r = get(&mut w, "/runs/1");
    assert!(r["planned"].as_array().unwrap().iter().all(|t| t == 100) && r["planned"].as_array().unwrap().len() > 3);
    assert!(r["tracking"]["worst"].as_f64().unwrap().abs() < 15.0, "{}", r["tracking"]);
    w.restart_board();
    run(&mut w, 3000);
    assert_eq!(get(&mut w, "/runs/1"), r);
    assert_eq!(call(&mut w, "DELETE", "/runs/1", Value::Null).0, 200);
    run(&mut w, 100);
    w.restart_board();
    run(&mut w, 3000);
    assert_eq!(get(&mut w, "/runs"), json!([]));
}

#[test]
fn runs_stored_as_json_still_load() {
    let old = br#"{"id":3,"name":"SAC305","started":5,"planned":[25,50],"step":2,"samples":[250,260],"result":"finished"}"#;
    let mut w = world();
    w.hub.load("run/3", old);
    w.hub.stored = Some(Box::new(|key| (key == "run/3").then(|| old.to_vec())));
    let r = get(&mut w, "/runs/3");
    assert_eq!((&r["name"], &r["samples"], &r["heat"]), (&json!("SAC305"), &json!([250, 260]), &json!([])));
}

#[test]
fn notes_on_a_run_are_kept_with_all_of_it() {
    let mut w = world();
    bake(&mut w, 60);
    let mut before = get(&mut w, "/runs/1");
    assert_eq!(call(&mut w, "PATCH", "/runs/1", json!({"notes": "Good"})).0, 200);
    before["notes"] = json!("Good");
    assert_eq!(get(&mut w, "/runs/1"), before, "even before it is in flash");
    run(&mut w, 100);
    w.restart_board();
    run(&mut w, 3000);
    assert_eq!(get(&mut w, "/runs/1"), before);
}

#[test]
fn a_damaged_run_hides_no_others_and_can_go() {
    let mut w = world();
    for id in 1..=3 {
        let r = json!({"id": id, "name": "A", "started": 5, "planned": [25], "step": 2, "samples": [250], "result": "finished"});
        w.hub.load(&format!("run/{id}"), r.to_string().as_bytes());
    }
    w.hub.stored = Some(Box::new(|key| {
        let r = json!({"id": key[4..].parse::<u32>().unwrap(), "name": "A", "started": 5, "planned": [25], "step": 2, "samples": [250], "result": "finished"});
        (key != "run/2").then(|| r.to_string().into_bytes())
    }));
    let names = |w: &mut World| get(w, "/runs").as_array().unwrap().iter().map(|r| r["name"].clone()).collect::<Vec<_>>();
    assert_eq!(names(&mut w), ["A", "Run 2", "A"]);
    assert_eq!(call(&mut w, "GET", "/runs/2", Value::Null).0, 404);
    assert_eq!(call(&mut w, "DELETE", "/runs/2", Value::Null).0, 200);
    assert_eq!(names(&mut w), ["A", "A"]);
}

#[test]
fn a_run_keeps_its_record_when_the_board_restarts() {
    let mut w = world();
    assert_eq!(call(&mut w, "POST", "/start", json!({"profile": 2})).0, 202);
    run(&mut w, 1000);
    for _ in 0..1200 {
        w.step(20, 100)
    }
    let before = w.hub.current.clone().unwrap();
    assert!(before.samples.len() > 55, "{}", before.samples.len());
    w.restart_board();
    for _ in 0..500 {
        w.step(20, 100)
    }
    let after = w.hub.current.clone().expect("carries on");
    assert_eq!((after.id, &after.name, after.paste.is_some()), (before.id, &before.name, true));
    assert!(after.samples.len() > before.samples.len());
    assert!(after.samples.windows(2).all(|p| (p[0] - p[1]).abs() < 60), "{:?}", after.samples);
    heat(&mut w, 400);
    run(&mut w, 3000);
    let runs = get(&mut w, "/runs");
    assert_eq!((runs.as_array().unwrap().len(), &runs[0]["result"]), (1, &json!("finished")));
}

#[test]
fn a_run_started_while_the_board_restarts_is_recorded() {
    let mut w = world();
    w.restart_board();
    run(&mut w, 200);
    w.key(Key::S);
    run(&mut w, 5000);
    assert_eq!(w.hub.current.as_ref().map(|r| r.result.as_str()), Some("running"));
    w.key(Key::S);
    run(&mut w, 1000);
    assert_eq!(get(&mut w, "/runs")[0]["result"], "stopped");
}

#[test]
fn a_run_that_ends_while_the_board_restarts_is_kept() {
    let mut w = world();
    assert_eq!(call(&mut w, "POST", "/start", json!({"profile": 2})).0, 202);
    run(&mut w, 1000);
    for _ in 0..1200 {
        w.step(20, 100)
    }
    w.restart_board();
    run(&mut w, 200);
    w.key(Key::S);
    run(&mut w, 8000);
    let runs = get(&mut w, "/runs");
    assert_eq!((runs.as_array().unwrap().len(), &runs[0]["result"]), (1, &json!("lost")));
    assert!(runs[0]["seconds"].as_u64().unwrap() > 80);
}

#[test]
fn password_mode_guards_everything_but_stop() {
    let mut w = locked();
    for k in [Key::F4, Key::F4] {
        w.key(k)
    }
    run(&mut w, 500);
    let first = w.app.password.clone().expect("password on").to_string();
    assert_eq!(w.hub.password.as_deref(), Some(&*first));

    let doc: Value = serde_json::from_str(OPENAPI).unwrap();
    let mut routes = 0;
    for (path, ops) in doc["paths"].as_object().unwrap() {
        for (method, op) in ops.as_object().unwrap() {
            let method = method.to_uppercase();
            let path = path.replace("{id}", "1");
            let open = op["security"].is_array();
            let (status, v) = call(&mut w, &method, &path, Value::Null);
            assert_eq!(status == 401, !open || path == "/login" && status == 401, "{method} {path} {v}");
            routes += 1;
        }
    }
    assert_eq!(routes, 44);

    let ask = |w: &mut World, key: &str, cookie: &str| {
        w.serve(&Request { api_key: key, cookie, ..request("GET", "/api/v1/status", b"") }).status
    };
    let dashed = format!("{}-{}-{}", &first[..4], &first[4..8], &first[8..]).to_lowercase();
    assert_eq!(ask(&mut w, &dashed, ""), 200);
    assert_eq!(ask(&mut w, "WRONGWRONGWR", ""), 401);
    assert_eq!(call(&mut w, "POST", "/login", json!({"password": "nope"})).0, 401);
    let body = json!({"password": first}).to_string();
    let r = w.serve(&request("POST", "/api/v1/login", body.as_bytes()));
    let cookie = r.headers[0].1.split(';').next().unwrap().to_string();
    assert_eq!(ask(&mut w, "", &cookie), 200);
    let qr = w.serve(&request("GET", &format!("/K/{first}"), b""));
    assert_eq!((qr.status, qr.headers.len()), (303, 2));

    w.key(Key::F2);
    run(&mut w, 200);
    assert_eq!(w.app.password.as_deref(), Some(&*first));
    w.key(Key::F2);
    run(&mut w, 500);
    assert_ne!(w.app.password.as_deref(), Some(&*first));
    assert_eq!((ask(&mut w, &first, ""), ask(&mut w, "", &cookie)), (401, 401));
    w.key(Key::F1);
    run(&mut w, 500);
    assert_eq!(ask(&mut w, "", ""), 200);
}

#[test]
fn password_mode_starts_on_and_stays_as_chosen() {
    fn rand() -> u32 {
        7
    }
    let mut a = Hub::new(rand);
    a.start();
    let made = a.changes().into_iter().find(|c| c.key == "password").unwrap().value.unwrap();
    assert_eq!(a.password.as_deref().map(str::as_bytes), Some(&*made));
    for (stored, kept) in [(&made[..], a.password.clone()), (b"", None)] {
        let mut b = Hub::new(rand);
        b.load("password", stored);
        b.start();
        assert_eq!(b.password, kept);
    }
}

#[test]
fn a_phone_on_the_setup_network_needs_no_second_password() {
    let mut w = locked();
    for k in [Key::F4, Key::F2, Key::F4, Key::F3] {
        w.key(k);
        run(&mut w, 1500);
    }
    assert_eq!(call(&mut w, "POST", "/wifi/join", json!({"ssid": "Workshop", "password": "correct horse"})).0, 202);
    run(&mut w, 3000);
    assert!(w.hub.online());
    assert_eq!(call(&mut w, "GET", "/status", Value::Null).0, 401);
}

#[test]
fn every_documented_route_exists() {
    let mut w = world();
    let doc: Value = serde_json::from_str(OPENAPI).unwrap();
    for (path, ops) in doc["paths"].as_object().unwrap() {
        for (method, op) in ops.as_object().unwrap() {
            let sample = &op["requestBody"]["content"]["application/json"]["schema"];
            let (method, path) = (method.to_uppercase(), path.replace("{id}", "77"));
            let (status, v) = call(&mut w, &method, &path, sample["example"].clone());
            assert_ne!(status, 405, "{method} {path}");
            assert_ne!(v["error"], "There's nothing here.", "{method} {path}");
            assert!(op["responses"].get(status.to_string()).is_some() || status == 415,
                "{method} {path} gave {status} {v}, which isn't documented");
        }
    }
}

#[test]
fn other_websites_are_kept_out_with_password_mode_off() {
    let mut w = world();
    let body = br#"{"profile":1}"#;
    let start = request("POST", "/api/v1/start", body);
    let evil = Request { origin: "http://evil.example", ..start };
    assert_eq!(w.serve(&evil).status, 403);
    assert_eq!(w.serve(&Request { host: "evil.example", ..start }).status, 421);
    assert_eq!(w.serve(&Request { content_type: "text/plain", ..start }).status, 415);
    run(&mut w, 500);
    assert_ne!(w.app.screen, Screen::Run);
    let ours = Request { origin: "http://192.168.1.42", ..start };
    assert_eq!(w.serve(&ours).status, 202);
}

fn oven_file(version: [u8; 3]) -> Vec<u8> {
    let program: Vec<u8> = (0..60_000u32).map(|i| (i * i >> 7) as u8).collect();
    let mut f = Header::new(version, &program).to_bytes().to_vec();
    f.extend(program);
    f
}

#[test]
fn oven_firmware_goes_across_the_serial_line_and_starts() {
    let mut w = world();
    let mut bad = oven_file([0, 2, 0]);
    bad[40_000] ^= 1;
    assert_eq!(w.serve(&request("POST", "/api/v1/updates", &bad)).status, 422);
    let good = oven_file([0, 2, 0]);
    assert_eq!(w.serve(&request("POST", "/api/v1/updates", &good)).status, 202);
    run(&mut w, 3000);
    assert_eq!(w.app.screen, Screen::Update);
    assert!(get(&mut w, "/updates")["installing"]["percent"].as_u64().unwrap() > 5);
    assert_eq!(call(&mut w, "POST", "/start", json!({"profile": 1})).0, 503);
    let mut ms = 3000;
    while w.hub.oven_update.is_some() {
        run(&mut w, 100);
        ms += 100;
        assert!(ms < 60_000);
    }
    run(&mut w, 1000);
    let u = get(&mut w, "/updates");
    assert_eq!((&u["oven"], &u["last"]), (&json!("0.2.0"), &json!("installed")));
    println!("60 KB took {ms} ms");
}

#[test]
fn updates_wait_for_a_run_to_end() {
    let mut w = world();
    w.key(Key::S);
    run(&mut w, 500);
    assert!(w.hub.heating());
    let r = w.serve(&request("POST", "/api/v1/updates", &oven_file([0, 2, 0])));
    assert_eq!(r.status, 409);
    let mut esp = vec![0u8; 400];
    esp[0] = 0xe9;
    esp[12] = 9;
    esp[32..36].copy_from_slice(&0xabcd_5432u32.to_le_bytes());
    esp[80..89].copy_from_slice(b"open-t962");
    assert_eq!(w.serve(&request("POST", "/api/v1/updates", &esp)).status, 409);
    w.key(Key::S);
    run(&mut w, 500);
    assert_eq!(w.serve(&request("POST", "/api/v1/updates", &esp)).status, 202);
    run(&mut w, 2000);
    assert_eq!(w.app.screen, Screen::Update);
    run(&mut w, 12_000);
    assert!(w.hub.online() && w.hub.oven_alive(), "Wi-Fi comes back by itself");
    assert_eq!(w.app.screen, Screen::Home);
    assert_eq!(w.hub.runs.len(), 1);
}

#[test]
fn both_lists_follow_each_other() {
    let mut w = world();
    let mine = |w: &mut World| {
        let list = get(w, "/profiles");
        list.as_array().unwrap().iter().find(|p| p["name"] == "Mine 1").unwrap().clone()
    };
    assert_eq!(mine(&mut w)["onOven"], true);
    assert_eq!(call(&mut w, "PUT", "/profiles/2/oven", Value::Null).0, 200);
    run(&mut w, 500);
    assert_eq!(w.app.name(6), "Leaded 63/37");
    for k in [Key::F2].into_iter().chain([Key::F3; 5]).chain([Key::F4, Key::F3]).chain([Key::F2; 24]).chain([Key::F4, Key::S]) {
        w.key(k)
    }
    run(&mut w, 500);
    let before = t962_ui::profile::BUILTIN[0].temps[24];
    assert_eq!(mine(&mut w)["temps"][24], before + 5);
    let id = mine(&mut w)["id"].as_u64().unwrap();
    assert_eq!(call(&mut w, "DELETE", &format!("/profiles/{id}"), Value::Null).0, 200);
    run(&mut w, 500);
    assert_eq!((w.app.name(5), w.app.count()), ("Leaded 63/37", 6));

    // A new name from the panel leaves the sliders alone. A new shape doesn't.
    let leaded = |w: &mut World| get(w, "/profiles").as_array().unwrap().iter().find(|p| p["id"] == 2).unwrap().clone();
    assert!(leaded(&mut w)["recipe"].is_object());
    // Past the end of the name to Save: down to the last row, then right.
    for k in [Key::F2, Key::F4, Key::F2, Key::F4, Key::F3, Key::F3, Key::F3, Key::F1, Key::S] {
        w.key(k)
    }
    run(&mut w, 500);
    assert_eq!(leaded(&mut w)["name"], "Leaded 63/3");
    assert!(leaded(&mut w)["recipe"].is_object());
    for k in [Key::F4, Key::S, Key::F4, Key::S] {
        w.key(k)
    }
    run(&mut w, 500);
    assert!(leaded(&mut w)["recipe"].is_null());
}

fn until(w: &mut World, secs: u32, what: &str, done: impl Fn(&mut World) -> bool) {
    for _ in 0..secs * 10 {
        if done(w) {
            return;
        }
        run(w, 100)
    }
    panic!("never happened: {what}. {}", get(w, "/updates"))
}

/// The simulated board always runs this version, so its half of an update
/// can only be seen by its slot.
#[test]
fn a_release_is_found_and_put_on_both_chips_from_the_panel() {
    let mut w = world();
    let current = w.released.unwrap();
    w.released = Some([9, 0, 0]);
    for k in [Key::F3].into_iter().chain([Key::F2; 8]).chain([Key::F4]) {
        w.key(k)
    }
    assert_eq!(w.app.screen, Screen::Firmware);
    assert_eq!((w.app.version, w.app.board_version), (current, current));
    w.key(Key::F1);
    until(&mut w, 5, "found", |w| w.app.news == News::New([9, 0, 0]));
    w.key(Key::F4);
    until(&mut w, 5, "panel shows it", |w| w.app.screen == Screen::Update);
    let now = |w: &mut World| {
        let i = get(w, "/updates")["installing"].clone();
        (i["step"].as_str().unwrap_or("").to_string(), i["number"].as_u64(), i["of"].as_u64())
    };
    assert_eq!(now(&mut w), ("download".into(), Some(1), Some(3)));
    assert_eq!(call(&mut w, "POST", "/start", json!({"profile": 1})).0, 409);
    let stays = |w: &mut World| w.app.version == [9, 0, 0] || w.app.screen == Screen::Update;
    until(&mut w, 20, "restarted", |w| {
        assert!(stays(w));
        w.hub.updates.running == 1
    });
    assert_eq!(w.app.version, current, "the oven waits for the board");
    assert_eq!(now(&mut w), ("board".into(), Some(2), Some(3)));
    until(&mut w, 60, "the oven's turn", |w| {
        assert!(stays(w));
        w.app.update.1
    });
    assert_eq!(now(&mut w), ("oven".into(), Some(3), Some(3)));
    until(&mut w, 60, "oven updated", |w| {
        assert!(stays(w), "the panel left the update");
        w.app.version == [9, 0, 0]
    });
    until(&mut w, 5, "done", |w| get(w, "/updates")["installing"].is_null());
    assert_eq!(get(&mut w, "/updates")["last"], "installed");
}

#[test]
fn a_bad_release_leaves_both_chips_as_they_were() {
    let mut w = world();
    let current = w.released.unwrap();
    assert_eq!(call(&mut w, "POST", "/updates/install", Value::Null).0, 409, "nothing found yet");
    w.released = Some([9, 0, 0]);
    assert_eq!(call(&mut w, "POST", "/updates/check", Value::Null).0, 202);
    until(&mut w, 5, "found", |w| get(w, "/updates")["latest"]["newer"] == true);

    w.released = None;
    assert_eq!(call(&mut w, "POST", "/updates/install", Value::Null).0, 202);
    until(&mut w, 10, "gave up", |w| w.app.news == News::NotInstalled);
    assert_eq!(w.app.screen, Screen::Firmware);
    run(&mut w, 300);
    assert_eq!(w.hub.updates.running, 0);

    w.released = Some([9, 0, 0]);
    w.dud = true;
    assert_eq!(call(&mut w, "POST", "/updates/install", Value::Null).0, 202);
    until(&mut w, 30, "went back", |w| w.serve(&request("GET", "/api/v1/updates", b"")).status == 200 && get(w, "/updates")["last"] == "failed");
    run(&mut w, 20_000);
    assert_eq!((w.hub.updates.running, w.app.version), (0, current));
    let u = get(&mut w, "/updates");
    assert!(u["problem"].as_str().unwrap().contains("went back"), "{u}");
}

#[test]
fn looking_for_releases_by_itself_can_be_turned_off() {
    let mut w = world();
    w.released = Some([9, 0, 0]);
    assert_eq!(call(&mut w, "PATCH", "/updates", json!({"automatic": false})).0, 200);
    run(&mut w, 70_000);
    assert_eq!(get(&mut w, "/updates")["latest"], Value::Null);
    assert_eq!(call(&mut w, "PATCH", "/updates", json!({"automatic": true})).0, 200);
    until(&mut w, 5, "found", |w| w.app.news == News::New([9, 0, 0]));
    assert_eq!(w.hub.updates.running, 0, "nothing is installed without asking");
}

#[test]
fn fahrenheit_is_one_setting_for_the_panel_and_the_page() {
    let mut w = world();
    assert_eq!(get(&mut w, "/settings")["fahrenheit"], false);
    let (status, v) = call(&mut w, "PATCH", "/settings", json!({ "fahrenheit": true, "leftOffset": 1.5 }));
    assert_eq!((status, &v["fahrenheit"], &v["leftOffset"]), (200, &json!(true), &json!(1.5)));
    run(&mut w, 500);
    assert!(w.app.fahrenheit());
    assert_eq!(get(&mut w, "/status")["fahrenheit"], true);
    // The API keeps to °C.
    let (_, v) = call(&mut w, "POST", "/bake", json!({ "temp": 121, "minutes": 5 }));
    assert_eq!(v["starting"], "Bake at 121 °C");
    run(&mut w, 500);
    assert_eq!((w.app.bake_temp, w.app.shown(w.app.bake_temp)), (121, 250));
    w.key(Key::S);
    run(&mut w, 500);
    // Back to °C on the panel.
    for k in [Key::F3, Key::F2, Key::F3, Key::S] {
        w.key(k)
    }
    run(&mut w, 500);
    assert_eq!(get(&mut w, "/status")["fahrenheit"], false);
    assert_eq!(call(&mut w, "PATCH", "/settings", json!({ "fahrenheit": 1 })).0, 422);

    // Older oven firmware never says which it uses.
    w.hub.fahrenheit = None;
    assert_eq!(call(&mut w, "PATCH", "/settings", json!({ "fahrenheit": true })).0, 409);
}

#[test]
fn an_update_signs_nobody_out() {
    let mut w = locked();
    let password = w.hub.password.clone().unwrap();
    let sign_in = json!({ "password": password }).to_string().into_bytes();
    let r = w.serve(&request("POST", "/api/v1/login", &sign_in));
    let cookie = r.headers[0].1.split(';').next().unwrap().to_string();
    let ask = |w: &mut World| w.serve(&Request { cookie: &cookie, ..request("GET", "/api/v1/status", b"") }).status;
    let slot = w.hub.updates.running;
    w.released = Some([9, 0, 0]);
    w.hub.check_updates();
    run(&mut w, 3000);
    w.hub.install_update().unwrap();
    for _ in 0..600 {
        run(&mut w, 100);
        if w.hub.updates.running != slot {
            break;
        }
    }
    assert_ne!(w.hub.updates.running, slot);
    assert_eq!(ask(&mut w), 200);
    // Signing out lasts as well.
    w.serve(&Request { cookie: &cookie, ..request("POST", "/api/v1/logout", b"") });
    assert_eq!(ask(&mut w), 401);
}

/// Every request a collector gets, with its answers taken from the front.
fn collector(w: &mut World, answers: &[&'static str]) -> Rc<RefCell<Vec<Value>>> {
    let got = Rc::new(RefCell::new(Vec::new()));
    let (log, mut answers) = (got.clone(), VecDeque::from(answers.to_vec()));
    w.collector = Box::new(move |p| match answers.pop_front().unwrap_or("200 OK") {
        "" => Err("The collector doesn't answer."),
        a => {
            let good = a.starts_with('2') && !a.contains("rejected");
            if good {
                log.borrow_mut().push(serde_json::from_str(&p.body).unwrap());
            }
            let (status, body) = a.split_once('|').unwrap_or((a, "{}"));
            Ok(format!("HTTP/1.1 {status}\r\n\r\n{body}").into_bytes())
        }
    });
    got
}

/// Run number, metric, sensor, time and value of everything that arrived.
fn arrived(got: &RefCell<Vec<Value>>) -> Vec<(u32, String, String, u64, f64)> {
    let mut out = Vec::new();
    for v in got.borrow().iter() {
        for m in v["resourceMetrics"][0]["scopeMetrics"][0]["metrics"].as_array().unwrap() {
            for p in m["gauge"]["dataPoints"].as_array().unwrap() {
                let of = |key: &str| p["attributes"].as_array().unwrap().iter().find(|a| a["key"] == key).map(|a| a["value"].clone());
                let run = of("t962.run.id").map_or(0, |v| v["intValue"].as_str().unwrap().parse().unwrap());
                let sensor = of("t962.sensor").map_or(String::new(), |v| v["stringValue"].as_str().unwrap().into());
                let nanos: u64 = p["timeUnixNano"].as_str().unwrap().parse().unwrap();
                out.push((run, m["name"].as_str().unwrap().into(), sensor, nanos / 1_000_000_000, p["asDouble"].as_f64().unwrap()))
            }
        }
    }
    out
}

/// Every sample of a run arrived once, in order, with the values on record.
fn whole(w: &mut World, got: &RefCell<Vec<Value>>, id: u32) {
    let r = get(w, &format!("/runs/{id}"));
    let (start, step) = (r["started"].as_u64().unwrap(), r["step"].as_u64().unwrap());
    let all = arrived(got);
    for (name, sensor, key, scale) in [
        ("t962.temperature.measured", "", "samples", 10.0),
        ("t962.temperature.sensor", "left", "left", 10.0),
        ("t962.temperature.sensor", "right", "right", 10.0),
        ("t962.heater.power", "", "heat", 100.0),
        ("t962.fan.speed", "", "fan", 100.0),
    ] {
        let sent: Vec<_> = all.iter().filter(|a| (a.0, &*a.1, &*a.2) == (id, name, sensor)).map(|a| (a.3, (a.4 * scale).round() as i64)).collect();
        let kept: Vec<_> = r[key].as_array().unwrap().iter().enumerate().map(|(i, v)| (start + i as u64 * step, v.as_i64().unwrap())).collect();
        assert_eq!(sent, kept, "run {id} {name} {sensor}");
    }
}

fn exporting(answers: &[&'static str]) -> (World, Rc<RefCell<Vec<Value>>>) {
    let mut w = world();
    w.set_clock(1_800_000_000);
    let got = collector(&mut w, answers);
    let (status, v) = call(&mut w, "PATCH", "/export", json!({"url": "192.168.1.10", "header": "X-Key: secret"}));
    assert_eq!((status, &v["url"], &v["header"]), (200, &json!("http://192.168.1.10:4318/v1/metrics"), &json!("X-Key")));
    assert!(!v.to_string().contains("secret"));
    (w, got)
}

fn bake(w: &mut World, secs: u32) {
    assert_eq!(call(w, "POST", "/bake", json!({"temp": 60, "minutes": 5})).0, 202);
    run(w, 500);
    heat(w, secs);
    call(w, "POST", "/stop", Value::Null);
    run(w, 1000);
}

#[test]
fn readings_go_to_a_collector_during_a_run_and_between_runs() {
    let (mut w, got) = exporting(&[]);
    run(&mut w, 500);
    let v = get(&mut w, "/export");
    assert_eq!((&v["sending"], &v["problem"]), (&json!(false), &Value::Null));
    assert!(v["sent"].as_u64() >= Some(1_800_000_000));
    assert!(arrived(&got).iter().any(|a| a.0 == 0 && a.1 == "t962.temperature.measured"));
    assert!(arrived(&got).iter().any(|a| a.1 == "t962.board.uptime"));
    let before = got.borrow().len();
    run(&mut w, 130_000);
    assert_eq!(got.borrow().len(), before + 2, "one a minute");

    bake(&mut w, 200);
    let id = get(&mut w, "/runs")[0]["id"].as_u64().unwrap() as u32;
    whole(&mut w, &got, id);
    assert!(arrived(&got).iter().any(|a| a.0 == id && a.1 == "t962.temperature.target" && a.4 == 60.0));

    assert_eq!(call(&mut w, "PATCH", "/export", json!({"url": ""})).1["url"], Value::Null);
    let before = got.borrow().len();
    bake(&mut w, 60);
    assert_eq!(got.borrow().len(), before, "off");
    assert_eq!(call(&mut w, "POST", "/export/test", Value::Null).0, 409);
}

#[test]
fn a_collector_that_was_away_gets_what_it_missed() {
    let (mut w, got) = exporting(&["", "503 Busy", "401 No", "200 OK"]);
    run(&mut w, 100);
    assert_eq!(get(&mut w, "/export")["problem"], "The collector doesn't answer.");
    bake(&mut w, 100);
    bake(&mut w, 100);
    run(&mut w, 100_000);
    assert_eq!(get(&mut w, "/export")["problem"], Value::Null);
    let ids: Vec<u32> = get(&mut w, "/runs").as_array().unwrap().iter().map(|r| r["id"].as_u64().unwrap() as u32).collect();
    assert_eq!(ids.len(), 2);
    for &id in &ids {
        whole(&mut w, &got, id)
    }

    // A restart doesn't send them twice, and the address is kept.
    w.restart_board();
    run(&mut w, 8000);
    for &id in &ids {
        whole(&mut w, &got, id)
    }
    // Asked for, they all go again. A new run with a deleted one's number goes too.
    got.borrow_mut().clear();
    assert_eq!(call(&mut w, "POST", "/export/runs", Value::Null).1["sending"], 2);
    run(&mut w, 5000);
    for &id in &ids {
        whole(&mut w, &got, id)
    }
    assert_eq!(call(&mut w, "DELETE", &format!("/runs/{}", ids[0]), Value::Null).0, 200);
    got.borrow_mut().clear();
    bake(&mut w, 50);
    assert_eq!(get(&mut w, "/runs")[0]["id"], ids[0]);
    whole(&mut w, &got, ids[0]);
}

#[test]
fn readings_a_collector_refuses_are_not_sent_again() {
    let refused = r#"200 OK|{"partialSuccess":{"rejectedDataPoints":"7","errorMessage":"too old"}}"#;
    let (mut w, got) = exporting(&["400 Bad|{\"message\":\"out of order\"}", refused]);
    run(&mut w, 1000);
    assert_eq!(get(&mut w, "/export")["problem"], "The collector answered 400. out of order");
    assert!(got.borrow().is_empty());
    run(&mut w, 61_000);
    assert_eq!(get(&mut w, "/export")["problem"], "The collector turned down 7 readings. too old");
    run(&mut w, 61_000);
    assert_eq!(get(&mut w, "/export")["problem"], Value::Null);
    assert_eq!(got.borrow().len(), 1);
}

#[test]
fn a_collectors_key_only_goes_where_it_was_meant_for() {
    let (mut w, _) = exporting(&[]);
    let set = |w: &mut World, v: Value| call(w, "PATCH", "/export", v);
    assert_eq!(set(&mut w, json!({"url": "192.168.1.10/other"})).1["header"], "X-Key");
    assert_eq!(set(&mut w, json!({"url": "192.168.1.11"})).1["header"], Value::Null);
    for bad in [json!({"url": "ftp://a"}), json!({"header": "nonsense"}), json!({"header": "A: b\r\nHost: c"})] {
        assert_eq!(set(&mut w, bad).0, 422);
    }
    assert_eq!(get(&mut w, "/export")["url"], "http://192.168.1.11:4318/v1/metrics");
}

fn screen(w: &mut World) -> (u16, Vec<u8>) {
    let r = w.serve(&request("GET", "/api/v1/screen", b""));
    let Body::Bytes(b) = r.body else { panic!() };
    (r.status, b)
}

#[test]
fn the_web_page_sees_and_works_the_panel() {
    let mut w = world();
    assert_eq!(screen(&mut w).0, 202);
    run(&mut w, 600);
    for keys in [vec![], vec!["F3"], vec!["F1", "F2"], vec!["S"]] {
        for k in keys {
            assert_eq!(call(&mut w, "POST", "/key", json!({ "key": k })).0, 202);
            run(&mut w, 200);
        }
        // Until nothing moves on it.
        let still = (0..200).any(|_| {
            run(&mut w, 100);
            screen(&mut w) == (200, w.fb.px.concat())
        });
        assert!(still, "{:?}", w.app.screen);
    }
    assert_eq!(call(&mut w, "POST", "/key", json!({ "key": "F5" })).0, 422);
    // It starts over once nobody has looked for a while.
    run(&mut w, 4000);
    assert_eq!(screen(&mut w).0, 202);
    run(&mut w, 600);
    assert_eq!(screen(&mut w).0, 200);

    w.app.raise(Fault::LeftSensor);
    run(&mut w, 500);
    assert_eq!(call(&mut w, "POST", "/key", json!({ "key": "S" })).0, 409);
    w.app.incoming(t962_link::ToOven::Key(4));
    assert_eq!(w.app.screen, Screen::Fault);
}

#[test]
fn an_oven_too_old_to_send_its_screen_is_told_apart() {
    let mut w = world();
    w.no_mirror = true;
    for _ in 0..25 {
        assert_eq!(screen(&mut w).0, 202);
        run(&mut w, 100);
    }
    run(&mut w, 100);
    assert_eq!(screen(&mut w).0, 409);
}

#[test]
fn runs_say_what_they_were_and_when_in_local_time() {
    let mut w = world();
    w.set_clock(1_782_900_000);
    assert_eq!(call(&mut w, "PATCH", "/clock", json!({ "zone": "Nowhere" })).0, 422);
    assert_eq!(call(&mut w, "PATCH", "/clock", json!({ "zone": "America/New_York" })).0, 200);
    call(&mut w, "POST", "/start", json!({ "profile": 1 }));
    run(&mut w, 1000);
    heat(&mut w, 460);
    call(&mut w, "POST", "/bake", json!({ "temp": 100, "minutes": 1 }));
    run(&mut w, 1000);
    heat(&mut w, 300);
    run(&mut w, 200);
    w.restart_board();
    run(&mut w, 3000);
    assert_eq!(get(&mut w, "/status")["zone"], "America/New_York");
    let runs = get(&mut w, "/runs");
    let (bake, solder) = (&runs[0], &runs[1]);
    assert!(solder["startedLocal"].as_str().unwrap().ends_with("-04:00"), "{solder}");
    assert!(solder["paste"].is_string() && solder["peak"].as_f64().unwrap() > 225.0 && solder["melted"].as_u64().unwrap() > 20, "{solder}");
    assert_eq!((&bake["bake"], &bake["paste"], &bake["melted"]), (&json!(100), &json!(null), &json!(null)));
    for r in [bake, solder] {
        let c = &r["curve"];
        let (p, m) = (c["planned"].as_array().unwrap(), c["measured"].as_array().unwrap());
        assert!((10..=24).contains(&p.len()) && (10..=24).contains(&m.len()), "{c}");
        assert!(m.iter().map(|t| t.as_f64().unwrap()).fold(0.0, f64::max) > r["peak"].as_f64().unwrap() - 12.0, "{c}");
    }
    assert_eq!(call(&mut w, "PATCH", "/clock", json!({ "zone": "" })).1["zone"], json!(null));
}

#[test]
fn the_oven_knows_the_boards_version_after_either_restarts() {
    let mut w = world();
    assert_eq!(w.app.board_version, w.app.version);
    w.restart_oven();
    run(&mut w, 2000);
    assert_eq!(w.app.board_version, w.app.version);
    // The board starts first, and its greeting goes unheard.
    w.restart_board();
    run(&mut w, 1400);
    w.app.board_version = [0; 3];
    run(&mut w, 1500);
    w.restart_oven();
    run(&mut w, 2000);
    assert_eq!(w.app.board_version, w.app.version);
}

#[test]
fn one_key_on_the_panel_gets_back_on_wifi() {
    let mut w = t962_sim::visit("Firmware");
    // The router was off for a while.
    w.hub.net_changed(Net { state: NetState::NotFound, ssid: "Workshop".try_into().unwrap(), ..Default::default() });
    run(&mut w, 500);
    w.key(Key::F1);
    run(&mut w, 3000);
    assert_eq!((w.hub.net.state, w.app.screen), (NetState::Online, Screen::Firmware));
}

#[test]
fn wifi_comes_back_by_itself_after_every_kind_of_restart() {
    // Watches the panel until the board is online with the same network again.
    let back = |w: &mut World| {
        let mut online = false;
        for _ in 0..200 {
            run(w, 50);
            let net = &w.app.net;
            assert!(!w.app.board || !matches!(net.state, NetState::Off | NetState::Unset), "{net:?}");
            online = w.app.board && net.state == NetState::Online && w.hub.online();
        }
        assert!(online && w.app.net.ssid == "Workshop");
    };
    let mut w = world();
    w.restart_oven();
    back(&mut w);
    w.restart_board();
    back(&mut w);
    w.restart_board();
    w.restart_oven();
    back(&mut w);
    assert_eq!(w.serve(&request("POST", "/api/v1/updates", &oven_file([0, 2, 0]))).status, 202);
    until(&mut w, 60, "installed", |w| w.app.version == [0, 2, 0]);
    back(&mut w);
    // A lost message is made up for.
    w.app.net.state = NetState::NotFound;
    run(&mut w, 6000);
    assert_eq!(w.app.net.state, NetState::Online);

    // Switched off by hand, it stays off.
    w.key(Key::F4);
    w.key(Key::F1);
    run(&mut w, 1000);
    assert_eq!((w.app.screen, w.hub.net.state), (Screen::Wifi, NetState::Off));
    w.restart_board();
    run(&mut w, 8000);
    assert_eq!((w.hub.net.state, w.app.net.state), (NetState::Off, NetState::Off));
}

#[test]
fn switching_wifi_shows_at_once_and_survives_a_restart() {
    let mut w = world();
    w.key(Key::F4);
    for on in [false, true, false, true] {
        w.key(Key::F1);
        // A second press right after it doesn't undo the first.
        run(&mut w, 200);
        w.key(Key::F1);
        run(&mut w, 200);
        assert_eq!(w.app.net.state != NetState::Off, on);
        run(&mut w, 4000);
        assert_eq!((w.app.net.state == NetState::Online, w.hub.online()), (on, on));
    }
    // The board loses power as the key is pressed.
    for on in [false, true] {
        w.restart_board();
        w.key(Key::F1);
        run(&mut w, 12_000);
        assert_eq!((w.app.net.state == NetState::Online, w.hub.online()), (on, on));
    }
}

#[test]
fn a_hot_oven_says_when_it_will_be_cool() {
    let mut w = world();
    call(&mut w, "POST", "/start", json!({"profile": 1}));
    run(&mut w, 1000);
    assert!(w.app.heating() && get(&mut w, "/status")["coolIn"].is_null());
    while w.app.heating() {
        w.step(1000, 1000)
    }
    let mut said = Vec::new();
    while w.app.temp() > 50 {
        w.step(1000, 1000);
        said.push(get(&mut w, "/status")["coolIn"].as_i64());
        assert!(said.len() < 3000);
    }
    assert!(said[..28].iter().all(Option::is_none) && said[40..said.len() - 10].iter().all(Option::is_some));
    assert!(said[40] > said[120] && said[120] > said[200]);
    w.step(6000, 6000);
    assert!(get(&mut w, "/status")["coolIn"].is_null());
}

#[test]
fn weak_power_does_not_end_a_trial_but_anything_else_does() {
    let start = |record: &[u8], why: &str| {
        let mut h = Hub::new(|| 7);
        h.load("trial", record);
        h.updates.running = 1;
        h.reset = why.into();
        assert!(h.on_trial());
        let fine = h.may_go_on();
        (fine, h.changes().pop().unwrap().value.unwrap())
    };
    // As 0.2.6 wrote it.
    let first = br#"{"slot":1,"oven":false}"#.to_vec();
    for why in ["restarted itself", "panic at main.rs:1", "CoreMwdt1"] {
        assert!(!start(&first, why).0, "{why}");
    }
    let mut record = first;
    let mut lasted = 0;
    while let (true, r) = start(&record, if lasted % 2 == 0 { DIPPED } else { "power" }) {
        record = r;
        lasted += 1;
    }
    assert_eq!(lasted, 10, "it may still be the new firmware's fault");

    let mut h = Hub::new(|| 7);
    h.load("trial", br#"{"slot":1,"oven":false}"#);
    assert!(!h.on_trial(), "the old firmware is back");
}
