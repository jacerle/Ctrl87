#!/usr/bin/env python3
"""Print the CTRL87 key matrix and default keymap layers from a vendor firmware file or a flash dump.

Reads only local files. Layout of the data (vendor fw 1.13, see docs/layout.md):
- scan-code permutation: 128 bytes at image offset 0xA204 (RAM 0x2000C204);
- default layers: four tables of 128 three-byte entries from image offset 0xA2DC (RAM 0x2000A2DC);
- live layers in a flash dump: the last 0x180-byte record in sectors 0xF1000..0xF4000.

  tools/c87-keymap.py work/fw/c87_keyboard_0113.bin
  tools/c87-keymap.py --dump work/xloader/flash-1.bin --fw work/fw/c87_keyboard_0113.bin
"""
import argparse
import sys

PERM_OFF = 0xA204
LAYER_OFF = 0xA2DC
LAYER_LEN = 0x180
ROWS, COLS = 7, 16
SCAN_COL_PINS = [16, 11, 10, 14, 15, 26, 27, 28, 18, 19, 20, 21, 13, 12, 1, 0]
ROW_PINS = [38, 37, 34, 32, 31, 30, 29]

HID = {0x28: "Enter", 0x29: "Esc", 0x2A: "Bksp", 0x2B: "Tab", 0x2C: "Space", 0x2D: "-", 0x2E: "=", 0x2F: "[",
       0x30: "]", 0x31: "\\", 0x33: ";", 0x34: "'", 0x35: "`", 0x36: ",", 0x37: ".", 0x38: "/", 0x39: "Caps",
       0x46: "PrtSc", 0x47: "ScrLk", 0x48: "Pause", 0x49: "Ins", 0x4A: "Home", 0x4B: "PgUp", 0x4C: "Del",
       0x4D: "End", 0x4E: "PgDn", 0x4F: "Right", 0x50: "Left", 0x51: "Down", 0x52: "Up", 0x64: "ISO\\",
       0x65: "App", 0x87: "Ro"}
HID.update({0x04 + i: chr(ord("A") + i) for i in range(26)})
HID.update({0x1E + i: str((i + 1) % 10) for i in range(10)})
HID.update({0x3A + i: f"F{i + 1}" for i in range(12)})
MODS = ["LCtl", "LSft", "LAlt", "LGui", "RCtl", "RSft", "RAlt", "RGui"]
CONSUMER = {0x6F: "Bri+", 0x70: "Bri-", 0xB5: "Next", 0xB6: "Prev", 0xCD: "Play", 0xE2: "Mute", 0xE9: "Vol+",
            0xEA: "Vol-"}


def describe(entry):
    kind, a, b = entry
    if kind == 0x00 or (kind == 0x10 and a == 0 and b == 0):
        return "."
    if kind == 0x10:
        names = [m for i, m in enumerate(MODS) if a >> i & 1]
        if b:
            names.append(HID.get(b, f"k{b:02X}"))
        return "+".join(names)
    if kind == 0x30:
        usage = a | b << 8
        return CONSUMER.get(usage, f"c{usage:03X}")
    if kind == 0x50:
        return "Fn" if (a, b) == (2, 0) else f"v{a:02X}"
    return f"{kind:02X}{a:02X}{b:02X}"


def print_layer(name, data):
    print(f"== {name}")
    print("     " + "".join(f"{c:>7}" for c in range(COLS)))
    for r in range(ROWS + 1):
        cells = [describe(data[(r * COLS + c) * 3:(r * COLS + c) * 3 + 3]) for c in range(COLS)]
        print(f"r{r:<3} " + "".join(f"{x:>7}" for x in cells))


def last_record(dump, sector):
    used = dump[sector:sector + 0x1000].rstrip(b"\xff")
    if len(used) < LAYER_LEN:
        return None
    start = (len(used) - 1) // LAYER_LEN * LAYER_LEN
    return dump[sector + start:sector + start + LAYER_LEN]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("fw", nargs="?", help="vendor update file (header included), e.g. work/fw/c87_keyboard_0113.bin")
    ap.add_argument("--fw", dest="fw_opt", help="same as the positional argument")
    ap.add_argument("--dump", help="1 MiB flash dump: also print the live layers from 0xF1000..0xF4000")
    args = ap.parse_args()
    fw_path = args.fw or args.fw_opt
    if not fw_path:
        ap.error("a firmware file is required")
    fw = open(fw_path, "rb").read()

    perm = fw[PERM_OFF:PERM_OFF + ROWS * COLS]
    # Key-index column c is on the c-th pad of the kscan pin list (confirmed on the keyboard, 2026-11-13). The table
    # maps the kscan block's reported column bits to key-index columns; hypothesis: the block reports columns 8-15
    # in a different bit order than its pin list, and the table undoes that.
    print("== electrical columns: key-index column <- pad (kscan status bit)")
    for col in range(COLS):
        scan = next(s for s in range(COLS) if perm[s] == col)
        print(f"  col {col:2} <- pad {SCAN_COL_PINS[col]:2} (status bit {scan:2})")
    for r in range(ROWS):
        if any(perm[r * COLS + c] != r * COLS + (perm[c] & 15) for c in range(COLS)):
            sys.exit(f"unexpected permutation in row {r}")
    print("  rows 0..6 <- pads " + ", ".join(map(str, ROW_PINS)))

    for i in range(4):
        print_layer(f"default layer {i}", fw[LAYER_OFF + i * LAYER_LEN:LAYER_OFF + (i + 1) * LAYER_LEN])
    if args.dump:
        dump = open(args.dump, "rb").read()
        for i in range(4):
            rec = last_record(dump, 0xF1000 + i * 0x1000)
            default = fw[LAYER_OFF + i * LAYER_LEN:LAYER_OFF + (i + 1) * LAYER_LEN]
            if rec is None:
                print(f"== live layer {i}: no record")
            elif rec == default:
                print(f"== live layer {i}: same as default")
            else:
                print_layer(f"live layer {i} (differs from default)", rec)


if __name__ == "__main__":
    main()
