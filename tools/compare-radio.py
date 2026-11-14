#!/usr/bin/env python3
"""Compare the radio register writes of our RAM probe with those of the dongle's vendor firmware, both run in
tools/emu-vendor.py. Offline only. Vendor code and traces stay in work/.

Both runs get the same model of the synthesizer's status register 0xB40400A0 (nine reads of 0, then "done" with a
calibration value), so their control flow can match. The compared window starts at the RF init (0xB4030130 = 0 after the
radio clock went on) and ends after the synthesizer calibration (0xB4040080/94/84 cleared). The probe runs its
self-test (`RADIO_SELFTEST` = 2, i.e. `radio cal`), the vendor its own SmartRF start at 2 Mbit/s.

  work/venv/bin/python tools/compare-radio.py work/fwbuild/ctrl87-probe.bin work/fwbuild/ctrl87-probe.nm \\
      work/xloader/dongle-flash-1.bin
"""
import argparse
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
RADIO = "b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108"
STATUS = ["--read-seq", "b40400a0:9:0xda8"]
# The probe's USB start-up needs the DWC2 configuration the keyboard and the dongle report.
DWC2 = ["--set", "0xB2000044=0x02AA9554", "--set", "0xB2000048=0x228F7152", "--set", "0xB200004C=0x09C806E8",
        "--set", "0xB2000050=0xDA10BA20"]


def writes(text):
    return [(int(a, 16), int(v, 16)) for a, v in re.findall(r" W (0x[0-9a-f]+) = (0x[0-9a-f]+)", text)]


def window(seq):
    on = next(i for i, w in enumerate(seq) if w == (0xB06000C0, 0xFB6000A3))
    start = next(i for i in range(on, len(seq)) if seq[i] == (0xB4030130, 0))
    end = next(i for i in range(start, len(seq)) if seq[i] == (0xB4040084, 0) and seq[i - 1] == (0xB4040094, 0)
               and seq[i - 2] == (0xB4040080, 0) and i > start + 300)
    return seq[start:end + 1]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("probe")
    ap.add_argument("nm")
    ap.add_argument("flash", help="the dongle's flash dump")
    args = ap.parse_args()
    sym = next(line.split()[0] for line in open(args.nm) if line.split()[-1:] == ["RADIO_SELFTEST"])
    emu = [sys.executable, "-W", "ignore", os.path.join(HERE, "emu-vendor.py"), args.flash, "--trace", RADIO] + STATUS
    vendor = subprocess.Popen(emu + ["--max-insns", "3200000"], stdout=subprocess.PIPE, text=True)
    probe = subprocess.run(emu + ["--ram", "0x20002980", "--image", args.probe, "--poke", f"{sym}=2@600000",
                                  "--time-scale", "50", "--max-insns", "3000000"] + DWC2,
                           stdout=subprocess.PIPE, text=True).stdout
    vendor = vendor.communicate()[0]
    try:
        v, p = window(writes(vendor)), window(writes(probe))
    except StopIteration:
        sys.exit("radio comparison: a run did not reach the end of the synthesizer calibration")
    for i, (a, b) in enumerate(zip(v, p)):
        if a != b:
            sys.exit(f"radio comparison: write {i} differs: vendor {a[0]:#010x} = {a[1]:#x}, probe {b[0]:#010x} = "
                     f"{b[1]:#x}")
    if len(v) != len(p):
        sys.exit(f"radio comparison: {len(v)} vendor writes, {len(p)} probe writes")
    print(f"radio comparison: the probe's RF set-up and synthesizer calibration write the same {len(v)} registers and "
          "values in the same order as the vendor firmware")


if __name__ == "__main__":
    main()
