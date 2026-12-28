<div align="center">

# open t962

**The T-962 reflow oven, with the software it should have come with.**

<img src="docs/images/panel.gif" width="640" alt="The oven's display: choosing a curve, then a run climbing to its peak and cooling down">

[What you get](#what-you-get) · [Put it on your oven](#put-it-on-your-oven) · [Updates](#updates) · [API and AI assistants](#api-and-ai-assistants) · [Credits](#credits)

</div>

The T-962 is a cheap infrared oven for soldering circuit boards. The hardware is fine. The software leaves much to be desired.

open t962 replaces it. New firmware runs on the oven's own chip, and a small ESP32-S3 board puts the oven on your Wi-Fi with a web page, an API and one-button updates.

> [!WARNING]
> **This is new, and it controls a mains heater.** It has soldered a board on a real oven, but only one oven has run it, and only a few times. A full tray came out with some of the solder not melted. Try your curve on a scrap board first, and check the joints before you do more. Never leave the oven alone while it's on, and be ready to switch it off at the wall.
>
> **Give the Wi-Fi board its own USB charger.** On the oven's 5 V supply it kept restarting.

## What you get

**A display worth looking at.** Your solder curve is a mountain, and the oven climbs it. Pick a curve, make its peak hotter or its soak longer, bake at one temperature, or join your Wi-Fi, all with the five keys the oven already has. It shows °C, or °F if you change **Degrees** in the menu.

<img src="docs/images/screens.png" width="100%" alt="Nine screens from the oven's display">

**The same oven in your browser.** Start a run from your desk and watch it live on a phone or computer, on a large chart or on a copy of the oven's own screen with its keys. It needs no app, account or cloud.

<img src="docs/images/oven.png" width="100%" alt="The web page during a run, planned and measured on one chart">

**An answer to "did that work?"** Tell it which solder paste you use. Every run is recorded and checked against the limits on that paste's data sheet: how fast it heated, how long it soaked, how long it stayed melted, and how hot it got.

<img src="docs/images/report.png" width="100%" alt="A finished run, planned against measured, with five checks against the paste's limits">

**It keeps working.** The oven's own chip does all the heating and every safety check. If the Wi-Fi drops or the ESP32 crashes, your run carries on.

### Try it without an oven

Download [docs/simulator.html](docs/simulator.html) and open it. It's one file with the whole oven inside: the real panel, the real web page, and a pretend heater.

## Put it on your oven

You need:

- a T-962 whose controller has an **LPC2134** chip
- an **ESP32-S3** board with 16 MB of flash
- a 4.7k resistor and some wire
- a computer with Python 3 and [uv](https://docs.astral.sh/uv/)

There's nothing to compile. Get `t962-wifi-board-install.bin` and `t962-oven-install.zip` from the [latest release](https://github.com/leftshiftlabs/open-t962/releases/latest), and unzip the second one.

> [!CAUTION]
> The oven has mains voltage inside. Unplug it before you open it, and close it up before you plug it in again.

### 1. Wire it up

Connect the ESP32 to the 5-pin ISP header on the oven's controller board.

<img src="docs/images/wiring.png" width="640" alt="Wiring: ISP to GPIO42 with a 4.7k resistor to ground, RESET to GPIO41, TX to GPIO1, RX to GPIO2, GND to GND">

Power the Wi-Fi board from its own USB charger, and don't connect the oven's 5 V to it. The two only share GND.

### 2. Set up the ESP32

Plug it into your computer and run:

```sh
uvx esptool --chip esp32s3 write-flash 0 t962-wifi-board-install.bin
```

### 3. Save the factory firmware

Switch the oven on, cold and empty. This reads its chip twice and compares the two:

```sh
python3 oven.py backup factory.bin
```

**Keep that file somewhere safe.** It's the only way back to the original firmware, and nobody can give you another copy.

### 4. Install

```sh
python3 oven.py install --backup factory.bin
```

It checks your backup against the oven before it changes anything, and takes about a minute. If it's interrupted, run it again.

### 5. Join your Wi-Fi

Press **F4** on the oven. Choose your network and type its password, or scan the code with your phone and do it there. The oven then shows its address and a QR code that opens the web page.

The web page asks for a password. The oven makes one up and shows it under **Pass**, where you can also change it or turn it off.

## Updates

The oven checks for a new release once a day and tells you when there is one. Nothing is installed until you press the button, under **Menu, Firmware** on the oven or **Settings** on its web page. Both chips are updated together.

It's built so an update can't leave you with a dead oven:

- **Signed.** The board only installs releases signed by this project.
- **Checked first.** Both files are downloaded and verified before anything changes.
- **Two copies.** The ESP32 keeps its old firmware next to the new one. If the new one crashes, hangs or can't get on your Wi-Fi, the old one comes back by itself.
- **Hard to interrupt.** If the power fails while the oven's chip is being updated, it asks for the file again when it comes back.

You can turn the daily check off, or install a file you built yourself.

## API and AI assistants

Everything the web page does goes through an API. Its docs are on the oven, at `http://t962.local/docs`.

```sh
curl -H "X-Api-Key: YOUR-PASSWORD" http://t962.local/api/v1/status
```

The oven is also an [MCP](https://modelcontextprotocol.io) server, so an assistant can plan a profile from a data sheet, start a run and tell you how it went.

To connect one, open **Settings** on the oven's web page and press **Set up an assistant**. It has ready-made steps for Claude Code, Codex, Cursor, VS Code, Copilot CLI, Gemini CLI, opencode, Amp, Zed and Claude Desktop, with your oven's address and password filled in. For anything else, this is what most of them take:

```json
{
  "mcpServers": {
    "oven": {
      "type": "http",
      "url": "http://t962.local/mcp",
      "headers": { "X-Api-Key": "YOUR-PASSWORD" }
    }
  }
}
```

An assistant can turn the heater on, so stay by the oven when you use one.

### Send readings to OpenTelemetry

The oven can send every reading to your own dashboards as it runs: planned and measured temperature, both sensors, heater, fan and the board's memory. Open **Settings**, **OpenTelemetry**, and enter the address of anything that takes OTLP over HTTP, such as an OpenTelemetry Collector. For a hosted service, add the header it gives you.

Runs are recorded on the oven first and sent from there, so a server that's down for a while still gets them later. Prometheus takes them directly if you start it with `--web.enable-otlp-receiver` and use `http://your-server:9090/api/v1/otlp/v1/metrics`. To let it accept runs that arrive late, add this to its configuration:

```yaml
storage:
  tsdb:
    out_of_order_time_window: 30d
```

## Build it yourself

You need Rust and Python 3. This runs the whole thing on your computer, with a simulated oven, at http://localhost:8620:

```sh
python3 web/build.py
cargo run --release -p t962-dev
```

| To | Run |
|---|---|
| test everything but the firmware | `cargo test` |
| test the oven's real firmware in an emulator | `python3 tools/oven.py test` |
| build and flash the ESP32 | `sh tools/flash.sh` |
| build the oven's firmware | `python3 tools/oven.py build` |
| publish a release | `python3 tools/release.py bump 0.3.0` |

The ESP32 build needs `espflash` and [Rust for the ESP32](https://github.com/esp-rs/espup), installed with `espup install --name esp-t962`.

[SPEC.md](SPEC.md) explains how it all works, and says what has been tested on real hardware and what hasn't. Every screen is in [docs/design.pen](docs/design.pen).

## Credits

This project stands on **[T-962-improvements](https://github.com/UnifiedEngineering/T-962-improvements)** by Werner Johansson of Unified Engineering, with Jan Pieter Waagmeester, Colin O'Flynn, Erkki Seppälä, Matthew Blythe and others. In 2014 they took this oven apart, worked out how its controller is wired, and published open firmware for it. open t962 is new code, but their work is how we knew where to start. If you'd rather not add an ESP32, or your oven has the cold junction sensor they describe, use theirs.

It's also built with:

- [esp-hal](https://github.com/esp-rs/esp-hal), [Embassy](https://embassy.dev) and [embedded-tls](https://github.com/drogue-iot/embedded-tls) on the ESP32, started by [ESP-IDF](https://github.com/espressif/esp-idf)'s bootloader
- [armv4t_emu](https://github.com/daniel5151/armv4t_emu), which lets us test the oven's firmware without an oven
- [Scalar](https://github.com/scalar/scalar) for the API docs
- [B612](https://github.com/polarsys/b612), a typeface made for aircraft cockpits

## License

open t962 is free software under the [GNU General Public License](LICENSE), version 3 or later. You can use it, change it, sell ovens with it and share it. If you pass on a changed version, share its source under the same terms.

As an additional permission under section 7 of that license, you may combine the ESP32 firmware with Espressif's Wi-Fi libraries, which are only published as compiled files, and pass on the result.
