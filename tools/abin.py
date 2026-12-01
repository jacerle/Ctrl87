#!/usr/bin/env python3
"""Inspect, check and build CTRL87 ABIN images, and predict which bank the bootloader boots.

The checks mirror the bootloader BINH as disassembled (docs/flash-map.md, "Boot flow"):
  BENV  magic "BENV", CRC-32 of bytes 0x000-0xFFB stored at 0xFFC; bank A/B flash offsets at 0x08/0x0C
  ABIN  magic "ABIN", CRC-32 of header bytes 0x00-0x3B at 0x3C, CRC-32 of hdr[0x0C] payload bytes from 0x40 at 0x10
  boot  the valid bank with the higher bin_boot_ver (hdr[0x24]); a tie goes to bank A; no valid bank -> hang

Usage:
  tools/abin.py info work/fw/c87_keyboard_0113.bin
  tools/abin.py select work/xloader/flash-1.bin
  tools/abin.py build work/fw/c87_keyboard_0113.bin out.bin --boot-ver 2 --replace "Ctrl 87=C87-dev" --pad 0x1000
  tools/abin.py select work/xloader/flash-1.bin --bank-a out.bin     # flash image with out.bin in bank A
  tools/abin.py wrap fw.bin fw-abin.bin --entry 0x10002040 --boot-ver 2 --pad 0x1000   # our own firmware
  tools/abin.py wrap fw.bin fw-abin.bin --entry 0x10002040 --boot-ver 2 --copy-end 0x1001D680   # SRAM part + XIP part

Standard library only. All CRCs are zlib CRC-32.
"""

import argparse
import struct
import sys
import zlib

HDR = 0x40
ABIN_MAGIC = b"ABIN"
BENV_MAGIC = b"BENV"
FIELDS = [  # offset, name
    (0x04, "header version"), (0x08, "build time"), (0x0C, "payload length"), (0x10, "payload CRC-32"),
    (0x14, "entry"), (0x18, "copy source offset"), (0x1C, "copy length"), (0x20, "load address"),
    (0x24, "bin_boot_ver"), (0x34, "0x34 (unchecked)"), (0x38, "bank offset (set in SRAM at boot)"), (0x3C, "header CRC-32"),
]


def word(buf, off):
    return struct.unpack_from("<I", buf, off)[0]


def check_abin(img):
    """Return a list of problems the bootloader would reject the image for (empty = it boots)."""
    if len(img) < HDR:
        return ["shorter than the 64-byte header"]
    errors = []
    if img[:4] != ABIN_MAGIC:
        errors.append("magic is not ABIN")
    if zlib.crc32(img[:0x3C]) != word(img, 0x3C):
        errors.append("header CRC-32 mismatch")
    n = word(img, 0x0C)
    if HDR + n > len(img):
        errors.append(f"payload length {n:#x} runs past the end")
    elif zlib.crc32(img[HDR:HDR + n]) != word(img, 0x10):
        errors.append("payload CRC-32 mismatch")
    return errors


def seal(img):
    """Recompute the payload CRC, then the header CRC."""
    img = bytearray(img)
    n = word(img, 0x0C)
    struct.pack_into("<I", img, 0x10, zlib.crc32(img[HDR:HDR + n]))
    struct.pack_into("<I", img, 0x3C, zlib.crc32(img[:0x3C]))
    return img


def replace(img, old, new):
    if len(old) != len(new):
        raise ValueError(f"{old!r} and {new!r} differ in length")
    payload = img[HDR:HDR + word(img, 0x0C)]
    hits = [i for i in range(len(payload)) if payload.startswith(old, i)]
    # Match whole C strings only, so "Ctrl 87" does not also hit "Ctrl 87 BT1".
    hits = [i for i in hits if (i == 0 or payload[i - 1] == 0) and payload[i + len(old):i + len(old) + 1] == b"\0"]
    if len(hits) != 1:
        raise ValueError(f"{old!r} occurs {len(hits)} times as a whole string, not once")
    img[HDR + hits[0]:HDR + hits[0] + len(old)] = new
    return HDR + hits[0]


def build(src, boot_ver, replacements, pad):
    img = bytearray(src)
    if check_abin(img):
        raise ValueError("input image is not valid: " + ", ".join(check_abin(img)))
    del img[HDR + word(img, 0x0C):]
    changes = []
    for old, new in replacements:
        changes.append((replace(img, old, new), old, new))
    if boot_ver is not None:
        struct.pack_into("<I", img, 0x24, boot_ver)
    img = seal(img)
    if pad:
        img += b"\xff" * (-len(img) % pad)
    assert not check_abin(img)
    return img, changes


SRAM_END = 0x10028000  # instruction-alias view of the end of SRAM (vendor sp = 0x20027F00)
TH_ICACHE_IALL = 0x0100000B  # first instruction of our SRAM `_entry` trampoline (switches 0x1000 -> 0x3000 view)


def check_entry(img):
    """Return a list of entry-point problems for an ABIN image (empty = OK).

    Our open firmware places `_entry` at `load + 0x40` (`0x10002040`), starting with `th.icache.iall` (`0x0100000B`),
    to jump from the bootloader's `0x1000` view into the linked `0x3000` view before `_start` computes `sp` via
    `auipc`. Wrapping with `_start` (`0x10002052`) instead of `_entry` traps on boot before Esc recovery can run.
    """
    errors = []
    if len(img) < HDR + 4:
        return ["image shorter than header + entry instruction"]
    entry = word(img, 0x14)
    copy = word(img, 0x1C)
    load = word(img, 0x20)
    if not (load + HDR <= entry < load + copy):
        errors.append(f"entry {entry:#x} is outside copied payload {load + HDR:#x}..{load + copy:#x}")
        return errors
    first_word = word(img, HDR)
    if first_word == TH_ICACHE_IALL and entry != load + HDR:
        errors.append(
            f"entry {entry:#x} skips the _entry trampoline at {load + HDR:#x} (th.icache.iall); "
            f"wrapping with _start instead of _entry traps before early_start"
        )
    return errors


def wrap(payload, entry, load, boot_ver, pad, copy_end=None):
    """Put an ABIN header in front of a raw binary linked to run from load + 0x40, and make the bootloader copy it into
    SRAM (copy source 0, copy length = header + payload). With `copy_end` (an address in the load view), only the part
    before it is copied (rounded up to 16 bytes); the rest stays in flash and runs from the XIP window."""
    payload = bytes(payload) + b"\0" * (-len(payload) % 16)
    copy = HDR + len(payload)
    if copy_end is not None:
        if not load + HDR <= copy_end <= load + copy:
            raise ValueError(f"copy end {copy_end:#x} is outside the image {load + HDR:#x}..{load + copy:#x}")
        copy = min(copy, (copy_end - load + 15) // 16 * 16)
    if not load <= entry < load + copy:
        raise ValueError(f"entry {entry:#x} is outside the copied image {load:#x}..{load + copy:#x}")
    if load + copy > SRAM_END:
        raise ValueError(f"image ends at {load + copy:#x}, past the end of SRAM {SRAM_END:#x}")
    hdr = bytearray(HDR)
    hdr[:4] = ABIN_MAGIC
    struct.pack_into("<IIIIIIIII", hdr, 0x04, 1, 0, len(payload), 0, entry, 0, copy, load, boot_ver)
    img = seal(hdr + payload)
    if pad:
        img += b"\xff" * (-len(img) % pad)
    assert not check_abin(img)
    entry_errors = check_entry(img)
    if entry_errors:
        raise ValueError("invalid entry point: " + "; ".join(entry_errors))
    return img


def benv_banks(flash):
    benv = flash[0x1000:0x2000]
    if benv[:4] != BENV_MAGIC or zlib.crc32(benv[:0xFFC]) != word(benv, 0xFFC):
        return None
    return word(benv, 0x08), word(benv, 0x0C)


def select(flash):
    """Mirror the bootloader's bank choice. Returns (bank name or None, report lines)."""
    lines = []
    banks = benv_banks(flash)
    if banks is None:
        return None, ["BENV invalid: the bootloader hangs"]
    valid = {}
    for name, off in zip("AB", banks):
        errors = check_abin(flash[off:])
        ver = word(flash, off + 0x24) if not errors else None
        lines.append(f"bank {name} @ {off:#x}: " + ("valid, bin_boot_ver %d" % ver if not errors else "INVALID (" + ", ".join(errors) + ")"))
        if not errors:
            valid[name] = ver
    if not valid:
        return None, lines + ["no valid bank: the bootloader hangs"]
    choice = "B" if "B" in valid and ("A" not in valid or valid["A"] < valid["B"]) else "A"
    return choice, lines + [f"boots bank {choice}"]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="mode", required=True)
    i = sub.add_parser("info", help="show the header and the bootloader's verdict")
    i.add_argument("image")
    s = sub.add_parser("select", help="which bank the bootloader would boot from a 1 MiB flash image")
    s.add_argument("flash")
    s.add_argument("--bank-a", help="put this ABIN image into bank A first (in memory only)")
    s.add_argument("--bank-b", help="put this ABIN image into bank B first (in memory only)")
    b = sub.add_parser("build", help="patch an ABIN image and recompute its CRCs")
    b.add_argument("input")
    b.add_argument("output")
    b.add_argument("--boot-ver", type=lambda v: int(v, 0), help="set bin_boot_ver (hdr[0x24])")
    b.add_argument("--replace", action="append", default=[], metavar="OLD=NEW",
                   help="replace a whole C string in the payload with one of the same length (exactly one match)")
    b.add_argument("--pad", type=lambda v: int(v, 0), default=0, help="pad with 0xFF to a multiple of this size")
    w = sub.add_parser("wrap", help="build an ABIN image around a raw binary that runs from SRAM (and optionally XIP)")
    w.add_argument("input", help="raw binary, linked for load address + 0x40")
    w.add_argument("output")
    w.add_argument("--entry", type=lambda v: int(v, 0), required=True, help="entry point (hdr[0x14])")
    w.add_argument("--load", type=lambda v: int(v, 0), default=0x10002000, help="load address (hdr[0x20])")
    w.add_argument("--boot-ver", type=lambda v: int(v, 0), default=2, help="bin_boot_ver (hdr[0x24])")
    w.add_argument("--pad", type=lambda v: int(v, 0), default=0x1000, help="pad with 0xFF to a multiple of this size")
    w.add_argument("--copy-end", type=lambda v: int(v, 0),
                   help="end of the SRAM part in the load view; the rest of the image runs from XIP (default: copy all)")
    args = ap.parse_args()

    try:
        if args.mode == "info":
            img = open(args.image, "rb").read()
            for off, name in FIELDS:
                print(f"  {off:#04x}  {name:34} {word(img, off):#010x}")
            errors = check_abin(img)
            print("bootloader check: " + ("OK" if not errors else "FAILS: " + ", ".join(errors)))
        elif args.mode == "select":
            flash = bytearray(open(args.flash, "rb").read())
            banks = benv_banks(flash)
            for path, idx in ((args.bank_a, 0), (args.bank_b, 1)):
                if path:
                    if banks is None:
                        sys.exit("BENV invalid; cannot place an image")
                    img = open(path, "rb").read()
                    end = banks[1] if idx == 0 else 0xEE000
                    if banks[idx] + len(img) > end:
                        sys.exit(f"{path} does not fit in bank {'AB'[idx]}")
                    flash[banks[idx]:banks[idx] + len(img)] = img
            choice, lines = select(flash)
            print("\n".join(lines))
            sys.exit(0 if choice else 1)
        elif args.mode == "build":
            reps = []
            for r in args.replace:
                old, _, new = r.partition("=")
                reps.append((old.encode(), new.encode()))
            img, changes = build(open(args.input, "rb").read(), args.boot_ver, reps, args.pad)
            with open(args.output, "wb") as f:
                f.write(img)
            for off, old, new in changes:
                print(f"replaced {old!r} -> {new!r} at image offset {off:#x}")
            print(f"wrote {args.output}: {len(img):#x} bytes, bin_boot_ver {word(img, 0x24)}, "
                  f"payload CRC {word(img, 0x10):#010x}, header CRC {word(img, 0x3C):#010x}")
        elif args.mode == "wrap":
            img = wrap(open(args.input, "rb").read(), args.entry, args.load, args.boot_ver, args.pad, args.copy_end)
            with open(args.output, "wb") as f:
                f.write(img)
            print(f"wrote {args.output}: {len(img):#x} bytes, entry {args.entry:#x}, copy {word(img, 0x1C):#x} bytes "
                  f"to {args.load:#x}, bin_boot_ver {args.boot_ver}")
    except ValueError as e:
        sys.exit(str(e))


if __name__ == "__main__":
    main()
