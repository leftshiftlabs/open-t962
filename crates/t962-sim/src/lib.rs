//! The whole machine without the hardware: panel, oven, serial line, Wi-Fi
//! board and home router. Runs in the browser and behind the dev server.

mod wasm;
mod world;

use t962_link::{Curve, Doing, Fault, ToOven, image::Header};
use t962_ui::app::SAFE;
use t962_ui::{Key, Screen};
pub use world::{World, request};

fn go(w: &mut World, keys: &[Key], ms: u32) {
    for k in keys {
        w.key(*k);
        // The panel holds on to a switch of Wi-Fi for a second.
        if w.app.screen == Screen::Wifi && *k == Key::F1 {
            settle(w, 1200)
        }
        w.step(400, 0);
    }
    for _ in 0..ms / 250 {
        w.step(10, 250)
    }
}

fn settle(w: &mut World, ms: u32) {
    for _ in 0..ms / 50 {
        w.step(50, 0)
    }
}

/// Types on the panel's keyboard the way a person would.
fn write(w: &mut World, text: &str) {
    for c in text.bytes() {
        let n = w.app.typing.text.len();
        while w.app.typing.text.len() == n {
            w.key(w.app.typing.towards(c))
        }
    }
}

/// Jumps to a screen as a user would reach it, with the oven at a matching temperature.
pub fn visit(name: &str) -> World {
    use Key::*;
    let mut w = World::new(1);
    if name == "Boot" {
        w.step(2300, 0);
        return w;
    }
    settle(&mut w, 300);
    go(&mut w, &[S], 0);
    if !name.starts_with("Wi-Fi") && name != "Settings" {
        go(&mut w, &[F4, F1], 0);
        w.hub.join(if name.ends_with("offline") { "Garage" } else { "Workshop" }, "correct horse");
        settle(&mut w, 2500);
        go(&mut w, &[S], 0);
    }
    match name {
        "Home" | "Home offline" => {}
        "Curves" => go(&mut w, &[F2], 0),
        "Change a curve" | "Shape" | "Shape, longer soak" | "Dots" | "Name" | "Delete" => {
            go(&mut w, &[F2, F2, F4], 0);
            match name {
                "Shape" => go(&mut w, &[S, F4, F4], 0),
                "Shape, longer soak" => go(&mut w, &[S, F2, F2, F4, F4, F4, F4, F4], 0),
                "Dots" => {
                    go(&mut w, &[F3], 0);
                    go(&mut w, &[F2; 24], 0)
                }
                "Name" => {
                    go(&mut w, &[F2, F4], 0);
                    write(&mut w, "2")
                }
                "Delete" => go(&mut w, &[F4], 0),
                _ => {}
            }
        }
        "Bake" => go(&mut w, &[F1], 0),
        "Bake time" => go(&mut w, &[F1, F2], 0),
        "Baking" => go(&mut w, &[F1, S], 1_900_000),
        "Bake in Fahrenheit" => go(&mut w, &[F3, F2, F4, S, F1, F4], 0),
        "Settings" => go(&mut w, &[F3, F2], 0),
        "About" => {
            go(&mut w, &[F3], 0);
            go(&mut w, &[F2; 9], 0);
            go(&mut w, &[F4], 0)
        }
        "Preheat" => go(&mut w, &[S], 95_000),
        "Climb" => go(&mut w, &[S], 180_000),
        "Peak" => go(&mut w, &[S], 243_000),
        "Cooling" => go(&mut w, &[S], 325_000),
        "Done" => go(&mut w, &[S], 440_000),
        "Safe" => {
            go(&mut w, &[S], 392_000);
            while w.app.temp() > SAFE {
                w.step(50, 1000)
            }
        }
        "Fault" => {
            go(&mut w, &[S], 60_000);
            w.app.raise(Fault::LeftSensor)
        }
        "Wi-Fi off" => go(&mut w, &[F3, F4], 0),
        "Wi-Fi set up" => go(&mut w, &[F4, F1], 0),
        "Wi-Fi turning on" => {
            go(&mut w, &[F4], 0);
            w.key(F1)
        }
        "Wi-Fi networks" => {
            go(&mut w, &[F4, F1, F2], 0);
            settle(&mut w, 1600);
            go(&mut w, &[F2], 0)
        }
        "Wi-Fi typing" | "Wi-Fi symbols" | "Wi-Fi ready to join" => {
            go(&mut w, &[F4, F1, F2], 0);
            settle(&mut w, 1600);
            go(&mut w, &[F4], 0);
            write(&mut w, if name == "Wi-Fi ready to join" { "correct horse" } else { "corr" });
            match name {
                "Wi-Fi typing" => {}
                "Wi-Fi symbols" => write(&mut w, "3&"),
                _ => go(&mut w, &[F3, F3, F3, F2, F2, F2], 0),
            }
        }
        "Wi-Fi joining" => {
            go(&mut w, &[F4, F1], 0);
            w.hub.join("Workshop", "correct horse");
            settle(&mut w, 900)
        }
        "Wi-Fi wrong password" => {
            go(&mut w, &[F4, F1], 0);
            w.hub.join("Workshop", "wrong password");
            settle(&mut w, 2500)
        }
        "Wi-Fi not found" => {
            go(&mut w, &[F4, F1], 0);
            w.hub.join("Garage", "correct horse");
            settle(&mut w, 2500)
        }
        "Wi-Fi phone" => {
            go(&mut w, &[F4, F1, F3], 0);
            settle(&mut w, 800)
        }
        "Online" => go(&mut w, &[F4], 0),
        "Open on phone" => {
            go(&mut w, &[F4, F4, S, F3], 0);
        }
        "Password off" => go(&mut w, &[F4, F4, F1], 0),
        "Password on" => go(&mut w, &[F4, F4], 1800),
        "Rotate" => {
            go(&mut w, &[F4, F4], 1800);
            go(&mut w, &[F2], 0)
        }
        "Updating" => w.show_update(43),
        "Downloading" => w.show_step(1, Doing::Download(43)),
        "Starting Wi-Fi" => w.show_step(2, Doing::Restart),
        "Updating oven" => {
            w.show_step(2, Doing::Restart);
            w.app.incoming(ToOven::UpdateBegin(Header::new([9, 0, 0], &[0; 1000])))
        }
        "Menu" => {
            go(&mut w, &[F3], 0);
            go(&mut w, &[F2; 8], 0)
        }
        "Menu with an update" => {
            w.released = Some([0, 9, 0]);
            go(&mut w, &[F3], 0);
            go(&mut w, &[F2; 8], 0);
            go(&mut w, &[F4, F1], 0);
            settle(&mut w, 2000);
            go(&mut w, &[S], 0)
        }
        "New loading screen offered" | "New loading screen" | "Loading screen installing" => {
            w.app.new_boot = true;
            go(&mut w, &[F3], 0);
            go(&mut w, &[F2; 8], 0);
            go(&mut w, &[F4, F1], 0);
            settle(&mut w, 2000);
            if name != "New loading screen offered" {
                go(&mut w, &[F4], 0);
                settle(&mut w, 3500)
            }
            if name == "Loading screen installing" {
                w.restart_board();
                w.key(F4)
            }
        }
        "Firmware" | "Firmware offline" | "New firmware" | "Firmware not installed" => {
            if !matches!(name, "Firmware" | "Firmware offline") {
                w.released = Some([0, 9, 0])
            }
            go(&mut w, &[F3], 0);
            go(&mut w, &[F2; 8], 0);
            go(&mut w, if name == "Firmware offline" { &[F4] } else { &[F4, F1] }, 0);
            settle(&mut w, 2000);
            if name == "Firmware not installed" {
                w.released = None;
                go(&mut w, &[F4], 0);
                settle(&mut w, 5000)
            }
        }
        _ => panic!("no screen called {name}"),
    }
    settle(&mut w, if name == "Rotate" || name == "Updating" { 400 } else { 600 });
    assert!(w.app.screen != Screen::Boot);
    w
}

pub const VIEWS: [&str; 52] = [
    "Boot",
    "Home",
    "Home offline",
    "Curves",
    "Change a curve",
    "Shape",
    "Shape, longer soak",
    "Dots",
    "Name",
    "Delete",
    "Bake",
    "Bake time",
    "Baking",
    "Bake in Fahrenheit",
    "Settings",
    "Menu",
    "Menu with an update",
    "About",
    "Preheat",
    "Climb",
    "Peak",
    "Cooling",
    "Done",
    "Safe",
    "Fault",
    "Wi-Fi off",
    "Wi-Fi turning on",
    "Wi-Fi set up",
    "Wi-Fi networks",
    "Wi-Fi typing",
    "Wi-Fi symbols",
    "Wi-Fi ready to join",
    "Wi-Fi joining",
    "Wi-Fi wrong password",
    "Wi-Fi not found",
    "Wi-Fi phone",
    "Online",
    "Open on phone",
    "Password off",
    "Password on",
    "Rotate",
    "Updating",
    "Downloading",
    "Starting Wi-Fi",
    "Updating oven",
    "Firmware",
    "Firmware offline",
    "New firmware",
    "Firmware not installed",
    "New loading screen offered",
    "New loading screen",
    "Loading screen installing",
];

/// A curve someone made on the panel, so the list has more than built-ins.
pub(crate) fn sample() -> Curve {
    Curve {
        name: "Mine 1".try_into().expect("short"),
        melt: 217,
        temps: t962_ui::profile::BUILTIN[0].temps.iter().copied().collect(),
    }
}
