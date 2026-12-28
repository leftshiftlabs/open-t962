//! The Wi-Fi board has about 60 KB to spare, so nothing it answers with may
//! need much at once.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use t962_portal::{Body, Hub, List};
use t962_sim::{World, request};
use t962_ui::Key;

struct Watched;

static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

// SAFETY: it only counts what passes through.
unsafe impl GlobalAlloc for Watched {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        MOST.fetch_max(NOW.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static HEAP: Watched = Watched;

/// The tests share the counters.
static TURN: Mutex<()> = Mutex::new(());

fn needs<T>(f: impl FnOnce() -> T) -> (usize, T) {
    let before = NOW.load(Relaxed);
    MOST.store(before, Relaxed);
    let r = f();
    (MOST.load(Relaxed) - before, r)
}

#[test]
fn long_lists_need_little_memory() {
    let _turn = TURN.lock();
    let mut w = World::new(5);
    let run = |w: &mut World, ms: u32| (0..ms / 20).for_each(|_| w.step(20, 0));
    run(&mut w, 1000);
    w.key(Key::S);
    w.hub.join("Workshop", "correct horse");
    run(&mut w, 3000);
    for k in [Key::F4, Key::F4, Key::F1, Key::S, Key::S] {
        w.key(k)
    }
    run(&mut w, 500);
    assert!(w.hub.password.is_none() && w.hub.online());
    let recipe = r#"{"ramp":1.2,"soakTemps":{"min":100,"max":150},"soakSecs":90,"climb":1.2,"peak":220,"holdSecs":5,"cooling":1.6}"#;
    for i in 0..30 {
        let body = format!(r#"{{"name":"Mine {i}","paste":1,"recipe":{recipe}}}"#);
        let r = w.serve(&request("POST", "/api/v1/profiles", body.as_bytes()));
        assert_eq!(r.status, 201);
    }
    assert_eq!(w.serve(&request("POST", "/api/v1/start", br#"{"profile":1}"#)).status, 202);
    (0..400).for_each(|_| w.step(100, 1000));

    for (path, l) in [("/api/v1/pastes", List::Pastes), ("/api/v1/profiles", List::Profiles), ("/api/v1/runs", List::Runs)] {
        let (n, r) = needs(|| w.hub.handle(&request("GET", path, b"")));
        assert!(matches!(r.body, Body::List(x) if x == l) && n < 2000, "{path} {n}");
        let mut count = 0;
        loop {
            let (n, item) = needs(|| w.hub.item(l, count));
            assert!(n < 8000, "{path} {count} {n}");
            if item.is_none() {
                break;
            }
            count += 1;
        }
        assert!(count > if l == List::Profiles { 30 } else { 0 }, "{path} {count}");
    }
    for path in ["/api/v1/status", "/api/v1/runs/1", "/api/v1/profiles/1", "/api/v1/wifi"] {
        let (n, r) = needs(|| w.hub.handle(&request("GET", path, b"")));
        assert_eq!(r.status, 200, "{path}");
        assert!(n < 24_000, "{path} {n}");
    }
}

#[test]
fn a_full_list_of_runs_leaves_room_for_an_update() {
    let _turn = TURN.lock();
    let sizes = |n: usize| vec![50; n];
    let notes = "Fine. ".repeat(66);
    let mut hub = Hub::new(|| 7);
    let before = NOW.load(Relaxed);
    for id in 1..=30 {
        let run = serde_json::json!({
            "id": id, "name": "A profile's name", "started": 5, "planned": sizes(60), "step": 2, "samples": sizes(300),
            "apart": sizes(300), "heat": sizes(300), "fan": sizes(300), "result": "finished", "notes": notes,
        });
        hub.load(&format!("run/{id}"), run.to_string().as_bytes());
    }
    assert_eq!(hub.runs.len(), 30);
    let n = NOW.load(Relaxed) - before;
    println!("{n}");
    assert!(n < 2000, "{n}");
}
