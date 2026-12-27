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
    python3 tools/oven.py test    # the oven's real firmware, in an emulator

## Install it on an oven

You need an ESP32-S3 with 16 MB of flash, wired to the oven's ISP header as in [docs/wiring.html](docs/wiring.html). The oven must have an LPC2134.

1. Install the [Rust toolchain for the ESP32](https://github.com/esp-rs/espup) as `esp-t962` (`espup install --name esp-t962`) and `espflash`, then put the firmware on the ESP32:

       sh tools/flash.sh

2. Read the oven's factory firmware and keep the file somewhere safe. It's the only way back.

       python3 tools/oven.py backup factory.bin

3. With the oven cold, empty and switched on, install. It takes a minute and checks the backup first.

       python3 tools/oven.py install --backup factory.bin

4. On the oven, press F4 for Wi-Fi. After this, updates go through the web page.

## Use it with an AI assistant

The oven is an MCP server. Its address and password are on its Wi-Fi page.

    {
      "mcpServers": {
        "oven": {
          "type": "http",
          "url": "http://t962.local/mcp",
          "headers": { "X-Api-Key": "the web password" }
        }
      }
    }

## License

GPL-3.0-only, see [LICENSE](LICENSE). The B612 font and Scalar in `web/vendor` have their own licenses beside them.

The hardware details were first worked out by the [T-962-improvements](https://github.com/UnifiedEngineering/T-962-improvements) project.
