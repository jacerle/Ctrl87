#!/usr/bin/env python3
"""Compare the radio register writes of our firmware with those of the vendor firmware, both run in tools/emu-vendor.py.
Offline only. Vendor code and traces stay in work/.

Both runs get the same models of the status registers the calibrations read (fixed read sequences, the same for every
reading instruction), so their control flow can match; no other radio register is answered as a polled one. A compared
window is a whole SmartRF PHY start: from the radio clock on (0xB06000C0 = 0xFB6000A3) to the next engine idle
(0xA0208004 = 0), with the RF set-up, the synthesizer and I/Q calibrations, the engine set-up, the output power and the
channel. Windows are compared write for write; the tool fails at the first difference or a missing window.

`dongle PROBE NM DONGLE_FLASH`: runs the probe's self-test (`RADIO_SELFTEST` = 2, i.e. `radio cal 2`) and the dongle's
vendor firmware (its own SmartRF start at 2 Mbit/s on channel 24) and compares the first window.

`keyboard OURS_TRACE VENDOR_KBD_DUMP`: OURS_TRACE is an emu-vendor.py trace of our keyboard firmware, made with the same
trace ranges and read sequences. The tool runs the keyboard's vendor firmware 1.13 (bank A dump), which runs the start
twice (2 Mbit/s at boot, 4 Mbit/s when it enters 2.4 GHz mode), requires exactly two complete windows in each trace,
and compares window 1 with window 1 and window 2 with window 2.

  work/venv/bin/python tools/compare-radio.py dongle work/fwbuild/ctrl87-probe.bin work/fwbuild/ctrl87-probe.nm \\
      work/xloader/dongle-flash-1.bin
  work/venv/bin/python tools/compare-radio.py keyboard OURS_TRACE work/emu-vendor/kbd-113-bankA.bin
"""
import argparse
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
RADIO = ("b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0200200,a0208000-a0208020,"
         "b0700028-b070002c,b070002c-b0700030")
# Status registers the calibrations wait on or compare: the synthesizer's done flags with a value, the I/Q measurement's
# done bit, and the I/Q comparator bits.
STATUS = ["--read-seq", "b40400a0:9:0xda8", "--read-seq", "b40400cc:3:0x8", "--read-seq", "b4040264:5:0x3"]
# The probe's USB start-up needs the DWC2 configuration the keyboard and the dongle report.
DWC2 = ["--set", "0xB2000044=0x02AA9554", "--set", "0xB2000048=0x228F7152", "--set", "0xB200004C=0x09C806E8",
        "--set", "0xB2000050=0xDA10BA20"]
# The keyboard's vendor firmware 1.13: its flash ID and eFuse, the 2.4 GHz mode switch position, and the poke that makes
# it enter 2.4 GHz mode (the second SmartRF start, done at about 1.42 M instructions).
KEYBOARD = ["--jedec", "856014", "--efuse", "128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613",
            "--set", "0xA8000014=0x101", "--poke", "2000e52c=1@231120", "--time-scale", "20", "--max-insns", "1500000"]
START, END = (0xB06000C0, 0xFB6000A3), (0xA0208004, 0)


def emu(dump):
    return [sys.executable, "-W", "ignore", os.path.join(HERE, "emu-vendor.py"), dump, "--trace", RADIO,
            "--no-answer", RADIO] + STATUS


def writes(text):
    return [(int(a, 16), int(v, 16)) for a, v in re.findall(r" W (0x[0-9a-f]+) = (0x[0-9a-f]+)", text)]


def windows(seq):
    """All complete start windows; a start without a following engine idle is not one."""
    found, i = [], 0
    while True:
        try:
            start = seq.index(START, i)
            end = seq.index(END, start)
        except ValueError:
            return found
        found.append(seq[start:end + 1])
        i = end + 1


def compare(v, o, name, label):
    for i, (a, b) in enumerate(zip(v, o)):
        if a != b:
            sys.exit(f"radio comparison: {label}write {i} differs: vendor {a[0]:#010x} = {a[1]:#x}, {name} "
                     f"{b[0]:#010x} = {b[1]:#x}")
    if len(v) != len(o):
        sys.exit(f"radio comparison: {label}{len(v)} vendor writes, {len(o)} {name} writes")


def dongle(args):
    sym = next(line.split()[0] for line in open(args.nm) if line.split()[-1:] == ["RADIO_SELFTEST"])
    cmd = emu(args.flash)
    vendor = subprocess.Popen(cmd + ["--max-insns", "3200000"], stdout=subprocess.PIPE, text=True)
    probe = subprocess.run(cmd + ["--ram", "0x20002980", "--image", args.probe, "--poke", f"{sym}=2@600000",
                                  "--time-scale", "50", "--max-insns", "3000000"] + DWC2,
                           stdout=subprocess.PIPE, text=True).stdout
    vendor = vendor.communicate()[0]
    v, p = windows(writes(vendor)), windows(writes(probe))
    if not v or not p:
        sys.exit("radio comparison: a run did not reach the end of the SmartRF start")
    compare(v[0], p[0], "probe", "")
    print(f"radio comparison: the probe's SmartRF start writes the same {len(v[0])} registers and values in the same "
          "order as the vendor firmware")


def keyboard(args):
    with open(args.ours) as f:
        o = windows(writes(f.read()))
    v = windows(writes(subprocess.run(emu(args.dump) + KEYBOARD, stdout=subprocess.PIPE, text=True).stdout))
    for name, w in (("the vendor run", v), ("our trace", o)):
        if len(w) != 2:
            sys.exit(f"radio comparison: {name} has {len(w)} complete SmartRF start windows, expected 2")
    for n in range(2):
        compare(v[n], o[n], "ours", f"window {n + 1}, ")
    print(f"radio comparison: our keyboard firmware's SmartRF start windows 1 ({len(o[0])} writes) and 2 "
          f"({len(o[1])} writes) write the same registers and values in the same order as the vendor firmware")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="mode", required=True)
    d = sub.add_parser("dongle", help="the probe's radio self-test against the dongle's vendor firmware")
    d.add_argument("probe")
    d.add_argument("nm")
    d.add_argument("flash", help="the dongle's flash dump")
    d.set_defaults(run=dongle)
    k = sub.add_parser("keyboard", help="a trace of our keyboard firmware against the keyboard's vendor firmware")
    k.add_argument("ours", help="emu-vendor.py trace of our keyboard firmware")
    k.add_argument("dump", help="the keyboard's vendor firmware 1.13 (work/emu-vendor/kbd-113-bankA.bin)")
    k.set_defaults(run=keyboard)
    args = ap.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
