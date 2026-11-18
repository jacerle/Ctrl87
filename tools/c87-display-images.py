#!/usr/bin/env python3
"""Extract the 16 x 12 display's pictures and animations from vendor fw 1.13 and render them as PNG / APNG.

Reads only local files and writes only into the output directory. Where the data sits and how fw 1.13 draws it:
docs/display-fw113.md. Nothing is written to the keyboard.

  tools/c87-display-images.py list  work/fw/c87_keyboard_0113.bin
  tools/c87-display-images.py render work/fw/c87_keyboard_0113.bin work/display
  tools/c87-display-images.py render work/xloader/flash-1.bin work/display-flash1   # + the user's image and GIF

SOURCE is either the vendor update file (fw 1.13's `ABIN` image at offset 0) or a 1 MiB flash dump (fw 1.13 found in
bank B at 0x78000 or bank A at 0x2000; the user's custom image and GIF frames are read from the dump's settings area).
The output is for looking at, not for committing: it is the vendor's artwork (keep it under work/).
"""
import argparse
import os
import struct
import sys
import zlib

# fw 1.13's ABIN header, first 20 bytes: magic, header version, a word 0x6A9925C3, payload length 0x51964, payload
# CRC-32 0x31E4E3F1 (the bootloader checks it over the payload from 0x40). The update file and bank B differ only in
# bin_boot_ver (0x24) and the header CRC (0x3C).
FW113_HEADER = b"ABIN\x01\x00\x00\x00\xc3\x25\x99\x6a\x64\x19\x05\x00\xf1\xe3\xe4\x31"
LINK_BASE = 0x13002000  # fw 1.13's flash-resident part is linked here, header included
FLASH_SIZE = 0x100000
BANKS = (0x78000, 0x2000)

ROWS, COLS = 12, 16
MONO_LEN = 24  # 12 rows x 2 bytes; byte 0 bit c = column c, byte 1 bit c = column 8 + c (a u16 LE per row)
BGR_LEN = ROWS * COLS * 3  # 576: pixels row by row, 3 bytes each in the order B, G, R
RGB565_LEN = ROWS * COLS * 2  # 384 = 0x180: pixels row by row, u16 LE, RRRRRGGG GGGBBBBB

# Addresses in fw 1.13's own view (LINK_BASE + image offset).
PIXEL_MAP = 0x130482A0  # 12 x 16 u16: LED number of pixel (r, c) on the chain = 89 + 16 r + c
WHEEL = 0x13048420  # 256 x RGB hue wheel
BREATH = 0x13048964  # 128 bytes breathing curve
COLOURS = 0x13048FBC  # 8 x RGB: the colour-key table (red, orange, yellow, green, cyan, blue, purple, white)
KEY_LABELS = 0x13050BA8  # mono image n = label of key index n (row x 16 + column); 0..95 are pictures
# The key handler 0x3000800A draws image n for key index n < 0x70, but matrix row 6 (n >= 96) has no keys and the bytes
# from slot 96 on are not pictures.
KEY_LABEL_SLOTS = 96
STATUS = {  # mono pictures drawn by the renderer 0x1301E250 through 0x1301CE68 (one colour, no brightness scaling)
    0x130488EC: ("conn-usb", (0x14, 0x14, 0x14)),
    0x13048904: ("conn-24g", (0x00, 0x28, 0x00)),
    0x1304891C: ("battery-low", (0x28, 0x00, 0x00)),
    0x13048934: ("battery-mid", (0x28, 0x28, 0x00)),
    0x1304894C: ("battery-high", (0x00, 0x28, 0x00)),
    0x13048DAC: ("power-on", (0x28, 0x28, 0x28)),
    0x13048DC4: ("popup-1", (0x14, 0x1E, 0x28)),
    0x13048DDC: ("popup-2", (0x14, 0x1E, 0x28)),
    0x13048DF4: ("conn-bt1", (0x00, 0x00, 0x28)),
    0x13048E0C: ("conn-bt2", (0x00, 0x00, 0x28)),
    0x13048E24: ("conn-bt3", (0x00, 0x00, 0x28)),
}
EYES_SEQ = 0x130452C4  # 13 bytes: image numbers of display mode 1, in play order
EYES_SEQ_LEN = 13
EYES = 0x13048E3C  # mono images of display mode 1
DINO_PTRS, DINO_FRAMES = 0x13048EE4, 24  # display mode 2: pointers to BGR frames
RAIN_PTRS, RAIN_FRAMES = 0x13048F44, 30  # display mode 3: pointers to BGR frames
# Factory defaults in fw 1.13's .data (RAM 0x2000xxxx = image offset + 0x20002000, so fw view 0x1300xxxx): written to
# flash by fw 1.13 when the sector is blank (0x13024D1E calls in 0x130251AA and the record-12 save).
CUSTOM_DEFAULT = 0x1300D05C  # RAM 0x2000D05C -> record 12 (0xFC000): a red heart
GIF_DEFAULT = 0x1300D1DC  # RAM 0x2000D1DC -> 0xFD000, one frame: all pixels 0xE318 (pink)

# The user's own pictures in a flash dump (written by the vendor's web driver).
SETTINGS_SECTOR = 0xF0000  # 64-byte records (RAM 0x2000C1C4), append log: the last written one counts
SETTINGS_LEN = 0x40
GIF_COUNT_OFF = 59  # 0x2000C1FF: number of GIF frames, at most 32
CUSTOM_SECTOR = 0xFC000  # record type 12 (RAM 0x20010420): one RGB565 picture per record, append log
GIF_FRAMES = 0xFD000  # display mode 5: frame n at 0xFD000 + n * 0x180, RGB565
GIF_MAX = 32

# Timing at the default display speed value 2 (display tick = max(speed, 1) ms; docs/display-fw113.md).
TICK_MS = 2


class Fw:
    def __init__(self, path):
        data = open(path, "rb").read()
        self.flash = None
        if len(data) == FLASH_SIZE:
            self.flash = data
            for bank in BANKS:
                if data[bank:bank + len(FW113_HEADER)] == FW113_HEADER:
                    self.base = bank
                    break
            else:
                sys.exit(f"{path}: no fw 1.13 in bank B (0x78000) or bank A (0x2000)")
        elif data[:len(FW113_HEADER)] == FW113_HEADER:
            self.base = 0
        else:
            sys.exit(f"{path}: neither fw 1.13's update file nor a 1 MiB flash dump")
        payload_len = struct.unpack_from("<I", FW113_HEADER, 12)[0]
        crc = zlib.crc32(data[self.base + 0x40:self.base + 0x40 + payload_len])
        if crc != struct.unpack_from("<I", FW113_HEADER, 16)[0]:
            sys.exit(f"{path}: fw 1.13's payload CRC does not match (0x{crc:08X})")
        self.data = data

    def read(self, addr, n):
        off = self.base + addr - LINK_BASE
        return self.data[off:off + n]

    def u32s(self, addr, n):
        return struct.unpack(f"<{n}I", self.read(addr, 4 * n))


def mono(raw, colour=(255, 255, 255)):
    """24-byte mono image -> 12 rows of 16 RGB pixels."""
    rows = []
    for r in range(ROWS):
        bits = raw[2 * r] | raw[2 * r + 1] << 8
        rows.append([colour if bits >> c & 1 else (0, 0, 0) for c in range(COLS)])
    return rows


def full(colour):
    """A dim LED value (fw 1.13 draws the status pictures at 0x14..0x28) scaled up to full brightness for the screen."""
    top = max(colour)
    return tuple(v * 255 // top for v in colour) if top else colour


def bgr(raw):
    return [[(raw[3 * (16 * r + c) + 2], raw[3 * (16 * r + c) + 1], raw[3 * (16 * r + c)]) for c in range(COLS)]
            for r in range(ROWS)]


def rgb565(raw):
    """As fw 1.13 expands it: R = hi & 0xF8, G = (v >> 5) << 2, B = v << 3 (each truncated to 8 bits)."""
    rows = []
    for r in range(ROWS):
        row = []
        for c in range(COLS):
            v = struct.unpack_from("<H", raw, 2 * (16 * r + c))[0]
            row.append((v >> 8 & 0xF8, (v >> 5) << 2 & 0xFF, v << 3 & 0xFF))
        rows.append(row)
    return rows


def lit(img):
    return sum(1 for row in img for p in row if p != (0, 0, 0))


# --- PNG / APNG writer (stdlib only) ---------------------------------------------------------------------------------

def _chunk(kind, body):
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))


def _scanlines(pixels):
    return zlib.compress(b"".join(b"\0" + bytes(v for p in row for v in p) for row in pixels), 9)


def raster(img, scale, gap):
    """One LED per pixel: a `scale` square with a `gap` of dark border, so the matrix reads as LEDs."""
    w, h = len(img[0]) * scale, len(img) * scale
    bg, off = (24, 24, 24), (40, 40, 40)
    out = [[bg] * w for _ in range(h)]
    for r, row in enumerate(img):
        for c, p in enumerate(row):
            # An unlit LED shows as grey, so a dark frame still shows the matrix.
            q = p if p != (0, 0, 0) else off
            for y in range(r * scale + gap, (r + 1) * scale - gap):
                out[y][c * scale + gap:(c + 1) * scale - gap] = [q] * (scale - 2 * gap)
    return out


def write_png(path, frames, delays_ms=None):
    """Write one frame as PNG, or several as APNG (`delays_ms` per frame)."""
    h, w = len(frames[0]), len(frames[0][0])
    out = [b"\x89PNG\r\n\x1a\n", _chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))]
    if len(frames) == 1:
        out.append(_chunk(b"IDAT", _scanlines(frames[0])))
    else:
        out.append(_chunk(b"acTL", struct.pack(">II", len(frames), 0)))
        seq = 0
        for i, f in enumerate(frames):
            out.append(_chunk(b"fcTL", struct.pack(">IIIIIHHBB", seq, w, h, 0, 0, delays_ms[i], 1000, 0, 0)))
            seq += 1
            data = _scanlines(f)
            if i == 0:
                out.append(_chunk(b"IDAT", data))
            else:
                out.append(_chunk(b"fdAT", struct.pack(">I", seq) + data))
                seq += 1
    out.append(_chunk(b"IEND", b""))
    with open(path, "wb") as f:
        f.write(b"".join(out))


def sheet(images, per_row, scale, gap, pad=6):
    """Contact sheet: images (12 x 16 each) in a grid."""
    cell_w, cell_h = COLS * scale + pad, ROWS * scale + pad
    n_rows = (len(images) + per_row - 1) // per_row
    out = [[(0, 0, 0)] * (per_row * cell_w) for _ in range(n_rows * cell_h)]
    for i, img in enumerate(images):
        tile = raster(img, scale, gap)
        y0, x0 = (i // per_row) * cell_h, (i % per_row) * cell_w
        for y, row in enumerate(tile):
            out[y0 + y][x0:x0 + len(row)] = row
    return out


# --- What fw 1.13 shows ----------------------------------------------------------------------------------------------

def inventory(fw):
    """(name, kind, addresses, images) for every picture group."""
    groups = []
    labels = [fw.read(KEY_LABELS + MONO_LEN * n, MONO_LEN) for n in range(KEY_LABEL_SLOTS)]
    groups.append(("key-labels", "mono", f"0x{KEY_LABELS:08X} + 24 n, n = key index (row x 16 + column)",
                   [mono(raw) for raw in labels]))
    groups.append(("status", "mono", ", ".join(f"0x{a:08X}" for a in STATUS),
                   [mono(fw.read(a, MONO_LEN), full(col)) for a, (_, col) in STATUS.items()]))
    seq = fw.read(EYES_SEQ, EYES_SEQ_LEN)
    eyes = [fw.read(EYES + MONO_LEN * n, MONO_LEN) for n in range(max(seq) + 1)]
    groups.append(("mode1-eyes", "mono", f"0x{EYES:08X} + 24 n, order 0x{EYES_SEQ:08X} = {list(seq)}",
                   [mono(raw) for raw in eyes]))
    for name, ptrs, count in (("mode2-dino", DINO_PTRS, DINO_FRAMES), ("mode3-rain", RAIN_PTRS, RAIN_FRAMES)):
        addrs = fw.u32s(ptrs, count)
        groups.append((name, "bgr", f"pointers 0x{ptrs:08X}: 0x{addrs[0]:08X} ... 0x{addrs[-1]:08X}",
                       [bgr(fw.read(a, BGR_LEN)) for a in addrs]))
    groups.append(("mode4-default", "rgb565", f"0x{CUSTOM_DEFAULT:08X} (.data, RAM 0x2000D05C)",
                   [rgb565(fw.read(CUSTOM_DEFAULT, RGB565_LEN))]))
    groups.append(("mode5-default", "rgb565", f"0x{GIF_DEFAULT:08X} (.data, RAM 0x2000D1DC)",
                   [rgb565(fw.read(GIF_DEFAULT, RGB565_LEN))]))
    if fw.flash:
        custom = last_record(fw.flash, CUSTOM_SECTOR, RGB565_LEN)
        if custom is not None:
            groups.append(("mode4-custom", "rgb565", f"flash 0x{CUSTOM_SECTOR + custom:05X}",
                           [rgb565(fw.flash[CUSTOM_SECTOR + custom:CUSTOM_SECTOR + custom + RGB565_LEN])]))
        count = gif_count(fw.flash)
        if count:
            groups.append(("mode5-gif", "rgb565", f"flash 0x{GIF_FRAMES:05X} + 0x180 n, {count} frames",
                           [rgb565(fw.flash[GIF_FRAMES + RGB565_LEN * n:GIF_FRAMES + RGB565_LEN * (n + 1)])
                            for n in range(count)]))
    return groups


def last_record(flash, sector, size):
    """Offset of the last written record of an append-log sector (records never straddle the 4 KiB end)."""
    last = None
    for off in range(0, 0x1000 - size + 1, size):
        if flash[sector + off:sector + off + size] != b"\xff" * size:
            last = off
    return last


def gif_count(flash):
    off = last_record(flash, SETTINGS_SECTOR, SETTINGS_LEN)
    if off is None:
        return 0
    n = flash[SETTINGS_SECTOR + off + GIF_COUNT_OFF]
    return 0 if n == 0xFF else min(n, GIF_MAX)


def eyes_animation(fw):
    """Display mode 1 with the default settings (mix 1 = hue wheel): one frame per step of 6 display ticks; the image
    changes every 10 steps along the 13-entry order; each row's hue is phase + 8 row, the phase going down 1 a step."""
    seq = fw.read(EYES_SEQ, EYES_SEQ_LEN)
    wheel = [tuple(fw.read(WHEEL + 3 * i, 3)) for i in range(256)]
    frames, phase = [], 0
    for k in range(EYES_SEQ_LEN):
        raw = fw.read(EYES + MONO_LEN * seq[k], MONO_LEN)
        for _ in range(10):
            phase = (phase - 1) & 0xFF
            img = mono(raw)
            frames.append([[wheel[(phase + 8 * r) & 0xFF] if p != (0, 0, 0) else p for p in row]
                           for r, row in enumerate(img)])
    return frames, [6 * TICK_MS] * len(frames)


def check_pixel_map(fw):
    want = [89 + 16 * r + c for r in range(ROWS) for c in range(COLS)]
    got = list(struct.unpack(f"<{ROWS * COLS}H", fw.read(PIXEL_MAP, 2 * ROWS * COLS)))
    return got == want


def cmd_list(fw, _args):
    print(f"fw 1.13 at file offset 0x{fw.base:X}; pixel map 0x{PIXEL_MAP:08X} = 89 + 16 r + c: {check_pixel_map(fw)}")
    for name, kind, where, images in inventory(fw):
        used = [i for i, img in enumerate(images) if lit(img)]
        print(f"{name:13} {kind:6} {len(images):3} images, {len(used):3} with pixels  {where}")
        if name == "key-labels":
            print(f"{'':13} blank slots: {[i for i in range(len(images)) if i not in used]}")
        if name == "status":
            for (addr, (label, col)), img in zip(STATUS.items(), images):
                print(f"{'':13} 0x{addr:08X} {label:13} colour {col}, {lit(img)} pixels")
    colours = fw.read(COLOURS, 24)
    print("colour table 0x13048FBC:", " ".join(colours[i:i + 3].hex() for i in range(0, 24, 3)))


def cmd_render(fw, args):
    out = args.out
    os.makedirs(out, exist_ok=True)
    s, g = args.scale, max(1, args.scale // 8)
    groups = inventory(fw)
    for name, kind, where, images in groups:
        write_png(os.path.join(out, f"{name}.png"), [sheet(images, 16 if len(images) > 16 else len(images), s, g)])
        d = os.path.join(out, name)
        os.makedirs(d, exist_ok=True)
        for i, img in enumerate(images):
            write_png(os.path.join(d, f"{i:03d}.png"), [raster(img, s, g)])
    by_name = {name: images for name, _, _, images in groups}
    eyes, delays = eyes_animation(fw)
    write_png(os.path.join(out, "mode1-eyes-anim.png"), [raster(f, s, g) for f in eyes], delays)
    # Mode 2: a frame every 30 display ticks. Mode 3: 140 ms per frame while no key is pressed (each press makes it
    # 2 ms faster down to about 21 ms). Mode 5: every 30 display ticks.
    for name, delay in (("mode2-dino", 30 * TICK_MS), ("mode3-rain", 140), ("mode5-gif", 30 * TICK_MS)):
        if name in by_name and len(by_name[name]) > 1:
            frames = by_name[name]
            write_png(os.path.join(out, f"{name}-anim.png"), [raster(f, s, g) for f in frames], [delay] * len(frames))
    print(f"wrote {out}/ ({', '.join(name for name, *_ in groups)}; *-anim.png are APNG animations)")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("list", help="where each picture group sits, how many images, how many are blank")
    p.add_argument("source")
    p = sub.add_parser("render", help="PNG per image, a contact sheet per group, APNG per animation")
    p.add_argument("source")
    p.add_argument("out")
    p.add_argument("--scale", type=int, default=24, help="pixels per LED (default 24)")
    args = ap.parse_args()
    fw = Fw(args.source)
    {"list": cmd_list, "render": cmd_render}[args.cmd](fw, args)


if __name__ == "__main__":
    main()
