#!/usr/bin/env python3
"""Offline tests for tools/battery-report.py with synthetic histories (no hardware needed).
  python3 tools/test_battery_report.py
"""

import contextlib
import importlib.util
import io
import os
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("battery_report", os.path.join(HERE, "battery-report.py"))
br = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(br)


def entry(i, t, mv, wfi=650, mode="auto", usb="suspended", out="radio", pins="01", ok=4):
    """One history line, formatted as firmware/src/bin/m3/battery.rs history() does."""
    return ("%5d %6d s %5d mV  wfi %3d.%d %%  %4s  usb %9s  out %5s  pins %s  ok %d"
            % (i, t, mv, wfi // 10, wfi % 10, mode, usb, out, pins, ok))


def dump(entries):
    return "\n".join([
        "battery history: %d entries, oldest first; t = s since start-up, wfi = time in wfi "
        "since the entry before, pins 2/25, ok = readings of 4" % len(entries),
    ] + entries + ["battery history: end"])


def linear(start_mv, step_per_min, count, t0=0, **kw):
    return [entry(i, t0 + 60 * i, start_mv + step_per_min * i, **kw) for i in range(count)]


class PercentTest(unittest.TestCase):
    def test_vendor_band_values(self):
        # BANDS in firmware/src/battery.rs, checked against percent() there.
        self.assertEqual(br.percent(3934), 100)
        self.assertEqual(br.percent(4124), 100)
        self.assertEqual(br.percent(3909), 99)
        self.assertEqual(br.percent(3690), 49)   # 3685 + 5, band (49, 1/7)
        self.assertEqual(br.percent(3800), 72)   # 3785 + 15, band (66, 100/222)
        self.assertEqual(br.percent(3115), 1)
        self.assertEqual(br.percent(3114), 0)
        self.assertEqual(br.percent(0), 0)


class ParseTest(unittest.TestCase):
    def test_ignores_log_and_console_lines(self):
        text = "\n".join([
            "[518075 ms] usb: suspend",
            "battery: 4124 mV, 100 % (vendor table, this reading alone); codes 0x09ec ...",
            dump(linear(4100, -1, 3)),
            "[518255 ms] bus reset",
            dump(linear(4000, -1, 2)),
        ])
        dumps = br.parse_text(text)
        self.assertEqual(len(dumps), 2)
        self.assertEqual([e.mv for e in dumps[-1].entries], [4000, 3999])

    def test_entry_fields(self):
        dumps = br.parse_text(dump([entry(7, 420, 4125, wfi=651, mode="off", usb="none",
                                         out="usb", pins="10", ok=2)]))
        e = dumps[0].entries[0]
        self.assertEqual((e.index, e.t, e.mv, e.wfi_pct, e.mode, e.usb, e.out, e.pins, e.ok),
                         (7, 420, 4125, 65.1, "off", "none", "usb", "10", 2))
        self.assertFalse(e.cell)


class SegmentTest(unittest.TestCase):
    def analyze(self, text, **kw):
        dumps = br.parse_text(text)
        dumps[-1].label = "test"
        return dumps, br.make_segments(dumps[-1], kw.get("keep_first", False),
                                       kw.get("from_mv"), kw.get("to_mv"))

    def test_linear_drain_slope(self):
        # 4124 -> 4119 mV over 5 minutes: -60 mV/h, exactly linear.
        _, segs = self.analyze(dump(linear(4124, -1, 6)))
        self.assertEqual(len(segs), 1)
        seg = segs[0]
        slope, se = seg.fit
        self.assertAlmostEqual(slope, -60.0, places=9)
        self.assertAlmostEqual(se, 0.0, places=9)
        self.assertEqual(len(seg.used), 5)          # first entry dropped by default
        self.assertAlmostEqual(seg.simple, -60.0, places=9)  # but kept in the naive drain
        self.assertEqual((seg.entries[0].mv, seg.entries[-1].mv), (4124, 4119))

    def test_keep_first_uses_all_entries(self):
        _, segs = self.analyze(dump(linear(4124, -1, 6)), keep_first=True)
        self.assertEqual(len(segs[0].used), 6)

    def test_cable_in_entries_are_not_cells(self):
        text = dump([
            entry(0, 0, 4659, wfi=0, usb="none", pins="10"),
            entry(1, 60, 4645, wfi=0, usb="active", pins="10"),
            entry(2, 120, 4124, pins="01"),
            entry(3, 180, 4123, pins="01"),
            entry(4, 240, 4122, pins="01"),
        ])
        dumps, segs = self.analyze(text)
        self.assertEqual(len(dumps[0].cells), 3)
        self.assertEqual(len(segs), 1)
        self.assertEqual([e.mv for e in segs[0].entries], [4124, 4123, 4122])

    def test_gap_starts_a_new_segment(self):
        text = dump(linear(4100, -1, 3) + linear(3900, -1, 2, t0=1800))
        _, segs = self.analyze(text)
        self.assertEqual(len(segs), 2)
        self.assertEqual([len(s.entries) for s in segs], [3, 2])
        self.assertEqual([s.entries[0].t for s in segs], [0, 1800])

    def test_voltage_window(self):
        # 10 entries from 4100 down 10 mV per minute; window 4050..4080 is the middle four.
        text = dump(linear(4100, -10, 10))
        _, segs = self.analyze(text, from_mv=4050, to_mv=4080)
        seg = segs[0]
        self.assertEqual([e.mv for e in seg.window_entries], [4080, 4070, 4060, 4050])
        self.assertEqual(len(seg.used), 4)      # the segment's first entry is outside the window
        self.assertAlmostEqual(seg.fit[0], -600.0, places=9)
        self.assertEqual(seg.simple, -600.0)
        self.assertEqual(len(seg.entries), 10)  # the segment itself is not cut

    def test_partial_entry_after_unplug_is_flagged(self):
        text = dump([
            entry(0, 0, 4651, wfi=0, usb="active", pins="10"),
            entry(1, 60, 4124, wfi=361, pins="01"),
            entry(2, 120, 4123, pins="01"),
            entry(3, 180, 4122, pins="01"),
        ])
        _, segs = self.analyze(text)
        seg = segs[0]
        self.assertTrue(seg.entries[0].partial)
        self.assertFalse(seg.entries[1].partial)
        self.assertNotIn(seg.entries[0], seg.used)
        # keep-first puts it back in the slope
        _, segs = self.analyze(text, keep_first=True)
        self.assertIn(segs[0].entries[0], segs[0].used)

    def test_comparison_runs(self):
        dumps = br.parse_text(dump(linear(4100, -1, 4)) + "\n" + dump(linear(4000, -2, 4)))
        dumps[0].label = dumps[1].label = "test"
        segs = []
        for d in dumps:
            segs += br.make_segments(d, False, None, None)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            br.print_comparison(segs)
        text = out.getvalue()
        self.assertIn("comparison", text)
        self.assertIn("-60.0", text)
        self.assertIn("-120.0", text)


class CsvTest(unittest.TestCase):
    def test_segment_column_and_used_flag(self):
        text = dump([
            entry(0, 0, 4650, wfi=0, pins="10"),
            entry(1, 60, 4124, pins="01"),
            entry(2, 120, 4123, pins="01"),
            entry(3, 180, 4122, pins="01"),
        ])
        dumps = br.parse_text(text)
        dumps[0].label = "test"
        dumps[0].source = "test.txt"
        dumps[0].number = 1
        br.make_segments(dumps[0], False, None, None)
        with tempfile.NamedTemporaryFile("r", suffix=".csv", delete=False) as f:
            path = f.name
        try:
            br.write_csv(path, dumps)
            with open(path, encoding="utf-8") as f:
                rows = f.read().splitlines()
        finally:
            os.unlink(path)
        self.assertEqual(rows[0].split(",")[:2], ["source", "dump"])
        self.assertEqual(rows[1].split(",")[2], "")     # cable in: no segment
        self.assertEqual(rows[2].split(",")[2], "1")    # first on-battery entry
        self.assertEqual(rows[2].split(",")[-1], "no")  # dropped from the slope
        self.assertEqual(rows[3].split(",")[-1], "yes")


if __name__ == "__main__":
    unittest.main()
