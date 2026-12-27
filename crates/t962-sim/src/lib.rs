//! The whole machine without the hardware: panel, oven, serial line, Wi-Fi
//! board and home router. Runs in the browser and behind the dev server.

mod wasm;
mod world;

use t962_link::{Curve, Fault};
use t962_ui::{Key, Screen};
pub use world::{World, request};

fn go(w: &mut World, keys: &[Key], ms: u32) {
    for k in keys {
        w.key(*k);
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

/// Types one character the way a person would.
fn press_for(w: &mut World, c: u8) {
    use Key::*;
    if w.app.screen != Screen::Typing {
        return;
    }
    let set = match c {
        b'a'..=b'z' => F1,
        b'A'..=b'Z' => F2,
        _ => F3,
    };
    if w.app.typing.choice(0).first().is_some_and(|f| match set {
        F1 => !f.is_ascii_lowercase(),
        F2 => !f.is_ascii_uppercase(),
        _ => f.is_ascii_alphabetic(),
    }) {
        w.key(S)
    }
    if !w.app.typing.choosing() {
        w.key(set)
    }
    let n = w.app.typing.text.len();
    while w.app.typing.text.len() == n {
        let k = (0..4).find(|&k| w.app.typing.choice(k).contains(&c));
        w.key([F1, F2, F3, F4][k.expect("typable") as usize]);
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
        w.hub.join("Workshop", "correct horse");
        settle(&mut w, 2500);
        go(&mut w, &[S], 0);
    }
    match name {
        "Home" => {}
        "Curves" => go(&mut w, &[F2], 0),
        "Edit" => {
            go(&mut w, &[F2, F2, F2, F4], 0);
            go(&mut w, &[F2; 24], 0)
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
        "Done" => go(&mut w, &[S], 392_000),
        "Safe" => go(&mut w, &[S], 900_000),
        "Fault" => {
            go(&mut w, &[S], 60_000);
            w.app.raise(Fault::LeftSensor)
        }
        "Wi-Fi off" => go(&mut w, &[F3, F4], 0),
        "Wi-Fi set up" => go(&mut w, &[F4, F1], 0),
        "Wi-Fi networks" => {
            go(&mut w, &[F4, F1, F2], 0);
            settle(&mut w, 1600);
            go(&mut w, &[F2], 0)
        }
        "Wi-Fi typing" | "Wi-Fi typing a letter" | "Wi-Fi ready to join" => {
            go(&mut w, &[F4, F1, F2], 0);
            settle(&mut w, 1600);
            go(&mut w, &[F4], 0);
            let text: &[u8] = match name {
                "Wi-Fi typing" => b"corr",
                "Wi-Fi typing a letter" => b"correct h",
                _ => b"correct horse",
            };
            for &c in text {
                press_for(&mut w, c)
            }
            match name {
                "Wi-Fi typing" => {}
                "Wi-Fi typing a letter" => go(&mut w, &[F3], 0),
                _ => go(&mut w, &[S], 0),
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
        "Updating oven" => {
            w.show_update(43);
            w.app.update.1 = true
        }
        "Firmware" | "New firmware" | "Firmware not installed" => {
            if name != "Firmware" {
                w.released = Some([0, 9, 0])
            }
            go(&mut w, &[F3], 0);
            go(&mut w, &[F2; 8], 0);
            go(&mut w, &[F4, F1], 0);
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

pub const VIEWS: [&str; 36] = [
    "Boot",
    "Home",
    "Curves",
    "Edit",
    "Bake",
    "Bake time",
    "Baking",
    "Bake in Fahrenheit",
    "Settings",
    "About",
    "Preheat",
    "Climb",
    "Peak",
    "Cooling",
    "Done",
    "Safe",
    "Fault",
    "Wi-Fi off",
    "Wi-Fi set up",
    "Wi-Fi networks",
    "Wi-Fi typing",
    "Wi-Fi typing a letter",
    "Wi-Fi ready to join",
    "Wi-Fi joining",
    "Wi-Fi wrong password",
    "Wi-Fi phone",
    "Online",
    "Open on phone",
    "Password off",
    "Password on",
    "Rotate",
    "Updating",
    "Updating oven",
    "Firmware",
    "New firmware",
    "Firmware not installed",
];

/// A curve someone made on the panel, so the list has more than built-ins.
pub(crate) fn sample() -> Curve {
    Curve {
        name: "Mine 1".try_into().expect("short"),
        melt: 217,
        temps: t962_ui::profile::BUILTIN[0].temps.iter().copied().collect(),
    }
}
