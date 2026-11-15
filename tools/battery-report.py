#!/usr/bin/env python3
"""Battery drain from our firmware's `battery history` console dump.

Reads the output of the M3 console command `battery history` (one line per entry between the
header and `battery history: end`, other console and log lines ignored) and reports the drain of
each on-battery stretch, so runs with different power modes (A: `power off`, B: `power auto`) can
be compared. Standard library only; it only reads files.

Only entries with pin 2 = 0 (no USB power) and ok > 0 are cell voltages: with the cable in, the
ADC reads a power-path node (4.45-4.65 V). The entry right after an unplug may still be partly
plugged (its wfi share is partial); it is kept but flagged, and left out of the slope unless
`--keep-first` is given.

  tools/battery-report.py work/console/2026-11-15.txt
  tools/battery-report.py a.txt b.txt --from-mv 3700 --to-mv 4100 --csv work/battery.csv

The vendor percentage table mirrors `BANDS`/`percent` in firmware/src/battery.rs.
"""

import argparse
import math
import re
import sys

# Seconds between history entries (PERIOD_S in firmware/src/bin/m3/battery.rs). An entry is
# deferred while the radio is busy, so allow some slack before a gap starts a new segment.
PERIOD_S = 60
GAP_MIN_S = 30
GAP_MAX_S = 120

# `battery history: 9 entries, oldest first; ...`
HEADER_RE = re.compile(r"^battery history: (\d+) entries\b")
END_RE = re.compile(r"^battery history: end\s*$")
# `    4    240 s  4124 mV  wfi  36.1 %  auto  usb suspended  out radio  pins 01  ok 4`
ENTRY_RE = re.compile(
    r"^\s*(\d+)\s+(\d+)\s+s\s+(\d+)\s+mV\s+wfi\s+(\d+)\.(\d)\s*%\s+"
    r"(off|auto|test)\s+usb\s+(none|active|suspended)\s+out\s+(radio|usb)\s+"
    r"pins\s+([01])([01])\s+ok\s+(\d+)\s*$"
)

# The vendor's percentage table (`0x13024584`, firmware/src/battery.rs BANDS): per band the
# lowest mV, the percentage there, and the slope of the rise within the band as (num, den).
BANDS = [
    (3934, 100, 0, 1),
    (3909, 99, 0, 1),
    (3887, 98, 0, 1),
    (3865, 97, 0, 1),
    (3845, 94, 100, 666),
    (3826, 89, 100, 380),
    (3805, 75, 100, 150),
    (3785, 66, 100, 222),
    (3766, 62, 100, 475),
    (3745, 58, 100, 525),
    (3726, 55, 100, 633),
    (3706, 52, 100, 666),
    (3685, 49, 1, 7),
    (3665, 45, 1, 5),
    (3645, 36, 100, 222),
    (3625, 30, 100, 333),
    (3605, 26, 1, 5),
    (3585, 23, 100, 666),
    (3565, 19, 1, 5),
    (3546, 17, 100, 950),
    (3526, 15, 1, 10),
    (3505, 13, 100, 1050),
    (3485, 10, 100, 666),
    (3465, 8, 1, 10),
    (3446, 6, 100, 950),
    (3341, 4, 100, 5250),
    (3275, 3, 0, 1),
    (3195, 2, 0, 1),
    (3115, 1, 0, 1),
]


def percent(mv):
    """The vendor's percentage for a battery voltage (mV), as firmware `battery::percent`."""
    for lo, base, num, den in BANDS:
        if mv >= lo:
            return base + (mv - lo) * num // den
    return 0


class Entry:
    """One history entry. `wfi` is kept in tenths of a percent, as the firmware prints it."""

    __slots__ = ("index", "t", "mv", "wfi", "mode", "usb", "out", "pin2", "pin25", "ok",
                 "partial", "segment", "used")

    def __init__(self, index, t, mv, wfi, mode, usb, out, pin2, pin25, ok):
        self.index = index
        self.t = t
        self.mv = mv
        self.wfi = wfi          # tenths of a percent
        self.mode = mode
        self.usb = usb
        self.out = out
        self.pin2 = pin2
        self.pin25 = pin25
        self.ok = ok
        self.partial = False    # the entry right after an unplug, possibly partly plugged
        self.segment = None     # 1-based segment number within the dump, None off battery
        self.used = False       # used for the slope and the simple drain

    @property
    def cell(self):
        """No USB power and at least one successful reading: the voltage is the cell."""
        return self.pin2 == 0 and self.ok > 0

    @property
    def pins(self):
        return "%d%d" % (self.pin2, self.pin25)

    @property
    def wfi_pct(self):
        return self.wfi / 10.0


class Dump:
    """One `battery history` dump. `label` names the source in reports."""

    def __init__(self, entries, declared):
        self.entries = entries
        self.declared = declared
        self.label = ""

    @property
    def cells(self):
        return [e for e in self.entries if e.cell]


def parse_text(text):
    """All `battery history` dumps in a console log, in order. Other lines are ignored."""
    dumps = []
    entries = None
    declared = 0
    for line in text.splitlines():
        m = HEADER_RE.match(line)
        if m:
            entries = []
            declared = int(m.group(1))
            continue
        if entries is None:
            continue
        if END_RE.match(line):
            dumps.append(Dump(entries, declared))
            entries = None
            continue
        m = ENTRY_RE.match(line)
        if m:
            entries.append(Entry(
                index=int(m.group(1)),
                t=int(m.group(2)),
                mv=int(m.group(3)),
                wfi=int(m.group(4)) * 10 + int(m.group(5)),
                mode=m.group(6),
                usb=m.group(7),
                out=m.group(8),
                pin2=int(m.group(9)),
                pin25=int(m.group(10)),
                ok=int(m.group(11)),
            ))
    return dumps


class Segment:
    """A stretch of consecutive on-battery entries."""

    def __init__(self, dump, number, entries, keep_first):
        self.dump = dump
        self.number = number
        self.entries = entries
        self.keep_first = keep_first
        self.fit = None         # (mV/h, standard error or None) over the window
        self.simple = None      # (end - start) / duration, mV/h
        self.used = []
        self.window_entries = []
        self.window = None      # (from_mv, to_mv), either may be None

    def all_modes(self):
        modes = []
        for e in self.entries:
            if e.mode not in modes:
                modes.append(e.mode)
        return modes

    def all_usb(self):
        states = []
        for e in self.entries:
            if e.usb not in states:
                states.append(e.usb)
        return states

    def wfi_entries(self):
        """Entries whose wfi share describes the segment (the first one is partial)."""
        if self.keep_first or len(self.entries) == 1:
            return self.entries
        return self.entries[1:]

    def label(self):
        if getattr(self.dump, "segments", 1) > 1:
            return "%s segment %d" % (self.dump.label, self.number)
        return self.dump.label


def linear_fit(points):
    """Least-squares slope of mV against hours, with its standard error.

    `points` is [(t_s, mv)], at least two with distinct t. Returns (slope, se) with se None when
    there are not enough points for a residual (n < 3).
    """
    n = len(points)
    if n < 2:
        return None
    t0 = points[0][0]
    xs = [(t - t0) / 3600.0 for t, _ in points]
    ys = [mv for _, mv in points]
    mx = sum(xs) / n
    my = sum(ys) / n
    sxx = sum((x - mx) ** 2 for x in xs)
    if sxx == 0:
        return None
    sxy = sum((x - mx) * (y - my) for x, y in zip(xs, ys))
    slope = sxy / sxx
    if n < 3:
        return slope, None
    a = my - slope * mx
    ss = sum((y - (a + slope * x)) ** 2 for x, y in zip(xs, ys))
    return slope, math.sqrt(ss / (n - 2) / sxx)


def make_segments(dump, keep_first, from_mv, to_mv):
    """Split one dump into on-battery segments and fit each."""
    for e in dump.entries:
        e.partial = False
        e.segment = None
        e.used = False
    groups = []
    cur = []
    for i, e in enumerate(dump.entries):
        if not e.cell:
            continue
        if cur and not (GAP_MIN_S <= e.t - cur[-1].t <= GAP_MAX_S):
            groups.append(cur)
            cur = []
        if not cur:
            prev = dump.entries[i - 1] if i > 0 else None
            e.partial = prev is not None and prev.pin2 == 1
        cur.append(e)
    if cur:
        groups.append(cur)

    dump.segments = len(groups)
    segments = []
    for k, entries in enumerate(groups, 1):
        seg = Segment(dump, k, entries, keep_first)
        seg.window = (from_mv, to_mv)
        for e in entries:
            e.segment = k
        seg.window_entries = [
            e for e in entries
            if (from_mv is None or e.mv >= from_mv) and (to_mv is None or e.mv <= to_mv)
        ]
        # The first entry of a segment (right after the unplug) is not trusted in the slope.
        seg.used = list(seg.window_entries)
        if not keep_first and seg.used and seg.used[0] is entries[0]:
            del seg.used[0]
        for e in seg.used:
            e.used = True
        seg.fit = linear_fit([(e.t, e.mv) for e in seg.used])
        # The naive drain uses the segment or window ends, first entry included.
        simple = seg.window_entries
        if len(simple) >= 2 and simple[-1].t != simple[0].t:
            hours = (simple[-1].t - simple[0].t) / 3600.0
            seg.simple = (simple[-1].mv - simple[0].mv) / hours
        segments.append(seg)
    return segments


def fmt_duration(seconds):
    seconds = int(round(seconds))
    return "%d:%02d" % (seconds // 3600, seconds % 3600 // 60)


def fmt_slope(value):
    if value is None:
        return "n/a"
    if abs(value) < 0.05:
        return "0.0"
    return "%.1f" % value


def print_segment(seg):
    entries = seg.entries
    first, last = entries[0], entries[-1]
    duration = last.t - first.t
    print("%s: %s, %d entr%s" % (
        seg.label(), "/".join(seg.all_modes()), len(entries), "y" if len(entries) == 1 else "ies"))
    print("  t %d-%d s (%s), %d -> %d mV, vendor %d -> %d %%" % (
        first.t, last.t, fmt_duration(duration), first.mv, last.mv,
        percent(first.mv), percent(last.mv)))
    print("  usb %s, out %s, pins %s" % (
        "/".join(seg.all_usb()), "/".join(sorted({e.out for e in entries})),
        "/".join(sorted({e.pins for e in entries}))))

    wfi_entries = seg.wfi_entries()
    mean_wfi = sum(e.wfi for e in wfi_entries) / (10.0 * len(wfi_entries))
    print("  mean wfi %.1f %% over %d entr%s%s" % (
        mean_wfi, len(wfi_entries), "y" if len(wfi_entries) == 1 else "ies",
        "" if wfi_entries is entries else ", first excluded"))

    if seg.fit:
        slope, se = seg.fit
        spread = " +/- %.1f" % se if se is not None else ""
        print("  slope %s%s mV/h over %d entr%s" % (
            fmt_slope(slope), spread, len(seg.used), "y" if len(seg.used) == 1 else "ies")
            + (" %d-%d mV" % (min(e.mv for e in seg.used), max(e.mv for e in seg.used))
               if seg.window != (None, None) else ""))
    else:
        print("  slope n/a (%d entr%s used)" % (
            len(seg.used), "y" if len(seg.used) == 1 else "ies"))
    if seg.simple is not None:
        w = seg.window_entries
        print("  simple %s mV/h, from %d to %d mV in %s" % (
            fmt_slope(seg.simple), w[0].mv, w[-1].mv, fmt_duration(w[-1].t - w[0].t)))
    if seg.fit:
        slope, _ = seg.fit
        if slope and slope < 0:
            print("  %.1f h per 100 mV" % (100.0 / -slope))
    if first.partial:
        print("  first entry t=%d s follows a cable-in entry: wfi %.1f %%, partly plugged%s" % (
            first.t, first.wfi_pct, "" if seg.keep_first else "; excluded from the slope"))


def print_comparison(segments):
    if len(segments) < 2:
        return
    print("")
    print("comparison")
    head = "  %-44s %-12s %18s %10s %9s" % ("history", "mode", "mV/h", "h/100mV", "mean wfi")
    print(head)
    print("  " + "-" * (len(head) - 2))
    for seg in segments:
        mode = "/".join(seg.all_modes())
        wfi_entries = seg.wfi_entries()
        mean_wfi = sum(e.wfi for e in wfi_entries) / (10.0 * len(wfi_entries))
        if seg.fit:
            slope, se = seg.fit
            slope_s = fmt_slope(slope) + (" +/- %.1f" % se if se is not None else "")
            per100 = "%.1f" % (100.0 / -slope) if slope and slope < 0 else "n/a"
        else:
            slope_s = "n/a"
            per100 = "n/a"
        print("  %-44s %-12s %18s %10s %8.1f %%" % (
            seg.label(), mode, slope_s, per100, mean_wfi))


def write_csv(path, dumps):
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write("source,dump,segment,index,t_s,mv,wfi_pct,power_mode,usb,out,pins,ok,cell,used\n")
        for dump in dumps:
            for e in dump.entries:
                f.write("%s,%d,%s,%d,%d,%d,%.1f,%s,%s,%s,%s,%d,%s,%s\n" % (
                    '"%s"' % dump.source.replace('"', '""'), dump.number,
                    "" if e.segment is None else e.segment,
                    e.index, e.t, e.mv, e.wfi_pct, e.mode, e.usb, e.out, e.pins, e.ok,
                    "yes" if e.cell else "no", "yes" if e.used else "no"))


def main(argv=None):
    ap = argparse.ArgumentParser(
        description="Battery drain from our firmware's `battery history` console output.")
    ap.add_argument("files", nargs="+", metavar="FILE",
                    help="console log, or - for stdin")
    ap.add_argument("--all", action="store_true",
                    help="use every battery history dump, not only the last per file")
    ap.add_argument("--from-mv", type=int, metavar="X",
                    help="lowest cell voltage used for the slope")
    ap.add_argument("--to-mv", type=int, metavar="Y",
                    help="highest cell voltage used for the slope")
    ap.add_argument("--keep-first", action="store_true",
                    help="keep the first entry of each on-battery segment in the slope")
    ap.add_argument("--csv", metavar="OUT", help="write all parsed entries to this CSV file")
    args = ap.parse_args(argv)

    if args.from_mv is not None and args.to_mv is not None and args.from_mv > args.to_mv:
        ap.error("--from-mv is above --to-mv")

    dumps = []
    for path in args.files:
        if path == "-":
            text = sys.stdin.read()
            name = "stdin"
        else:
            try:
                with open(path, encoding="utf-8", errors="replace") as f:
                    text = f.read()
            except OSError as e:
                print("%s: %s" % (path, e.strerror), file=sys.stderr)
                return 1
            name = path
        found = parse_text(text)
        if not found:
            print("%s: no `battery history` dump" % name, file=sys.stderr)
            continue
        chosen = found if args.all else found[-1:]
        for dump in chosen:
            dump.source = name
            dump.number = found.index(dump) + 1
            if len(found) == 1:
                dump.label = name
            else:
                dump.label = "%s dump %d/%d" % (name, dump.number, len(found))
            if dump.declared != len(dump.entries):
                print("%s: header says %d entries, parsed %d" % (
                    dump.label, dump.declared, len(dump.entries)), file=sys.stderr)
            dumps.append(dump)

    if not dumps:
        print("no history entries found", file=sys.stderr)
        return 1

    segments = []
    for dump in dumps:
        segments.extend(make_segments(dump, args.keep_first, args.from_mv, args.to_mv))

    entries = sum(len(d.entries) for d in dumps)
    cells = sum(len(d.cells) for d in dumps)
    print("%d entr%s parsed, %d on battery, %d segment%s%s" % (
        entries, "y" if entries == 1 else "ies", cells, len(segments),
        "" if len(segments) == 1 else "s",
        " (only entries with pin 2 = 0 and ok > 0 are cell voltages)" if cells < entries else ""))
    if args.from_mv is not None or args.to_mv is not None:
        print("slope over %s-%s mV" % (
            "" if args.from_mv is None else args.from_mv,
            "" if args.to_mv is None else args.to_mv))
    for seg in segments:
        print("")
        print_segment(seg)
    print_comparison(segments)

    if args.csv:
        write_csv(args.csv, dumps)
        print("")
        print("wrote %s (%d entries)" % (args.csv, entries))
    return 0


if __name__ == "__main__":
    sys.exit(main())
