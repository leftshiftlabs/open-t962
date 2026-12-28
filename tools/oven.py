"""Builds the oven's firmware and moves it over USB, through the Wi-Fi board.

    python3 tools/oven.py build               # makes oven/target/oven.t962 and oven-flash.img
    python3 tools/oven.py test                # runs them in an emulator
    python3 tools/oven.py backup FILE         # reads the oven's whole flash, twice
    python3 tools/oven.py install --backup FILE
    python3 tools/oven.py restore FILE        # puts a backup back

`install` erases the factory firmware. It first reads the flash and stops unless
that matches the backup, or already is this firmware. Later updates are simpler:
press Install on the oven or its web page.
"""
import argparse, binascii, glob, os, select, struct, subprocess, sys, termios, time, tty, zlib

HERE = os.path.dirname(os.path.abspath(__file__))
OVEN = os.path.join(HERE, "..", "oven")
OUT = os.path.join(OVEN, "target")
# A release has this file with the firmware beside it, already built.
BUILT = os.path.exists(os.path.join(HERE, "oven-flash.img"))
if BUILT:
    OUT = HERE
SIZE = 128 * 1024
APP_PAGE, APP = 0x4000, 0x4100
# Goes up when `oven/src/bin/boot.rs` changes. An oven with a lower one offers to
# replace its bootloader. The first one had no number.
BOOT, BOOT_VERSION = 8192, 2


def flat(name, start):
    """The loaded bytes of a program built for the oven, from address `start`."""
    d = open(f"{OUT}/lpc2134/release/{name}", "rb").read()
    at, count = struct.unpack_from("<I", d, 28)[0], struct.unpack_from("<H", d, 44)[0]
    out = bytearray()
    for i in range(count):
        kind, offset, _, where, size = struct.unpack_from("<5I", d, at + i * 32)
        if kind == 1 and size:
            where -= start
            out = out.ljust(where, b"\0")
            out[where : where + size] = d[offset : offset + size]
    return bytes(out)


def sum_vectors(image):
    """The boot ROM only starts a program whose first eight words add up to zero."""
    words = list(struct.unpack_from("<8I", image))
    words[5] = 0
    words[5] = -sum(words) & 0xFFFFFFFF
    return struct.pack("<8I", *words) + image[32:]


def build():
    cargo = ["cargo", "build", "--release", "--quiet"]
    subprocess.run(cargo + ["--bin", "boot", "--bin", "loader"], cwd=OVEN, check=True)
    boot = sum_vectors(flat("boot", 0))
    used = len(boot)
    if used > BOOT - 4:
        sys.exit("The bootloader has no room left for its number")
    boot = boot.ljust(BOOT - 4, b"\xff") + struct.pack("<I", BOOT_VERSION)
    open(f"{OUT}/boot.bin", "wb").write(boot)
    # The app brings the bootloader along.
    subprocess.run(cargo + ["--bin", "app"], cwd=OVEN, check=True)
    app = flat("app", APP)
    app = app.ljust(-(-len(app) // 4) * 4, b"\0")
    manifest = open(f"{OVEN}/Cargo.toml").read()
    version = bytes(int(n) for n in manifest.split('version = "')[1].split('"')[0].split("."))
    head = b"T962OVEN" + version + b"\x01" + struct.pack("<II", len(app), zlib.crc32(app)) + bytes(8)
    head += struct.pack("<I", zlib.crc32(head))
    image = (boot.ljust(APP_PAGE, b"\xff") + head.ljust(APP - APP_PAGE, b"\xff") + app).ljust(SIZE, b"\xff")
    open(f"{OUT}/oven.t962", "wb").write(head + app)
    open(f"{OUT}/oven-flash.img", "wb").write(image)
    open(f"{OUT}/loader.bin", "wb").write(flat("loader", 0x40000200))
    print(f"Bootloader {used} of {BOOT - 4} bytes, app {len(app)} of {SIZE - APP} bytes")
    return image


class Line:
    """The oven's serial line, through the Wi-Fi board's `oven` command."""

    def __init__(self, port):
        port = port or next(iter(glob.glob("/dev/cu.usbmodem*") + glob.glob("/dev/ttyACM*")), None)
        if not port:
            sys.exit("No board found. Is the USB cable in?")
        self.fd = os.open(port, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        tty.setraw(self.fd)
        termios.tcflush(self.fd, termios.TCIOFLUSH)
        self.text, self.data = b"", bytearray()
        self.put(b"\noven\n")
        self.wait("ready")

    def put(self, b):
        while b:
            select.select([], [self.fd], [])
            b = b[os.write(self.fd, b[:256]) :]

    def pump(self, seconds):
        """Takes in what has arrived. Returns the bridge's own remarks."""
        if not select.select([self.fd], [], [], seconds)[0]:
            return []
        *lines, self.text = (self.text + os.read(self.fd, 65536)).split(b"\n")
        said = []
        for line in lines:
            line = line.strip().decode(errors="replace")
            if line[:1] == "@":
                try:
                    self.data += bytes.fromhex(line[1:])
                except ValueError:
                    said.append(line[1:])
            elif "Stop it first" in line:
                sys.exit(line)
        return said

    def wait(self, word, seconds=3):
        end = time.time() + seconds
        while time.time() < end:
            if word in self.pump(0.1):
                return
        raise IOError(f"The Wi-Fi board didn't say {word!r}")

    def order(self, letter, body=b""):
        self.put(letter + struct.pack("<H", len(body)) + body)

    def restart(self, boot_rom, baud):
        self.order(b"I" if boot_rom else b"R", struct.pack("<I", baud))
        self.wait("restarted")
        self.data.clear()

    def send(self, b):
        self.order(b"T", b)

    def take(self, n, seconds=2):
        end = time.time() + seconds
        while len(self.data) < n:
            if time.time() > end:
                raise IOError(f"The oven sent {len(self.data)} of {n} bytes")
            self.pump(0.05)
        b = bytes(self.data[:n])
        del self.data[:n]
        return b

    def line(self, seconds=2):
        end = time.time() + seconds
        while True:
            head, mark, rest = self.data.partition(b"\n")
            if mark:
                self.data = rest
                if head.strip():
                    return head.strip().decode(errors="replace")
            elif time.time() > end:
                raise IOError("The oven's boot ROM didn't answer")
            else:
                self.pump(0.05)

    def close(self):
        self.order(b"Q")
        self.wait("ended")


def start_loader(line):
    """Loads our loader through the chip's boot ROM and starts it.

    The heater pin floats for these two seconds or so. Then the loader has it."""
    program = open(f"{OUT}/loader.bin", "rb").read()
    program += bytes(-len(program) % 4)
    problem = "garbled replies"
    for attempt in range(4):
        try:
            line.restart(True, 57600)
            line.send(b"?")
            if not line.line().endswith("Synchronized"):
                continue
            for say in (b"Synchronized", b"11059"):
                line.send(say + b"\r\n")
                while line.line() != "OK":
                    pass
            break
        except IOError as e:
            problem = e
    else:
        raise IOError(f"No answer from the oven's chip. Is it on? ({problem})")

    def command(text, answer="0"):
        line.send(text.encode() + b"\r\n")
        while (got := line.line()) != answer:
            if got != text:
                raise IOError(f"The boot ROM answered {got} to {text!r}")

    command("A 0")
    command("U 23130")
    command(f"W {0x40000200} {len(program)}")
    time.sleep(0.02)
    # Twenty lines of 45 bytes, then their sum.
    for i in range(0, len(program), 900):
        block = program[i : i + 900]
        for j in range(0, len(block), 45):
            line.send(binascii.b2a_uu(block[j : j + 45]).replace(b" ", b"`").rstrip(b"\n") + b"\r\n")
            time.sleep(0.025)
        line.send(b"%d\r\n" % sum(block))
        if line.line() != "OK":
            raise IOError("The loader arrived damaged")
    line.send(b"G %d A\r\n" % 0x40000200)
    time.sleep(0.05)
    line.order(b"B", struct.pack("<I", 115200))
    time.sleep(0.2)
    line.pump(0.1)
    line.data.clear()
    line.send(b"?")
    if line.take(4) != b"T962":
        raise IOError("The loader didn't start")


def ask(line, body, size, seconds=2):
    for attempt in range(4):
        line.send(body)
        try:
            return line.take(size, seconds)
        except IOError as e:
            problem = e
            time.sleep(0.6)
            line.pump(0.1)
            line.data.clear()
    raise problem


def read(line, start=0, size=SIZE):
    out = b""
    while len(out) < size:
        at, n = start + len(out), min(4096, size - len(out))
        for attempt in range(4):
            b = ask(line, b"R" + struct.pack("<II", at, n), n + 4)
            if struct.unpack("<I", b[n:])[0] == zlib.crc32(b[:n]):
                break
        else:
            raise IOError("The serial line is too noisy to read")
        out += b[:n]
        print(f"\r  reading {(len(out)) * 100 // size}%", end="", flush=True)
    print()
    return out


def write(line, image):
    """Page 0 goes last. Until it is there the chip starts its boot ROM, so a
    failed install can always be repeated."""
    for sector in range(11):
        code = struct.unpack("<I", ask(line, b"E" + struct.pack("<II", sector, sector), 4, 3))[0]
        if code:
            raise IOError(f"Erasing sector {sector} failed with code {code}")
    pages = [at for at in range(0, SIZE, 256) if image[at : at + 256] != b"\xff" * 256]
    for i, at in enumerate(reversed(pages)):
        page = image[at : at + 256]
        body = b"W" + struct.pack("<I", at) + page + struct.pack("<I", zlib.crc32(page))
        for attempt in range(4):
            code = struct.unpack("<I", ask(line, body, 4))[0]
            if code == 0:
                break
        else:
            raise IOError(f"Writing {at:#x} failed with code {code}")
        print(f"\r  writing {(i + 1) * 100 // len(pages)}%", end="", flush=True)
    print()
    if read(line) != image:
        raise IOError("What was written reads back differently. Run this again, the chip can still be reached.")


def startable(image):
    return len(image) == SIZE and sum(struct.unpack_from("<8I", image)) & 0xFFFFFFFF == 0


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("what", choices=["build", "test", "backup", "install", "restore"])
    p.add_argument("file", nargs="?")
    p.add_argument("--backup", help="the backup that `install` checks the oven against")
    p.add_argument("--port")
    a = p.parse_args()
    if a.what in ("backup", "restore") and not a.file:
        p.error(f"{a.what} needs a file")
    if a.what == "install" and not a.backup:
        p.error("install needs --backup FILE. Make one with `backup` first.")
    if BUILT and a.what in ("build", "test"):
        p.error("that needs the source code")
    image = open(f"{OUT}/oven-flash.img", "rb").read() if BUILT else build()
    if a.what == "build":
        return
    if a.what == "test":
        sys.exit(subprocess.run(["cargo", "test", "-p", "t962-chip"], cwd=f"{HERE}/..").returncode)
    if a.what == "backup" and os.path.exists(a.file):
        sys.exit(f"{a.file} already exists")
    if a.what == "restore":
        image = open(a.file, "rb").read()
    saved = open(a.backup, "rb").read() if a.what == "install" else None
    if not startable(image) or saved and not startable(saved):
        sys.exit("That file isn't a whole, working copy of the oven's flash")

    line = Line(a.port)
    try:
        start_loader(line)
        print("Loader running, heater held off")
        now = read(line)
        if a.what == "backup":
            if read(line) != now or not startable(now):
                raise IOError("Two readings differ. Nothing was saved.")
            open(a.file, "xb").write(now)
            print(f"Saved {a.file}, read twice and the same both times")
        elif a.what == "install" and now != saved and now[:8192] != image[:8192]:
            raise IOError("The oven's flash isn't what the backup holds, so nothing was changed. Make a new backup.")
        elif now == image:
            print("Already installed")
        else:
            print("The backup matches the oven" if now == saved else "The oven already has this bootloader")
            write(line, image)
            print("Written and checked")
    finally:
        line.restart(False, 115200)
        line.close()


if __name__ == "__main__":
    try:
        main()
    except IOError as e:
        sys.exit(str(e))
