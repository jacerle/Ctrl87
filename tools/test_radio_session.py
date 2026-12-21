#!/usr/bin/env python3
"""Unit tests for tools/radio-session.py."""
import importlib.util
import os
import unittest

TOOLS = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("radio_session", os.path.join(TOOLS, "radio-session.py"))
rs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rs)


SAMPLE_LOG = """\
=== 2026-12-20T15:25:00 /dev/ttyACM0
radio: connected; connects 1, requests 4, events 0 ok 0 failed (0 skipped), reports 0 at events 0 between (0 replaced), retries 0, leads 0, link losses 0, windows over 0, engine timeouts 0, latency mean 0 us max 0 us, host data 0
afh: ch 52 degraded (5/33 failed), probing wide
radio: connected; connects 2, requests 37, events 154 ok 7 failed (0 skipped), reports 0 at events 0 between (0 replaced), retries 507, leads 161, link losses 0, windows over 0, engine timeouts 0, latency mean 0 us max 0 us, host data 2
afh: probe started on wide (18 channels)
afh: probe done (prev 128 -> new 5), switching to: 8 16 28 76
radio: connected; connects 3, requests 70, events 288 ok 21 failed (0 skipped), reports 0 at events 0 between (0 replaced), retries 1392, leads 309, link losses 0, windows over 0, engine timeouts 0, latency mean 0 us max 0 us, host data 3
afh: applied (prev 128 -> new 5), map: 8 16 28 76
radio: closed, disconnect answered; radio off; connects 3, requests 70, events 1288 ok 31 failed (0 skipped), reports 10 at events 90 between (0 replaced), retries 2592, leads 1319, link losses 0, windows over 0, engine timeouts 0, latency mean 5936 us max 82847 us, host data 6
1.0.3; stack 15980/58684 free
"""


class RadioSessionTest(unittest.TestCase):
    def test_parses_stretches_and_deltas(self):
        sessions = rs.parse_sessions(SAMPLE_LOG)
        self.assertEqual(len(sessions), 1)
        s = sessions[0]
        self.assertEqual(s["version"], "1.0.3")
        self.assertEqual(len(s["stretches"]), 3)

        st0, st1, st2 = s["stretches"]
        self.assertEqual(st0["map"], "initial")
        self.assertEqual((st0["ok"], st0["failed"], st0["d_req"]), (154, 7, 33))
        self.assertAlmostEqual(st0["dur_s"], 16.1, places=1)
        self.assertEqual(st0["trigger"], "ch 52 degraded (5/33 failed)")
        self.assertIsNone(st0["stretch_lat_mean"])

        self.assertEqual(st1["map"], "wide")
        self.assertEqual((st1["ok"], st1["failed"], st1["d_req"]), (134, 14, 33))
        self.assertEqual(st1["trigger"], "")

        self.assertEqual(st2["label"], "3 -> USB")
        self.assertEqual(st2["map"], "8 16 28 76")
        self.assertEqual((st2["ok"], st2["failed"]), (1000, 10))
        self.assertAlmostEqual(st2["dur_s"], 101.0, places=1)
        self.assertEqual((st2["ev_rep"], st2["betw_rep"], st2["repl"]), (10, 90, 0))
        self.assertEqual((st2["lat_mean"], st2["lat_max"]), (5936, 82847))
        self.assertAlmostEqual(st2["stretch_lat_mean"], 5936.0, places=1)

        out = rs.format_session(s)
        self.assertIn("`8 16 28 76`", out)
        self.assertIn("5.9 / 82.8", out)
        self.assertIn("ch 52 degraded (5/33 failed)", out)

    def test_computes_per_stretch_mean_latency_from_cumulative_stats(self):
        log = """\
=== 2026-12-21T18:48:13 /dev/ttyACM0
radio: connected; connects 48, requests 2291, events 68047 ok 1710 failed (0 skipped), reports 181 at events 4487 between (0 replaced), retries 110351, leads 69756, link losses 0, windows over 0, engine timeouts 0, latency mean 17507 us max 440377 us, host data 49
afh: probe started on wide (18 channels)
radio: connected; connects 49, requests 2324, events 68158 ok 1788 failed (0 skipped), reports 188 at events 4612 between (2 replaced), retries 113919, leads 69945, link losses 0, windows over 0, engine timeouts 0, latency mean 19625 us max 574335 us, host data 50
"""
        sessions = rs.parse_sessions(log)
        st = sessions[0]["stretches"][0]
        self.assertAlmostEqual(st["dur_s"], 18.9, places=1)
        self.assertAlmostEqual(st["stretch_lat_mean"] / 1000.0, 94.5, places=1)
        out = rs.format_session(sessions[0])
        self.assertIn("94.5 / 574.3", out)


if __name__ == "__main__":
    unittest.main()
