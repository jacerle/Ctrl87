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
