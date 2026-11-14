#!/usr/bin/env python3
"""Compare the radio register writes of our RAM probe with those of the dongle's vendor firmware, both run in
tools/emu-vendor.py. Offline only. Vendor code and traces stay in work/.

Both runs get the same models of the status registers the calibrations read (fixed read sequences, the same for every
reading instruction), so their control flow can match; no other radio register is answered as a polled one. The compared window is the whole SmartRF PHY start: from the
radio clock on (0xB06000C0 = 0xFB6000A3) to the engine idle (0xA0208004 = 0), with the RF set-up, the synthesizer and
I/Q calibrations, the engine set-up, the output power and the channel. The probe runs its self-test (`RADIO_SELFTEST` =
2, i.e. `radio cal 2`), the vendor its own SmartRF start at 2 Mbit/s on channel 24.

  work/venv/bin/python tools/compare-radio.py work/fwbuild/ctrl87-probe.bin work/fwbuild/ctrl87-probe.nm \\
      work/xloader/dongle-flash-1.bin
"""
import argparse
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
RADIO = "b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0200200,a0208000-a0208020,b070002c-b0700030"
# Status registers the calibrations wait on or compare: the synthesizer's done flags with a value, the I/Q measurement's
# done bit, and the I/Q comparator bits.
STATUS = ["--read-seq", "b40400a0:9:0xda8", "--read-seq", "b40400cc:3:0x8", "--read-seq", "b4040264:5:0x3"]
# The probe's USB start-up needs the DWC2 configuration the keyboard and the dongle report.
DWC2 = ["--set", "0xB2000044=0x02AA9554", "--set", "0xB2000048=0x228F7152", "--set", "0xB200004C=0x09C806E8",
        "--set", "0xB2000050=0xDA10BA20"]


def writes(text):
    return [(int(a, 16), int(v, 16)) for a, v in re.findall(r" W (0x[0-9a-f]+) = (0x[0-9a-f]+)", text)]


def window(seq):
    start = next(i for i, w in enumerate(seq) if w == (0xB06000C0, 0xFB6000A3))
    end = next(i for i in range(start, len(seq)) if seq[i] == (0xA0208004, 0))
    return seq[start:end + 1]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("probe")
    ap.add_argument("nm")
    ap.add_argument("flash", help="the dongle's flash dump")
    args = ap.parse_args()
    sym = next(line.split()[0] for line in open(args.nm) if line.split()[-1:] == ["RADIO_SELFTEST"])
    emu = [sys.executable, "-W", "ignore", os.path.join(HERE, "emu-vendor.py"), args.flash, "--trace", RADIO,
           "--no-answer", RADIO] + STATUS
    vendor = subprocess.Popen(emu + ["--max-insns", "3200000"], stdout=subprocess.PIPE, text=True)
    probe = subprocess.run(emu + ["--ram", "0x20002980", "--image", args.probe, "--poke", f"{sym}=2@600000",
                                  "--time-scale", "50", "--max-insns", "3000000"] + DWC2,
                           stdout=subprocess.PIPE, text=True).stdout
    vendor = vendor.communicate()[0]
    try:
        v, p = window(writes(vendor)), window(writes(probe))
    except StopIteration:
        sys.exit("radio comparison: a run did not reach the end of the SmartRF start")
    for i, (a, b) in enumerate(zip(v, p)):
        if a != b:
            sys.exit(f"radio comparison: write {i} differs: vendor {a[0]:#010x} = {a[1]:#x}, probe {b[0]:#010x} = "
                     f"{b[1]:#x}")
    if len(v) != len(p):
        sys.exit(f"radio comparison: {len(v)} vendor writes, {len(p)} probe writes")
    print(f"radio comparison: the probe's SmartRF start writes the same {len(v)} registers and values in the same "
          "order as the vendor firmware")


if __name__ == "__main__":
    main()
