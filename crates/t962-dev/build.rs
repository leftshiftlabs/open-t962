use std::process::Command;

fn main() {
    let web = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web");
    for f in ["index.html", "docs.html", "build.py", "vendor"] {
        println!("cargo:rerun-if-changed={web}/{f}");
    }
    let packed = Command::new("python3").arg(format!("{web}/build.py")).status();
    assert!(packed.is_ok_and(|s| s.success()), "web/build.py needs python3");
}
