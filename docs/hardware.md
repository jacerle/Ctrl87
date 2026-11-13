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

- **Main SoC: `RDM8312B4` (confirmed by package marking, 2026-11-01).** QFN/LQFP with about 48 pins, reference
  `U2`, vendor logo "R" in a circle (the RDM solution house, rdmctmzt.com). Second line `N26MAY26`
  (lot/date code). This matches the firmware project path `apps/RDM8312B4_C87/...`.
  - The part is branded by the vendor. The die underneath is **unknown**. The firmware strings `Apus NimBLE`,
    `gx_nor_sync()` and `gxbb_transport_pool` point to a NationalChip (国芯) BLE SoC (hypothesis).
  - No public datasheet or SDK has been found for `RDM8312B4`.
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
| `0x00004000`–`0x00004FFF` | Mask-ROM routines called by the bootloader and the app (e.g. CRC-32 at `0x4AD8`) | Confirmed (call targets) |
| `0x10000000`–`0x10000FFF` | SRAM instruction alias of `0x20000000`. The ROM loads the flash bootloader (`BINH`) here. | Confirmed (bootloader disassembly, 2026-11-13) |
| `0x10002000`+ | SRAM copy of the first `hdr[0x1C]` bytes of the active bank (`0xC1E0` for 1.13): the 64-byte `ABIN` header, then the payload. The same bytes appear at `0x20002000` (data) and `0x30002000` (code). | Confirmed (bootloader, app reset code) |
| `0x10002040` | CLIC vector table (`mtvt`). Entries point to `0x3000xxxx` (SRAM) or `0x1300xxxx` (flash). | Confirmed (reset code) |
| `0x10002180` | Reset handler = `ABIN` entry `hdr[0x14]`. It sets `gp`, `mtvec`, `mtvt`, `sp`, then jumps to `0x3000269A`. | Confirmed |
| `0x30002000`+ | Where the SRAM-resident code runs (vector entries, e.g. `0x300023C0`; the reset handler's jump). | Strongly supported: the two banks differ from offset `0x4C`, and this code runs before any flash remap, so it cannot be fetched from raw flash |
| `0x13000000`+ | Flash XIP window, raw flash offsets (the bootloader reads `0x13000000` + bank offset). The app's flash-resident code and read-only data live at `0x13002000` + image offset. | Confirmed |
| `0xF0200000` | Address remap unit: an enable mask at `+0`, then 8 entries of 12 bytes (virtual base, physical base, size). Early init (`0x3000275C`) maps virtual `0x13002000`, size `0x76000`, to bank index (`hdr[0x38]` / `0x76000`) × `0x76000` above it, so bank B (`0x78000`) appears at `0x13002000`. | Confirmed (disassembly); register meaning inferred from use |
| `0x20000000`–`~0x20028000` | SRAM. `gp = 0x2000E1E0` (= end of the copy), initial `sp = 0x20027F00` (fw 1.13). | Confirmed (reset code), size is a hypothesis |
| `0xE0004000`, `0xE000BFF8` | CLINT `mtimecmp` / `mtime` | Strongly supported |
| `0xE0800000` | CLIC | Hypothesis (constant present) |
| `0xA1000000`, `0xA1000100` | SPI flash controller and its XIP configuration (used by the bootloader) | Confirmed (bootloader) |
| `0xB0700000` | Boot/system block: `+4` holds the ROM's boot source and UART number | Supported (stage-2 loader) |
| `0xB0730100` | Pad configuration, one word per pin (`+4·pin`). The kscan setup clears bit 15 on matrix pins. | Supported (app); bit meaning unknown |
| `0xB0800000` | **Key-scan controller (`kscan`)**: configuration at `+0x04`–`+0x38`, enable bit 0 of `+0x28`, row status words from `+0x3C`, a second block at `+0x1004`–`+0x103C`. Interrupt 45. | Confirmed (app `kscan` driver) |
| `0xB0900000`, `0xB0910000` | **Pinmux**, one word per pin (`+4·pin`, pins 0–44). `0xB0910000`: function in bits 2:0; value 4 selects an extended function, which is then in bits 7:0 of `0xB0900000`. Driver function codes ≥ 8 mean extended function (code − 8). | Confirmed (app pinmux function `0x1301091C`) |
| `0xB2000000` | **USB device controller, Synopsys DWC2 (DesignWare HS OTG)**. The driver uses DCTL `+0x804`, DSTS `+0x808`, PCGCCTL `+0xE00`, and compares GSNPSID `+0x40` with `0x4F54300A`–`0x4F54430A`. | Confirmed (app USB driver) |
| `0xB2100000` | USB wrapper/PHY control: `+4` is written `0x102`/`0x103` around suspend and resume | Supported; meaning unknown |
| `0xA0200000`, `0xB0300000`–`0xB0600000`, `0xB0A00000`–`0xB0D00000`, `0xB2200000`, `0xB4000000`–`0xB4230000`, `0xB5000000`, `0xF0000000` | Peripheral register blocks (frequent `lui` bases). Not yet identified. | Hypothesis |

So the image is linked for two places at once: the first `hdr[0x1C]` bytes for SRAM at `0x30002000` (and `0x1000`/`0x2000`
aliases), the rest for flash at `0x13002000`. Calls between the two use `auipc` with a `0x1D000000` distance.

**Address correction (2026-11-13).** The Ghidra project used until then (now `work/ghidra-v1-payload`) imported the payload
*without* its header at `0x10002000` and mirrored it at `0x30002000` and `0x4D002000`. All app code addresses in older notes
come from that project. To convert one, take the low 24 bits, subtract `0x2000`, and add `0x40`. That gives the image offset.
If the offset is below `hdr[0x1C]` (`0xC1E0`), the runtime address is `0x30002000` + offset; otherwise it is `0x13002000` +
offset. Examples: the old `reset_handler` at `0x10002140` is image offset `0x180` (it is the one SRAM function entered through the
`0x1000` alias, at `0x10002180`); the old `FUN_10024cde` is
image offset `0x22D1E` = `0x13024D1E`. The old `0x4D00xxxx` call targets were SRAM functions seen from flash code with the wrong
PC (`0x4D…` − `0x1D000000` = `0x30…`). Constants that are not PC-relative (peripheral and RAM addresses, `0x1300xxxx` data
pointers, vector entries) were always right. The new project `work/ghidra` (`tools/run-ghidra.sh --import`) uses the layout
above.

### Key matrix (from the app's `kscan` configuration, fw 1.13)

The keys are scanned by the hardware `kscan` block, not by software GPIO polling. Its configuration is a 20-byte structure at
flash `0x130490D0` (image offset `0x470D0`), passed to the `kscan` init function `0x13032176` from the main function:

- Mode 0: a plain row × column matrix. (Another mode with N(N−1)/2 keys on N lines exists in the driver but is not used.)
- **7 rows** on pins **38, 37, 34, 32, 31, 30, 29** (row 0 first), pinmux codes `0x3A`–`0x40`.
- **16 columns** on pins **16, 11, 10, 14, 15, 26, 27, 28, 18, 19, 20, 21, 13, 12, 1, 0** (column 0 first). Columns 0–7 get pinmux
  codes `0x26`–`0x2D`; columns 8–15 get function 2.
- The interrupt handler (`0x13032020`) reads one status word per row (bit = column), and reports **scan code = row × 16 + column**
  to a callback (`0x30007C6A`), which maps it to the vendor's logical 6 × 21 key table ([layout.md](layout.md)).
- Pin numbers are the SoC's pad numbers as used by the pinmux (0–44). They are not yet matched to the PCB, and the row/column
  roles (which side drives) are inferred from the driver's names and loops only.

## USB controller: Synopsys DWC2 (confirmed)

The firmware contains the standard DWC2 core-reset and identification logic:
- It compares `GSNPSID` against `0x4F54300A` and `0x4F54430A` (core versions 3.00a and 4.30a).
- It writes `GRSTCTL` (offset `0x10`) bit 0 `CSFTRST` and waits for bit 29 `CSFTRSTDONE`, which is required from core 4.30a.
- It uses the OUT endpoint registers at offset `0xB00`.

The functions are at `0x3000664C`, `0x300091D0` and `0x1300E2CC` (vendor v1.13, current Ghidra layout; the old project had
`0x3000660C`, `0x30009190` and `0x3000E28C`, which convert to these as described under Memory map).

Consequence: Rust's `embassy-usb-synopsys-otg` (used by STM32 and ESP32-S2/S3), Zephyr's
`udc_dwc2`, and TinyUSB/CherryUSB DWC2 ports are all candidate drivers.

**Register base `0xB2000000`** (confirmed 2026-11-13): both USB start-up paths (`0x13011122`, `0x13028854`) pass a
configuration structure that starts with `0xB2000000`. The suspend recovery (`0x130299A6`) then clears PCGCCTL bit 0, pulses
DCTL bit 0 (remote wakeup) while DSTS bit 0 (suspended) is set, and writes `0x103` to `0xB2100004`.

Still unknown:
- the PHY, and what `0xB2100000` controls;
- the FIFO sizes;
- the interrupt number.

The core runs at **high speed** (confirmed 2026-11-13: Linux logs `new high-speed USB device` for `36b0:2009`).
That is needed for 8 kHz polling.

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
- One diode per key (`D4`, `D6`, `D7`, …), so a **diode key matrix**, which RMK supports directly. The firmware scans it with a
  hardware key-scan block, 7 × 16 (see [Key matrix](#key-matrix-from-the-apps-kscan-configuration-fw-113)).
- One 4-pad SMD LED per key (`LED19`, `LED38`, …). Probably addressable RGB (hypothesis).
- A **flat flex cable** between two FPC connectors, labelled something like `CON2`/`CON3`. The
  main PCB is probably connected to a second board, such as the display module or a board with the SoC, USB and battery. Unverified.
- A **2×5 pin header** in a cutout near the FPC connector. Same form factor as common JTAG/SWD
  headers, but it may just be the display or board-to-board connector.
- A row of **four small round gold pads** below the lower FPC connector. These are candidate test points (programming/UART?). Unverified.
- Small power parts nearby: transistors `Q5`/`Q6`, inductor `L7`, tantalum capacitors.

## PCB (user's own photos, 2026-11-01)

Photos are in `work/photos/` (not committed). Some had to be rotated to read the silkscreen.

### Main PCB (bottom/hot-swap side)

- PCB marking: `C87-SMARGBKC-8K-RDR-XDW-20260513-V02`, partly readable.
- **SoC `U2` = `RDM8312B4`**, near the top edge (see [SoC](#soc)).
- **Crystal `Y1`: 24.000 MHz** (marked `RJH 24.000M`), next to the SoC. Load capacitors `C13`/`C14`.
- **`RF1`** label at the board edge next to the SoC. Probably the antenna feed or matching network (hypothesis).
- **Programming header `JP1` (1×6 plated through-holes, unpopulated). Labels confirmed:**

  | Pin | Label |
  |---|---|
  | 1 | `3V3` |
  | 2 | `GND` |
  | 3 | `RST` |
  | 4 | `BOOT` |
  | 5 | `RX` |
  | 6 | `TX` |

- **Unpopulated push-button footprint labelled `BOOT`**, a 2-pad SMD switch next to `JP1`, with
  resistors `R13`–`R15` nearby. So the board was designed for a "hold BOOT at reset" entry. It starts a USB loader
  (see [`JP1` behaviour](#jp1-behaviour-confirmed-2026-11-13)).
- Together, this is an **in-system-programming interface**: hold `BOOT` while toggling `RST`. It is
  **not** SWD/JTAG. The loader it starts talks **USB**, not UART (see below).

- **SOP-8 `U4`:** **not flash.** It sits with a 3.3 µH inductor (`L5`, marked `3R3`), a feedback
  divider (`RA7`–`RA10`), `CA1`/`CA2` and a diode, so it is a **DC-DC converter**, e.g. a boost for the LEDs (hypothesis).
- No separate SPI flash chip has been seen. The flash is probably inside the SoC package (hypothesis).
- **Two FPC connectors.** One goes to the USB/power daughterboard (`CON1` there).
- **Bare copper test pads:** a group of 5 next to the right-hand FPC connector, and about 7 next to the lower FPC connector.

### `JP1` behaviour (confirmed 2026-11-13)

- **`RST` (pin 3) is active low.** Shorting it to `GND` (pin 2) for ~0.3 s resets the SoC: USB disconnects and the
  keyboard re-enumerates about 1 s later. This is the way to reboot the chip without unplugging the batteries.
- **`BOOT` (pin 4) held at `GND` during the reset starts a USB loader** instead of the app. The LEDs stay off, and the
  host sees:
  - VID:PID `a700:0002`, `bcdDevice` `0x0110`, manufacturer `X`, product **`X-Loader`**, serial `0001`;
  - high speed, one vendor-specific interface (`0xFF/0x00/0x00`) with bulk OUT `0x07` and bulk IN `0x81` (512 bytes).
- Releasing `BOOT` and tapping `RST` again returns to the vendor app (`36b0:2009`, firmware 1.13).
- The UART pins stayed silent (0 bytes on pin 5 and pin 6 at 115200) on a normal reset and in loader mode.
- Neither the loader strings nor its VID/PID occur in the vendor images. The loader is therefore in mask ROM or in the
  boot stage (flash `0x0000`–`0x2000`). Its protocol, and whether it can read flash, are **unknown**.
- **VID `0xA700` is NationalChip's boot-ROM USB VID (confirmed).** NationalChip's USB download tool `bootx`, published
  as Apache-2.0 source in Rokid's YodaOS
  ([`framework/libs/ota/bootx/usb_slave.hpp`](https://github.com/yodaos-project/yodaos/blob/v9.x/framework/libs/ota/bootx/usb_slave.hpp)),
  defines `LEO_VID 0xa700` / `LEO_PID 0x0001` for the LEO chips (GX8008/GX8010/GX8012). They enter USB boot by holding a BOOT
  button at power-on. Our PID `0x0002` and the "X-Loader" string appear in no public source. A newer ROM generation
  of the same loader family is likely (hypothesis). This supports both the NationalChip-die hypothesis and a **mask-ROM** loader.
- The `0x0001` protocol, as `bootx` implements it (summary in our own words; untested on `0x0002`):
  - Framing: USB mass-storage "bulk-only" wrappers on a vendor-class interface. A 31-byte command wrapper
    (`USBC` signature, fixed tag, data length, direction, up to 16 command bytes, first byte = opcode) goes out, and
    a 13-byte status wrapper (`USBS`) comes back.
  - ROM opcodes: `0xE0` get info (an 8-byte header with version and length, then that many bytes), `0xE1` get
    status (32-bit word), `0x2A` write (used to upload stage 1), `0xE3` run, `0xE2` exit.
  - Stage 1 is a 32 KiB RAM image whose last 8 bytes hold a CRC-32 of the rest. After run, the device re-enumerates.
    Stage 1 then loads a vendor stage-2 blob (`0xF1`/`0xF2`), and stage 2 takes text commands (`0xF0`) such as a flash
    dump, erase and download.
  - **The ROM itself has no flash-read command.** A dump needs code uploaded to RAM. The vendor stage-1/stage-2 blobs are not
    public. Code of our own would also work, if the ROM checks only the CRC (unknown: whether it requires a signature).
- libre-gxdl ([matu6968/libre-gxdl](https://github.com/matu6968/libre-gxdl)) is UART-only, for set-top-box chips.
  It does not apply here.
- **Tested 2026-11-13:** our loader accepts the 31-byte `USBC` frames for GET_STATUS (`0xE1`) and GET_INFO (`0xE0`) on bulk
  OUT, but sends nothing back on bulk IN (2 s timeout). It stays enumerated.
- **The chip family is NationalChip "Sagitta" (GX831X), and NationalChip's current `bootx` targets exactly our loader
  (confirmed by static analysis, 2026-11-13).**
  - NationalChip's Sagitta keyboard/mouse SDK docs
    ([DFU page](https://document.nationalchip.com/software/sagitta/private/键鼠方案应用开发手册/doc/ota/dfu/)) describe our
    image format exactly. The 64-byte `ABIN` app header has magic, header version, build time, payload size, payload CRC, jump entry,
    load offset/size/address, `bin_boot_ver`, reserved words and a header CRC. The flash layout is: 4 KiB bootloader at
    `0x0`, 4 KiB `bootenv` at `0x1000`, app bank A at `0x2000`, app bank B in the upper half, and a kv area at the end. The ROM loads
    the flash bootloader into SRAM. The bootloader reads `bootenv` and boots the valid bank with the higher `bin_boot_ver`.
    The Sagitta OTA frames (`FF 64` start, `FF 68` data, `FF 70` status, 4096-byte chunks) match
    [update-protocol.md](update-protocol.md).
  - `bootx` v1.13.9 (2026-08-31, Windows x64, `bootx_v1.13.9.zip`, SHA-256
    `f7343264fbb5406f9e54a88c43f62c52efc64ddbbb48720e8ffd100bd5a54ca9`) is published on NationalChip's public share
    `http://yun.nationalchip.com:10000/l/IF2mba`, next to `GXDownloader_v4.4.2.zip`. It keeps its symbols. Its device filter
    `is_interesting()` matches **VID `0xA700`, PID `0x0002`**. A separate HID transport looks for `a700:0003`.
    Its changelog lists Sagitta UART and USB download support (e.g. v1.12.9, 2025-11-04: "fix Sagitta USB download failure").
    Machine list: `leo`, `leo_mini`, `grus`, `fornax`, `gx8303b`, `lynx`, plus `auto` (Aquila, Apus, Sagitta).
  - Its `PosixUsbSlave::GetStatus` builds the same 31-byte frame we sent, byte for byte. It waits for the 4-byte answer with
    no timeout, and then for the 13-byte CSW.
  - That CBW path (`Boot::SendBoot`) serves only the LEO/Grus chips. The Sagitta uses a separate, unframed ASCII protocol on the same
    bulk endpoints ([xloader-protocol.md](xloader-protocol.md)). That explains why our CBW frames got no answer.
  - The embedded `sagitta_boot` blob (73,168 bytes, header magic `toob`) is NationalChip's RAM-resident flash tool. Its strings
    include `GET_VERSION`, `GET_CHIPID`, `SPL_CONFIG`, `DOWNLOAD_STAGE2[_XIP]`, a NOR flash part table (P25Q, GD25, W25Q,
    MX25, ZB25, …), and the bootx commands `dump <addr> <len> <file>`, `download`, `flash erase`. A full flash dump is
    therefore a supported, vendor-designed operation on this loader. It runs from RAM. Static analysis of stage 2 shows that the `dump`
    handler does not unlock, erase or program ([xloader-protocol.md](xloader-protocol.md)).
  - We keep vendor binaries in `work/nationalchip/` only (git-ignored).

### USB/power daughterboard (in the case, behind the USB-C port)

- `USB1`: USB-C receptacle. `ESD1`: ESD protection (marked `A7`). `CON1`: FPC to the main PCB.
- **`U7`: `LD1117AG` 3.3 V LDO** (marked `LD1117AG 33ACSLT-S`, SOT-223). Produces the 3.3 V rail, which is also the `3V3` pin on `JP1`.
- **`U6`: `TC118S`** (SOP-8, marked `TC118S CSC41T1`). This is most likely a single-channel brushed **DC motor
  driver** (H-bridge) for the tilt mechanism (`M1`/`M2`). Not checked against a datasheet. The two direction inputs
  must come from the SoC over the FPC.
- `U5` (SOT-23-6, marked **`LP5314`**, confirmed from a close-up photo by the user): function not verified.
  It probably handles battery charging or protection (hypothesis).
- `D7` (marked `K14`): diode. `EC5`: 100 µF 6.3 V bulk capacitor.
- `M1`, `M2`: 2/3-pin connectors to the **two tilt motors**.
- `PH1`, `PH2`: 3-pin battery connectors labelled `B-`, `N`, `B+`. `N` is probably an NTC thermistor.
  There are **two battery packs**. The plugs sit very tightly; the user could not pull them without risking the
  board-side receptacles (2026-11-13). Use `JP1` `RST` to reboot instead.

### Battery

- Two Li-po packs, each printed **4000 mAh** (2 × 4000 = the advertised 8000 mAh), date `202606`.

### Low-risk first probe of the header (done 2026-11-12)

Listen only. Connect **GND** and the board's **TX** to the RX pin of a **3.3 V** USB-UART adapter.
**Do not connect 3V3, RST or BOOT, and do not drive the board's RX.** Then power the keyboard
normally and log at 115200 baud (then other common rates). Both a ROM loader and the vendor app may
print a banner. The app has `printf` strings such as `cpu freq=%d`, `Keybaord Demo App: %s` and
`CPU Exception`. This sends nothing to the chip.

Equipment (arrived 2026-11-12): a CP2102 USB-UART module (3.3 V logic) and a spring-loaded pogo-pin
PCB clip, so nothing has to be soldered into `JP1`. Use [tools/uart-listen.py](../tools/uart-listen.py)
for logging. If the `TX` pin stays silent, try the `RX` pin: the silkscreen may describe the
adapter's side. Connecting only the adapter's RXD there is still listen-only.

**Result (2026-11-12): the vendor application prints nothing (confirmed statically).** Its printf
`FUN_3002f102` is an empty stub: it spills `a1`–`a7` to the stack and returns 0. It is the only
function that receives format strings, with 70 call sites (`C87FormatCallees.java`). `main`
(`0x3002c602`) sends `Keybaord Demo App`, `cpu freq=`, `xip freq=` and the exception dump all through
it. No standard baud-rate constant (9600–2000000) appears as a 32-bit word or as a `lui`+`addi` pair for
115200. So no UART output is expected while the app runs. That matches the measured silence. Any output on `JP1` could only come from the boot stage or a ROM loader.
**Tested 2026-11-13:** there is none on a reset, and none with `BOOT` held. With `BOOT` held, the chip starts a
**USB** loader instead (see [`JP1` behaviour](#jp1-behaviour-confirmed-2026-11-13)).

Photo coverage is now sufficient for the firmware work.
