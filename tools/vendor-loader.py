#!/usr/bin/env python3
"""Ask the vendor firmware (fw 1.13, 36b0:2009) to reboot into the mask-ROM USB loader, without JP1. Standard library only.

  sudo tools/vendor-loader.py            # asks for confirmation
  sudo tools/vendor-loader.py --yes

Sends the vendor's OTA command 0xF0 ("upgrade preparation") as a 64-byte output report on HID interface 1 (EP 8 OUT).
The vendor handler 0x1302739A answers with a 1-byte input report 0x80, waits 10 ms, writes 3 to the boot-mode register
0xB0700008 and resets the chip; the ROM then starts its USB loader (a700:0002). See docs/hardware.md, "Reset and boot
mode". This changes the keyboard's state: run it only with approval (docs/safety.md).

The boot mode stays 3 until a stage-2 `download` (tools/xloader.py write/restore) clears it, so every reset ends in the
loader until something has been written. Needs root (the hidraw nodes are root-only on this host).
"""
import argparse
import glob
import os
import sys
import time

VID, PID = "36b0", "2009"
LOADER = ("a700", "0002")
# Interface 1 of fw 1.13: vendor page 0xFF60, usage 0x61, 64-byte input and output reports, no report IDs.
EXPECTED_DESCRIPTOR = bytes.fromhex(
    "0660ff0961a1010962150026ff009540750881020963150026ff00954075089102c0")


def find_hidraw():
    for node in sorted(glob.glob("/sys/class/hidraw/hidraw*")):
        intf = os.path.realpath(os.path.join(node, "device", ".."))
        usb = os.path.dirname(intf)
        try:
            ids = (open(os.path.join(usb, "idVendor")).read().strip(), open(os.path.join(usb, "idProduct")).read().strip())
            number = open(os.path.join(intf, "bInterfaceNumber")).read().strip()
        except OSError:
            continue
        if ids == (VID, PID) and number == "01":
            desc = open(os.path.join(node, "device", "report_descriptor"), "rb").read()
            return "/dev/" + os.path.basename(node), desc
    return None, None


def loader_present():
    for dev in glob.glob("/sys/bus/usb/devices/*"):
        try:
            ids = (open(os.path.join(dev, "idVendor")).read().strip(), open(os.path.join(dev, "idProduct")).read().strip())
        except OSError:
            continue
        if ids == LOADER:
            return True
    return False


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--yes", action="store_true", help="do not ask for confirmation")
    args = ap.parse_args()

    node, desc = find_hidraw()
    if not node:
        raise SystemExit(f"no hidraw node for interface 1 of {VID}:{PID} (is the vendor firmware running, wired?)")
    if desc != EXPECTED_DESCRIPTOR:
        raise SystemExit(f"{node}: unexpected report descriptor {desc.hex()}; not sending anything")
    if not args.yes and input(f"send 0xF0 (reboot into the ROM USB loader) to {node}? [y/N] ").strip().lower() != "y":
        raise SystemExit("nothing sent")

    fd = os.open(node, os.O_RDWR)
    try:
        # hidraw: the first byte is the report ID; 0 means "no report IDs" and is not sent.
        os.write(fd, bytes([0, 0xF0]) + bytes(63))
        print(f"sent 0xF0 to {node}")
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
    print("a700:0002 did not appear within 5 s", file=sys.stderr)
    sys.exit(1)


if __name__ == "__main__":
    main()
