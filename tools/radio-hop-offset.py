#!/usr/bin/env python3
"""Estimate how many hops the dongle is ahead of M3 from `radio log` output (docs/analysis-log.md 2026-11-23).

  tools/radio-hop-offset.py --capture 300        # read `radio log` every 4 s for 300 s through tools/c87-console.py
  tools/radio-hop-offset.py log1.txt log2.txt    # or analyse saved `radio log` outputs

M3 hops with BLE channel selection #1 (map indices 6, 20, 32, increment 5; src/srf.rs). If the dongle's hop index is
d events ahead, an event can only be answered when the channel d hops ahead equals ours. For every window of events
this prints the d that best separates answered (E) from failed (F) events. d = 0 with all events answered is a
healthy link. Standard library only.
"""

import argparse
import os
import re
import subprocess
import sys
import time

MAP = (6, 20, 32)
INCREMENT = 5
INDICES = 37
LINE = re.compile(r"^([EFBS]) +(\d+) us ch +(\d+) pid \d tries +\d+")


def channel(u):
    u %= INDICES
    index = u if u in MAP else MAP[u % len(MAP)]
    return ((index >> 1) + 1) * 4  # 4 Mbit/s (src/radio.rs rf_channel)


def read_events(texts):
    events = {}
    for text in texts:
        for line in text.splitlines():
            m = LINE.match(line)
            if m:
                events[int(m[2])] = (m[1], int(m[3]))
    return [events[t] for t in sorted(events) if events[t][0] in "EFS"]


def capture(seconds):
    console = os.path.join(os.path.dirname(os.path.abspath(__file__)), "c87-console.py")
    texts, end = [], time.time() + seconds
    while time.time() < end:
        out = subprocess.run([sys.executable, console, "radio log"], capture_output=True, text=True).stdout
        texts.append(out)
        time.sleep(4)
    return texts


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("logs", nargs="*", help="saved `radio log` outputs")
    ap.add_argument("--capture", type=int, metavar="S", help="read `radio log` every 4 s for S seconds")
    ap.add_argument("--window", type=int, default=30, help="events per window (default 30)")
    a = ap.parse_args()
    texts = capture(a.capture) if a.capture else [open(p).read() for p in a.logs]
    events = read_events(texts)
    if not events:
        sys.exit("no `radio log` entries")
    chans = [c for _, c in events]
    starts = [u for u in range(INDICES) if all(channel(u + INCREMENT * i) == c for i, c in enumerate(chans))]
    if not starts:
        sys.exit("the channels do not follow one hop sequence (events missing between captures?)")
    u0 = starts[0]
    failed = sum(k == "F" for k, _ in events)
    print(f"{len(events)} events, {failed} failed; our hop sequence fits from index {u0}")
    for s in range(0, max(1, len(events) - a.window + 1), a.window):
        part = events[s:s + a.window]
        score = {}
        for d in range(INDICES):
            score[d] = sum(
                (channel(u0 + INCREMENT * (s + i + d)) == c) == (k == "E") for i, (k, c) in enumerate(part) if k != "S"
            )
        d = max(score, key=lambda x: (score[x], -x))
        n = sum(k != "S" for k, _ in part)
        print(f"events {s}-{s + len(part) - 1}: dongle {d} hops ahead ({score[d]}/{n} events fit)")


if __name__ == "__main__":
    main()
