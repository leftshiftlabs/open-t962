"""Writes openapi.json. Run it after changing the API."""
import json, pathlib

S, N, I, B = ({"type": t} for t in ("string", "number", "integer", "boolean"))
ref = lambda n: {"$ref": f"#/components/schemas/{n}"}
arr = lambda t: {"type": "array", "items": t}
maybe = lambda t: {"anyOf": [t, {"type": "null"}]}
def obj(need="", **p):
    o = {"type": "object", "properties": p}
    if need: o["required"] = need.split()
    return o
about = lambda t, d, **k: {**t, "description": d, **k}
body = lambda t: {"required": True, "content": {"application/json": {"schema": t}}}
fits = lambda t, d="Done", kind="application/json": {"description": d, "content": {kind: {"schema": t}}}
ERR = {"400": "The JSON doesn't fit", "401": "Password needed", "404": "Not found", "409": "Not possible right now", "422": "A value is out of range", "503": "The oven isn't answering"}

def op(tag, name, out, *errors, send=None, code="200", text="", open=False, kind="application/json", idp=None):
    o = {"tags": [tag], "summary": name, "operationId": "".join(w.capitalize() if i else w.lower() for i, w in enumerate(name.replace("'", "").replace("-", "").split())),
         "responses": {code: fits(out, kind=kind)}}
    for e in errors + (() if open else (401,)):
        o["responses"][str(e)] = fits(ref("Error"), ERR[str(e)])
    if text: o["description"] = text
    if send:
        o["requestBody"] = send
        if "application/json" in send["content"]: o["responses"]["400"] = fits(ref("Error"), ERR["400"])
    if open: o["security"] = []
    if idp: o["parameters"] = [{"name": "id", "in": "path", "required": True, "schema": idp}]
    return o

LOCAL = about(maybe(S), "The same in the oven's time zone, such as `2026-07-04T09:30:00-04:00`. UTC until a zone is set.")
R = lambda d: about(obj("min max", min=N, max=N), d)
BYTES = {"type": "string", "format": "binary"}
recipe = {"ramp": 1.2, "soakTemps": {"min": 150, "max": 185}, "soakSecs": 50, "climb": 1.3, "peak": 240, "holdSecs": 5, "cooling": 1.8}
schemas = {
    "Error": obj("error", error=S),
    "Range": obj("min max", min=N, max=N),
    "Limits": obj("ramp soakTemps soakSecs liquidSecs peak cooling",
        ramp=about(N, "Fastest heating, °C per second"), soakTemps=R("The soak is the time spent between these temperatures"),
        soakSecs=R("Soak time in seconds"), liquidSecs=R("Seconds above the melting point"), peak=R("Peak in °C"), cooling=about(N, "Fastest cooling, °C per second")),
    "Paste": obj("name meltsAt limits", id=about(I, "Set by the oven", readOnly=True), name=S, alloy=S, meltsAt=about(N, "°C"), limits=ref("Limits"), notes=S),
    "Recipe": {**obj("ramp soakTemps soakSecs climb peak holdSecs cooling",
        ramp=about(N, "°C per second up to the soak"), soakTemps=R("Soak start and end in °C"), soakSecs=N, climb=about(N, "°C per second from the soak to the peak"),
        peak=about(N, "°C, up to 300"), holdSecs=N, cooling=about(N, "°C per second after the peak")), "example": recipe},
    "ProfileInput": {**obj("name", name=about(S, "Up to 16 plain letters", maxLength=16), paste=maybe(I), recipe=maybe(ref("Recipe")),
        temps=about(arr(I), "A temperature every 10 seconds, 2 to 60 of them. Ignored when there is a recipe."), notes=S),
        "example": {"name": "My SAC305", "paste": 1, "recipe": recipe}},
    "Profile": obj("id name temps onOven", id=I, name=S, paste=maybe(I), recipe=maybe(ref("Recipe")), temps=arr(I), slot=maybe(I),
        onOven=about(B, "Whether the oven keeps a copy that works without Wi-Fi"), notes=S, report=maybe(ref("Report"))),
    "Check": obj("name unit value min max index", name=S, unit=S, value=N, min=N, max=N, index=about(N, "0 is the middle of the window, 100 or -100 is its edge")),
    "Report": about(obj("index within checks", index=about(N, "Process window index. The worst check, and 100 or less is within the window."), within=B, checks=arr(ref("Check"))),
        "How a curve compares with the paste's data sheet"),
    "Status": obj("online activity temp", online=B, activity={"type": "string", "enum": ["offline", "repairing", "idle", "reflow", "bake", "cooling", "fault", "updating"]},
        fault=maybe(S), problem=about(maybe(S), "Why the oven turned the last request down"), starting=B, temp=about(N, "°C"), sensors=about(arr(N), "Left and right, °C"),
        aim=about(maybe(I), "°C, or null with the heater off"), coolIn=about(maybe(I), "Roughly how many seconds until a hot oven is down to 50 °C. Null when it isn't cooling, and for the first half minute."), fahrenheit=about(maybe(B), "Whether the person using the oven reads °F. Values here are °C either way."), zone=about(maybe(S), "The oven's time zone. Null until one is set."), elapsed=about(I, "Seconds"), total=about(I, "Seconds"), heat=about(I, "Percent"), fan=about(I, "Percent"),
        board=about(obj(up=I, started=S, free=I, temp=maybe(N)), "The Wi-Fi board: seconds since it started, why it started, its free memory in bytes, and how hot its chip is in °C"),
        run=maybe(obj(id=I, name=S, profile=maybe(I)))),
    "RunSummary": obj(id=I, name=S, profile=maybe(I), paste=about(maybe(S), "The paste's name"), bake=about(maybe(I), "What a bake was set to, °C"), started=about(I, "Unix time, 0 if unknown"), startedLocal=LOCAL,
        result=ref("Result"), seconds=I, peak=about(maybe(N), "Highest temperature, °C"), melted=about(maybe(I), "Seconds above the paste's melting point"), report=maybe(ref("Report")), notes=S,
        curve=about(obj(step=I, planned=arr(I), measured=arr(I)), "The run in up to 24 points, °C every `step` seconds. `/runs/{id}` has all of it.")),
    "Result": {"type": "string", "enum": ["running", "finished", "stopped", "fault", "lost"]},
    "Run": obj(id=I, name=S, profile=maybe(I), paste=maybe(ref("Paste")), started=I, startedLocal=LOCAL, planned=about(arr(I), "The target, °C every 10 seconds"),
        step=about(I, "Seconds between samples"), samples=about(arr(I), "Measured, the average of both sensors, in tenths of a °C"),
        left=about(arr(I), "Left sensor at each sample, tenths of a °C. Empty for runs from before 0.2.3, like the next three."), right=about(arr(I), "Right sensor, tenths of a °C"),
        heat=about(arr(I), "Heater, percent, averaged since the sample before"), fan=about(arr(I), "Fan, percent, averaged since the sample before"),
        tracking=about(maybe(obj(average=N, worst=N, at=I)), "How far the oven was from the plan, in °C: on average, at worst (negative is too cold), and the second when that was. A bake counts from when it first gets close, and a profile until its plan is below melting again."), result=ref("Result"), report=maybe(ref("Report")), notes=S),
    "Settings": obj(fanMinimum=about(N, "Fan speed while heating, 0 to 254. Under 26 is off, and otherwise it runs at 40% or more. Best left at 0."), finishBeep=about(N, "Seconds"), leftGain=N, leftOffset=about(N, "°C"), rightGain=N, rightOffset=about(N, "°C"),
        fahrenheit=about(maybe(B), "Whether the panel and the web page show °F. The API always uses °C. Null if the oven's firmware is older than 0.2.")),
    "Clock": obj(time=about(maybe(S), "Now, such as `2026-07-04T09:30:00-04:00`. Null until the board has the time from the internet."), zone=about(maybe(S), "Such as `America/New_York`. Null means UTC.")),
    "Wifi": obj(state={"type": "string", "enum": ["off", "unset", "joining", "online", "wrongPassword", "notFound", "phoneSetup"]}, ssid=S, address=maybe(S), bars=I,
        networks=arr(obj(ssid=S, bars=I, locked=B))),
    "Export": obj("url header sending sent problem", url=about(maybe(S), "The collector's address. Null when nothing is sent."), header=about(maybe(S), "The name of the header that signs in. Its value can't be read back."),
        sending=about(B, "Whether a test is still waiting for its answer"), sent=about(maybe(I), "Unix time readings last arrived"), problem=about(maybe(S), "What went wrong last time")),
    "Updates": obj(board=about(S, "Version on the Wi-Fi board"), oven=about(maybe(S), "Version on the oven"), 
        latest=about(maybe(obj(version=S, newer=about(B, "Whether either chip has something older"), page=about(S, "Its page on GitHub"))), "The newest release, once one has been found"),
        checking=B, checked=about(maybe(I), "Unix time of the last answer from GitHub"), automatic=about(B, "Whether to check once a day. Nothing is installed without being asked for."),
        installing=maybe(obj(step=about({"type": "string", "enum": ["download", "board", "oven"]}, "Downloading, starting the Wi-Fi board's new firmware, or sending the oven its own"), number=about(maybe(I), "Which step this is. Null for a file someone sent"), of=maybe(I), version=maybe(S), percent=maybe(I))),
        last=maybe({"type": "string", "enum": ["installed", "failed"]}), problem=about(maybe(S), "What went wrong last time")),
}
gone = obj(deleted=I)
started = obj(starting=S)
W = ref("Error")
paths = {
    "/status": {"get": op("Oven", "Read the oven", ref("Status"), text="Poll this as often as once a second.")},
    "/start": {"post": op("Oven", "Start a profile", started, 404, 409, 503, send=body({**obj("profile", profile=I), "example": {"profile": 1}}), code="202",
        text="The heater comes on. Make sure the drawer is shut and the board is in. Read `/status` to see the oven take it up.")},
    "/bake": {"post": op("Oven", "Hold a temperature", started, 409, 422, 503, send=body({**obj("temp minutes", temp=about(I, "30 to 300 °C"), minutes=about(I, "1 to 95, counted once hot")), "example": {"temp": 120, "minutes": 60}}), code="202")},
    "/stop": {"post": op("Oven", "Stop and cool", obj(stopping=B), 503, code="202", open=True, text="Never needs the password.")},
    "/profiles": {"get": op("Profiles", "List profiles", arr(ref("Profile"))), "post": op("Profiles", "Add a profile", ref("Profile"), 400, 422, send=body(ref("ProfileInput")), code="201")},
    "/profiles/{id}": {"get": op("Profiles", "Read a profile", ref("Profile"), 404, idp=I), "put": op("Profiles", "Change a profile", ref("Profile"), 400, 404, 409, 422, send=body(ref("ProfileInput")), idp=I),
        "delete": op("Profiles", "Delete a profile", gone, 404, 409, idp=I)},
    "/profiles/{id}/oven": {"put": op("Profiles", "Copy a profile to the oven", ref("Profile"), 404, 409, 503, idp=I, text="The oven keeps up to six, and they work without Wi-Fi."),
        "delete": op("Profiles", "Take a profile off the oven", ref("Profile"), 404, 409, 503, idp=I)},
    "/preview": {"post": op("Profiles", "Try a profile without saving", ref("Profile"), 400, 422, send=body(ref("ProfileInput")))},
    "/pastes": {"get": op("Pastes", "List pastes", arr(ref("Paste"))), "post": op("Pastes", "Add a paste", ref("Paste"), 400, 422, send=body(ref("Paste")), code="201")},
    "/pastes/{id}": {"get": op("Pastes", "Read a paste", ref("Paste"), 404, idp=I), "put": op("Pastes", "Change a paste", ref("Paste"), 400, 404, 422, send=body(ref("Paste")), idp=I),
        "delete": op("Pastes", "Delete a paste", gone, 404, 409, idp=I)},
    "/runs": {"get": op("Runs", "List runs", arr(ref("RunSummary")), text="The last 30, newest first.")},
    "/runs/{id}": {"get": op("Runs", "Read a run", ref("Run"), 404, idp=S, text="Use `current` for the one in progress."),
        "patch": op("Runs", "Write a note on a run", obj(notes=S), 404, 409, 422, send=body(obj("notes", notes=S)), idp=S), "delete": op("Runs", "Delete a run", gone, 404, 409, idp=S)},
    "/runs/{id}.csv": {"get": op("Runs", "Download a run", S, 404, idp=S, kind="text/csv")},
    "/settings": {"get": op("Oven", "Read settings", ref("Settings"), 503), "patch": op("Oven", "Change settings", ref("Settings"), 400, 422, 503, send=body(ref("Settings")))},
    "/clock": {"get": op("Oven", "Read the clock", ref("Clock")), "patch": op("Oven", "Set the time zone", ref("Clock"), 400, 422, send=body({**obj("zone", zone=S), "example": {"zone": "America/New_York"}}),
        text="Takes a name from the time zone database, and knows its summer time. Empty for UTC.")},
    "/screen": {"get": op("Oven", "Read the oven's screen", BYTES, 409, 503, kind="application/octet-stream",
        text="The panel's picture as it is now, in 1024 bytes: 8 rows of 128, where each byte is a column of 8 pixels with the lowest bit on top. The oven only sends it while someone asks, so the first answer is a 202 without it. Ask again after a moment, and as often as 10 times a second.")},
    "/key": {"post": op("Oven", "Press a key", obj(pressed=S), 409, 422, 503, send=body({**obj("key", key={"type": "string", "enum": ["F1", "F2", "F3", "F4", "S"]}), "example": {"key": "F3"}}), code="202",
        text="Does what the key on the oven does, which can include starting it. Refused after a fault, because that has to be looked at where the oven is.")},
    "/wifi": {"get": op("Wi-Fi", "Read Wi-Fi", ref("Wifi"))},
    "/wifi/scan": {"post": op("Wi-Fi", "Scan for networks", obj(scanning=B), code="202", text="Read `/wifi` a few seconds later for the list.")},
    "/wifi/join": {"post": op("Wi-Fi", "Join a network", obj(joining=S), 422, send=body(obj("ssid", ssid=S, password=S)), code="202")},
    "/access": {"get": op("Password", "Check access", obj(password=about(B, "Whether password mode is on"), signedIn=B), open=True)},
    "/login": {"post": op("Password", "Sign in", obj(signedIn=B), 401, open=True, send=body({**obj("password", password=S), "example": {"password": "ABCD-2345-EFGH"}}), text="Sets a cookie. Scripts can send the password as `X-Api-Key` instead.")},
    "/logout": {"post": op("Password", "Sign out", obj(signedIn=B))},
    "/password": {"get": op("Password", "Read the password", obj(password=about(maybe(S), "Null when password mode is off")), text="For setting up scripts and assistants. Only someone already signed in can read it.")},
    "/export": {"get": op("Export", "Read the export", ref("Export"), text="Where readings are sent as OpenTelemetry metrics, and whether they arrive."),
        "patch": op("Export", "Change the export", ref("Export"), 400, 422, send=body({**obj(url=about(S, "The collector's address. `/v1/metrics` is added if it isn't there, and port 4318 if an `http` address has no port. Empty to stop sending."),
            header=about(S, "Sent with every request, as `Name: value`. Empty for none. Dropped if the address moves to another server and no new one is given.")), "example": {"url": "http://192.168.1.10:4318"}}),
            text="Sends the run in progress and every later one, and a reading a minute in between, as OTLP metrics in JSON over HTTP. What a collector misses while it is away is sent when it is back. The certificate of an `https` address isn't checked.")},
    "/export/test": {"post": op("Export", "Send a test", obj(sending=B), 409, 503, code="202", text="Sends a reading now. Read `/export` a few seconds later to see whether it arrived.")},
    "/export/runs": {"post": op("Export", "Send every recorded run", obj(sending=about(I, "How many runs")), 409, 503, code="202",
        text="Starts again from the oldest run. Prometheus turns down readings older than its newest unless `out_of_order_time_window` is set.")},
    "/updates": {"get": op("Updates", "Read versions", ref("Updates")),
        "post": op("Updates", "Install firmware", obj(installing=S), 409, 422, code="202", send={"required": True, "content": {"application/octet-stream": {"schema": {"type": "string", "format": "binary"}}}},
            text="Takes the file for either chip and works out which it is for. The file is checked before anything is changed."),
        "patch": op("Updates", "Check for releases daily, or don't", ref("Updates"), 400, 422, send=body(obj("automatic", automatic=B)))},
    "/updates/check": {"post": op("Updates", "Check for a new release", obj(checking=B), 503, code="202", text="Asks GitHub. Read `/updates` a few seconds later.")},
    "/updates/install": {"post": op("Updates", "Install the latest release", obj(installing=S), 409, code="202",
        text="Downloads the release, checks its signature, and updates the Wi-Fi board and then the oven. The board restarts on the way, and goes back to its old firmware if the new one doesn't work. Follow it in `/updates`.")},
}
paths["/screen"]["get"]["responses"]["202"] = fits(obj(waiting=B), "It isn't here yet")
version = (pathlib.Path(__file__).with_name("Cargo.toml")).read_text().split('version = "')[1].split('"')[0]
doc = {
    "openapi": "3.1.0",
    "info": {"title": "open t962", "version": version, "license": {"name": "GPL-3.0-or-later", "identifier": "GPL-3.0-or-later"},
        "description": "Everything the oven's web page can do.\n\nWith password mode on, send the password from the oven's Wi-Fi page as `X-Api-Key`:\n\n```\ncurl -H 'X-Api-Key: ABCD-2345-EFGH' http://t962.local/api/v1/status\n```"},
    "servers": [{"url": "/api/v1"}],
    "tags": [{"name": n} for n in "Oven Profiles Pastes Runs Export Wi-Fi Password Updates".split()],
    "security": [{"password": []}],
    "components": {"securitySchemes": {"password": {"type": "apiKey", "in": "header", "name": "X-Api-Key"}}, "schemas": schemas},
    "paths": paths,
}
pathlib.Path(__file__).with_name("openapi.json").write_text(json.dumps(doc, ensure_ascii=False, separators=(",", ":")))


# The same schemas again, as tools for AI assistants. src/mcp.rs maps each tool to its API route.
def inline(t):
    if isinstance(t, dict):
        if "$ref" in t: return inline(schemas[t["$ref"].rsplit("/", 1)[1]])
        return {k: inline(v) for k, v in t.items() if k != "example"}
    return [inline(v) for v in t] if isinstance(t, list) else t

def tool(tool_name, title, text, kind="reads", need="", **p):
    hints = {"reads": {"readOnlyHint": True}, "adds": {"destructiveHint": False, "idempotentHint": False}, "sets": {"destructiveHint": False, "idempotentHint": True},
             "risky": {"destructiveHint": True}}[kind]
    return {"name": tool_name, "title": title, "description": text, "inputSchema": {**inline(obj(need, **p)), "additionalProperties": False},
            "annotations": {**hints, "openWorldHint": False}}

ID = about(I, "From the matching list tool")
given = lambda n: {k: v for k, v in schemas[n]["properties"].items() if not v.get("readOnly")}
change = "Leave out `id` to add a new one. With `id`, everything about that one is replaced, so read it first."
ask = "This turns on a mains heater. Before calling it, ask the person to confirm that they are next to the oven, the drawer is shut and the right board is in. "
tools = [
    tool("get_status", "Read the oven", "Temperature, what the oven is doing, the target, time elapsed and any fault. Temperatures are °C and times are seconds. Poll every 5 seconds or slower during a run."),
    tool("start_profile", "Start a reflow run", ask + "Then read `get_status` to see whether the oven took it up.", "risky", "profile", profile=about(I, "Profile id from `list_profiles`")),
    tool("start_bake", "Hold a temperature", ask + "Holds one temperature, for drying boards or parts.", "risky", "temp minutes", temp=about(I, "°C", minimum=30, maximum=300), minutes=about(I, "Counted once the oven is hot", minimum=1, maximum=95)),
    tool("stop", "Stop and cool", "Switches the heater off and cools down. Safe to call at any time, without asking first.", "sets"),
    tool("list_profiles", "List profiles", "Every reflow profile with its paste and how well its plan fits that paste's data sheet. `index` is the process window index: 0 is ideal and above 100 is outside the limits."),
    tool("get_profile", "Read a profile", "One profile in full, with its recipe, its temperature every 10 seconds and its checks against the paste.", need="id", id=ID),
    tool("preview_profile", "Try a profile", "Works out a profile's curve and its checks against the paste without saving it. Use this to tune a recipe before `save_profile`.", need="name", **given("ProfileInput")),
    tool("save_profile", "Save a profile", change, "risky", "name", id=ID, **given("ProfileInput")),
    tool("delete_profile", "Delete a profile", "Can't be undone. It also comes off the oven's own list.", "risky", "id", id=ID),
    tool("keep_on_oven", "Keep a profile on the oven", "Copies a profile to the oven so it can be started from the panel without Wi-Fi, or takes it off again. The oven has room for six.", "sets", "id keep", id=ID, keep=B),
    tool("list_pastes", "List pastes", "Solder pastes with the limits from their data sheets."),
    tool("save_paste", "Save a paste", "Take the limits from the paste's own data sheet. " + change, "risky", "name meltsAt limits", id=ID, **given("Paste")),
    tool("delete_paste", "Delete a paste", "Can't be undone. Refused while a profile uses it.", "risky", "id", id=ID),
    tool("list_runs", "List runs", "The last 30 runs, newest first, each with what it was, when, its peak, its result and how the measured curve compares with the paste's limits."),
    tool("get_run", "Read a run", "One run in full: the target every 10 seconds, and at every `step` seconds the measured temperature, each sensor, the heater and the fan. Also each check against the paste, and how closely the oven followed the plan. Use it to refine a profile.", need="id", id=about(S, "Run id from `list_runs`, or `current` for the one in progress")),
    tool("note_run", "Write a note on a run", "Replaces the run's note, for example with how the joints looked.", "sets", "id notes", id=ID, notes=about(S, "Up to 400 letters", maxLength=400)),
    tool("delete_run", "Delete a run", "Can't be undone.", "risky", "id", id=ID),
    tool("get_settings", "Read settings", "Sensor calibration, fan speed while heating, the finish beep, and whether the oven shows °F."),
    tool("change_settings", "Change settings", "Changes only what is given. The gains and offsets change what every temperature means, so ask before touching them.", "risky", **given("Settings")),
    tool("set_time_zone", "Set the time zone", "Times such as `startedLocal` in `list_runs` are then given in it.", "sets", "zone", zone=about(S, "Such as `America/New_York`, or empty for UTC")),
    tool("get_wifi", "Read Wi-Fi", "The network, signal and address, and the networks found by the last `find_networks`."),
    tool("find_networks", "Scan for networks", "Starts a search. Read `get_wifi` about 5 seconds later.", "sets"),
    tool("join_network", "Join a network", "Moves the oven to another Wi-Fi network. This connection ends, and the oven gets a new address.", "risky", "ssid", ssid=S, password=about(S, "Empty for an open network")),
    tool("get_versions", "Read firmware versions", "Versions on both chips, the latest release that was found, and the state of an update."),
    tool("check_for_update", "Check for a new release", "Asks GitHub for the latest release. Read `get_versions` about 10 seconds later.", "sets"),
    tool("install_update", "Install the latest release", "Updates the firmware on both chips, which takes about two minutes. The oven can't be used and this connection drops for a while. Ask first. Refused during a run. Follow it with `get_versions`.", "risky"),
]
line = json.dumps(tools, ensure_ascii=False, separators=(",", ":"))
pathlib.Path(__file__).with_name("tools.json").write_text(line)
print(len(tools), "tools,", len(line), "bytes")
