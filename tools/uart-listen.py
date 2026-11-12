#!/usr/bin/env python3
"""Passive UART logger for the CTRL87 JP1 header (listen only).

The serial port is opened read-only, so this script cannot transmit anything.
Only connect the keyboard's TX (and GND) to the adapter's RXD.

Usage:
  tools/uart-listen.py                     # 115200 baud until Ctrl+C
  tools/uart-listen.py -b 921600
  tools/uart-listen.py --sweep             # step through common rates, Enter = next rate
  tools/uart-listen.py --sweep --rates 57600,9600

Type a note and press Enter (e.g. "power on") to put a timestamped marker in the log.
In single-rate mode an empty Enter also adds a numbered marker.

Raw bytes go to work/uart/<time>-<baud>.bin; a timestamped hex/ASCII log goes to .txt.
Standard library only (Linux).
"""

import argparse
import array
import datetime
import fcntl
import os
import select
import sys
import termios
import time

SWEEP_RATES = [115200, 921600, 460800, 230400, 57600, 38400, 19200, 9600, 1000000, 1500000, 2000000]
REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def open_port(path, baud):
    speed = getattr(termios, f"B{baud}", None)
    if speed is None:
        sys.exit(f"Unsupported baud rate: {baud}")
    fd = os.open(path, os.O_RDONLY | os.O_NOCTTY | os.O_NONBLOCK)
    attrs = termios.tcgetattr(fd)
    # INPCK makes the cp210x driver report breaks and framing errors (as \x00 bytes)
    # instead of silently dropping them, so a wrong baud rate or a glitch still shows up.
    attrs[0] = termios.INPCK  # iflag
    attrs[1] = 0  # oflag
    attrs[2] = termios.CS8 | termios.CREAD | termios.CLOCAL  # 8N1, no flow control
    attrs[3] = 0  # lflag: raw
    attrs[4] = attrs[5] = speed
    attrs[6][termios.VMIN] = 0
    attrs[6][termios.VTIME] = 0
    termios.tcsetattr(fd, termios.TCSANOW, attrs)
    termios.tcflush(fd, termios.TCIFLUSH)
    return fd


def line_errors(fd):
    """Driver error counters via TIOCGICOUNT, or None if unsupported.

    cp210x does not count ordinary received bytes, only line errors and breaks.
    """
    buf = array.array("i", [0] * 20)
    try:
        fcntl.ioctl(fd, 0x545D, buf)  # TIOCGICOUNT
    except OSError:
        return None
    # serial_icounter_struct: cts dsr rng dcd rx tx frame overrun parity brk buf_overrun
    return {"frame": buf[6], "overrun": buf[7], "parity": buf[8], "brk": buf[9]}


def printable(data, keep_newlines=True):
    keep = (9, 10, 13) if keep_newlines else ()
    return "".join(chr(b) if 32 <= b < 127 or b in keep else f"\\x{b:02x}" for b in data)


def listen(path, baud, outdir, until_enter):
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(outdir, f"{stamp}-{baud}")
    fd = open_port(path, baud)
    start_counts = line_errors(fd)
    total = good = 0
    interrupted = False
    t0 = time.monotonic()
    hint = "text+Enter = marker, Enter = next rate" if until_enter else "Enter/text+Enter = marker"
    markers = 0
    print(f"\n=== {path} @ {baud} baud, logging to {base}.bin/.txt ({hint}, Ctrl+C = stop) ===", file=sys.stderr)
    with open(base + ".bin", "wb") as raw, open(base + ".txt", "w", encoding="utf-8") as txt:
        txt.write(f"# {path} @ {baud} 8N1, started {datetime.datetime.now().isoformat()}\n")
        try:
            while True:
                ready, _, _ = select.select([fd, sys.stdin], [], [], 0.5)
                if sys.stdin in ready:
                    note = sys.stdin.readline().strip()
                    if until_enter and not note:
                        break
                    markers += 1
                    t = time.monotonic() - t0
                    txt.write(f"[{t:9.3f}] ### marker {markers}: {note}\n")
                    txt.flush()
                    print(f"[{t:9.3f}] ### marker {markers}: {note}", file=sys.stderr)
                    if fd not in ready:
                        continue
                if fd not in ready:
                    continue
                data = os.read(fd, 4096)
                if not data:
                    continue
                t = time.monotonic() - t0
                raw.write(data)
                raw.flush()
                txt.write(f"[{t:9.3f}] {data.hex(' ')}  |{printable(data, keep_newlines=False)}|\n")
                txt.flush()
                total += len(data)
                good += sum(1 for b in data if 32 <= b < 127 or b in (9, 10, 13))
                sys.stdout.write(printable(data))
                sys.stdout.flush()
        except KeyboardInterrupt:
            interrupted = True
        finally:
            end_counts = line_errors(fd)
            os.close(fd)
            counts = ""
            if start_counts and end_counts:
                counts = ", ".join(f"{k}={end_counts[k] - start_counts[k]}" for k in end_counts)
                txt.write(f"# driver counters: {counts}\n")
    ratio = good / total if total else 0.0
    print(f"\n--- {baud}: {total} bytes, {ratio:.0%} printable; driver: {counts or 'n/a'} ---", file=sys.stderr)
    return (baud, total, ratio), interrupted


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("-p", "--port", default="/dev/ttyUSB0")
    ap.add_argument("-b", "--baud", type=int, default=115200)
    ap.add_argument("--sweep", action="store_true", help="step through common baud rates")
    ap.add_argument("--rates", help="comma-separated rates for --sweep, e.g. 57600,38400,19200,9600")
    ap.add_argument("-o", "--outdir", default=os.path.join(REPO, "work", "uart"))
    args = ap.parse_args()
    os.makedirs(args.outdir, exist_ok=True)

    results = []
    rates = [int(r) for r in args.rates.split(",")] if args.rates else SWEEP_RATES
    for baud in rates if args.sweep else [args.baud]:
        if args.sweep:
            print(f"\nPower-cycle the keyboard now, then exercise it ({baud} baud).", file=sys.stderr)
        result, interrupted = listen(args.port, baud, args.outdir, until_enter=args.sweep)
        results.append(result)
        if interrupted:
            break
    if len(results) > 1:
        print("\nSummary (high printable ratio = likely correct rate):", file=sys.stderr)
        for baud, total, ratio in results:
            print(f"  {baud:>8}: {total:>7} bytes, {ratio:.0%} printable", file=sys.stderr)


if __name__ == "__main__":
    main()
