# CTRL87 open firmware

Rust firmware for the Focus Lab CTRL87 (NationalChip Sagitta SoC, T-Head RV32IMAFC core). The plan and milestones are in
[docs/firmware-plan.md](../docs/firmware-plan.md); the hardware facts it relies on are in [docs/hardware.md](../docs/hardware.md).

**Status: milestone M1, tested on the keyboard 2026-11-13: it enumerates** as an empty HID boot keyboard with the pid.codes
test ID `1209:0001`, at full speed. No key matrix, lighting, display, motor or wireless.

| File | Contents |
|---|---|
| `link.x` | Runs everything from SRAM: code linked for the `0x3000` view, data for the `0x2000` view, loaded through the `0x1000` view |
| `src/rt.rs` | Entry stub, `.bss`, trap loop, critical section, `embassy-time` driver on `mtime`, panic handler |
| `src/soc.rs` | Clock gates, pinmux, GPIO, the safe pin states, the Sagitta-specific USB prelude |
| `src/usb.rs` | Wraps `embassy-usb-synopsys-otg` with the DWC2 core reset and PHY set-up, forces full speed |
| `src/main.rs` | USB device with one HID keyboard interface, run in a busy-polling loop without interrupts |

Build (see [tools/README.md](../tools/README.md#open-firmware-build-and-offline-smoke-test-linux)):

```sh
tools/build-firmware.sh        # -> work/fwbuild/ctrl87-fw-abin.bin
```

Writing the image to the keyboard needs the ROM loader and the user's approval for that specific write
([docs/safety.md](../docs/safety.md)):

```sh
tools/xloader.py write 0x2000 work/fwbuild/ctrl87-fw-abin.bin                     # into bank A
tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes     # way back: vendor 1.13 boots again
```
