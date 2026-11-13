#!/usr/bin/env python3
"""Read-only Vial/VIA queries to the RMK build of our firmware (test ID 1209:0001). Standard library only.

  tools/vial-probe.py              # protocol versions, keyboard ID, the keyboard definition, keymap layers 0 and 1

Sends only read commands (VIA 0x01, 0x11, 0x12; Vial 0xFE 0x00/0x01/0x02/0x05) to the Vial interface (usage page
0xFF60) of our own firmware. It never talks to the vendor firmware. Needs access to the hidraw device: run with sudo, or
install tools/udev/70-ctrl87-vial.rules.
"""
import glob
import json
import lzma
import os
import select
import struct
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ROWS, COLS = 6, 16


def find_vial_hidraw():
    for dev in sorted(glob.glob("/sys/class/hidraw/hidraw*")):
        uevent = open(os.path.join(dev, "device", "uevent")).read()
        if "HID_ID=0003:00001209:00000001" not in uevent:
            continue
        desc = open(os.path.join(dev, "device", "report_descriptor"), "rb").read()
        if desc.startswith(b"\x06\x60\xff"):
            return "/dev/" + os.path.basename(dev)
    return None


class Vial:
    def __init__(self, path):
        self.fd = os.open(path, os.O_RDWR)

    def query(self, payload):
        out = bytes(payload).ljust(32, b"\0")
        os.write(self.fd, b"\0" + out)  # report ID 0 (the interface has none)
        r, _, _ = select.select([self.fd], [], [], 1.0)
        if not r:
            raise TimeoutError(f"no answer to {out[:4].hex()}")
        return os.read(self.fd, 64)


def main():
    path = find_vial_hidraw()
    if not path:
        sys.exit("no Vial interface of 1209:0001 found (is the RMK build running?)")
    v = Vial(path)
    print(f"{path}")
    via = struct.unpack(">H", v.query([0x01])[1:3])[0]
    r = v.query([0xFE, 0x00])
    print(f"VIA protocol {via:#06x}; Vial protocol {struct.unpack('<I', r[0:4])[0]}, keyboard ID {r[4:12].hex()}")
    size = struct.unpack("<I", v.query([0xFE, 0x01])[0:4])[0]
    blob = b"".join(v.query([0xFE, 0x02, *struct.pack("<H", page)]) for page in range((size + 31) // 32))[:size]
    definition = json.loads(lzma.decompress(blob))
    ours = json.load(open(os.path.join(ROOT, "firmware", "src", "bin", "rmk", "vial.json")))
    print(f"keyboard definition: {size} bytes compressed, {'matches' if definition == ours else 'DIFFERS from'} "
          f"firmware/src/bin/rmk/vial.json")
    r = v.query([0xFE, 0x05])
    print(f"unlocked {r[0]}, unlocking {r[1]}, unlock keys {[(r[i], r[i + 1]) for i in range(2, 30, 2) if r[i] != 0xFF]}")
    layers = v.query([0x11])[1]
    print(f"{layers} layers")
    for layer in range(min(layers, 2)):
        codes = []
        for off in range(0, ROWS * COLS * 2, 28):
            n = min(28, ROWS * COLS * 2 - off)
            r = v.query([0x12, *struct.pack(">H", layer * ROWS * COLS * 2 + off), n])
            codes += struct.unpack(f">{n // 2}H", r[4:4 + n])
        print(f"layer {layer} (VIA keycodes):")
        for row in range(ROWS):
            print("  " + " ".join(f"{c:04x}" for c in codes[row * COLS:(row + 1) * COLS]))


if __name__ == "__main__":
    main()
