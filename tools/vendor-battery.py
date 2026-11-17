#!/usr/bin/env python3
"""Ask the keyboard for its battery through the vendor channel, as the kernel driver kernel/hid-rdmctmzt.c does.
Standard library only.

  tools/vendor-battery.py            # through the 2.4 GHz dongle (36b0:2002)
  tools/vendor-battery.py --keyboard # vendor fw 1.13 over USB (36b0:2009, wired mode)

Sends the web driver's battery query as output reports on HID interface 1 (usage page 0xFF60): AA 10 (start a
session), AA 30 (battery), AA 11 (end it), each with the report size in byte 4, and waits for each answer: AA, the
command, byte 7 = 0x55 when carried out; the battery answer has the charge (%) in byte 8 and the charger state in byte 9
(0 on battery, 1 charging, 2 full). Other input reports (the dongle's own link status AA D0) are printed and skipped.
docs/hardware.md, "Battery status to the host". These requests only read; fw 1.13 sets its session flags
(+130/+139 of 0x2001B320) as when the web driver asks.

Needs access to the hidraw node: root, or tools/udev/70-ctrl87-vendor.rules.
"""
import argparse
import importlib.util
import os
import select
import sys
import time

_spec = importlib.util.spec_from_file_location("vendor_loader", os.path.join(os.path.dirname(__file__), "vendor-loader.py"))
vendor_loader = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vendor_loader)

START, STOP, BATTERY = 0x10, 0x11, 0x30
DONE = 0x55
STATES = {0: "on battery", 1: "charging", 2: "full"}


def command(fd, cmd, size, timeout_s):
    """Send AA cmd and return its answer (bytes), or None after timeout_s."""
    request = bytes([0xAA, cmd, 0, 0, size]).ljust(size, b"\0")
    os.write(fd, b"\0" + request)  # report ID 0: the interface has none
    sent = time.monotonic()
    deadline = sent + timeout_s
    while (left := deadline - time.monotonic()) > 0:
        if not select.select([fd], [], [], left)[0]:
            break
        report = os.read(fd, 64)
        ms = (time.monotonic() - sent) * 1000
        if len(report) >= 10 and report[0] == 0xAA and report[1] == cmd:
            print(f"  AA {cmd:02X} -> {report[:10].hex(' ')}  ({ms:.0f} ms)")
            return report
        print(f"  (other report after {ms:.0f} ms: {report[:16].hex(' ')} ...)")
    print(f"  AA {cmd:02X} -> no answer within {timeout_s * 1000:.0f} ms")
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--keyboard", action="store_true", help="the keyboard over USB (fw 1.13), not the dongle")
    ap.add_argument("--timeout", type=float, default=1.0, help="seconds to wait for each answer (default 1)")
    args = ap.parse_args()

    target = vendor_loader.TARGETS["keyboard" if args.keyboard else "dongle"]
    nodes = vendor_loader.find_hidraw(target["vid"], target["pid"])
    if len(nodes) != 1:
        sys.exit(f"expected one hidraw node for interface 1 of {target['vid']}:{target['pid']}, found {len(nodes)}")
    node, desc = nodes[0]
    if desc != target["descriptor"]:
        sys.exit(f"{node}: unexpected report descriptor {desc.hex()}")
    size = target["report_len"]
    print(f"{node} ({target['vid']}:{target['pid']} interface 1, {size}-byte reports)")
    fd = os.open(node, os.O_RDWR)
    try:
        start = command(fd, START, size, args.timeout)
        if not start or start[7] != DONE:
            sys.exit("no session: the keyboard did not answer AA 10")
        battery = command(fd, BATTERY, size, args.timeout)
        command(fd, STOP, size, args.timeout)
    finally:
        os.close(fd)
    if not battery or battery[7] != DONE:
        sys.exit("no battery status")
    print(f"battery: {battery[8]} %, {STATES.get(battery[9], f'charger state {battery[9]}')}")


if __name__ == "__main__":
    main()
