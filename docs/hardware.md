# Hardware

Nothing here comes from opening the keyboard yet. Everything is derived from USB enumeration,
the vendor web driver, and static analysis of the vendor firmware v1.13.

## Product

| Item | Value | Source |
|---|---|---|
| Model | Focus Lab CTRL87 ("C87" internally) | Product page, web driver |
| Connectivity | USB wired, 2.4 GHz (dongle), Bluetooth LE | Product page, firmware strings |
| Polling | "Dual 8K" | Product page; web driver classifies it as an "8K keyboard" |
| Extras | 16×12 dot-matrix display, motorised tilt (7–20°), RGB/logo/side lights, 8000 mAh battery | Product page, web driver |

## USB identity (confirmed, read from Windows PnP)

- VID `0x36B0`, PID `0x2009`, `bcdDevice` `0x0113` (= firmware 1.13), product string `Ctrl 87`.
- Composite device with three HID interfaces:
  - MI_00: keyboard (boot keyboard).
  - MI_01: vendor-defined (configuration/OTA channel).
  - MI_02: mouse, system control, consumer control, NKRO keyboard, and a vendor collection.
- The 2.4 GHz dongle is PID `0x2002`. The web driver lists it as "C87 2.4G Dongle".

## SoC

- **Hypothesis: a NationalChip (国芯) "Apus" BLE SoC.** Evidence:
  - The firmware strings `Apus NimBLE`, `gx_nor_sync()` and `gxbb_transport_pool`. `gx` is NationalChip's prefix.
  - The vendor project path `apps/RDM8312B4_C87/...`.
  - No public datasheet or SDK has been found.

  Confirm by reading the chip marking when the case is opened.
- **CPU core: T-Head XuanTie RV32, most likely E906/E907 (hypothesis, strong).** Evidence:
  - The reset code executes `0x0100000B`, the T-Head `th.icache.iall` encoding.
  - There are thousands of instructions in the custom-0 opcode space, i.e. XThead extensions. Ghidra's stock RISC-V language shows them as `custom0*`.
  - `mtvec` is set to mode 3 (CLIC) and the vector table is written to CSR `0x307` (`mtvt`).
  - The code uses CLINT-style timer registers at `0xE0004000`/`0xE000BFF8` and a CLIC at `0xE0800000`. This matches the XuanTie E9xx system map.
- **RTOS/stacks in the vendor firmware:**
  - RT-Thread (`RT-Thread Team.`, `RTT HID-Device`)
  - Apache NimBLE host
  - "SmartRF" 2.4 GHz stack (`srf_init`)
  - EasyFlash-style key-value storage (`ef_port_*`, `kvs_*`)

## Memory map

| Address | What | Status |
|---|---|---|
| `0x10000000`–`0x10001FFF` | Boot stage (8 KiB). Not part of the update file. | Hypothesis: the app's load address is `0x10002000`. |
| `0x10002000` | Application image (ABIN payload) in flash | Confirmed (ABIN header load address) |
| `0x10002000` | CLIC vector table (`mtvt`) | Confirmed (reset code) |
| `0x10002140` | Reset handler | Confirmed (sets `gp`, `mtvec`, `mtvt`, `sp`) |
| `0x30000000`+ | Flash alias used for instruction fetch. Function pointers and vector entries point here (e.g. `0x300023C0`). | Strongly supported |
| `0x13000000`+ | Flash alias used for read-only data (strings at `0x1304xxxx`) | Strongly supported |
| `0x20000000`–`~0x20028000` | SRAM. `gp = 0x2000E1A0`, initial `sp = 0x20027EC0`. | Confirmed (reset code), size is a hypothesis |
| `0xE0004000`, `0xE000BFF8` | CLINT `mtimecmp` / `mtime` | Strongly supported |
| `0xE0800000` | CLIC | Hypothesis (constant present) |
| `0xA0200000`, `0xB0300000`–`0xB0D00000`, `0xB2000000`–`0xB2200000`, `0xB4000000`–`0xB4230000`, `0xB5000000`, `0xF0000000` | Peripheral register blocks (frequent `lui` bases). Not yet identified. | Hypothesis |

The reset code runs at `0x10002140` and computes `gp` and `sp` PC-relatively. It then jumps
into the `0x3000xxxx` alias. So the image is linked for the aliases, and the boot stage
enters it through the `0x1000xxxx` view.

## USB controller: Synopsys DWC2 (confirmed)

The firmware contains the standard DWC2 core-reset and identification logic:
- It compares `GSNPSID` against `0x4F54300A` and `0x4F54430A` (core versions 3.00a and 4.30a).
- It writes `GRSTCTL` (offset `0x10`) bit 0 `CSFTRST` and waits for bit 29 `CSFTRSTDONE`, which is required from core 4.30a.
- It uses the OUT endpoint registers at offset `0xB00`.

The functions are at `0x3000660C`, `0x30009190` and `0x3000E28C` (vendor v1.13).

Consequence: Rust's `embassy-usb-synopsys-otg` (used by STM32 and ESP32-S2/S3), Zephyr's
`udc_dwc2`, and TinyUSB/CherryUSB DWC2 ports are all candidate drivers.

Still unknown:
- the register base address;
- whether the core runs in high speed (needed for 8 kHz polling) and with which PHY;
- the FIFO sizes.

## Key combinations (printed quick-start card)

The card in the box (Korean text) lists:

| Combo | Card text | Meaning |
|---|---|---|
| Fn + Shift + I | 원클릭 웹 드라이버 실행 | "One-click web driver launch". Opens the vendor web driver. |
| Fn + (key drawn with a red mark) | 키 입력 맵핑 기능 ON / OFF | "Key input mapping ON/OFF". Exact key and function unclear from the drawing. |

The power switch (slide type) is under the magnetic cover next to the display.

Firmware cross-check: the web-driver URL `https://focuslab.rdmctmzt.com/` is referenced from the
main key-event handler `FUN_10007fca` (`0x10008178`). That fits a shortcut that opens or types the
URL. **Neither combo is a bootloader or recovery mode.** The firmware also logs
`"ESC Switch_Mode USB"` in its power-up mode selection, which suggests that holding Esc at power-on
forces wired mode (hypothesis). That logic is in the application, so a custom firmware would replace it too.

## PCB (from a third-party video screenshot, low resolution)

Main PCB, top side, partial view. The SoC is not visible. Observations:

- White solder mask. Hot-swap sockets.
- One diode per key (`D4`, `D6`, `D7`, …), so a **diode key matrix**, which RMK supports directly.
- One 4-pad SMD LED per key (`LED19`, `LED38`, …). Probably addressable RGB (hypothesis).
- A **flat flex cable** between two FPC connectors, labelled something like `CON2`/`CON3`. The
  main PCB is probably connected to a second board, such as the display module or a board with the SoC, USB and battery. Unverified.
- A **2×5 pin header** in a cutout near the FPC connector. Same form factor as common JTAG/SWD
  headers, but it may just be the display or board-to-board connector.
- A row of **four small round gold pads** below the lower FPC connector. These are candidate test points (programming/UART?). Unverified.
- Small power parts nearby: transistors `Q5`/`Q6`, inductor `L7`, tantalum capacitors.

## PCB (user's own photos, 2026-11-01, bottom side of the main PCB)

The photos show the hot-swap side of the main PCB. The silkscreen is upside down in the photos, so the
crops were rotated 180° to read it. Photos are in `work/photos/` (not committed).

- PCB marking along the top edge: something like `C87-SMARGBKC-8K-RDR-XDW-2025061x-V02`, only partly readable.
- **Programming header (1×6 plated through-holes, unpopulated), next to a QFN package near the top edge:**

  | Pin (in silkscreen order) | Label | Confidence |
  |---|---|---|
  | 1 | `3V3` | high |
  | 2 | `GND` | high |
  | 3 | `RST` (or `NRST`) | medium |
  | 4 | `BOOT` | medium |
  | 5 | `RX` | high |
  | 6 | `TX` | high |

  This is a typical **UART in-system-programming header**: hold `BOOT` while toggling `RST` to enter a
  ROM serial bootloader, then talk over `RX`/`TX`. It is **not** SWD/JTAG. Whether the ROM loader can
  *read* flash, and what protocol it uses, is unknown. NationalChip's set-top-box SoCs use a serial
  ROM boot protocol ("gxdl"; open reimplementation:
  [matu6968/libre-gxdl](https://github.com/matu6968/libre-gxdl)) that can dump flash. Whether the
  CTRL87's chip uses the same protocol is **unverified**.
- **QFN (~5×5 mm) next to the header:** probably the main SoC, since the header is next to it. The marking is
  not readable in the current photos (too dark/soft). No crystal or antenna has been identified next to it yet.
- **SOP-8 `U4`:** **not flash.** It sits with a 3.3 µH inductor (`L5`, marked `3R3`), a feedback
  divider (`RA7`–`RA10`), `CA1`/`CA2` and a diode, so it is a **DC-DC converter**, e.g. a boost for the LEDs (hypothesis).
- **Two FPC connectors.** The cable from one leads off the board, probably to a second board with USB-C and the battery.
- **Bare copper test pads:** a group of 5 next to the right-hand FPC connector, and about 7 next to the lower FPC connector.

### Low-risk first probe of the header (not done yet; needs the user's approval)

Listen only. Connect **GND** and the board's **TX** to the RX pin of a **3.3 V** USB-UART adapter.
**Do not connect 3V3, RST or BOOT, and do not drive the board's RX.** Then power the keyboard
normally and log at 115200 baud (then other common rates). Both a ROM loader and the vendor app may
print a banner. The app has `printf` strings such as `cpu freq=%d`, `Keybaord Demo App: %s` and
`CPU Exception`. This sends nothing to the chip.

Photos still needed:
1. the QFN marking, sharp, with light at a low angle from the side;
2. the header labels 3 and 4, sharper;
3. the PCB edge around the QFN (looking for an antenna and a crystal);
4. the board(s) at the other end of the FPC cables, especially the one with USB-C.
