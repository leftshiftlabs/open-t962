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
| 1 ISP | GPIO42 | 4.7k resistor from this pin to GND. Tested with 5k, made of five 1k |
| 2 RESET | GPIO41 | |
| 3 TX | GPIO1 | 3.3 V |
| 4 RX | GPIO2 | 3.3 V |
| 5 GND | GND | |

GPIO41 and GPIO42 must be **open-drain, active low, never driven high**. The ESP32 has 16 MB of flash. See [docs/wiring.html](docs/wiring.html). (Measured)

Power the board from its own USB charger. On one oven, a board that ran from the oven's 5 V supply kept restarting. To take less, the radio dozes between messages unless someone is watching the oven's screen or an update is coming in, sends at 11 dBm while the router is near and 15 dBm when it isn't, and the processor runs at 80 MHz. After its power has dipped, the radio dozes the whole time. By its data sheet, the chip takes 88 mA just to listen and up to 340 mA to send at full power.

### Oven chip pins

| Function | Pins | Source |
|---|---|---|
| Heater, active low | P0.9 | Factory code |
| Fan, active low | P0.8 | Factory code |
| Beeper | P0.21 | Factory code, use inferred |
| Keys F1, F2, F3, F4, S, active low | P0.23, P0.15, P0.16, P0.4, P0.20 | Factory code |
| Display data, RS, RW, E, CS | P1.16-23, P0.22, P0.19, P0.18, P0.12 and P0.13 | Factory code |
| Temperature sensors | ADC0 channels 1 and 2 | Factory code |

The factory firmware switches heat on when the oven is 5 or more below target and the fan on when it is more than 10 above or the run is over. Both are only ever fully on or off, and the chip's PWM unit is never used. It never uses the serial port either, so it can't be controlled from outside.

The fan is a shaded-pole mains motor behind a triac. The triac's driver (MOC3021) fires at any point of the mains wave and then stays on to the end of that half cycle. The board has no way to see where the wave is, so the fan's speed can't be set smoothly, only by leaving out whole bursts.

The display is blue with pale pixels, 128 x 64. No terminal temperature sensor is fitted, so absolute accuracy depends on calibration.

### The heater during reset

In reset and in the chip's ISP mode, P0.8 and P0.9 float. Both are active low, so the heater may switch on. The heater connector is potted and can't be unplugged.

- The app's and bootloader's first instructions drive both pins off.
- Updates jump between the two without a reset, so the pins never float.
- The first install loads a small program into the chip's RAM (`loader`), which takes about 2 seconds in ISP mode. It holds the heater off while it reads, erases and writes the flash.
- The Wi-Fi board never holds RESET to stop the oven. It touches RESET and ISP for `tools/oven.py`, and to repair a bootloader that was cut off while it was replaced (section 7).

## 3. The serial line between the chips

115200 baud, both ways. Crate `t962-link`. (Measured on hardware)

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
| Check for a new version, install it | What it found |
| Saved curves and settings | Saved curves and settings |
| Bootloader is waiting | Firmware |
| The screen, while someone looks at it | A request for the screen, keys pressed on the web page |

**The screen** goes to the board only while a browser asks for it. The oven sends the 16 by 8 pixel tiles that changed, up to 256 bytes every 40 ms, so a whole new screen takes about a sixth of a second. It remembers a checksum for each tile instead of a copy of the picture, which wouldn't fit in its memory. Tiles are sent once. If one is lost, it comes again within 4 seconds, or half a second when the board noticed. Keys pressed on the web page work like the real ones, except after a fault, which has to be cleared at the oven.

The oven checks every curve itself: 2 to 60 points, 20 to 300 °C. It refuses a start while running, updating or in a fault.

## 4. Panel

52 screens in `t962-ui`, all in [docs/design.fig](docs/design.fig) and playable in [docs/simulator.html](docs/simulator.html). The code draws them, so the design file and the simulator show exactly what the oven will.

**Keys** are drawn as small caps with their names, F1 to F4 and S, above what each one does, because the real keys are spread wider than the display. A key with no cap does nothing on that screen.

**Back** is S. Where S does something else, such as Start or Save, Back is F1. On the dots page it is F1 on the first dot, and on the keyboard it is also F4 when nothing is typed. Home ignores S for the first third of a second, so pressing Back twice can't start a run. Holding a key repeats it only where it moves along or changes a number.

**Bake** sets one number at a time. F2 switches between temperature and time, and the one being changed is lit from behind.

**Edit**, in the curve list, asks what to change. Work goes into a draft, so Back drops it. A built-in curve is never changed: saving makes a copy named "Mine 1" to "Mine 6", with the same melting point.

- **Shape** changes one value at a time: the peak, the time melted, the soak, the heat up and the cool down. It stretches or scales that part of the curve and leaves the rest as it was. The soak is from 60 to 15 °C below the melting point. A curve that doesn't pass through all of these only offers its peak.
- **Name** opens the keyboard.
- **Dots** moves single points, one every 10 seconds.
- **Delete** asks first. The Wi-Fi board keeps its copy of the profile.

The oven remembers which curve was picked last, and starts on it after a restart, an update or a power cut. Looking through the list without picking changes nothing.

**The keyboard** has a highlight that F1, F2 and F3 move left, right and down, going around at the edges. S types what is under it, and F4 deletes. The last row switches to capitals, numbers and symbols, and has space, Back and Join or Save.

**Menu** (F3 on the home screen) opens the settings.

**Wi-Fi** is the first row in the menu, and F4 on the home screen. From there:

1. **On** starts the radio.
2. **Scan** lists networks. Pick one and type its password.
3. **Phone** shows a QR code instead. The phone joins a temporary network with a one-time password, and a page asks for the home network.
4. Once connected, the page shows the address, **QR** opens the web page on a phone, and **Pass** opens password mode.

When it can't get on the saved network, or the board stops answering, the home screen says **No Wi-Fi**. **Join** on the Wi-Fi and Firmware pages tries that network again at once, with the saved password. The board also tries by itself every 20 seconds.

The network and its password are kept through updates, restarts and power cuts, and the board joins again by itself. Wi-Fi only stays off after someone turned it off.

**Password mode** starts on, with a 12 character password made at first start. It can be turned off, and that choice is kept. **New** makes another and signs everyone out, after a second press to confirm. The QR code signs a phone in without typing.

**Degrees**, in the menu, switches the panel and the web page between °C, the default, and °F. It only changes what is shown. Curves, messages between the chips and the API stay in °C, and set temperatures are kept as whole °C. A multiple of 5 °F comes back as the same number.

**Firmware**, in the menu, shows the oven's version there. When there is a new release, it says **Update available** there instead. Its page shows the version on each chip and any new release. Without Wi-Fi it says so. **Join** tries the saved network again with one press and **Wi-Fi** opens that page. **Check** asks GitHub now and **Install** updates both chips. It is one update in three steps that never leaves its screen: downloading, starting the Wi-Fi board's new firmware, and updating the oven. A dot on the home screen means there is a new version.

## 5. Profiles, the way process engineers do it

1. A **paste** holds the limits from its data sheet: melting point, fastest heating and cooling, soak temperatures and time, time above melting, and peak.
2. A **profile** is built for a paste from eight numbers (heating rates, soak, peak, hold, cooling), or drawn by hand. The oven follows a point every 10 seconds.
3. Each profile and each finished run gets a **process window index**. Each measurement is scored by how far it sits from the middle of its window: 0 is the middle, 100 is the limit. The worst one is the result.
4. Every **run** and bake is recorded with its paste, target, result and a note. Every 2 seconds, or 4 or more on long ones, the record has the temperature, each sensor, the heater and the fan. The page plots them, says how closely the oven followed the plan, and exports a CSV. Assistants read the same with `get_run`. Runs can be deleted one at a time or all together. The last 30 are kept. The run in progress is saved every 30 seconds, so it carries on if the Wi-Fi board restarts.

Starter pastes: SAC305, 63/37 and SnBi. The first two use published data sheet limits, except the cooling limit for 63/37. SnBi uses typical values. Heating and cooling rates are measured over 10 seconds.

The index uses the oven's own sensors. A board can run cooler than the air around it, so a new board type needs one run with a thermocouple on it.

## 6. API

Everything the web page does goes through `/api/v1`. AI assistants use the same routes as 26 tools at `/mcp`, over MCP (protocol 2026-07-28 and the older versions back to 2025-03-26). The web page's `#assistants` page has steps for the common ones with the address and password filled in. It reads the password from `GET /password`, which answers only someone already signed in. The full reference is [openapi.json](crates/t962-portal/openapi.json), shown with Scalar at `/docs` on the oven. Scalar is stored on the board, so the docs work without internet.

| Rule | Reason |
|---|---|
| With password mode on, everything needs the password except `stop`, `access`, `login` and the docs | Anyone nearby should be able to stop it |
| Scripts send the password as `X-Api-Key`. Browsers get an HttpOnly, SameSite=Strict cookie | |
| Changes from another website's page are refused, and so are unknown host names | Otherwise any page you visit could start the oven, even with password mode off |
| Traffic is plain HTTP | Browsers don't trust certificates for home addresses. Use it on a network you trust |

### The web page while the oven runs

The Oven page has two views, and remembers which one was used last. **Details** has the plan and the measurements on a large chart, with each sensor, the heater, the fan, and how the run compares with the paste so far. **Oven's screen** shows the panel itself, with its five keys. The temperature, the time left and Start or Stop stay at the top of both.

The oven finishes a run without the Wi-Fi board. If the board or the oven stops answering during one, the page keeps the run on screen with the last readings dimmed, for up to 2 minutes, and carries on when it hears from them again. It says so when the board has restarted.

An answer has to fit in the 60 KB or so that the board has to spare, next to other requests. Lists are written one entry at a time and end with the connection. `crates/t962-sim/tests/memory.rs` checks how much each answer needs.

An update needs about 53 KB of that at once. So finished runs stay in flash and are read when someone asks for them. In memory each one takes 16 bytes, and the same tests check that a full list of 30 leaves room for an update.

### Time

The board asks pool.ntp.org for the time when it gets on Wi-Fi and every 6 hours after that. It has no clock of its own while it's off. Times are stored in UTC. The time zone is a name such as `America/New_York`, kept on the board and used only to show times: on the web page, and as `startedLocal` in the API. The board has the rules for every zone, summer time included, in 10 KB. `crates/t962-portal/zones.py` writes them. A run that starts before the time is known gets its start time when the answer comes.

### Sending readings out

With an address set in `/export`, the board posts readings as OTLP/HTTP JSON to an OpenTelemetry Collector or anything else that takes it.

| Metric | Unit |
|---|---|
| `t962.temperature.measured`, `t962.temperature.target` | Cel |
| `t962.temperature.sensor`, with `t962.sensor` = `left` or `right` | Cel |
| `t962.heater.power`, `t962.fan.speed` | 1 |
| `t962.board.uptime`, `t962.board.memory.free` | s, By |

- During a run it sends every sample, in batches of 10, with `t962.run.id` and `t962.run.name` on each. When idle it sends one reading a minute.
- Samples come from the stored run, so nothing is lost while the server is away. It tries again after 10 seconds, then less often, up to every 5 minutes. `/export/runs` sends the stored runs again.
- Data that the server refuses is dropped, and Settings shows why.
- The header is a secret. It can be set but not read back, and it's forgotten when the address moves to another server.
- `.local` names don't work, because the board has no way to look them up.

## 7. Updates

There are two ways in: install the newest release from GitHub, or drop a file on the Settings page (or post it to `/api/v1/updates`). Either way the board checks the file before changing anything, and nothing is updated during a run.

### From GitHub

The board reads `update.txt` from the latest release a minute after it starts, then once a day. That check can be turned off. It never installs anything until someone presses the button, on the oven, on the web page or through the API.

1. `update.txt` holds the version, and the size and SHA-256 of both files. Its first line is an Ed25519 signature. The board checks it with the public key built into its firmware, `crates/t962-portal/release.pub`.
2. The board downloads both files and checks them. Nothing has changed yet.
3. It updates itself and restarts.
4. Once the new board firmware has proved itself, it updates the oven chip.

The signature is what makes this safe. The connection is TLS 1.3, but the board doesn't check GitHub's certificate, so someone on the network could hide a new release, or offer one that isn't the newest. They can't offer their own firmware, or a version older than the one installed. (Measured: 0.2.0 was installed on both chips this way. A check takes about 1.4 seconds.)

### The Wi-Fi board

The board has two app slots. An update goes to the spare one, so the working firmware stays where it is. The new firmware is then on trial:

| If the new firmware | Then | Measured |
|---|---|---|
| Runs for 30 seconds and is on Wi-Fi | It is kept | 30 s |
| Hangs on its first instruction | The bootloader's watchdog restarts the board | Old firmware back in 15 s |
| Crashes while starting | It restarts | Back in 5 s |
| Hangs later | The app's 15 second watchdog restarts it | Back in 33 s |
| Can't get on the Wi-Fi in 3 minutes | It gives up and restarts | Back in 185 s |

Until the new firmware has started, any restart makes the bootloader go back, so this works even if it never runs a line of its own code. As soon as it starts, it takes over that decision. After a crash, a hang or a restart of its own, it goes back to the old firmware. After a power failure it carries on with the trial, up to 10 times, because weak power says nothing about the firmware. (Measured: on an oven whose supply kept dipping, 0.2.9 never lasted its 30 seconds. The rule itself has only been tested in software.) That needs a bootloader with rollback and a watchdog turned on, so the project builds its own from ESP-IDF 5.5.1, in `firmware/bootloader`. Updates never rewrite the bootloader. If the board can't tell which slot it is running from, it refuses updates.

### The oven chip

Files start with a 32 byte header: `T962OVEN`, version, board, length, CRC-32 of the program, CRC-32 of the header. `tools/oven.py build` makes one.

| Flash | Use |
|---|---|
| 0x00000, 8 KB | Bootloader. The last word is its number. Never rewritten by an update |
| 0x02000, 8 KB | Saved curves and settings, eight records in turn |
| 0x04000, 256 bytes | Header of the installed app, written last |
| 0x04100, 111 KB | App |

1. The board stores and checks the whole file, then asks the oven to update.
2. The app stops, turns the heater off and restarts into the bootloader.
3. The bootloader drives the heater pin off, erases, writes in 256 byte pieces and checks the CRC.
4. If power fails halfway, the bootloader finds no valid app and asks the board for the file again.

An update takes 14 seconds. (Measured) The bootloader also waits for a file when the app is damaged, when it has crashed three times in a row, or when S is held at power-on. A normal start goes straight to the app and shows nothing of this. The Wi-Fi board starts on the same supply and can pull it down for a moment, so the bootloader checks the app and the key again for half a second before it believes that something is wrong. While it waits, it tries the app again every 5 seconds.

While it works, a small sun climbs a mountain shaped like a solder curve and lights it on the way. If no program arrives, the screen says so and the sun walks to and fro. The bootloader has no fonts, so the build draws its words.

### Replacing the oven's bootloader

The app carries the newest bootloader. If the oven has an older one, an update that someone asked for ends with replacing it. That is left out when the oven is hot, when someone is using the panel, or when the Wi-Fi board last started because its power dipped. Then the Firmware page offers it as a new loading screen. The Wi-Fi board has to be on 0.2.8 or newer first, because older ones never answer the request.

1. The oven has to be idle and below 50 °C. The app asks the board, which first notes in its own flash that a replacement is under way.
2. The app erases the bootloader and writes the new one, page 0 last, then reads it back. That takes about half a second. The app keeps running all the while, so the heater pin never floats and a failed write is repeated.
3. It starts the new bootloader, which starts the app. Once the board hears from it, the note goes.

If the power fails in that half second, the chip can't start by itself. The board finds its note, hears nothing from the oven for 3 seconds, and brings the chip up in its boot ROM through RESET and ISP. It loads `loader`, writes the bootloader from its own copy, reads it back and restarts the oven. Saved curves, settings and the app stay as they are. It tries again until that works, also after another power cut.

During a repair the heater pin floats from the moment the power is back until `loader` runs, which takes the board about 5 seconds plus its own start. That is why the oven has to be cool, and why someone should be near it.

All of this has been tested in the emulator, with the power cut at different points of both the replacement and the repair. **None of it has been tried on a real oven yet.** Whoever changes the bootloader raises `BOOT_VERSION` in `tools/oven.py`.

## 8. Fit on the oven chip

| | Used | Available |
|---|---|---|
| Bootloader | 7.9 KB | 8 KB |
| App, with a copy of the bootloader | 100 KB | 111 KB |
| RAM, static plus deepest stack | 13.8 KB | 16 KB |

RAM is the tight one. The app checks that the stack hasn't reached its variables, and restarts if it has. The build needs a nightly toolchain and a custom target, because this core has no atomic instructions. There is no Embassy on this chip for the same reason and for the RAM: one loop and one interrupt do the work.

## 9. Heat control and safety

Crate `t962-heat`, four times a second. It heats towards where the curve will be in 10 seconds, and looks 7.5 seconds ahead along the oven's own slope, because the elements go on heating for about half a minute after they are switched off. On the way down there is no heat unless the oven is below its curve. The heater is on for part of each half second, to the nearest 10 ms, and what rounding leaves over goes into the next half second.

The fan rests until the oven is over its curve and cooling is due. It starts with a second of full power, runs for at least 3 seconds, and never runs below 40%. It switches a tenth of a second at a time, spread evenly. Slower than that it jerks instead of turning, which the reference firmware does. While it blows, the two sensors drift 15 to 25 °C apart, which is a reason not to run it while heating.

These rules were chosen by running them, the reference firmware's and the factory's on models of two real ovens, made from their [logged](https://github.com/UnifiedEngineering/T-962-improvements/issues/46) [runs](https://github.com/UnifiedEngineering/T-962-improvements/issues/181), with three sorts of paste and the heat turned up by 0, 30 and 60%:

| | Off by, while cooling | Fan starts in a run | Fan while heating |
|---|---|---|---|
| Now | 9 °C | 3 | off |
| 0.2.2 | 15 °C | 4 | rarely |
| Factory | 12 °C | 50 | off |
| Reference | 14 °C | never stops | always, in jerks |

At full heat a T-962 climbs 1.0 to 1.7 °C a second, less as it gets hotter. A curve that asks for more falls behind, whatever the firmware.

| Condition | Action |
|---|---|
| Either sensor 25 °C above the hottest point of the run, or above 320 °C | Heater off, fault |
| Full heat for 60 s with under 5 °C of rise | Heater off, fault |
| Sensors differ by more than 40 °C for 10 s | Heater off, fault |
| A sensor reads the top of its range | Heater off, fault |
| Main loop stalls for 0.6 s | The timer interrupt switches the heater off |
| Everything stalls for 2 s | Watchdog restarts the chip, heater off first |

A fault clears only with S on the oven. All of these are tested in the emulator (section 10). **None has been tried with the real heater yet**, and the numbers are starting points to tune against logged runs. Software can't switch off a heater relay that has failed closed, so don't leave the oven running unattended.

After a run the fan goes on until the oven is down to 47 °C. When it stopped at 50 °C, the warm walls took a real oven back up to 52 °C. (Measured on hardware)

After a run the panel and the web page say how long it is until 50 °C, from how fast the oven cooled in the last 40 seconds. Warm walls slow it down, so it is taken to cool towards 40 °C. On a recorded cooldown from 110 °C, which took 5.5 minutes, the estimate was off by 25 seconds at most. (Measured on hardware, estimate checked against the recording)

## 10. Code

| Path | What | State |
|---|---|---|
| `oven/` | Oven chip: app, bootloader, loader | On the oven. Heat not tried yet |
| `firmware/` | ESP32-S3: Wi-Fi, web server, storage | On hardware |
| `crates/t962-heat` | Heat control and safety rules | Emulated |
| `crates/t962-link` | Serial line and messages | On hardware |
| `crates/t962-ui` | Panel | On the oven |
| `crates/t962-portal` | Profiles, runs, passwords, API, MCP | On hardware |
| `crates/t962-chip` | Emulator of the oven chip, runs the real firmware in tests | |
| `crates/t962-sim` | Both chips, the line and a router, for tests and the browser | |
| `crates/t962-dev` | The same as a server on a computer | |
| `web/` | Web page and docs page | On hardware |

The crates have no hardware in them, and both firmwares use them unchanged.

    cargo run --release -p t962-dev     # web page, docs and panel on localhost:8620
    cargo test
    python3 tools/oven.py test          # the oven's real firmware, in the emulator
    sh crates/t962-sim/build.sh         # rebuilds docs/simulator.html
    python3 crates/t962-portal/openapi.py   # after changing the API

Installing is in the [README](README.md).

## 11. Releases

1. `python3 tools/release.py bump 0.2.0` sets the version everywhere, runs the tests, commits and tags.
2. Push the commit and the tag. GitHub Actions tests everything, builds both firmwares, signs `update.txt` and publishes the release.

The private half of the signing key is the repository secret `RELEASE_KEY`. Keep a copy offline: ovens only accept releases signed with it, so if it's lost, each oven has to be given a new key by hand, with a file.

## 12. Next

1. First heat: a 50 °C bake with someone beside the oven, then an empty run beside a separate thermocouple. The two sensors read 9 °C apart in a cool oven, so they need calibrating.
2. Setup with a phone, over the oven's own network. Built, not tried with a real phone.
3. Restoring the factory firmware with `tools/oven.py restore`. It uses the same steps as the install, but hasn't been tried.
