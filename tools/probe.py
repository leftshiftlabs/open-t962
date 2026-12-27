#!/usr/bin/env python3
"""Talk to the ESP32 probe firmware.

  tools/probe.py            interactive terminal, Ctrl-] quits
  tools/probe.py dump FILE  back up the oven flash, read twice and compared
"""

import glob
import hashlib
import os
import select
import struct
import sys
import termios
import time
import tty

VECTOR_BYTES = 64


class ProbeError(Exception):
    pass


def open_port():
    ports = sorted(glob.glob("/dev/cu.usbmodem*") + glob.glob("/dev/ttyACM*"))
    if len(ports) != 1:
        sys.exit(f"expected one USB serial port, found {ports or 'none'}")
    fd = os.open(ports[0], os.O_RDWR | os.O_NOCTTY)
    tty.setraw(fd)
    return fd


def parse_dump(lines):
    """Builds the flash image from the probe's output lines."""
    size = None
    image = bytearray()
    vectors = bytearray()
    for line in lines:
        word, _, rest = line.partition(" ")
        if word == "FAILED":
            raise ProbeError(line)
        if word == "DUMP":
            size = int(rest)
        elif word in ("D", "V") and size is not None:
            target = image if word == "D" else vectors
            addr, _, data = rest.partition(" ")
            if int(addr, 16) != len(target):
                raise ProbeError(f"missing data before {word} {addr}")
            target += bytes.fromhex(data)
        elif word == "END":
            break
    else:
        raise ProbeError("dump ended early")
    if len(image) != size or len(vectors) != VECTOR_BYTES:
        raise ProbeError(f"got {len(image)} of {size} bytes, {len(vectors)} vector bytes")
    image[:VECTOR_BYTES] = vectors
    if sum(struct.unpack("<8I", image[:32])) & 0xFFFFFFFF:
        raise ProbeError("vector table checksum is wrong")
    return bytes(image)


def read_lines(fd, silence=15):
    pending = b""
    while True:
        if not select.select([fd], [], [], silence)[0]:
            raise ProbeError(f"no output for {silence} s")
        pending += os.read(fd, 4096)
        *done, pending = pending.split(b"\n")
        for raw in done:
            line = raw.decode("ascii", "replace").strip()
            if line and line[:2] not in ("D ", "V "):
                print(line)
            yield line


def dump(path):
    if os.path.exists(path):
        sys.exit(f"{path} already exists")
    print("The oven's heater can switch on for about 4 s at a time during the dump.")
    print("Unplug its HEATER connector, or empty the oven and stay next to it.")
    if input("Type 'ready' to continue: ").strip() != "ready":
        sys.exit("stopped")
    fd = open_port()
    termios.tcflush(fd, termios.TCIFLUSH)
    os.write(fd, b"u")
    images = []
    for n in (1, 2):
        print(f"--- pass {n} of 2")
        os.write(fd, b"d")
        images.append(parse_dump(read_lines(fd)))
        time.sleep(10)
    if images[0] != images[1]:
        raise ProbeError("the two passes differ, nothing saved")
    with open(path, "xb") as f:
        f.write(images[0])
    print(f"saved {path}, {len(images[0])} bytes, sha256 {hashlib.sha256(images[0]).hexdigest()}")


def terminal():
    fd = open_port()
    stdin = sys.stdin.fileno()
    saved = termios.tcgetattr(stdin)
    print("Ctrl-] quits, h for help")
    try:
        tty.setraw(stdin)
        os.write(fd, b"h")
        while True:
            for ready in select.select([fd, stdin], [], [])[0]:
                data = os.read(ready, 4096)
                if ready == stdin:
                    if b"\x1d" in data:
                        return
                    os.write(fd, data)
                else:
                    os.write(sys.stdout.fileno(), data)
    finally:
        termios.tcsetattr(stdin, termios.TCSADRAIN, saved)


if __name__ == "__main__":
    try:
        if len(sys.argv) == 1:
            terminal()
        elif len(sys.argv) == 3 and sys.argv[1] == "dump":
            dump(sys.argv[2])
        else:
            sys.exit(__doc__)
    except ProbeError as e:
        sys.exit(f"probe: {e}")
