#!/usr/bin/env python3
"""Live 16-band audio spectrum analyzer for the CTRL87 16 x 12 dot-matrix display.

Stdlib-only (no numpy/scipy). Captures system audio output via PipeWire/PulseAudio
(`parec --device=@DEFAULT_MONITOR@`), computes a 1024-point Hann-windowed FFT,
groups into 16 log-spaced bands (50 Hz - 15 kHz) with AGC and silence gating,
and streams 16 bar levels (0..=96, 8 sub-levels per LED row) to the keyboard.

Transports:
  - USB CDC-ACM (`1209:0001`, auto-detected): sends `display spec <style> <32hex>`
  - 2.4 GHz dongle (`36b0:2002` interface 1 hidraw, `--wireless`): fire-and-forget `AA C1` report
  - Terminal preview (`--preview`): live ANSI 16 x 12 bar meter without touching hardware

Examples:
  tools/c87-spectrum.py --preview                 # test audio capture & FFT in terminal
  tools/c87-spectrum.py                           # stream to keyboard over USB (VU style)
  tools/c87-spectrum.py --style synth             # synthwave cyan -> magenta -> pink
  tools/c87-spectrum.py --style theme --wireless  # follow keyboard colour/rainbow over 2.4 GHz
"""

from __future__ import annotations

import argparse
import glob
import math
import os
import select
import shutil
import signal
import struct
import subprocess
import sys
import termios
import time
import tty

SAMPLE_RATE = 48000
FFT_SIZE = 1024
BANDS = 16
MAX_LEVEL = 96  # 12 rows * 8 sub-levels

STYLES = {"vu": 0, "theme": 1, "synth": 2}


# --- Pure-Python radix-2 Cooley-Tukey FFT --------------------------------------------------------


class FastFFT:
    """Precomputed bit-reversal, Hann window, and twiddle tables for real-input radix-2 FFT."""

    def __init__(self, n: int) -> None:
        assert n & (n - 1) == 0
        self.n = n
        bits = n.bit_length() - 1
        self.bitrev = [int(f"{i:0{bits}b}"[::-1], 2) for i in range(n)]
        self.window = [0.5 * (1.0 - math.cos(math.tau * i / (n - 1))) for i in range(n)]
        # Precompute twiddle factors per butterfly stage
        self.stages: list[tuple[int, list[float], list[float]]] = []
        size = 2
        while size <= n:
            half = size // 2
            angle = -math.tau / size
            wr = [math.cos(angle * k) for k in range(half)]
            wi = [math.sin(angle * k) for k in range(half)]
            self.stages.append((size, wr, wi))
            size *= 2

    def magnitudes(self, samples: tuple[int, ...]) -> list[float]:
        """Return magnitude spectrum for bins 0..N/2 (normalized to ~[0, 1])."""
        n = self.n
        w = self.window
        br = self.bitrev
        scale = 1.0 / (32768.0 * (n / 4.0))
        re = [samples[br[i]] * w[br[i]] * scale for i in range(n)]
        im = [0.0] * n

        for size, wr, wi in self.stages:
            half = size // 2
            for start in range(0, n, size):
                for k in range(half):
                    i = start + k
                    j = i + half
                    cr, ci = wr[k], wi[k]
                    tr = cr * re[j] - ci * im[j]
                    ti = cr * im[j] + ci * re[j]
                    re[j] = re[i] - tr
                    im[j] = im[i] - ti
                    re[i] += tr
                    im[i] += ti

        return [math.hypot(re[k], im[k]) for k in range(n // 2)]


def build_band_edges(n_fft: int, rate: int, bands: int = BANDS, f_min: float = 50.0, f_max: float = 15000.0):
    """Log-spaced FFT bin ranges `(lo, hi, tilt_gain)` for each of the 16 columns."""
    bin_hz = rate / n_fft
    ratio = (f_max / f_min) ** (1.0 / bands)
    edges: list[tuple[int, int, float]] = []
    prev_hi = 1
    for b in range(bands):
        f0 = f_min * (ratio**b)
        f1 = f_min * (ratio ** (b + 1))
        lo = max(prev_hi, int(round(f0 / bin_hz)))
        hi = max(lo + 1, int(round(f1 / bin_hz)))
        hi = min(hi, n_fft // 2)
        lo = min(lo, hi - 1)
        prev_hi = hi
        # Gentle +3 dB/octave pink-noise tilt so treble balances bass visually
        fc = math.sqrt(f0 * f1)
        tilt = (fc / 120.0) ** 0.35
        edges.append((lo, hi, tilt))
    return edges


# --- Transports (USB CDC-ACM, 2.4 GHz dongle hidraw, terminal ANSI preview) ----------------------


def find_usb_port(serial_filter: str | None = None) -> str | None:
    ports: list[tuple[str, str]] = []
    for dev in sorted(glob.glob("/sys/class/tty/ttyACM*")):
        usb = os.path.realpath(os.path.join(dev, "device", ".."))
        try:
            vid = open(os.path.join(usb, "idVendor")).read().strip()
            pid = open(os.path.join(usb, "idProduct")).read().strip()
        except OSError:
            continue
        if (vid, pid) == ("1209", "0001"):
            try:
                ser = open(os.path.join(usb, "serial")).read().strip()
            except OSError:
                ser = ""
            if serial_filter is None or ser == serial_filter:
                ports.append(("/dev/" + os.path.basename(dev), ser))
    if len(ports) > 1:
        listed = ", ".join(f"{p} (serial {s!r})" for p, s in ports)
        raise SystemExit(f"several 1209:0001 ttyACM devices: {listed}; choose with --port or --serial")
    return ports[0][0] if ports else None


def find_dongle_hidraw() -> str | None:
    for node in sorted(glob.glob("/sys/class/hidraw/hidraw*")):
        dev = os.path.realpath(os.path.join(node, "device"))
        usb_iface = os.path.dirname(dev)
        usb_dev = os.path.dirname(usb_iface)
        try:
            vid = open(os.path.join(usb_dev, "idVendor")).read().strip().lower()
            pid = open(os.path.join(usb_dev, "idProduct")).read().strip().lower()
            iface = open(os.path.join(usb_iface, "bInterfaceNumber")).read().strip()
        except OSError:
            continue
        if (vid, pid, iface) == ("36b0", "2002", "01"):
            return "/dev/" + os.path.basename(node)
    return None


class UsbTransport:
    def __init__(self, port: str) -> None:
        self.port = port
        self.fd = os.open(port, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        tty.setraw(self.fd)

    def _drain(self) -> None:
        while True:
            try:
                data = os.read(self.fd, 4096)
                if not data:
                    break
            except BlockingIOError:
                break
            except OSError:
                break

    def send_bars(self, style: int, bars: list[int]) -> None:
        self._drain()
        hex_str = "".join(f"{b:02x}" for b in bars)
        cmd = f"display spec {style} {hex_str}\r".encode("ascii")
        try:
            os.write(self.fd, cmd)
        except BlockingIOError:
            pass

    def clear(self) -> None:
        try:
            os.write(self.fd, b"display spec off\r")
        except OSError:
            pass
        self._drain()

    def close(self) -> None:
        os.close(self.fd)


class WirelessTransport:
    """Fire-and-forget 32-byte `AA C1` spectrum report over the 2.4 GHz dongle's interface-1 hidraw."""

    def __init__(self, path: str) -> None:
        self.path = path
        self.fd = os.open(path, os.O_RDWR | os.O_NONBLOCK)

    def send_bars(self, style: int, bars: list[int]) -> None:
        pkt = bytearray(33)  # byte 0 = report ID 0 (no numbered reports on interface 1)
        pkt[1] = 0xAA
        pkt[2] = 0xC1
        pkt[3] = style & 0xFF
        pkt[4] = 0x00
        pkt[5:21] = bytes(bars)
        try:
            os.write(self.fd, pkt)
        except BlockingIOError:
            pass

    def clear(self) -> None:
        pkt = bytearray(33)
        pkt[1] = 0xAA
        pkt[2] = 0xC1
        pkt[4] = 0x01  # clear flag
        try:
            os.write(self.fd, pkt)
        except OSError:
            pass

    def close(self) -> None:
        os.close(self.fd)


class TerminalPreview:
    """Live 16 x 12 ANSI preview in the terminal."""

    def __init__(self) -> None:
        self.peaks = [0] * BANDS
        self.last_decay = time.monotonic()
        sys.stdout.write("\x1b[?25l\x1b[2J")
        sys.stdout.flush()

    def send_bars(self, style: int, bars: list[int]) -> None:
        now = time.monotonic()
        decay = now - self.last_decay >= 0.12
        if decay:
            self.last_decay = now
        for c, v in enumerate(bars):
            rows = (v + 7) // 8
            if rows > self.peaks[c]:
                self.peaks[c] = rows
            elif decay and self.peaks[c] > rows:
                self.peaks[c] -= 1

        lines = ["\x1b[HCTRL87 16x12 Spectrum Preview (Ctrl+C to quit)\n"]
        for r in range(12):
            h = 11 - r
            row_chars = []
            for c in range(BANDS):
                full = bars[c] // 8
                rem = bars[c] % 8
                peak = self.peaks[c]
                if style == 2:
                    color = "\x1b[38;5;51m" if h <= 4 else ("\x1b[38;5;201m" if h <= 8 else "\x1b[38;5;213m")
                elif style == 1:
                    color = f"\x1b[38;5;{196 + (c % 6) * 3}m"
                else:
                    color = "\x1b[38;5;46m" if h <= 5 else ("\x1b[38;5;226m" if h <= 8 else "\x1b[38;5;196m")

                if peak > 0 and h == peak - 1 and h >= full:
                    row_chars.append("\x1b[97m▀▀\x1b[0m ")
                elif h < full:
                    row_chars.append(f"{color}██\x1b[0m ")
                elif h == full and rem > 0:
                    ch = "▄▄" if rem >= 4 else "░░"
                    row_chars.append(f"{color}{ch}\x1b[0m ")
                else:
                    row_chars.append("\x1b[90m··\x1b[0m ")
            lines.append("".join(row_chars))
        sys.stdout.write("\n".join(lines) + "\n")
        sys.stdout.flush()

    def clear(self) -> None:
        pass

    def close(self) -> None:
        sys.stdout.write("\x1b[?25h\n")
        sys.stdout.flush()


# --- Audio capture -------------------------------------------------------------------------------


def spawn_audio_capture(device: str | None) -> subprocess.Popen[bytes]:
    if shutil.which("parec"):
        dev = device or "@DEFAULT_MONITOR@"
        cmd = [
            "parec",
            "--format=s16le",
            f"--rate={SAMPLE_RATE}",
            "--channels=1",
            "--latency-msec=20",
            f"--device={dev}",
        ]
    elif shutil.which("pw-record"):
        cmd = [
            "pw-record",
            "--format",
            "s16",
            "--rate",
            str(SAMPLE_RATE),
            "--channels",
            "1",
            "-",
        ]
        if device:
            cmd.extend(["--target", device])
    else:
        raise SystemExit("neither `parec` nor `pw-record` found on PATH")
    return subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


# --- Main loop -----------------------------------------------------------------------------------


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Stream live 16-band system audio spectrum to CTRL87.")
    ap.add_argument("--style", choices=sorted(STYLES), default="vu", help="bar palette: vu, theme, synth (default: vu)")
    ap.add_argument("--fps", type=float, default=30.0, help="target update rate in Hz (default: 30)")
    ap.add_argument("--gain", type=float, default=1.0, help="sensitivity multiplier (default: 1.0)")
    ap.add_argument("--floor-db", type=float, default=-54.0, help="noise floor in dBFS (default: -54)")
    ap.add_argument("--device", help="PulseAudio/PipeWire capture device (default: @DEFAULT_MONITOR@)")
    ap.add_argument("--port", help="explicit ttyACM port for USB CDC-ACM")
    ap.add_argument("--serial", help="USB serial filter for 1209:0001")
    ap.add_argument("--wireless", action="store_true", help="send over 2.4 GHz dongle hidraw (36b0:2002)")
    ap.add_argument("--preview", action="store_true", help="render live ANSI preview in terminal (no device needed)")
    args = ap.parse_args(argv)

    style_id = STYLES[args.style]
    fps = max(5.0, min(50.0, args.fps))
    frame_samples = max(FFT_SIZE, int(round(SAMPLE_RATE / fps)))
    chunk_bytes = frame_samples * 2  # s16le mono

    if args.preview:
        transport = TerminalPreview()
    elif args.wireless:
        node = find_dongle_hidraw()
        if not node:
            raise SystemExit("2.4 GHz dongle (36b0:2002 interface 1) hidraw not found")
        transport = WirelessTransport(node)
        print(f"streaming {args.style} spectrum over 2.4 GHz ({node}) at {fps:.0f} fps — Ctrl+C to stop")
    else:
        port = args.port or find_usb_port(args.serial)
        if not port:
            raise SystemExit("no CTRL87 ttyACM device (1209:0001) found; try --wireless or --preview")
        transport = UsbTransport(port)
        print(f"streaming {args.style} spectrum over USB ({port}) at {fps:.0f} fps — Ctrl+C to stop")

    proc = spawn_audio_capture(args.device)
    assert proc.stdout is not None

    fft = FastFFT(FFT_SIZE)
    edges = build_band_edges(FFT_SIZE, SAMPLE_RATE, BANDS)
    smooth = [0.0] * BANDS
    agc_ref = 0.08
    silent_frames = 0
    silence_gate = int(fps * 1.5)
    active = False

    stop = False

    def _on_signal(_sig, _frame):
        nonlocal stop
        stop = True

    signal.signal(signal.SIGINT, _on_signal)
    signal.signal(signal.SIGTERM, _on_signal)

    try:
        while not stop:
            raw = proc.stdout.read(chunk_bytes)
            if len(raw) < FFT_SIZE * 2:
                break
            # Analyze the most recent FFT_SIZE samples for minimal latency
            tail = raw[-FFT_SIZE * 2 :]
            samples = struct.unpack(f"<{FFT_SIZE}h", tail)
            mags = fft.magnitudes(samples)

            band_vals: list[float] = []
            frame_peak = 0.0
            for lo, hi, tilt in edges:
                # RMS across bins in this band
                acc = 0.0
                for k in range(lo, hi):
                    m = mags[k]
                    acc += m * m
                rms = math.sqrt(acc / max(1, hi - lo)) * tilt * args.gain
                if rms > frame_peak:
                    frame_peak = rms
                band_vals.append(rms)

            # Slow AGC tracks rolling peak while never boosting pure silence
            agc_ref = max(frame_peak, agc_ref * 0.992, 0.015)

            bars: list[int] = []
            any_lit = False
            floor_db = args.floor_db
            span_db = max(12.0, -floor_db)
            for i, val in enumerate(band_vals):
                norm = val / agc_ref
                db = 20.0 * math.log10(norm + 1e-9)
                target = max(0.0, min(1.0, (db - floor_db) / span_db))
                # Punchy attack, smooth decay
                alpha = 0.72 if target > smooth[i] else 0.34
                smooth[i] += (target - smooth[i]) * alpha
                lvl = int(round(smooth[i] * MAX_LEVEL))
                if lvl <= 2:
                    lvl = 0
                else:
                    any_lit = True
                bars.append(min(MAX_LEVEL, lvl))

            if any_lit:
                silent_frames = 0
                active = True
                transport.send_bars(style_id, bars)
            else:
                silent_frames += 1
                if args.preview:
                    transport.send_bars(style_id, bars)
                elif active and silent_frames <= silence_gate:
                    transport.send_bars(style_id, bars)
                elif active:
                    # Silence persisted: stop streaming so firmware restores Bank B slot
                    active = False
    finally:
        transport.clear()
        transport.close()
        proc.terminate()
        try:
            proc.wait(timeout=1.0)
        except subprocess.TimeoutExpired:
            proc.kill()

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
