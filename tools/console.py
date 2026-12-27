"""Talks to the Wi-Fi board over USB.

    python3 tools/console.py status
    python3 tools/console.py wifi --from FILE    # FILE has the network name, then the password
"""
import argparse, glob, os, select, sys, termios, time, tty

p = argparse.ArgumentParser()
p.add_argument("command", nargs="?", default="status")
p.add_argument("--from", dest="file", help="send the lines of this file after the command, without showing them")
p.add_argument("--port", default=None)
p.add_argument("--seconds", type=float, default=2)
a = p.parse_args()

port = a.port or next(iter(glob.glob("/dev/cu.usbmodem*") + glob.glob("/dev/ttyACM*")), None)
if not port:
    sys.exit("No board found. Is the USB cable in?")
fd = os.open(port, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
tty.setraw(fd)
termios.tcflush(fd, termios.TCIFLUSH)
lines = [a.command]
if a.file:
    lines += open(a.file).read().rstrip("\n").split("\n")
for line in lines:
    os.write(fd, line.encode() + b"\n")
    time.sleep(0.2)
end = time.time() + a.seconds
while (left := end - time.time()) > 0:
    if select.select([fd], [], [], left)[0]:
        try:
            sys.stdout.write(os.read(fd, 4096).decode(errors="replace").replace("\r\n", "\n"))
        except BlockingIOError:
            continue
        except OSError:
            break
        sys.stdout.flush()
