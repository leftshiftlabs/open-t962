use t962_ui::gfx::{Align::Left, BOLD, Fb, SMALL};

/// The bootloader has no room for fonts, so its few words are drawn here.
fn pictures() -> String {
    let words = [("Updating oven", "Leave it plugged in"), ("Waiting", "for the Wi-Fi board")];
    let mut end = 0;
    let words = words.map(|(title, hint)| {
        let mut fb = Fb::new();
        end = end.max(fb.text(&BOLD, title, 2, 10, Left, true));
        end = end.max(fb.text(&SMALL, hint, 2, 21, Left, true));
        fb.px
    });
    let words = words.map(|px| [0, 1, 2].map(|page| px[page][..end as usize].to_vec()));
    let mut fb = Fb::new();
    for (i, c) in "0123456789%".chars().enumerate() {
        fb.text(&BOLD, c, i as i32 * 6, 10, Left, true);
    }
    format!(
        "static TOPS: [u8; 128] = {:?};
         static WORDS: [[[u8; {end}]; 3]; 2] = {words:?};
         static DIGITS: [[u8; 70]; 2] = [{:?}, {:?}];",
        t962_ui::tops(),
        &fb.px[0][..70],
        &fb.px[1][..70],
    )
}

fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(format!("{out}/pictures.rs"), pictures()).unwrap();
    let here = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-search={here}");
    println!("cargo:rerun-if-changed=sections.x");
    for bin in ["app", "boot", "loader"] {
        println!("cargo:rerun-if-changed={bin}.x");
        println!("cargo:rustc-link-arg-bin={bin}=-T{here}/{bin}.x");
    }
}
