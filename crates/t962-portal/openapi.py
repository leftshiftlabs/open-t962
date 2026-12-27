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

R = lambda d: about(obj("min max", min=N, max=N), d)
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
    "Status": obj("online activity temp", online=B, activity={"type": "string", "enum": ["offline", "idle", "reflow", "bake", "cooling", "fault", "updating"]},
        fault=maybe(S), problem=about(maybe(S), "Why the oven turned the last request down"), starting=B, temp=about(N, "°C"), sensors=about(arr(N), "Left and right, °C"),
        aim=about(maybe(I), "°C, or null with the heater off"), elapsed=about(I, "Seconds"), total=about(I, "Seconds"), heat=about(I, "Percent"), fan=about(I, "Percent"),
        run=maybe(obj(id=I, name=S, profile=maybe(I)))),
    "RunSummary": obj(id=I, name=S, profile=maybe(I), started=about(I, "Unix time, 0 if unknown"), result=ref("Result"), seconds=I, report=maybe(ref("Report")), notes=S),
    "Result": {"type": "string", "enum": ["running", "finished", "stopped", "fault", "lost"]},
    "Run": obj(id=I, name=S, profile=maybe(I), paste=maybe(ref("Paste")), started=I, planned=about(arr(I), "°C every 10 seconds"),
        step=about(I, "Seconds between samples"), samples=about(arr(I), "Tenths of a °C"), result=ref("Result"), report=maybe(ref("Report")), notes=S),
    "Settings": obj(fanMinimum=about(N, "0 to 254"), finishBeep=about(N, "Seconds"), leftGain=N, leftOffset=about(N, "°C"), rightGain=N, rightOffset=about(N, "°C")),
    "Wifi": obj(state={"type": "string", "enum": ["off", "unset", "joining", "online", "wrongPassword", "notFound", "phoneSetup"]}, ssid=S, address=maybe(S), bars=I,
        networks=arr(obj(ssid=S, bars=I, locked=B))),
    "Updates": obj(board=about(S, "Version on the Wi-Fi board"), oven=about(maybe(S), "Version on the oven"), installing=maybe(obj(version=S, percent=I)),
        last=maybe({"type": "string", "enum": ["installed", "failed"]})),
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
    "/wifi": {"get": op("Wi-Fi", "Read Wi-Fi", ref("Wifi"))},
    "/wifi/scan": {"post": op("Wi-Fi", "Look for networks", obj(scanning=B), code="202", text="Read `/wifi` a few seconds later for the list.")},
    "/wifi/join": {"post": op("Wi-Fi", "Join a network", obj(joining=S), 422, send=body(obj("ssid", ssid=S, password=S)), code="202")},
    "/access": {"get": op("Password", "Check access", obj(password=about(B, "Whether password mode is on"), signedIn=B), open=True)},
    "/login": {"post": op("Password", "Sign in", obj(signedIn=B), 401, open=True, send=body({**obj("password", password=S), "example": {"password": "ABCD-2345-EFGH"}}), text="Sets a cookie. Scripts can send the password as `X-Api-Key` instead.")},
    "/logout": {"post": op("Password", "Sign out", obj(signedIn=B))},
    "/updates": {"get": op("Updates", "Read versions", ref("Updates")),
        "post": op("Updates", "Install firmware", obj(installing=S), 409, 422, code="202", send={"required": True, "content": {"application/octet-stream": {"schema": {"type": "string", "format": "binary"}}}},
            text="Takes the file for either chip and works out which it is for. The file is checked before anything is changed.")},
}
doc = {
    "openapi": "3.1.0",
    "info": {"title": "open t962", "version": "0.1.0", "license": {"name": "GPL-3.0-only", "identifier": "GPL-3.0-only"},
        "description": "Everything the oven's web page can do.\n\nWith password mode on, send the password from the oven's Wi-Fi page as `X-Api-Key`:\n\n```\ncurl -H 'X-Api-Key: ABCD-2345-EFGH' http://t962.local/api/v1/status\n```"},
    "servers": [{"url": "/api/v1"}],
    "tags": [{"name": n} for n in "Oven Profiles Pastes Runs Wi-Fi Password Updates".split()],
    "security": [{"password": []}],
    "components": {"securitySchemes": {"password": {"type": "apiKey", "in": "header", "name": "X-Api-Key"}}, "schemas": schemas},
    "paths": paths,
}
pathlib.Path(__file__).with_name("openapi.json").write_text(json.dumps(doc, ensure_ascii=False, separators=(",", ":")))
