#!/usr/bin/env python3
"""Ask the vendor firmware to reboot into the mask-ROM USB loader, without JP1. Standard library only.

  sudo tools/vendor-loader.py            # keyboard (fw 1.13, 36b0:2009); asks for confirmation
  sudo tools/vendor-loader.py --yes
  sudo tools/vendor-loader.py --dongle   # 2.4 GHz dongle (36b0:2002)

Sends the vendor's OTA command 0xF0 ("upgrade preparation") as an output report on HID interface 1:
- keyboard: a 64-byte report on EP 8 OUT. The vendor handler 0x1302739A (fw 1.13) answers with a 1-byte input report
  0x80, waits 10 ms, writes 3 to the boot-mode register 0xB0700008 and resets the chip.
- dongle: a 32-byte report on EP 8 OUT (usage page 0xFF60). In the dongle image 1.05 the handler 0x1300E8B4 does the
  same (input report 0x80, 10 ms, 3 -> 0xB0700008, CSR 0x7E1 bits 1:0 = 10). Tested on 2026-11-14 on the installed
  firmware (bcdDevice 0x0102): the reply is a full 32-byte input report starting 0x80 (the other bytes are stale buffer
  content), and a700:0002 appears within a second.
The ROM then starts its USB loader (a700:0002). See docs/hardware.md, "Reset and boot mode". This changes the device's
state: run it only with approval (docs/safety.md).

The tool refuses unless exactly one hidraw node matches the target's VID:PID and interface 1, its report descriptor is
exactly the expected one, and no a700:0002 is present yet (so the wait below cannot see an older loader).

The boot mode stays 3 until a stage-2 `download` (tools/xloader.py write/restore) clears it, so every reset ends in the
loader until something has been written. A power loss clears it too: the bus-powered dongle leaves the loader when it is
unplugged and replugged (tested 2026-11-14).
Needs root (the hidraw nodes are root-only on this host).
"""
import argparse
import glob
import os
import select
import sys
import time

LOADER = ("a700", "0002")
TARGETS = {
    # Interface 1 of keyboard fw 1.13: vendor page 0xFF60, usage 0x61, 64-byte input and output reports, no report IDs.
    "keyboard": dict(vid="36b0", pid="2009", report_len=64, descriptor=bytes.fromhex(
        "0660ff0961a1010962150026ff009540750881020963150026ff00954075089102c0")),
    # Interface 1 of the dongle (sysfs, 2026-11-14; equal to image 1.05 offset 0x11AC0): the same with 32-byte reports.
    "dongle": dict(vid="36b0", pid="2002", report_len=32, descriptor=bytes.fromhex(
        "0660ff0961a1010962150026ff009520750881020963150026ff00952075089102c0")),
}


def find_hidraw(vid, pid):
    """All hidraw nodes of interface 1 of vid:pid, as (node, report descriptor)."""
    found = []
    for node in sorted(glob.glob("/sys/class/hidraw/hidraw*")):
        intf = os.path.realpath(os.path.join(node, "device", ".."))
        usb = os.path.dirname(intf)
        try:
            ids = (open(os.path.join(usb, "idVendor")).read().strip(), open(os.path.join(usb, "idProduct")).read().strip())
            number = open(os.path.join(intf, "bInterfaceNumber")).read().strip()
        except OSError:
            continue
        if ids == (vid, pid) and number == "01":
            desc = open(os.path.join(node, "device", "report_descriptor"), "rb").read()
            found.append(("/dev/" + os.path.basename(node), desc))
    return found


def loader_present():
    for dev in glob.glob("/sys/bus/usb/devices/*"):
        try:
            ids = (open(os.path.join(dev, "idVendor")).read().strip(), open(os.path.join(dev, "idProduct")).read().strip())
        except OSError:
            continue
        if ids == LOADER:
            return True
    return False


def read_reply(fd, timeout_s=0.5):
    """The first input report within timeout_s (the handler's 0x80), or None. The device may vanish meanwhile."""
    try:
        if select.select([fd], [], [], timeout_s)[0]:
            return os.read(fd, 64)
    except OSError:
        pass
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--dongle", action="store_true", help="target the 2.4 GHz dongle (36b0:2002), not the keyboard")
    ap.add_argument("--yes", action="store_true", help="do not ask for confirmation")
    args = ap.parse_args()
    name = "dongle" if args.dongle else "keyboard"
    t = TARGETS[name]

    found = find_hidraw(t["vid"], t["pid"])
    if not found:
        raise SystemExit(f"no hidraw node for interface 1 of {t['vid']}:{t['pid']} ({name}; vendor firmware running?)")
    if len(found) > 1:
        raise SystemExit(f"{len(found)} hidraw nodes match {t['vid']}:{t['pid']} interface 1 "
                         f"({', '.join(n for n, _ in found)}); connect only one {name}. Nothing sent")
    node, desc = found[0]
    if desc != t["descriptor"]:
        raise SystemExit(f"{node}: unexpected report descriptor {desc.hex()}; not sending anything")
    if loader_present():
        raise SystemExit("a700:0002 is already present; leave that loader first. Nothing sent")
    if not args.yes and input(f"send 0xF0 (reboot into the ROM USB loader) to the {name} at {node}? [y/N] "
                              ).strip().lower() != "y":
        raise SystemExit("nothing sent")

    fd = os.open(node, os.O_RDWR)
    try:
        # hidraw: the first byte is the report ID; 0 means "no report IDs" and is not sent, so the device gets
        # F0 00 ... (report_len bytes).
        os.write(fd, bytes([0, 0xF0]) + bytes(t["report_len"] - 1))
        print(f"sent 0xF0 to {node}")
        if args.dongle:
            reply = read_reply(fd)
            if reply is None:
                print("no input report within 0.5 s (the handler sends 0x80 first)")
            else:
                note = "the handler's acknowledgement" if reply[:1] == b"\x80" else "not the expected 0x80"
                print(f"input report: {reply.hex(' ')} ({note})")
    finally:
        try:
            os.close(fd)
        except OSError:
            pass  # the device may already have gone

    for _ in range(50):
        time.sleep(0.1)
        if loader_present():
            print("ROM loader a700:0002 is present")
            return
    hint = "; if the dongle has not come back as 36b0:2002 either, unplug and replug it" if args.dongle else ""
    print(f"a700:0002 did not appear within 5 s{hint}", file=sys.stderr)
    sys.exit(1)


if __name__ == "__main__":
    main()
