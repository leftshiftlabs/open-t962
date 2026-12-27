//! Writes every screen as raw 128x64 bytes, one byte per pixel.

fn main() {
    let dir = std::env::args().nth(1).expect("output folder");
    for name in t962_sim::VIEWS {
        let s = t962_sim::visit(name);
        let px: Vec<u8> = (0..128 * 64)
            .map(|i| s.fb.px[i / 1024][i % 128] >> (i / 128 % 8) & 1)
            .collect();
        std::fs::write(format!("{dir}/{name}.raw"), px).unwrap();
    }
}
