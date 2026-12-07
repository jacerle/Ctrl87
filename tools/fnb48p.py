#!/usr/bin/env python3
"""Read live voltage/current telemetry from an FNIRSI FNB48P USB tester over its PC Micro-USB HID port."""

import argparse
import glob
import os
import select
import statistics
import struct
import sys
import time

VID = "00002E3C"
PID = "00000049"


def find_fnb48p() -> str:
    for uevent in sorted(glob.glob("/sys/class/hidraw/hidraw*/device/uevent")):
        try:
            text = open(uevent, "r", encoding="utf-8", errors="ignore").read()
        except OSError:
            continue
        if f"HID_ID=0003:{VID}:{PID}" in text:
            dev = os.path.basename(os.path.dirname(os.path.dirname(uevent)))
            return f"/dev/{dev}"
    raise FileNotFoundError("FNIRSI FNB48P (2e3c:0049) not found in /sys/class/hidraw")


def send_cmd(fd: int, cmd: int, checksum: int) -> None:
    pkt = bytearray(65)
    pkt[0] = 0x00  # unnumbered HID report
    pkt[1] = 0xAA
    pkt[2] = cmd
    pkt[64] = checksum
    os.write(fd, pkt)


def sample_fnb48p(
    dev: str, seconds: float, settle: float = 0.0
) -> tuple[list[tuple[float, float, float, float, float]], float, int]:
    """Return (samples, actual_seconds, dropped_packets) at ~100 Hz."""
    fd = os.open(dev, os.O_RDWR)
    try:
        send_cmd(fd, 0x81, 0x8E)
        send_cmd(fd, 0x82, 0x96)
        send_cmd(fd, 0x83, 0x9E)
        t_start = time.monotonic()
        t_measure = t_start + settle
        t_end = t_measure + seconds
        last_keepalive = t_start
        samples: list[tuple[float, float, float, float, float]] = []
        t_first: float | None = None
        t_last: float | None = None
        dropped = 0

        while True:
            now = time.monotonic()
            if now >= t_end:
                break
            if now - last_keepalive >= 1.0:
                send_cmd(fd, 0x83, 0x9E)
                last_keepalive = now
            timeout = min(0.2, max(0.01, t_end - now))
            ready, _, _ = select.select([fd], [], [], timeout)
            if not ready:
                continue
            data = os.read(fd, 64)
            rx_t = time.monotonic()
            if len(data) < 62 or data[0] != 0xAA or data[1] != 0x04:
                if rx_t >= t_measure:
                    dropped += 1
                continue
            if rx_t < t_measure:
                continue
            if t_first is None:
                t_first = rx_t
            t_last = rx_t
            for i in range(4):
                off = 2 + 15 * i
                v_raw, i_raw, dp_raw, dn_raw, _unk, t_raw = struct.unpack_from("<IIHHBH", data, off)
                samples.append((v_raw / 1e5, i_raw / 1e2, dp_raw / 1e3, dn_raw / 1e3, t_raw / 10.0))
        elapsed = (t_last - t_first) if (t_first is not None and t_last is not None) else 0.0
        return samples, elapsed, dropped
    finally:
        os.close(fd)


def main() -> int:
    ap = argparse.ArgumentParser(description="Measure voltage/current from FNIRSI FNB48P (100 Hz)")
    ap.add_argument("--dev", default=None, help="hidraw device path (default: auto-detect 2e3c:0049)")
    ap.add_argument("--seconds", "-s", type=float, default=15.0, help="measurement window in seconds (default: 15)")
    ap.add_argument("--settle", type=float, default=0.5, help="initial settle/discard time in seconds (default: 0.5)")
    ap.add_argument("--label", "-l", default="", help="optional label printed with the summary")
    ap.add_argument("--csv", default=None, help="optional path to write raw samples as CSV")
    args = ap.parse_args()

    try:
        dev = args.dev or find_fnb48p()
        samples, elapsed, dropped = sample_fnb48p(dev, args.seconds, args.settle)
    except FileNotFoundError as e:
        print(f"error: {e} (check that the Micro-USB 'PC' port is plugged in)", file=sys.stderr)
        return 1
    except PermissionError as e:
        print(
            f"error: {e} — install tools/udev/70-fnirsi-fnb48p.rules and run "
            "'sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw'",
            file=sys.stderr,
        )
        return 1
    if not samples:
        print("error: no samples received", file=sys.stderr)
        return 1

    vs = [s[0] for s in samples]
    cs = [s[1] for s in samples]
    ps = [s[0] * s[1] for s in samples]  # mW
    dps = [s[2] for s in samples]
    dns = [s[3] for s in samples]
    ts = [s[4] for s in samples]

    cs_sorted = sorted(cs)
    n = len(cs_sorted)
    p10 = cs_sorted[int(0.10 * (n - 1))]
    p90 = cs_sorted[int(0.90 * (n - 1))]
    mean_v = statistics.fmean(vs)
    mean_c = statistics.fmean(cs)
    med_c = statistics.median(cs)
    mean_p = statistics.fmean(ps)

    prefix = f"[{args.label}] " if args.label else ""
    drop_note = f"  dropped={dropped}" if dropped else ""
    print(
        f"{prefix}n={n} ({elapsed:.1f}s) "
        f"V={mean_v:.4f}V  "
        f"I_avg={mean_c:.2f}mA (med={med_c:.2f}, p10={p10:.2f}, p90={p90:.2f}, min={cs_sorted[0]:.2f}, max={cs_sorted[-1]:.2f})  "
        f"P={mean_p:.1f}mW  "
        f"D+/D-={statistics.fmean(dps):.2f}/{statistics.fmean(dns):.2f}V  "
        f"T={statistics.fmean(ts):.1f}C{drop_note}"
    )

    if args.csv:
        with open(args.csv, "w", encoding="utf-8") as f:
            f.write("idx,voltage_v,current_ma,power_mw,dp_v,dn_v,temp_c\n")
            for idx, (v, c, dp, dn, t) in enumerate(samples):
                f.write(f"{idx},{v:.5f},{c:.3f},{v*c:.3f},{dp:.3f},{dn:.3f},{t:.1f}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
