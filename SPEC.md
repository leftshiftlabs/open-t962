# open t962 spec

New firmware for both chips in the oven setup: the oven's own LPC2134 and an ESP32-S3 on its ISP header. The oven keeps control of heat. The ESP32 ("the Wi-Fi board") adds a web page, an API and updates.

Each claim below is marked where it matters:

- **Measured**: seen on the real hardware.
- **Factory code**: read or emulated from the factory firmware dump.
- **Simulated**: works in the simulator and its tests, not yet on hardware.
- **Planned**: designed, not written.

## 1. Who does what

| Oven chip | Wi-Fi board |
|---|---|
| Sensors, heater, fan, beeper | Wi-Fi, web page, API, docs |
| Runs the curve and every safety cutoff | Paste and profile library, run records |
| Panel: display and five keys | Makes and checks the web password |
| Keeps 5 built-in and 6 saved curves | Holds firmware files and sends them to the oven |

A run continues if the Wi-Fi board crashes or the network drops. The oven works on its own with no board fitted.

## 2. Hardware

| Oven header | ESP32-S3 | Notes |
|---|---|---|
| 1 ISP | GPIO42 | Five 1k resistors in series from this pin to GND |
| 2 RESET | GPIO41 | |
| 3 TX | GPIO1 | 3.3 V |
| 4 RX | GPIO2 | 3.3 V |
| 5 GND | GND | |

GPIO41 and GPIO42 must be **open-drain, active low, never driven high**. The ESP32 has 16 MB of flash. See [docs/wiring.html](docs/wiring.html). (Measured)

### Oven chip pins

| Function | Pins | Source |
|---|---|---|
| Heater, active low | P0.9 | Factory code |
| Fan, active low | P0.8 | Factory code |
| Beeper | P0.21 | Factory code, use inferred |
| Keys F1, F2, F3, F4, S, active low | P0.23, P0.15, P0.16, P0.4, P0.20 | Factory code |
| Display data, RS, RW, E, CS | P1.16-23, P0.22, P0.19, P0.18, P0.12 and P0.13 | Factory code |
| Temperature sensors | ADC0 channels 1 and 2 | Factory code |

The factory firmware switches heat on when the oven is 5 or more below target and the fan on when it is more than 10 above. It never uses the serial port, so it can't be controlled from outside.

The display is blue with pale pixels, 128 x 64. No terminal temperature sensor is fitted, so absolute accuracy depends on calibration.

### The heater during reset

In reset and in the chip's ISP mode, P0.8 and P0.9 float. Both are active low, so the heater may switch on. The heater connector is potted and can't be unplugged.

This makes the **first install** the only risky one. It takes 20 to 30 seconds in ISP mode, with the oven cold and empty and someone beside the switch. Every later update goes through our own bootloader, which drives the heater pin off the whole time (section 7).

The Wi-Fi board never holds RESET to stop the oven.

## 3. The serial line between the chips

115200 baud, both ways. Crate `t962-link`. (Simulated)

- Frames are COBS packed and carry a CRC-16.
- Commands repeat until confirmed, and arrive once and in order. Readings are sent once, 4 times a second.
- Each side sends a heartbeat every second. Three seconds of silence means the other side is gone.
- After about a second without an answer, queued commands are thrown away. A "start" can't arrive late.
- `Stop` goes ahead of everything queued.
- Both sides say hello with a protocol number. On a mismatch the board refuses to start anything until both are updated.

| Oven to board | Board to oven |
|---|---|
| Status, run started, run ended, request refused | Start this curve, bake, stop |
| Wi-Fi on or off, scan, join, forget, phone setup | Wi-Fi state, networks found |
| Password on, off or new | The password to show |
| Saved curves and settings | Saved curves and settings |
| Bootloader is waiting | Firmware |

The oven checks every curve itself: 2 to 60 points, 20 to 300 °C. It refuses a start while running, updating or in a fault.

## 4. Panel

30 screens in `t962-ui`, all in [docs/design.pen](docs/design.pen) and playable in [docs/simulator.html](docs/simulator.html). The code draws them, so the Pen file and the simulator show exactly what the oven will.

**Wi-Fi** is the first row in Settings, and F4 on the home screen. From there:

1. **On** starts the radio.
2. **Find** lists networks. Pick one and type its password. Four keys each hold a group of letters, and each press narrows it, so any character takes at most four presses.
3. **Phone** shows a QR code instead. The phone joins a temporary network with a one-time password, and a page asks for the home network.
4. Once connected, the page shows the address, **QR** opens the web page on a phone, and **Lock** opens password mode.

**Password mode** starts on, with a 12 character password made at first start. It can be turned off, and that choice is kept. **New** makes another and signs everyone out, after a second press to confirm. The QR code signs a phone in without typing.

## 5. Profiles, the way process engineers do it

1. A **paste** holds the limits from its data sheet: melting point, fastest heating and cooling, soak temperatures and time, time above melting, and peak.
2. A **profile** is built for a paste from eight numbers (heating rates, soak, peak, hold, cooling), or drawn by hand. The oven follows a point every 10 seconds.
3. Each profile and each finished run gets a **process window index**. Each measurement is scored by how far it sits from the middle of its window: 0 is the middle, 100 is the limit. The worst one is the result.
4. Every **run** is recorded with its paste, plan, measured curve, result and a note, and exports as CSV. The last 30 are kept.

Starter pastes: SAC305, 63/37 and SnBi. The first two use published data sheet limits, except the cooling limit for 63/37. SnBi uses typical values. Heating and cooling rates are measured over 10 seconds.

The index uses the oven's own sensors. A board can run cooler than the air around it, so a new board type needs one run with a thermocouple on it.

## 6. API

Everything the web page does goes through `/api/v1`. The full reference is [openapi.json](crates/t962-portal/openapi.json), shown with Scalar at `/docs` on the oven. Scalar is stored on the board, so the docs work without internet.

| Rule | Reason |
|---|---|
| With password mode on, everything needs the password except `stop`, `access`, `login` and the docs | Anyone nearby should be able to stop it |
| Scripts send the password as `X-Api-Key`. Browsers get an HttpOnly, SameSite=Strict cookie | |
| Changes from another website's page are refused, and so are unknown host names | Otherwise any page you visit could start the oven, even with password mode off |
| Traffic is plain HTTP | Browsers don't trust certificates for home addresses. Use it on a network you trust |

## 7. Updates

Drop a file on the Settings page, or post it to `/api/v1/updates`. The board works out which chip it's for, and checks it before changing anything. No updates during a run.

**Wi-Fi board.** The file goes to the spare one of two app slots, then the board restarts into it. If the new firmware doesn't confirm itself, the bootloader goes back to the old one. (Planned. The simulator only acts out the restart.)

**Oven.** Files start with a 32 byte header: `T962OVEN`, version, board, length, CRC-32 of the program, CRC-32 of the header. Make one with `t962-dev pack`.

| Flash | Use |
|---|---|
| 0x00000 to 0x01FFF, 8 KB | Bootloader. Never rewritten by an update |
| 0x02000 to 0x1FFFF, 120 KB | App, saved curves and settings |

1. The board stores and checks the whole file, then asks the oven to update.
2. The app stops, turns the heater off and restarts into the bootloader.
3. The bootloader drives the heater pin off, erases, writes in 256 byte pieces and checks the CRC.
4. If power fails halfway, the bootloader finds no valid app and asks the board for the file again.

The exchange is simulated: 60 KB took 10 seconds. The bootloader itself is planned. Flash can't be read while it's being written, so its write routine and the serial handler must run from RAM.

## 8. Fit on the oven chip

Built for the chip and run in an emulator, panel and link together:

| | Used | Available |
|---|---|---|
| Flash | 73 KB | 120 KB |
| RAM, static plus deepest stack | 12.8 KB | 16 KB |
| Slowest frame, not counting the display itself | 61 ms | 100 ms |

RAM is the tight one: about 3 KB is left for drivers and heat control. The build needs a custom nightly target, because this core has no atomic instructions.

## 9. Safety rules for the oven firmware (planned)

| Condition while heating | Action |
|---|---|
| Either sensor above 280 °C on a curve, or 20 above target | Heater off, fault |
| Full heat for 60 s with under 5 °C of rise | Heater off, "sensor isn't warming up" |
| Sensors differ by more than 40 °C for 10 s | Heater off, fault |
| Main loop stalls | Watchdog resets the chip, heater off first |

A fault clears only with S on the oven. These numbers are starting points to tune against logged runs. Software can't switch off a heater relay that has failed closed, so don't leave the oven running unattended.

## 10. Code

| Path | What | State |
|---|---|---|
| `crates/t962-core` | The chip's ISP protocol | Used on the real oven to read its flash |
| `crates/t962-link` | Serial line and messages | Simulated |
| `crates/t962-ui` | Panel | Simulated |
| `crates/t962-portal` | Profiles, runs, passwords, API | Simulated |
| `crates/t962-sim` | Both chips, the line and a router, for tests and the browser | |
| `crates/t962-dev` | The same as a server on a computer | |
| `web/` | Web page and docs page | Simulated |
| `firmware/` | ESP32 probe | Used on hardware |

`t962-link`, `t962-ui` and `t962-portal` have no hardware in them, and the firmware will use them unchanged.

    cargo run --release -p t962-dev     # web page, docs and panel on localhost:8620
    sh crates/t962-sim/build.sh         # rebuilds docs/simulator.html
    python3 web/build.py                # after editing web/
    python3 crates/t962-portal/openapi.py   # after changing the API
    cargo test

The ESP32 network crates (esp-radio 1.0.0-rc.0, embassy-net 0.9.1, picoserve 0.21) compile together with esp-hal 1.3. They haven't been run.

## 11. Next

1. ESP32 firmware: Wi-Fi, web server and storage around `t962-portal`. Testable now, with the oven untouched.
2. Oven bootloader and app: display, keys, sensors, heater control and the rules in section 9. Tested in the emulator first.
3. First install on the oven. **This erases the factory firmware and needs an explicit go-ahead.** The backup is `backup/factory-t962.bin`, outside git. Restoring it hasn't been tried.
4. First heat: a 50 °C bake, then an empty run beside a separate thermocouple.
