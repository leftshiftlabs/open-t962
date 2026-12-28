"""Writes zones.txt from this computer's time zone files: each line is a rule and the places that keep it."""
import os, pathlib

root = os.path.realpath("/usr/share/zoneinfo")
rules = {}
for folder, _, files in os.walk(root):
    for f in files:
        path = os.path.join(folder, f)
        data = open(path, "rb").read()
        name = os.path.relpath(path, root)
        if data[:4] != b"TZif" or data[4:5] < b"2" or name.startswith(("posix", "right")) or name in ("localtime", "Factory"):
            continue
        rule = data.rstrip(b"\n").rsplit(b"\n", 1)[1].decode()
        rules.setdefault(rule, []).append(name)
text = "".join(f"{r} {' '.join(sorted(n))}\n" for r, n in sorted(rules.items()))
pathlib.Path(__file__).with_name("zones.txt").write_text(text)
print(len(rules), "rules,", len(text), "bytes")
