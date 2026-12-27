# open t962

New firmware for the T-962 reflow oven. It replaces the software on the oven's own chip and adds an ESP32-S3 that puts the oven on Wi-Fi, with a web page, an API and updates.

- **On the oven:** live curves, a profile editor, baking, and Wi-Fi setup, all drawn for the 128 x 64 display.
- **In the browser:** solder pastes with their data sheet limits, profiles built from them, live runs, and a record of each run scored against its paste.
- **For scripts:** everything the page does, through a documented API with its docs served by the oven.

Open [docs/simulator.html](docs/simulator.html) in a browser to try the panel and the web page without an oven.

> **This controls a mains heater.** Stay with the oven while it runs, and be ready to switch it off at the wall. Installing the oven firmware erases the factory one, so make a backup first.

[SPEC.md](SPEC.md) covers the design, the wiring, what has been tested on real hardware and what hasn't.

## Try it on a computer

You need Rust and Python 3.

    cargo run --release -p t962-dev

That serves the web page at http://localhost:8620, the API docs at `/docs` and the oven's panel at `/panel`, with a simulated oven behind them. The password is on the panel's Wi-Fi page.

    cargo test

## License

GPL-3.0-only, see [LICENSE](LICENSE). The B612 font and Scalar in `web/vendor` have their own licenses beside them.

The hardware details were first worked out by the [T-962-improvements](https://github.com/UnifiedEngineering/T-962-improvements) project.
