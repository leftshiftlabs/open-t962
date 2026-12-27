fn main() {
    let here = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-search={here}");
    println!("cargo:rerun-if-changed=sections.x");
    for bin in ["app", "boot", "loader"] {
        println!("cargo:rerun-if-changed={bin}.x");
        println!("cargo:rustc-link-arg-bin={bin}=-T{here}/{bin}.x");
    }
}
