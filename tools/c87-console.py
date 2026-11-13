#!/usr/bin/env python3
"""Talk to the console of our own CTRL87 firmware (CDC-ACM, test ID 1209:0001). Standard library only.

  tools/c87-console.py                       # interactive: type commands, Ctrl+D to quit
  tools/c87-console.py info scan             # run commands and print the answers
  tools/c87-console.py --dump work/rom/rom.bin rom          # save a hex dump (rom, peek) as a binary file
  tools/c87-console.py "log on" --log 30     # turn on the key event log, then print what the firmware logs for 30 s

Commands that change the keyboard's state (reboot, loader) are sent like any other; run them only with approval
(docs/safety.md). Output is also appended to work/console/<date>.txt.
"""
import argparse
import datetime
import glob
import os
import re
import select
import sys
import termios
import time
import tty

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HEX_LINE = re.compile(r"^([0-9a-f]{8}):((?: (?:[0-9a-f]{8}|-{8})){1,8})$")


def find_port():
    for dev in sorted(glob.glob("/sys/class/tty/ttyACM*")):
        usb = os.path.realpath(os.path.join(dev, "device", ".."))
        try:
            vid = open(os.path.join(usb, "idVendor")).read().strip()
            pid = open(os.path.join(usb, "idProduct")).read().strip()
        except OSError:
            continue
        if (vid, pid) == ("1209", "0001"):
            return "/dev/" + os.path.basename(dev)
    return None


class Console:
    def __init__(self, port, logfile):
        self.fd = os.open(port, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        tty.setraw(self.fd)
        self.log = logfile

    def read_until_quiet(self, quiet, total=None):
        out = bytearray()
        start = time.monotonic()
        last = start
        while True:
            now = time.monotonic()
            if now - last > quiet or (total and now - start > total):
                return bytes(out)
            r, _, _ = select.select([self.fd], [], [], 0.05)
            if r:
                try:
                    chunk = os.read(self.fd, 4096)
                except OSError:
                    return bytes(out)
                if not chunk:
                    return bytes(out)
                out += chunk
                self.log.write(chunk.decode("ascii", "replace"))
                self.log.flush()
                last = time.monotonic()

    def send(self, data):
        try:
            os.write(self.fd, data)
        except BlockingIOError:
            raise SystemExit("the device does not take input (write would block)")

    def command(self, cmd, quiet=0.5):
        self.send(cmd.encode() + b"\r")
        return self.read_until_quiet(quiet)


def parse_dump(text):
    """Turn `peek`/`rom` output into (start address, bytes); faulting words stop the image."""
    start, data = None, bytearray()
    for line in text.splitlines():
        m = HEX_LINE.match(line.strip())
        if not m:
            continue
        addr = int(m.group(1), 16)
        if start is None:
            start = addr
        if addr != start + len(data):
            raise SystemExit(f"gap in dump at {addr:#010x}")
        for word in m.group(2).split():
            if word.startswith("-"):
                return start, bytes(data)
            data += int(word, 16).to_bytes(4, "little")
    return start, bytes(data)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("commands", nargs="*")
    ap.add_argument("--port", help="default: the ttyACM device of 1209:0001")
    ap.add_argument("--dump", metavar="FILE", help="save the hex dump printed by the (last) command as binary")
    ap.add_argument("--log", type=float, metavar="SECONDS", help="after the commands, print the firmware's log for this long")
    args = ap.parse_args()

    port = args.port or find_port()
    if not port:
        raise SystemExit("no ttyACM device for 1209:0001 (is our firmware running?)")
    os.makedirs(os.path.join(ROOT, "work", "console"), exist_ok=True)
    logname = os.path.join(ROOT, "work", "console", datetime.date.today().isoformat() + ".txt")
    with open(logname, "a") as log:
        log.write(f"\n=== {datetime.datetime.now().isoformat(timespec='seconds')} {port}\n")
        con = Console(port, log)
        try:
            run(con, args)
        finally:
            # Drop unsent output, so that closing does not wait for a device that stopped taking data.
            try:
                termios.tcflush(con.fd, termios.TCOFLUSH)
            except termios.error:
                pass  # the device has gone (reboot, loader)


def run(con, args):
    pending = con.read_until_quiet(0.3)
    if pending:
        sys.stdout.write(pending.decode("ascii", "replace"))
        sys.stdout.flush()
    if not args.commands and not args.log:
        interactive(con)
        return
    text = b""
    for cmd in args.commands:
        quiet = 2.0 if cmd.split()[0] in ("rom", "peek") else 0.5
        text = con.command(cmd, quiet)
        sys.stdout.write(text.decode("ascii", "replace"))
        sys.stdout.flush()
    if args.dump:
        start, data = parse_dump(text.decode("ascii", "replace"))
        if start is None:
            raise SystemExit("no hex dump in the output")
        os.makedirs(os.path.dirname(os.path.abspath(args.dump)), exist_ok=True)
        open(args.dump, "wb").write(data)
        print(f"saved {len(data):#x} bytes from {start:#010x} to {args.dump}")
    if args.log:
        sys.stdout.write(con.read_until_quiet(args.log, total=args.log).decode("ascii", "replace"))


def interactive(con):
    print("(type commands, Ctrl+D to quit)")
    while True:
        r, _, _ = select.select([sys.stdin, con.fd], [], [])
        if con.fd in r:
            try:
                chunk = os.read(con.fd, 4096)
            except OSError:
                print("\n(port closed)")
                return
            if not chunk:
                return
            con.log.write(chunk.decode("ascii", "replace"))
            sys.stdout.write(chunk.decode("ascii", "replace"))
            sys.stdout.flush()
        if sys.stdin in r:
            line = sys.stdin.readline()
            if not line:
                return
            con.send(line.rstrip("\n").encode() + b"\r")


if __name__ == "__main__":
    main()
