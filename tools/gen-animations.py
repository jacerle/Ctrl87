#!/usr/bin/env python3
"""Generate procedural 16 x 12 APNG animations for the CTRL87 dot-matrix display.

Stdlib-only (no external packages). Writes native 16 x 12 lossless 24-bit RGB
APNG files (`.png` extension) ready to import and preview in `ctrl87-companion`
(with optional `REACTIVE_SPEED` typing reactivity).

Examples:
  tools/gen-animations.py                          # all animations -> work/animations/
  tools/gen-animations.py --only campfire plasma   # selected animations only
  tools/gen-animations.py --list                   # list available generators
"""

from __future__ import annotations

import argparse
import math
import os
import struct
import sys
import zlib
from typing import Callable

ROWS = 12
COLS = 16

RGB = tuple[int, int, int]
Frame = list[list[RGB]]


# --- Color helpers -------------------------------------------------------------------------------


def clamp8(v: float) -> int:
    if v <= 0.0:
        return 0
    if v >= 255.0:
        return 255
    return int(round(v))


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def lerp_rgb(c0: RGB, c1: RGB, t: float) -> RGB:
    t = max(0.0, min(1.0, t))
    return (
        clamp8(lerp(c0[0], c1[0], t)),
        clamp8(lerp(c0[1], c1[1], t)),
        clamp8(lerp(c0[2], c1[2], t)),
    )


def add_rgb(a: RGB, b: RGB) -> RGB:
    return (min(255, a[0] + b[0]), min(255, a[1] + b[1]), min(255, a[2] + b[2]))


def scale_rgb(c: RGB, s: float) -> RGB:
    return (clamp8(c[0] * s), clamp8(c[1] * s), clamp8(c[2] * s))


def ramp(stops: list[tuple[float, RGB]], t: float) -> RGB:
    """Piecewise-linear RGB gradient over sorted `(pos, rgb)` stops."""
    if t <= stops[0][0]:
        return stops[0][1]
    for (p0, c0), (p1, c1) in zip(stops, stops[1:]):
        if t <= p1:
            span = p1 - p0
            return lerp_rgb(c0, c1, 0.0 if span <= 0.0 else (t - p0) / span)
    return stops[-1][1]


def blank_frame(bg: RGB = (0, 0, 0)) -> Frame:
    return [[bg for _ in range(COLS)] for _ in range(ROWS)]


# --- Pure-stdlib APNG writer ---------------------------------------------------------------------


def _chunk(kind: bytes, body: bytes) -> bytes:
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))


def _scanlines(frame: Frame) -> bytes:
    return zlib.compress(
        b"".join(b"\x00" + bytes(v for px in row for v in px) for row in frame),
        9,
    )


def write_apng(path: str, frames: list[Frame], delay_ms: int) -> None:
    """Write a looping 24-bit RGB APNG with uniform per-frame delay."""
    if not frames:
        raise ValueError("frames must be non-empty")
    h, w = len(frames[0]), len(frames[0][0])
    out = [
        b"\x89PNG\r\n\x1a\n",
        _chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)),
    ]
    if len(frames) == 1:
        out.append(_chunk(b"IDAT", _scanlines(frames[0])))
    else:
        # acTL: num_frames, num_plays (0 = infinite loop)
        out.append(_chunk(b"acTL", struct.pack(">II", len(frames), 0)))
        seq = 0
        for i, frame in enumerate(frames):
            # fcTL: dispose_op=0 (NONE), blend_op=0 (SOURCE)
            out.append(
                _chunk(
                    b"fcTL",
                    struct.pack(">IIIIIHHBB", seq, w, h, 0, 0, delay_ms, 1000, 0, 0),
                )
            )
            seq += 1
            data = _scanlines(frame)
            if i == 0:
                out.append(_chunk(b"IDAT", data))
            else:
                out.append(_chunk(b"fdAT", struct.pack(">I", seq) + data))
                seq += 1
    out.append(_chunk(b"IEND", b""))
    with open(path, "wb") as f:
        f.write(b"".join(out))


# --- Animation generators (all seamless loops) ---------------------------------------------------


def gen_campfire() -> tuple[list[Frame], int]:
    """Crackling campfire: glowing logs, layered rising flames, and drifting sparks."""
    n_frames = 48
    delay_ms = 80
    tau = math.tau

    flame_stops = [
        (0.00, (0, 0, 0)),
        (0.18, (65, 8, 0)),
        (0.38, (185, 32, 0)),
        (0.60, (255, 95, 0)),
        (0.80, (255, 190, 20)),
        (0.95, (255, 245, 160)),
        (1.00, (255, 255, 220)),
    ]

    # Periodic sparks: (base_x, phase_offset, speed_cycles, sway_amp)
    sparks = [
        (5.5, 0.05, 1, 1.2),
        (7.5, 0.38, 1, 1.0),
        (9.5, 0.72, 1, 1.3),
        (6.5, 0.55, 2, 0.8),
        (8.8, 0.18, 2, 0.9),
    ]

    frames: list[Frame] = []
    for f in range(n_frames):
        t = f / n_frames
        ph = t * tau
        frame = blank_frame()

        # Flame body (rows 0..10)
        for r in range(ROWS - 1):
            # y_up: 0 at log bed (row 10), 1 at top (row 0)
            y_up = (ROWS - 2 - r) / (ROWS - 2)
            for c in range(COLS):
                dx = (c - 7.5) / 5.2
                # Slight flickering lean left/right
                lean = 0.18 * math.sin(ph + y_up * 2.4) + 0.10 * math.sin(2.0 * ph - y_up * 3.8)
                x = dx - lean * y_up

                # Cone tapers narrower as it rises
                width = max(0.18, 1.05 - 0.80 * (y_up**0.95))
                radial = max(0.0, 1.0 - (x / width) ** 2)

                # Upward-scrolling periodic flame tongues
                wave1 = math.sin(y_up * 5.2 - ph * 2.0 + c * 0.65)
                wave2 = math.sin(y_up * 8.5 - ph * 3.0 - c * 1.15)
                wave3 = math.cos(y_up * 3.5 - ph * 1.0 + c * 0.40)
                turb = 0.5 + 0.28 * wave1 + 0.15 * wave2 + 0.07 * wave3

                # Vertical falloff
                heat = radial * (1.18 - 0.92 * (y_up**1.15)) * (0.62 + 0.58 * turb)
                # Core boost near base center
                if y_up < 0.35 and abs(dx) < 0.55:
                    heat += (0.35 - y_up) * 0.75 * (1.0 - abs(dx) / 0.55)

                if heat > 0.12:
                    frame[r][c] = ramp(flame_stops, min(1.0, heat))

        # Rising embers / sparks
        for bx, poff, cycles, amp in sparks:
            u = (t * cycles + poff) % 1.0
            # Visible only during middle of its cycle so sparks appear sporadically
            if u < 0.72:
                prog = u / 0.72
                ry = (ROWS - 3.5) - prog * (ROWS - 2.5)
                rx = bx + amp * math.sin(prog * tau * 1.5 + poff * tau)
                ir, ic = int(round(ry)), int(round(rx))
                if 0 <= ir < ROWS - 2 and 0 <= ic < COLS:
                    fade = math.sin(prog * math.pi)
                    spark_col = scale_rgb(lerp_rgb((255, 220, 70), (220, 45, 0), prog), fade)
                    frame[ir][ic] = add_rgb(frame[ir][ic], spark_col)

        # Logs and glowing ember bed on bottom row (row 11) + log ends on row 10
        for c in range(2, 14):
            pulse = 0.70 + 0.30 * math.sin(ph * 2.0 + c * 0.9)
            if c in (2, 13):
                # Charred wood log ends
                frame[11][c] = (55, 24, 8)
            elif c in (3, 12):
                frame[11][c] = (95, 36, 10)
            else:
                # Hot coal bed under the flame
                ember = lerp_rgb((150, 20, 0), (255, 115, 10), pulse * (1.0 - abs(c - 7.5) / 6.5))
                frame[11][c] = ember
                if c in (5, 7, 8, 10):
                    frame[10][c] = add_rgb(frame[10][c], scale_rgb((140, 35, 0), pulse))

        frames.append(frame)

    return frames, delay_ms


def gen_plasma() -> tuple[list[Frame], int]:
    """Classic demoscene multi-sine plasma with vivid jewel-tone LED palette."""
    n_frames = 60
    delay_ms = 60
    tau = math.tau

    palette = [
        (0.00, (18, 6, 75)),
        (0.18, (85, 0, 175)),
        (0.38, (235, 18, 135)),
        (0.56, (255, 135, 18)),
        (0.74, (25, 235, 205)),
        (0.90, (25, 85, 245)),
        (1.00, (18, 6, 75)),
    ]

    frames: list[Frame] = []
    for f in range(n_frames):
        ph = (f / n_frames) * tau
        frame = blank_frame()
        cx1 = 7.5 + 4.5 * math.sin(ph)
        cy1 = 5.5 + 3.5 * math.cos(ph)
        cx2 = 7.5 + 5.0 * math.cos(ph)
        cy2 = 5.5 + 3.0 * math.sin(2.0 * ph)

        for r in range(ROWS):
            for c in range(COLS):
                v1 = math.sin(c * 0.42 + ph)
                v2 = math.sin(r * 0.52 - ph)
                v3 = math.sin((c * 0.30 + r * 0.35) + ph)
                d1 = math.hypot(c - cx1, r - cy1)
                d2 = math.hypot(c - cx2, r - cy2)
                v4 = math.sin(d1 * 0.55 - ph * 2.0)
                v5 = math.cos(d2 * 0.48 + ph)

                val = (v1 + v2 + v3 + v4 + v5) / 5.0  # [-1, 1]
                u = (0.5 + 0.5 * val + f / n_frames) % 1.0
                frame[r][c] = ramp(palette, u)

        frames.append(frame)

    return frames, delay_ms


def gen_lava_lamp() -> tuple[list[Frame], int]:
    """Glowing metaball wax blobs rising and sinking in a dark indigo lava lamp."""
    n_frames = 72
    delay_ms = 70
    tau = math.tau

    # Each blob: (x_center, x_amp, x_freq, x_phase, y_center, y_amp, y_freq, y_phase, radius)
    blobs = [
        (4.0, 2.2, 1, 0.0, 6.0, 4.6, 1, 0.0, 2.35),
        (11.5, 2.4, 1, 2.1, 5.8, 4.5, 1, 3.1, 2.45),
        (7.8, 3.0, 1, 4.2, 5.5, 4.8, 1, 1.5, 2.60),
        (5.5, 2.6, 2, 1.0, 6.2, 4.2, 1, 4.5, 2.00),
        (10.0, 2.0, 1, 5.1, 6.4, 4.0, 2, 0.7, 1.95),
        (7.5, 4.5, 1, 2.7, 10.6, 0.7, 2, 0.0, 2.20),  # warm base pool
    ]

    frames: list[Frame] = []
    for f in range(n_frames):
        ph = (f / n_frames) * tau
        frame = blank_frame()

        positions = [
            (
                xc + xa * math.sin(xf * ph + xp),
                yc + ya * math.cos(yf * ph + yp),
                rad,
            )
            for (xc, xa, xf, xp, yc, ya, yf, yp, rad) in blobs
        ]

        for r in range(ROWS):
            # Vertical heat gradient: bottom is warmer (amber/orange), top is cooler (magenta/violet)
            heat_y = r / (ROWS - 1)
            for c in range(COLS):
                field = 0.0
                for bx, by, rad in positions:
                    d2 = (c - bx) ** 2 + (r - by) ** 2
                    field += (rad * rad) / (d2 + 0.65)

                if field < 0.72:
                    # Very dim deep-indigo liquid glow near bottom lamp
                    bg_glow = max(0.0, (heat_y - 0.35) / 0.65)
                    frame[r][c] = (
                        clamp8(10 + 18 * bg_glow),
                        clamp8(3 + 4 * bg_glow),
                        clamp8(24 + 14 * (1.0 - heat_y)),
                    )
                else:
                    # Inside or on edge of glowing wax blob
                    edge = min(1.0, (field - 0.72) / 1.15)
                    rim_col = lerp_rgb((165, 12, 130), (235, 35, 45), heat_y)
                    core_col = lerp_rgb((255, 65, 185), (255, 200, 35), heat_y)
                    frame[r][c] = lerp_rgb(rim_col, core_col, edge**0.85)

        frames.append(frame)

    return frames, delay_ms


def gen_snow() -> tuple[list[Frame], int]:
    """Gentle drifting snowfall with two parallax depths and a soft bottom snowdrift."""
    n_frames = 64
    delay_ms = 95
    tau = math.tau

    # (base_x, start_y_frac, y_loops, sway_amp, sway_phase, layer: 1=fg bright, 0=bg dim)
    flakes = [
        (1.0, 0.05, 1, 1.1, 0.2, 1),
        (3.5, 0.42, 1, 0.9, 1.4, 0),
        (5.0, 0.18, 2, 1.2, 2.6, 1),
        (7.5, 0.65, 1, 1.0, 0.8, 1),
        (9.5, 0.30, 1, 0.8, 3.8, 0),
        (11.5, 0.78, 2, 1.1, 4.9, 1),
        (13.5, 0.12, 1, 0.9, 5.5, 0),
        (15.0, 0.52, 1, 1.2, 2.0, 1),
        (2.0, 0.82, 1, 0.7, 4.1, 0),
        (6.2, 0.50, 1, 0.8, 1.1, 0),
        (8.8, 0.02, 2, 1.0, 3.1, 1),
        (12.8, 0.40, 1, 0.8, 0.5, 0),
        (4.2, 0.90, 1, 1.0, 5.2, 1),
        (10.5, 0.60, 1, 0.9, 2.3, 0),
        (14.2, 0.85, 2, 1.0, 1.7, 1),
    ]

    # Static undulating snowdrift contour height (in pixels from bottom)
    drift = [1, 1, 2, 2, 1, 1, 1, 2, 2, 2, 1, 1, 2, 2, 1, 1]

    frames: list[Frame] = []
    for f in range(n_frames):
        t = f / n_frames
        ph = t * tau
        frame = blank_frame()

        # Bottom snowdrift with soft icy shimmer
        for c in range(COLS):
            h = drift[c]
            shimmer = 0.85 + 0.15 * math.sin(ph + c * 0.8)
            frame[ROWS - 1][c] = scale_rgb((115, 165, 225), shimmer)
            if h >= 2:
                frame[ROWS - 2][c] = scale_rgb((165, 210, 255), shimmer)

        # Falling snowflakes with smooth vertical sub-pixel blending
        for bx, y0, loops, amp, sp, fg in flakes:
            yf = ((t * loops + y0) % 1.0) * ROWS
            xf = (bx + amp * math.sin(ph + sp)) % COLS

            base_col: RGB = (235, 248, 255) if fg else (85, 130, 185)
            r0 = int(math.floor(yf))
            frac = yf - r0
            ic = int(round(xf)) % COLS

            for dr, weight in ((0, 1.0 - frac), (1, frac)):
                rr = r0 + dr
                if 0 <= rr < ROWS - drift[ic]:
                    frame[rr][ic] = add_rgb(frame[rr][ic], scale_rgb(base_col, weight))

        frames.append(frame)

    return frames, delay_ms


def gen_aquarium() -> tuple[list[Frame], int]:
    """Deep-blue aquarium: swaying kelp, rising shimmering bubbles, and a swimming clownfish."""
    n_frames = 60
    delay_ms = 80
    tau = math.tau

    # Bubble emitters: (base_x, phase_offset, loops, wobble_amp, brightness)
    bubbles = [
        (3.0, 0.00, 2, 0.65, 1.00),
        (3.5, 0.50, 2, 0.55, 0.75),
        (8.0, 0.20, 1, 0.75, 0.90),
        (8.4, 0.70, 2, 0.60, 0.80),
        (12.0, 0.35, 2, 0.70, 1.00),
        (12.5, 0.85, 1, 0.55, 0.70),
        (6.0, 0.10, 1, 0.50, 0.65),
    ]

    # Kelp stalks: (base_col, height, phase)
    kelp = [
        (1, 6, 0.0),
        (2, 4, 1.2),
        (13, 5, 2.4),
        (14, 7, 3.6),
    ]

    frames: list[Frame] = []
    for f in range(n_frames):
        t = f / n_frames
        ph = t * tau
        frame = blank_frame()

        # Subtle water depth gradient (dim deep blue at top, near-black toward bottom)
        for r in range(ROWS - 1):
            top_glow = (1.0 - r / (ROWS - 1)) ** 1.6
            caustic = 0.75 + 0.25 * math.sin(ph + r * 0.5)
            for c in range(COLS):
                wave = 0.5 + 0.5 * math.sin(ph + c * 0.55) if r == 0 else 0.0
                frame[r][c] = (
                    0,
                    clamp8((6 + 14 * top_glow) * caustic + 14 * wave),
                    clamp8((16 + 38 * top_glow) * caustic + 24 * wave),
                )

        # Sandy floor on row 11
        for c in range(COLS):
            grain = 0.85 + 0.15 * math.sin(c * 1.9)
            frame[ROWS - 1][c] = scale_rgb((62, 48, 22), grain)

        # Swaying sea kelp
        for base_c, height, kp in kelp:
            for seg in range(height):
                rr = ROWS - 2 - seg
                sway = int(round(0.65 * (seg / max(1, height - 1)) * math.sin(ph + kp + seg * 0.6)))
                cc = max(0, min(COLS - 1, base_c + sway))
                tip = seg / max(1, height - 1)
                frame[rr][cc] = lerp_rgb((10, 95, 32), (35, 210, 85), tip)

        # Swimming orange-and-white clownfish (moves left-to-right across 22 virtual cols)
        fish_x = int(round(t * (COLS + 6))) - 3
        fish_y = int(round(4.5 + 1.4 * math.sin(ph * 2.0)))
        # Fish sprite relative to (fish_x, fish_y): tail, body stripe, head
        tail_flip = 1 if (f // 6) % 2 == 0 else 0
        fish_pixels = [
            (-2, -1 + tail_flip, (255, 95, 10)),   # tail fin
            (-1, 0, (255, 115, 10)),               # rear body
            (0, 0, (255, 245, 235)),               # white stripe
            (1, 0, (255, 130, 15)),                # head
            (0, -1, (255, 100, 10)),               # dorsal fin
        ]
        for dx, dy, col in fish_pixels:
            fx, fy = fish_x + dx, fish_y + dy
            if 0 <= fx < COLS and 0 <= fy < ROWS - 1:
                frame[fy][fx] = col

        # Rising bubbles
        for bx, poff, loops, wob, bri in bubbles:
            u = (t * loops + poff) % 1.0
            ry = (ROWS - 2.0) - u * (ROWS - 1.5)
            rx = bx + wob * math.sin(u * tau * 2.0 + poff * tau)
            ir = int(round(ry))
            ic = int(round(rx)) % COLS
            if 0 <= ir < ROWS - 1:
                bubble_col = lerp_rgb((70, 210, 255), (215, 250, 255), 0.4 + 0.6 * u)
                frame[ir][ic] = add_rgb(frame[ir][ic], scale_rgb(bubble_col, bri))

        frames.append(frame)

    return frames, delay_ms


GENERATORS: dict[str, Callable[[], tuple[list[Frame], int]]] = {
    "campfire": gen_campfire,
    "plasma": gen_plasma,
    "lava-lamp": gen_lava_lamp,
    "snow": gen_snow,
    "aquarium": gen_aquarium,
}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Generate 16 x 12 APNG animations for the CTRL87 dot-matrix display."
    )
    parser.add_argument(
        "--out-dir",
        default="work/animations",
        help="Output directory for generated APNG `.png` files (default: work/animations).",
    )
    parser.add_argument(
        "--only",
        nargs="+",
        choices=sorted(GENERATORS),
        help="Generate only the named animation(s).",
    )
    parser.add_argument(
        "--list",
        action="store_true",
        help="List available animations and exit.",
    )
    args = parser.parse_args(argv)

    if args.list:
        for name in GENERATORS:
            print(name)
        return 0

    names = args.only if args.only else list(GENERATORS)
    os.makedirs(args.out_dir, exist_ok=True)

    for name in names:
        frames, delay_ms = GENERATORS[name]()
        path = os.path.join(args.out_dir, f"{name}.png")
        write_apng(path, frames, delay_ms)
        size = os.path.getsize(path)
        dur_s = (len(frames) * delay_ms) / 1000.0
        rgb565_kb = (len(frames) * ROWS * COLS * 2) / 1024.0
        print(
            f"{path:34s}  {len(frames):3d} frames @ {delay_ms:3d} ms ({dur_s:4.2f} s)  "
            f"file={size:5d} B  Rgb565={rgb565_kb:4.1f} KiB"
        )

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
