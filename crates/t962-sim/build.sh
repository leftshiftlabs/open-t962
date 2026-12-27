#!/bin/sh
# Builds docs/simulator.html, a single file with the oven and its web page inside.
set -e
cd "$(dirname "$0")/../.."
python3 web/build.py
# Keep this computer's folder names out of the file.
export RUSTFLAGS="--remap-path-prefix=$HOME=home"
cargo +nightly build -q --release -p t962-sim --target wasm32-unknown-unknown
python3 - <<'PY'
import base64
wasm = base64.b64encode(open("target/wasm32-unknown-unknown/release/t962_sim.wasm", "rb").read()).decode()
web = base64.b64encode(open("web/dist/index.html", "rb").read()).decode()
page = open("crates/t962-sim/page.html").read()
open("docs/simulator.html", "w").write(page.replace("@WASM@", wasm).replace("@WEB@", web))
PY
