#!/usr/bin/env python3
"""Summarize 2.4 GHz wireless sessions from tools/c87-console.py logs into per-stretch tables.

Usage:
  tools/radio-session.py                            # latest work/console/*.txt, last wireless session
  tools/radio-session.py --drain                    # drain live buffer via c87-console.py info, then summarize
  tools/radio-session.py work/console/2026-12-20.txt
  tools/radio-session.py --all work/console/2026-12-20.txt
  tools/radio-session.py - < session.txt
"""
import argparse
import glob
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

RE_SESSION_HEADER = re.compile(r"^=== (\S+) ")
RE_RADIO_LINE = re.compile(
    r"^radio: (connected|closed, disconnect answered; radio off|link lost, connecting again); "
    r"connects (?P<connects>\d+), requests (?P<requests>\d+), "
    r"events (?P<ok>\d+) ok (?P<failed>\d+) failed \((?P<skipped>\d+) skipped\), "
    r"reports (?P<ev_rep>\d+) at events (?P<betw_rep>\d+) between \((?P<repl>\d+) replaced\), "
    r"retries (?P<retries>\d+), leads (?P<leads>\d+), link losses (?P<losses>\d+), "
    r"windows over (?P<over>\d+), engine timeouts (?P<timeouts>\d+)"
    r"(?:, latency mean (?P<lat_mean>\d+) us max (?P<lat_max>\d+) us)?"
)
RE_AFH_TRIGGER = re.compile(r"^afh: (.+), (?:probing|switching to) wide$")
RE_AFH_PROBE = re.compile(r"^afh: probe started on wide")
RE_AFH_APPLIED = re.compile(r"^afh: applied \([^)]*\), map: ([0-9 ]+)")
RE_VERSION = re.compile(r"^([0-9]+\.[0-9]+\.[0-9]+); stack ")


def parse_sessions(text):
    """Parse console log text into a list of wireless sessions, each with a list of stretches."""
    sessions = []
    cur = None

    def finish_session():
        nonlocal cur
        if cur and cur["stretches"]:
            sessions.append(cur)
        cur = None

    for raw in text.splitlines():
        line = raw.strip()
        m_hdr = RE_SESSION_HEADER.match(line)
        if m_hdr:
            finish_session()
            cur = {
                "timestamp": m_hdr.group(1),
                "version": None,
                "stretches": [],
                "prev": None,
                "cur_map": "initial",
                "trigger": "",
            }
            continue
        if cur is None:
            cur = {
                "timestamp": "stdin",
                "version": None,
                "stretches": [],
                "prev": None,
                "cur_map": "initial",
                "trigger": "",
            }

        m_ver = RE_VERSION.match(line)
        if m_ver:
            cur["version"] = m_ver.group(1)
            continue

        m_trig = RE_AFH_TRIGGER.match(line)
        if m_trig:
            cur["trigger"] = m_trig.group(1)
            continue

        if RE_AFH_PROBE.match(line):
            cur["cur_map"] = "wide"
            continue

        m_app = RE_AFH_APPLIED.match(line)
        if m_app:
            cur["cur_map"] = m_app.group(1).strip()
            continue

        m_rad = RE_RADIO_LINE.match(line)
        if not m_rad:
            continue

        kind = m_rad.group(1)
        snap = {
            "kind": kind,
            "connects": int(m_rad.group("connects")),
            "requests": int(m_rad.group("requests")),
            "ok": int(m_rad.group("ok")),
            "failed": int(m_rad.group("failed")),
            "ev_rep": int(m_rad.group("ev_rep")),
            "betw_rep": int(m_rad.group("betw_rep")),
            "repl": int(m_rad.group("repl")),
            "retries": int(m_rad.group("retries")),
            "losses": int(m_rad.group("losses")),
            "lat_mean": int(m_rad.group("lat_mean")) if m_rad.group("lat_mean") else None,
            "lat_max": int(m_rad.group("lat_max")) if m_rad.group("lat_max") else None,
        }

        # Reset baseline when a new radio session starts (connects == 1 and events == 0).
        if kind == "connected" and snap["connects"] == 1 and snap["ok"] == 0 and snap["failed"] == 0:
            if cur["stretches"]:
                finish_session()
                cur = {
                    "timestamp": "next",
                    "version": None,
                    "stretches": [],
                    "prev": None,
                    "cur_map": "initial",
                    "trigger": "",
                }
            cur["prev"] = snap
            continue

        prev = cur["prev"]
        if prev is not None:
            d_ok = snap["ok"] - prev["ok"]
            d_fail = snap["failed"] - prev["failed"]
            d_req = snap["requests"] - prev["requests"]
            d_ev_rep = snap["ev_rep"] - prev["ev_rep"]
            d_betw_rep = snap["betw_rep"] - prev["betw_rep"]
            d_repl = snap["repl"] - prev["repl"]
            d_ret = snap["retries"] - prev["retries"]
            d_loss = snap["losses"] - prev["losses"]
            if d_ok > 0 or d_fail > 0 or d_req > 0 or d_loss > 0:
                tot = d_ok + d_fail
                fail_pct = (100.0 * d_fail / tot) if tot else 0.0
                pkts = d_ok + d_ev_rep + d_betw_rep
                ret_per_pkt = (d_ret / pkts) if pkts else 0.0
                n0 = prev["ev_rep"] + prev["betw_rep"]
                n1 = snap["ev_rep"] + snap["betw_rep"]
                dn = n1 - n0
                stretch_lat_mean = None
                if dn > 0 and prev["lat_mean"] is not None and snap["lat_mean"] is not None:
                    stretch_lat_mean = max(0.0, (snap["lat_mean"] * n1 - prev["lat_mean"] * n0) / dn)
                label = f"{prev['connects']} -> {'USB' if kind.startswith('closed') else snap['connects']}"
                if kind.startswith("link lost"):
                    label = f"{prev['connects']} -> LOSS"
                cur["stretches"].append({
                    "label": label,
                    "map": cur["cur_map"],
                    "dur_s": tot * 0.1,
                    "ok": d_ok,
                    "failed": d_fail,
                    "fail_pct": fail_pct,
                    "ret_per_pkt": ret_per_pkt,
                    "ev_rep": d_ev_rep,
                    "betw_rep": d_betw_rep,
                    "repl": d_repl,
                    "lat_mean": snap["lat_mean"],
                    "stretch_lat_mean": stretch_lat_mean,
                    "lat_max": snap["lat_max"],
                    "d_req": d_req,
                    "d_loss": d_loss,
                    "trigger": cur["trigger"],
                })
                cur["trigger"] = ""
        cur["prev"] = snap

    finish_session()
    return sessions


def format_session(s):
    ver = f" ({s['version']})" if s["version"] else ""
    lines = [
        f"### Session {s['timestamp']}{ver}",
        "| Stretch | Map | Dur (s) | Events (ok/fail) | Fail % | Ret/pkt | Reports (ev/betw/repl) | Latency (stretch mean/max ms) | +Reqs | Trigger |",
        "|---|---|---:|---:|---:|---:|---|---|---:|---|",
    ]
    for st in s["stretches"]:
        lat = "—"
        if st["lat_max"] is not None:
            mean_s = f"{st['stretch_lat_mean']/1000:.1f}" if st["stretch_lat_mean"] is not None else "—"
            lat = f"{mean_s} / {st['lat_max']/1000:.1f}"
        lines.append(
            f"| {st['label']} | `{st['map']}` | {st['dur_s']:.1f} | {st['ok']} / {st['failed']} | "
            f"{st['fail_pct']:.2f}% | {st['ret_per_pkt']:.2f} | "
            f"{st['ev_rep']} / {st['betw_rep']} / {st['repl']} | {lat} | +{st['d_req']} | {st['trigger']} |"
        )
    return "\n".join(lines)


def latest_console_log():
    files = sorted(glob.glob(os.path.join(ROOT, "work", "console", "????-??-??.txt")))
    return files[-1] if files else None


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("file", nargs="?", help="console log file (default: latest work/console/*.txt; '-' for stdin)")
    ap.add_argument("--all", action="store_true", help="show all wireless sessions in the file (default: last only)")
    ap.add_argument(
        "--drain",
        action="store_true",
        help="drain the live wireless log via tools/c87-console.py info first, then summarize the latest log",
    )
    args = ap.parse_args()

    if args.drain:
        if args.file:
            raise SystemExit("--drain cannot be combined with an explicit file argument")
        subprocess.run(
            [sys.executable, os.path.join(ROOT, "tools", "c87-console.py"), "info"],
            check=True,
            stdout=subprocess.DEVNULL,
        )

    if args.file == "-":
        text = sys.stdin.read()
    else:
        path = args.file or latest_console_log()
        if not path:
            raise SystemExit("no console logs found in work/console/")
        text = open(path, encoding="utf-8", errors="replace").read()

    sessions = parse_sessions(text)
    if not sessions:
        raise SystemExit("no wireless sessions found")
    chosen = sessions if args.all else [sessions[-1]]
    print("\n\n".join(format_session(s) for s in chosen))


if __name__ == "__main__":
    main()
