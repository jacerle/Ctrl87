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

## 2.4 GHz dongle USB identity (confirmed, read from Linux sysfs, 2026-11-14)

Read without opening the device (`/sys/bus/usb/devices/<port>/descriptors` and each interface's `report_descriptor`), with
the keyboard running our firmware, so the radio link was idle.

- VID `0x36B0`, PID `0x2002`, `bcdDevice` `0x0102`, manufacturer `RDMCTMZT`, product `wireless 2.4G Dongle`, serial
  `199712170414` (the same serial string as the keyboard's vendor firmware). The image 1.05 has a static device descriptor
  with `bcdDevice` `0x0105` (file offset `0x7F68`) and the product string `Ctrl 87 2.4G` (confirmed). So `bcdDevice` *is*
  the firmware version, as on the keyboard, and this dongle runs an older firmware than 1.05 (confirmed by the flash dump:
  the installed image's descriptor has `bcdDevice` `0x0102`, see
  [Dongle flash and installed firmware](#dongle-flash-and-installed-firmware-dump-2026-11-14)).
- **High speed** (480 Mbit/s), `bDeviceClass` `0xEF/0x02/0x01` (IAD class codes, although there is no IAD), bus powered,
  remote wake-up, 100 mA, one configuration.
- Three HID interfaces, each with one interrupt IN and one interrupt OUT endpoint, all at `bInterval` 1 (125 µs, 8 kHz):

  | Interface | Class | Endpoints | Report descriptor | Content |
  |---|---|---|---|---|
  | 0 | HID boot keyboard (`03/01/01`) | IN `0x81`, OUT `0x07`, 64 bytes | 68 bytes | Standard 8-byte boot keyboard report, LED output report. No report IDs. |
  | 1 | HID (`03/00/00`) | IN `0x82`, OUT `0x08`, 32 bytes | 34 bytes | Usage page `0xFF60`, usage `0x61`; 32-byte input (usage `0x62`) and output (usage `0x63`). These are the usage page and usages of QMK's raw HID (used by VIA). |
  | 2 | HID boot mouse (`03/01/02`) | IN `0x83`, OUT `0x09`, 64 bytes | 211 bytes | Report IDs: `2` mouse (8 buttons, X/Y, wheel, AC Pan, 8 bits each); `3` system control (16-bit usage); `4` consumer control (16-bit usage up to `0x2A0`); `6` NKRO keyboard (modifiers + a 240-bit bitmap for usages `0x00`–`0xEF`, LED output); `0x3F` vendor page `0xFF00` usage 1, 63-byte input and output. |

- The endpoint numbers follow the same one-way pattern as the keyboard's DWC2 core (IN 1–3, OUT 7–9), which suggested the same
  USB IP. Confirmed since: the dongle's mask ROM answers `ID` with `Sagitta`
  ([Dongle flash and installed firmware](#dongle-flash-and-installed-firmware-dump-2026-11-14)).
- Linux binds `usbhid` to all three interfaces. The hidraw nodes are root-only on this host (no udev rule).
- **The web driver's channel to the dongle is interface 1** (`0xFF60`/`0x61`), with report ID `0` and 32-byte reports
  (confirmed, driver: its device list keeps `0xFF60`/`0x61` collections, and dongle PIDs use 33-byte writes including the
  report ID). The driver uses the `0xFF00`/1 filter only for the keyboard-iap boot device `0x36B0:0x33FF`. Dongle 1.05
  ignores OUT data on interface 2: it re-arms the endpoint and drops the data, and SET_REPORT is only acknowledged
  (confirmed, static). An earlier note here guessed report `0x3F` on interface 2; that was wrong.
- All three report descriptors are byte-identical to the ones in the image 1.05 (file offsets `0x11940`, `0x11AC0`,
  `0x119C0`); the device descriptor and product string are not (see above).

### Dongle firmware (static analysis of image 1.05, 2026-11-14)

Ghidra project `work/ghidra-dongle`. All addresses are for 1.05. The installed firmware (`0x0102`) is compared with 1.05
[below](#installed-firmware-0x0102-compared-with-105-static-2026-11-14).

**Image layout (confirmed):**
- The whole file sits in flash bank A, at flash offset `0x2000` (XIP `0x13002000`), as on the keyboard.
- The first `0x8B80` bytes are copied to SRAM at `0x10004000`, with the aliases `0x20004000` (data) and `0x30004000` (code).
- `gp` = `0x2000CB80`; the initial `sp` = `0x20027F00`, the same SRAM top as the keyboard.

**Flash layout implied by the code:**

| Flash offset | Content | Status |
|---|---|---|
| `0x00000`–`0x02000` | Boot area (`BINH`/`BENV` as on the keyboard); the app never reads it | Confirmed by the dump |
| `0x02000`–`0x20000` | Bank A, `0x1E000` bytes | Confirmed (backup-bank logic, the remap code at `0x300046A8`) |
| `0x20000`–`0x3E000` | Bank B, `0x1E000` bytes | Confirmed |
| `0x3E000`–`0x40000` | Key-value store, 8 KiB (pairing, probably) | Confirmed (the KV functions refuse other addresses) |

- **Flash size:** the app assumes 256 KiB (it clamps lengths to `0x40000`). The flash driver's part table is the SDK's
  generic one (27 parts in 1.05 and `0x0102`), so the part is not derivable from the image. For what the dump and stage 2
  reveal about the part, see [below](#dongle-flash-and-installed-firmware-dump-2026-11-14).
- The installed firmware runs from bank A (dump).
- The vendor OTA into the other bank is described in [update-protocol.md](update-protocol.md#dongle-iap-the-24-ghz-dongle-0x36b00x2002).

**Interface-1 OUT dispatch** (`0x1300E8B4`, confirmed), by the first byte of the 32-byte report:

| First byte(s) | Action |
|---|---|
| `F0` | **Reboot into the ROM USB loader** (handler `0x1300E8B4`, reset sequence at `0x1300E934`), see below |
| `FF`, `F1` | Posted to the OTA queue. Only `FF 64` (START) and `FF 68` (DATA) are handled; `F1` is ignored. |
| `AA D0` | Reply: dongle and link info (the link state, mapped; `4` = connected) |
| `AA D1` | Reply: 24 bytes from a RAM structure (the driver reads the dongle version from it) |
| `CC`, `DD` | Reply `CC CC` + 30 bytes of constant data (probably pairing info; hypothesis) |
| Other `AA xx` | Forwarded **to the keyboard over 2.4 GHz** unconditionally (`0x13010060`–`0x13010126`) |
| Anything else | Forwarded only when the mapped link state is 0 (raw state 3, "failed"); otherwise echoed (`01…` → `01 01 00 0C`). What the states mean is a hypothesis. (Corrected 2026-11-14: an earlier note said "forwarded while the link is up".) |

The `F0` handler does the following:
1. Sends an input report starting `0x80` (the code sets one byte; on the wire it is a full 32-byte report whose other bytes
   are stale buffer content, observed 2026-11-14).
2. Waits about 10 ms and disables interrupts.
3. Runs the shutdown hooks and cleans the D-cache.
4. **Writes 3 to `0xB0700008` and sets CSR `0x7E1` bits 1:0 to `10`**, then spins.

This is the same sequence as the keyboard's `0xF0` handler (`0x130273F8`, see [Reset and boot mode](#reset-and-boot-mode-fw-113-2026-11-13-night)).
It is the dongle's only store to `0xB0700008`. **Tested on the installed firmware (`0x0102`) on 2026-11-14:** it has the
handler too, and the ROM enumerates as `a700:0002` ([below](#dongle-flash-and-installed-firmware-dump-2026-11-14)).

The other interfaces:
- Interface 0: the OUT LED byte is sent to the keyboard over RF.
- Interface 2: OUT data is dropped.
- Messages from the keyboard over RF trigger no reset.
- `F0`, `FF` and `F1` are consumed by the dongle and never reach the keyboard.

**Chip identity:**
- Strings in 1.05 (confirmed): `GX831x KBD-MS-USB-Dongle`, `platform/soc/gx831x/…`, `/SmartRF/GX83xx`, `apps/RDM8312G4_C87`.
- The image has no "Sagitta" string, no eFuse access and no chip-ID check (confirmed).
- **The dongle's mask ROM answers `ID` with `Sagitta` and `INFO` with `01 00 FF FF`, as the keyboard's does** (confirmed
  2026-11-14), so it is the keyboard's chip family. The static evidence pointed the same way:
  - "8312" appears in both project names;
  - the same single mask-ROM call (CRC-32 at `0x4AC0`);
  - the same SRAM top;
  - the same peripheral map (DWC2, SPI flash, remap unit, PMU, pinmux, CLIC);
  - the same `ABIN`/`BINH` boot contract;
  - the same boot-mode register and reset sequence;
  - the same endpoint numbering.
- **Sagitta = GX831x** (confirmed by strings): the remnant of NationalChip's factory test firmware in the dongle's flash prints
  `@@@Sagitta:` messages and lists the parts `GX8310B3`, `GX8312A3`/`B3`/`G`, `GX8313A3`/`B3`/`BA`, `GX8315A2`/`B2`/`G`.
  That the keyboard's `RDM8312B4` is a GX8312B and the dongle's `RDM8312G4` a GX8312G is a hypothesis (from the names only).

### Dongle flash and installed firmware (dump, 2026-11-14)

Read through the ROM loader with the user's approval (procedure and logs in [analysis-log.md](analysis-log.md)). Two dumps:
`0 0x40000` (SHA-256 `8d46244e…b6cf`) and `0 0x80000` (`b5bf29a8…9a8c`, its first 256 KiB identical to the first dump).

- **Flash size: 256 KiB.** Above `0x40000`, every 8 KiB block of the second dump equals the KV block `0x3E000`–`0x40000`.
  Stage 2 causes this: it refuses reads past the size in its part table and resends the last good block
  ([xloader-protocol.md](xloader-protocol.md#flash-dump-stage-2)). So the table size is exactly `0x40000`.
- **Flash part: Puya P25Q21U (`85 40 12`) or Giantec GT25Q20D (`C4 40 12`)** (confirmed 2026-11-14, by elimination):
  - stage 2's probe fails on IDs missing from its table, and the dump worked, so the part is in the table;
  - these two are the only 256 KiB rows.

  Which one is a hypothesis. A 4 KiB `download` took 42 ms, as on the keyboard's Puya P25Q80L (44 ms), so Puya is
  likely.
- **`BINH` is byte-identical to the keyboard's.** At every boot it sets the flash's QE bit if it is clear (`01` for
  `85 40 12`, `31` for `C4 40 12`), as the app does at start-up. Neither writes protect bits.
- **Content** (`tools/abin.py select`, and a scan for erased 4 KiB sectors):

  | Flash offset | Content |
  |---|---|
  | `0x00000`–`0x01000` | `BINH` (bootloader) |
  | `0x01000`–`0x02000` | `BENV`, CRC valid; bank A `0x2000`, bank B `0x20000` |
  | `0x02000`–`0x13D4C` | Bank A: the installed firmware, valid `ABIN` (boots) |
  | `0x13D4C`–`0x14000` | Erased |
  | `0x14000`–`0x26288` | Remnant of NationalChip's factory test firmware (overlaps bank B, whose header is not `ABIN`, so bank B is invalid) |
  | `0x27000`–`0x3E000` | Erased |
  | `0x3E000`–`0x40000` | KV store: records `boot_times` and four `/srf/pair_info` |

- **Installed firmware (bank A header):** build time `0x6A31015E` (2026-06-16 07:55:10 UTC), payload `0x11D0C` bytes,
  `bin_boot_ver` `0x0A31015E` (not the `1` the OTA writes, so probably never updated by OTA; hypothesis), copy length
  `0x86C0` (1.05: `0x8B80`), field `0x34` = `0x00100005` (as in 1.05). Strings: `apps/RDM8312G4/…` (1.05:
  `apps/RDM8312G4_C87`), `Dongle Ver: 1.0.0`, built `Jun 16 2026`, product `wireless 2.4G Dongle`; its device descriptor
  (flash `0x9AC8`) has `bcdDevice` `0x0102`.
- **Factory test remnant:** strings such as `bbt_boot_tool`, `GOLDEN_RF_SUPERLINK_TX`, `GOLDEN_USBOTG_TEST`, `PMU_*_TEST`,
  `FLASH_TEST`, the chip list above and `@@@Sagitta:` messages. That the factory tool erased only the sectors the app
  needed, leaving the rest, is a hypothesis.
- **The pairing lives in the KV store** (confirmed: `/srf/pair_info` records at `0x3E000`+), the area the vendor OTA erases.
- **Written and restored once** (sector `0x30000`, 2026-11-14 09:51 and 10:09). The dongle booted after each step, and the
  full flash equals the backup again ([safety.md](safety.md#24-ghz-dongle-read-path-and-sector-write-and-restore-verified-2026-11-14)).

### Dongle state at the ROM loader's hand-over (RAM probe, 2026-11-14)

Read by our RAM probe, which the loader's stage 1 ran from SRAM (no flash write; log in
[analysis-log.md](analysis-log.md)). Confirmed:

- **Its mask ROM is byte-identical to the keyboard's** (64 KiB from address 0, SHA-256 `c2b759bb…625f`).
- **USB core:** GSNPSID `0x4F54430A` and GHWCFG1–4 `0x02AA9554 0x228F7152 0x09C806E8 0xDA10BA20`, identical to the
  keyboard's. The same one-way endpoints and FIFO size.
- The ROM leaves:
  - sysclk 24 MHz;
  - DCFG `0x08120190` (high speed), GUSBCFG `0x50002C08`, GAHBCFG `0x1`, GCCFG `0`;
  - the USB clock register `0xA0000000`;
  - pinmux of pins 22 and 23 at `0`;
  - `0xB220000C` = `0x88`, `0xB2100004` = `0x103`, `0xB0700010` = `0x000BA110`;
  - `0xB0700004` = 3 and the boot mode 3.
- Our USB start-up (pinmux function 1 on pins 22/23, `0x47` into `0xB220000C`) enumerates at full speed at the ROM's
  24 MHz.

Why the ROM's USB works with pinmux 0 and PHY `0x88` is a hypothesis: either the USB pads bypass the pinmux, or
function 0 is USB too.

### Installed firmware 0x0102 compared with 1.05 (static, 2026-11-14)

Function-level diff of bank A (`0x0102`, Ghidra project `work/ghidra-dongle-0102`) against 1.05. 467 of 585 functions
match exactly in shape, and 68 more by similarity.

- **The same in both (confirmed):**
  - the image layout (copy length `0x86C0`, `gp` `0x2000C6C0`);
  - the flash layout (banks `0x2000`/`0x20000`, `0x1E000` each; KV store `0x3E000`–`0x40000`);
  - the OTA receiver and DFU task, including erasing the KV store after an update;
  - the flash part table (27 parts) and the start-up QE routine, the only status-register write in the app;
  - the report descriptors;
  - the store of 3 to `0xB0700008` and the CSR `0x7E1` write in the `F0` handler (`0x1300E4E8` in `0x0102`).
- **`F0` in `0x0102` adds PMU writes** (confirmed) before the reset: `0xB071002C` = 0, and `0x1300B88A` writes 0, then
  `0xFFFFFFFF`, to `0xB0710010`, `+0x1C`, `+0x20` and `+0x80`. Probably this clears AON wake/status registers (hypothesis).
  The OTA's reset path has the same additions.
- **The `F0` acknowledgement's tail is explained** (confirmed):
  - Vendor IN reports always go out as 32 bytes from a static TX buffer (`0x2000D680`).
  - `F0` overwrites only byte 0 with `0x80`, so the rest is whatever the previous report left there.
  - The previous report was the dongle's unsolicited periodic `AA D0` status report. The main loop sends it about every
    10 s while the link state differs from the last one sent.
  - In that report, bytes 9–12 `b0 36 20 02` are the default VID/PID, and `ef be ad de` is RT-Thread's stack fill
    (`0xDEADBEEF`) left in the uninitialised part of the message (hypothesis for the exact path).
- **`0x0102` answers only `AA D0` locally** (confirmed). It has no `AA D1`, `CC` or `DD` replies and no local echo:
  everything else goes to the RF forward path, or is dropped without a link.
  - Its `AA D0` reply carries the **raw** link state: 0 means connected, failed or never started. 1.05 maps it (connected
    → `4`).
  - So the web driver probably never sees `0x0102` as linked, and it gets no version from `D1` (hypothesis).
  - **What the raw byte shows when the keyboard goes away** (static, 2026-11-18, analysis-log.md): `DISCONNECTED` → 2,
    a reconnect attempt (`CONNECTE_START`) → 2, and a failed attempt (`CONNECTE_FAILED`, at a deadline in the SmartRF
    connect state machine) → **0, the same as connected** [C for the mapping; H that 0102's SmartRF has the deadline
    of 1.05's].
  - **Observed** (2026-11-18 20:44–21:36, analysis-log.md): power switch off → its own `AA D0` with `02` at once,
    still `02` after 7.5 min; on → `AA D0` with `00` at once. A dongle powered up without the keyboard reports **`00`
    (38 min observed)** and sends no `AA D0` when the keyboard then connects (the byte does not change).
- **SmartRF:** the same files and PHY defaults. 1.05 adds a `txen_sync_offset_us` computed in the PHY init and used by the
  link-layer host to shift a timer; `0x0102` lacks it. This is probably the 1.05 note "improve receiver connection / driver
  lag" (hypothesis). 1.05 also logs the CPU and XIP clocks at start.

## SoC

- **Main SoC: `RDM8312B4` (confirmed by package marking, 2026-11-01).** QFN/LQFP with about 48 pins, reference
  `U2`, vendor logo "R" in a circle (the RDM solution house, rdmctmzt.com). Second line `N26MAY26`
  (lot/date code). This matches the firmware project path `apps/RDM8312B4_C87/...`.
  - The part is branded by the vendor. The die is NationalChip **Sagitta** (confirmed 2026-11-13: the boot ROM's `ID`
    command), which NationalChip's own test firmware calls the **GX831x** family (confirmed 2026-11-14, strings in the
    dongle's flash; see [Chip identity](#dongle-firmware-static-analysis-of-image-105-2026-11-14)). The exact part (GX8312B?)
    is a hypothesis.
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
| `0xB0000000` | **Watchdog**, a Synopsys DW_apb_wdt: `CR` `+0x00`, `TORR` `+0x04`, `CCVR` `+0x08`, `CRR` `+0x0C` (restart key `0x76`), `STAT` `+0x10`, `EOI` `+0x14`. Clock ID `0x0B`, interrupt 40. See [Watchdog](#watchdog-stage-2-static-2026-11-16). | Supported (NationalChip's stage 2, 2026-11-16) |
| `0x20000000`–`0x20028000` | SRAM, 160 KiB. `gp = 0x2000E1E0` (= end of the copy), initial `sp = 0x20027F00` (fw 1.13). The bootloader runs from the first 8 KiB (its stack ends just below `0x20002000`) and leaves them unused after the jump; our firmware puts its log ring there. The mask ROM's stack starts at `0x20022D80` (ROM `0x160`). Our crash record (M3 0.17) sits in `0x20027F00`–`0x20028000`, which nothing else uses. | Confirmed (reset code; the end by reading with our console, 2026-11-14: `0x20027F00`–`0x20027FFF` holds random RAM contents, `0x20028000`+ repeats one word, `0x2002FFF0` faults) |
| `0xE0004000`, `0xE000BFF8` | CLINT `mtimecmp` / `mtime` | Strongly supported |
| `0xE0800000` | CLIC: `cliccfg` at `+0`, then 4 bytes per interrupt from `+0x1000`: pending (`+0`), enable (`+1`), attributes (`+2`). The reset code sets attributes 1 on all 64 interrupts and enables interrupt 3. Interrupt 7 = machine timer, 11 = PMU regulator done. | Supported (reset code `0x3000269A`, enable/disable `0x300032DA`/`0x300032F8`) |
| `0xA1000000`, `0xA1000100`, `0xA1001080` | **SPI flash controller**, a DesignWare DWC_ssi: manual registers, its XIP configuration at `+0x100`, and a chip-select control word at `+0x1080`. See [SPI flash controller](#spi-flash-controller-dwc_ssi-2026-11-14). | Confirmed (bootloader); details supported (vendor app) |
| `0xB0700000` | Boot/system block and PMU: `+4` holds the ROM's boot source and UART number; **`+8` is a register kept across a soft reset (boot mode, see [Reset](#reset-and-boot-mode-fw-113-2026-11-13-night))**; `+0x14`, `+0x18`, `+0x20`, `+0x24` hold core-voltage settings | Supported (stage-2 loader, app PMU and reset code) |
| `0xB0710000` | Always-on PMU block: reset/wake reasons (`+0x04`–`+0x0C`), regulator mode `+0xB8` (changed around a `wfi`), handshake `+0x90`; writing 2 to `+0x00` is one of the vendor's reset paths | Supported (app `0x3000730C`, `0x1301AC4C`) |
| `0xB0C00000` | **eFuse/OTP** reader, 32 bytes: chip ID in word 0, PMU trims at bytes 15–24. Clock ID `0x0C`. | Supported (app `0x3000B308`) |
| `0xB0600000` | **Clock controller**: one register per clock ID (source select, dividers, gates), PLL at `+0x14`. See [Clocks](#clock-controller-fw-113-2026-11-13). | Supported (app clock API, 2026-11-13) |
| `0xB0730100` | Pad configuration, one word per pin (`+4·pin`, pins 0–44). Bits 9:8 select the pull for GPIO inputs (`0x300` or `0x100`, see [GPIO](#gpio-and-board-pins-fw-113-2026-11-13)). The pad set-up `0x13010A2C` clears bit 3 on every pad and switches clock ID `0x12` on. Bit 15 is set or cleared by `0x13010AB4` (set on pin 2, which has a wake-up interrupt; cleared on the matrix pins by the kscan setup). | Supported (app); exact bit meaning unknown |
| `0xB0200000`, `0xB0201000` | **GPIO** ports for pins 0–31 and 32–44 (port = pin >> 5, bit = pin & 31). Interrupt 23, clock ID `0x0D`. | Confirmed (app GPIO driver, 2026-11-13) |
| `0xB0101000`–`0xB0108000` | Eight identical blocks, 4 KiB apart, used as **PWM** channels (the motor code sets a period and a 90 % duty). Pinmux code `0x18` + channel. | Supported (app, 2026-11-13) |
| `0xB0D00000` | **IODMA** (named in its error strings): streams a word buffer from RAM to a pin with a programmable delay. Drives the per-key LEDs (pin 3). Interrupt 47, clock ID `0x16`. | Supported (app, 2026-11-13) |
| `0xB2200000` | USB PHY/pad configuration (hypothesis): before each USB start, `0x13010E90` enables clock ID `0x10`, sets pins 22/23 to function 1 and writes `0x47` to the low byte of `+0x0C`. | Supported (both USB start-up paths call it) |
| `0xB0300000` | **SAR ADC** (the vendor's own log string calls its driver "SAR DRV"): control `+0x08`, calibration `+0x0C`, status `+0x14`, slot descriptors `+0x30`–`+0x4C`, slot times `+0x50`–`+0x6C`, count `+0xB4`, start `+0xB8`. Measures the battery. Interrupt 52, clock ID `0x19`. See [Battery voltage ADC](#battery-voltage-adc-fw-113-static-2026-11-15). | Supported (app `0x1301AC96`, `0x13010AE2`, 2026-11-15) |
| `0xA8000000` | Result FIFO of the SAR ADC: mode `+0x04` bits 1:0, `+0x0C` = `0x20`, status `+0x14` (bit 8 = empty), data `+0x18` (12-bit samples). | Supported (app `0x13010AE2`, 2026-11-15) |
| `0xB5000000` | Analog control (hypothesis): the SAR ADC init sets bits in `+0x38`–`+0x44` and the SAR shutdown (`0x13028E48`) clears them again. Main init logs the low byte of `+0x24`. See [Battery voltage ADC](#battery-voltage-adc-fw-113-static-2026-11-15). | Supported (registers); meaning a hypothesis |
| `0xA0200000`, `0xA0208000` | **SmartRF packet engine** (the vendor's 2.4 GHz link) and probably its timer. Used by the SmartRF code in both the keyboard and the dongle, not by the BLE controller. See [Radio](#radio-static-analysis-2026-11-14). | Supported (static) |
| `0xB4000000` | **CEVA RivieraWaves BLE IP**: common registers at `+0x000` (interrupts, deep sleep, AES, timer targets, `SLOTCLK`, `ACTSCHCNTL` at `+0x100`), BLE core at `+0x800`. See [Radio](#radio-static-analysis-2026-11-14). | Strongly supported (register offsets) |
| `0xB4020000` | Radio modem / PHY registers (shared by BLE and SmartRF). *Earlier hypothesis that this was BLE exchange memory was disproved on 2026-12-01: exchange memory lives in SRAM, pointed to by `0xB40002B4`.* | Confirmed (static + emulated, 2026-12-01) |
| `0xB4030000`, `0xB4040000`, `0xB4060000` | Radio/RF front end, shared by BLE and SmartRF (both images use them). | Supported (static) |
| `0xB0800000` | **Key-scan controller (`kscan`)**: configuration at `+0x04`–`+0x38`, enable bit 0 of `+0x28`, row status words from `+0x3C`, a DMA part at `+0x1004`–`+0x103C` that writes key events into RAM buffers. Interrupt 45, clock ID `0x17` (8 MHz). See [The kscan controller](#the-kscan-controller-fw-113-static-2026-11-15). | Confirmed (app `kscan` driver); register meanings partly inferred |
| `0xB0900000`, `0xB0910000` | **Pinmux**, one word per pin (`+4·pin`, pins 0–44). `0xB0910000`: function in bits 2:0; value 4 selects an extended function, which is then in bits 7:0 of `0xB0900000`. Driver function codes ≥ 8 mean extended function (code − 8). | Confirmed (app pinmux function `0x1301091C`) |
| `0xB2000000` | **USB device controller, Synopsys DWC2 (DesignWare HS OTG)**, core 4.30a. The driver uses DCTL `+0x804`, DSTS `+0x808`, PCGCCTL `+0xE00`, and compares GSNPSID `+0x40` with `0x4F54300A`–`0x4F54430A`. **One-way endpoints:** 1–6 IN only, 7–12 OUT only, 13–15 both (GHWCFG1). | Confirmed (app USB driver; registers read 2026-11-13) |
| `0xB2100000` | USB wrapper/PHY control: `+4` is written `0x102`/`0x103` around suspend and resume | Supported; meaning unknown |
| `0xB0400000`–`0xB0500000`, `0xB0A00000`–`0xB0B00000`, `0xB4230000`, `0xF0000000` | Peripheral register blocks (frequent `lui` bases). Not yet identified. | Hypothesis |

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
- The status-word handler (`0x13032020`) reads one status word per row (bit = column), and reports **scan code = row × 16 +
  column** to a callback (`0x30007C6A`); the events the vendor normally gets come through DMA instead, with the same
  scan codes (see [The kscan controller](#the-kscan-controller-fw-113-static-2026-11-15)). The callback reorders
  columns 8–15 into the firmware's 7 × 16 **key index**, which indexes the keymap directly. Key-index column *c* is on
  the *c*-th pin of the list above (confirmed on the keyboard with our M3 firmware, 2026-11-13), so the reordering only
  undoes the order in which the block reports columns 8–15 (hypothesis). The full key table and the keymap format are
  in [layout.md](layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13)
  (confirmed 2026-11-13). Row 6 (pad 29) carries no key.
- Pin numbers are the SoC's pad numbers as used by the pinmux (0–44). They are not yet matched to the PCB.
- **Diode direction (confirmed 2026-11-13, our M2 diag firmware):** with pad pull mode 3 on all 23 lines, they idle high.
  When a **column** is driven low, a pressed key pulls its **row** low. Driving a row low is never seen on the columns
  (29 of 29 presses were seen only with the columns driving). So: drive columns, read rows.

### The kscan controller (fw 1.13, static, 2026-11-15)

Decompiled from `work/ghidra` (`work/out/kscan-dec*.txt`, not committed). Nothing was run on the keyboard. Register names
are ours; the values are what fw 1.13 writes on this keyboard (chip ID `0xD2138312`).

**Driver state.** A struct at RAM `0x2000D66C` (initialised data): `+0x00` base `0xB0800000`, `+0x04` clock 8 000 000,
timing fields `+0x08`–`+0x22`, the mode (`+0x24`), line counts (`+0x28` = 7, `+0x29` = 16), DMA on (`+0x2A` = 1), 4 DMA
buffer descriptors (`+0x34` + 8·i: address, length), callbacks `+0x54` (status) and `+0x58` (DMA). The per-key state is a
heap array of 112 words at `*0x2000E650`: bit 31 = down, bit 29 = "no accepted change yet", bits 27:0 = time of the last
accepted change (1 MHz timer `0x30006EF4`, which reads `0xB0101014`). `0x2000E660` = keys down.

**Init** (`0x13032176(params, config)`, called from `main` at `0x1302C938`; the same sequence again in `0x13031F5C` and
`0x13031F92` after a sleep):
- `params` (stack at `0x1302C90A`): speed 6, filter time 10.0 (float at `0x13045290`), event callback `0x30007C6A`,
  argument 0. `config` = the 20 bytes at `0x130490D0` (above), copied to `0x20013698`.
- Chip check: eFuse word 0 byte 1 must be `0x83`. On chips whose low byte is not `0x10`, `0x12` or `0x13`, speeds above 3
  are lowered to 3; the block is only started if the low byte is `0x12`/`0x13` or the speed is below 4 (ours: `0x12`).
- **Scan period by speed** (floats `0x13045384`–`0x130453BC`, in ms; inference from the 8 MHz arithmetic): 1 → 0.5,
  2 → 0.25, 3 → 0.125, 4 → 0.0625, 5 → 0.03125, **6 → 0.02 (fw 1.13: one scan every 20 µs)**, other → 1.0. The idle
  part of a period in 8 MHz ticks = (period − (7 · 0.00200025 + 0.002)) · 8000 = 31 for speed 6, i.e. about 2 µs per
  line for the 7 lines of the first pin list plus 2 µs.
- Pads: pad bit 15 cleared on all 23 lines (`0x13010AB4`), pinmux: rows `0x3A`–`0x40`, columns 0–7 `0x26`–`0x2D`,
  columns 8–15 function 2 (tables `0x130453C0`, `0x130522F4`); per line bit 15 first, then the function, rows first
  (`emu-vendor.py` trace). The pull bits are not touched here: fw 1.13's pad set-up (`0x13010A50`) writes 0 to every
  pad early, and `0x13028B28(16, 4)` gives pad 16 (column 0) pull mode 4 (bits 9:8 = `01`) before `kscan` starts, so
  under fw 1.13 the matrix lines have no pull except pad 16 (emulator trace; on silicon the reset values could differ).
- Clock ID `0x17`: `0x30003842(0x17, 0)` (24 MHz crystal), divider 3 (`0x30003A4E`), on (`0x30003CCE`): 8 MHz.
- Disable (`0x130324DA`: `+0x1004` = 0, `+0x28` bit 0 = 0), configure (`0x1303254A`), clear `+0x18` bit 16
  (`0x1303250C`), interrupt 45 → `0x3000B4E4`, enable (`0x130324B6`: `+0x1004` = 1, `+0x28` bit 0 = 1).
- A wake lock named `kscan` (`0x2000E664`, `0x1301B26E`) and a PM device (`0x2000D658`: suspend `0x13031E7A`, resume
  `0x13031EAE`, re-init `0x13031F5C`; `0x1301B18E`) are registered. `0x1303212A` (from `main`) makes the 7 rows wake-up
  pins of one kind and the 16 columns of the other (`0x1301AA26`, AON wake masks; meaning a hypothesis).

**Registers written by `0x1303254A`** (base `0xB0800000`; values for fw 1.13):

| Offset | Value | Source / meaning (inference unless noted) |
|---|---|---|
| `+0x04` | `0x001F0010` | idle ticks per period (31) << 16 \| ticks per line (16 = 2 µs at 8 MHz) |
| `+0x08` | `0x00800808` | timing fields 8, 8, 8 (struct `+0x0C`, `+0x0E`, `+0x14`) |
| `+0x0C` | `0x00080008` | timing fields 8, 8 |
| `+0x10` | `0x00002808` | `0x28` << 8 \| 8 |
| `+0x14` | `0x14` | 5-bit field, 20 |
| `+0x18` | `0x11000`, then bit 16 cleared | interrupt enables (DMA mode; `0x11111` without DMA) |
| `+0x24` | `0x00FFFF7F` | line masks: bits 6:0 the 7 rows, bits 23:8 the 16 columns (confirmed from the code) |
| `+0x28` | mode << 4 \| (no DMA) << 8, then bit 0 = enable | mode 0 = matrix (confirmed from the code) |
| `+0x38` | 80 000 | fw 1.13's "filter time" 10 ms in 8 MHz ticks. **On silicon (2026-11-16, M3 0.18 `scan latency`): the period of the row-word report** (`+0x1C` bit 16 while `+0x18` bit 16 is on: 1.01 ms at 8 000, 10.01 ms at 80 000, 100.4 ms at 800 000); event bytes are reported within one polling pass whatever its value |
| `+0x1004` | 1 | DMA on |
| `+0x1008` | 3 | |
| `+0x100C` | `0x3F` | (1 << buffers) − 1 \| `0x30` |
| `+0x1010` | `0x3F` | DMA status, write 1 to clear (below) |
| `+0x1018` + 8·i, `+0x101C` + 8·i | `0x000136C0` + `0x40`·i, `0x20` | 4 DMA buffers of 32 bytes at SRAM `0x200136C0` + `0x40`·i, written as SRAM offsets (confirmed in `emu-vendor.py`) |
| `+0x1038` | 3 | buffers − 1 |
| `+0x103C` | MHz of clock ID `0x29` | (the bus clock) CPU clock / (clock register `+0x10` bits 13:8 + 1), from `0x30003F54(0x29)`; `0x50` (80) in `emu-vendor.py` |

Read: `+0x1C` status (bit 16 handled), `+0x20` status clear (write the value read), `+0x3C`… one status word per row
(bit = column; the handler reads 12 words), `+0x1010` DMA status, `+0x1014` DMA position (bits 1:0 buffer, bits 31:16
bytes written).

**Interrupt 45** (`0x3000B4E4` → `0x3000B798`): if `+0x1010` ≠ 0, write it back (clear) and call the DMA callback
`0x3000B65E` with it: status bit i (0–3) = buffer i full, process it from the read index to 32; bit 4 = a partly filled
buffer (timeout, inference), process up to the position in `+0x1014`. Then, if `+0x1C` ≠ 0, call `0x13032020` with it
and write it to `+0x20`. After DMA events the vendor sets `+0x18` bit 16; `0x13032020` (bit 16 in the status) then
reads the row status words, sets every key's state from them, and clears `+0x18` bit 16 again. Hypothesis: a one-shot
"matrix state" interrupt that resynchronises the key states after the events.

**Checked in `emu-vendor.py` (2026-11-15, fw 1.13, `--trace b0800000-b0802000`):** the register writes come in the order
and with the values of the table above, with `+0x38` = `0x13880` (80 000) and `+0x103C` = `0x50`; the DMA buffer
addresses are written as SRAM offsets (`0x000136C0`, `0x00013700`, …), not as `0x200136C0`; interrupt 45 is enabled in
the CLIC. The vendor keeps each buffer's read index in the word right after its 32 bytes (buffer + `0x20`).

**DMA events** (`0x3000B4FA`): one byte per event, **scan code = (byte >> 5) · 16 + (byte & `0x1F`)** (row, column). Each
event toggles the key. A toggle is accepted only if the key has none yet (bit 29) or at least 10 000 µs (10 × 1000,
`0x2000E66C`) have passed since its last accepted toggle (timer `0xB0101014`; a model must count it up, or every
release after the first toggle is filtered); an accepted toggle stores the time, calls `0x30007C6A`, which stores 1/0
at `0x2001B594[table[scan code]]` (the table at `0x2000C204`, equal to the key-index table in [layout.md](layout.md)),
and counts keys down. The vendor's own debounce `0x130223BA` follows.

**How fw 1.13 rides out a bounce (static, 2026-11-22, `work/out/kscan-dec*.txt`):** three layers, of which M3 0.37
has only the last two.
1. **The 10 ms lock-out (`0x3000B4FA`):** an event byte within 10 000 µs of the key's last *accepted* toggle is dropped
   without touching the key, so the toggles of a bounce after the first are ignored; the state it reports is "first
   edge, then nothing for 10 ms".
2. **The row words are the truth (`0x13032020`):** after any batch with event bytes (counted before the lock-out, so
   a batch of only dropped bytes asks too, `0x3000B65E`), it asks once for the row words; when they come (within one
   `+0x38` period, 10 ms) every key whose bit differs is set to the row word's level, without the lock-out and without
   touching the key's time stamp, and the request is cleared. No request follows unless new event bytes come.
3. **The 7 ms release debounce (`0x130223BA`)** in the main loop, on the key states `0x2001B594` that 1 and 2 write.

So under fw 1.13 the toggles of a bounce cannot leave a wrong state: only the row words can, if they are read while
the contact is open and no event byte follows that asks again. M3 0.37 accepts every toggle (no lock-out) and applies
it relative to its own state, so once a row-word read or a missing edge has put a key out of step, the next toggle
inverts it, and its release debounce then releases a held key after 7 ms (inference; analysis-log.md 2026-11-22
17:10). fw 1.13 sets the request (`+0x18` bit 16) after the events and clears it in the same pass if the status
already has bit 16, so row words latched before the last event can end the request (inference from the order in
`0x3000B798`; whether the row words are latched or live is not known). **Since M3 0.55 / M4 0.10, `kscan::poll`
drops row words that arrive in the same pass as event bytes** (counted, acknowledged, the request kept), and
`matrix` stamps applied row words with the previous pass's time, so a release is only confirmed from row words raised
after its debounce deadline and never undone by a snapshot older than the newest edge (code review 2026-11-27; this
assumes the words are no older than the status bit that announces them).

**Power management.** After each batch of events: keys down = 0 → the `kscan` wake lock is released (`0x1301B2A4`),
otherwise it is taken (`0x30007524`). The wake locks are the list at `0x2000E3C4` (`gp`+484) that the idle hook
`0x1301A704` sums: **while a key is down, fw 1.13 only uses the light sleep (`wfi`, woken by its 1 kHz tick and by
interrupt 45); with no key down it may take the deeper path**, where the PM device's suspend hook sets pad bit 15 on
the 7 rows (wake-up enable, inference) so a key press wakes the chip.

**Our firmware (M3 0.12, offline, 2026-11-15):** `firmware/src/kscan.rs` does the init above with the same writes in
the same order (checked against fw 1.13 in `emu-vendor.py` by `tools/compare-kscan.py`), reads the DMA status and the
row words from its polling loop (no interrupt handler) and enables interrupt 45 in the CLIC during the idle sleep, so
a key event ends the `wfi`; the 1 ms scan wake-up goes ([firmware/README.md](../firmware/README.md#hardware-key-scan-kscan-m3-012)).
`tools/emu-vendor.py --kscan` models the block as fw 1.13's driver reads it; fw 1.13 itself gets its key states through
the model. **On the keyboard since 2026-11-16** (M3 0.14 `scan hw`, the start-up scan since M3 0.18): events are
toggles, the row words come when `+0x18` bit 16 is on, interrupt 45 ends `wfi`, an event byte is reported within one
polling pass of landing (no wait for a partly filled buffer), and `+0x38` is the row-word period (table above). Open:
the meaning of `+0x08`–`+0x14` and the other `+0x18` bits; whether the block drives the rows (the timing counts 7
lines, while our GPIO scan drives the columns; with the diodes this fits if it drives the rows high and senses the
columns, inference); whether it holds an event back after the contact closes (the GPIO input registers read the
matrix pins as 0 while it scans, so only a logic analyser can tell); the current at speed 6 vs a slower speed.

**Where the timing values come from (2026-11-16, static, `work/out/kscan-dec.txt`):** `0x13032176` stores fixed
constants in the driver state and `0x1303254A` packs them: `+0x04` = idle ticks (computed from the speed, the only
computed field) << 16 | `0x10`; `+0x08` = 8 << 20 | 8 << 8 | 8; `+0x0C` = 8 << 16 | 8; `+0x10` = `0x28` << 8 | 8;
`+0x14` = 20 (`0x2000D68C`, initialised data, 5 bits). None is derived from a time or a count with a name, so fw
1.13 does not tell what they mean; at 8 MHz, 8 ticks = 1 µs (inference). Only silicon experiments (one field at a
time, with a logic analyser on a row and a column line) or another firmware built on the same SDK can tell more. The
one "filter time" (10.0 ms, `0x13045290`) gives both `+0x38` (× 8000.0 at `0x1304539C` = 80 000 ticks) and the
software lock-out (× 1000.0 at `0x13045398` = 10 000 µs); with 0.0 the driver takes 5.0 ms (`0x13045394`). On
silicon `+0x38` turned out to be the row-word report period, not an event delay (measured with M3 0.18's `scan
latency`, a test since removed; [analysis-log.md](analysis-log.md); table above).

### GPIO and board pins (fw 1.13, 2026-11-13)

**GPIO registers (confirmed).** Two ports, `0xB0200000` (pins 0–31) and `0xB0201000` (pins 32–44); the driver keeps the bases in
a table at RAM `0x2000BBC0`. One bit per pin (`1 << (pin & 31)`):

| Offset | Access | Use | Evidence |
|---|---|---|---|
| `+0x08` | R | direction, 1 = output | interrupt setup only configures pins whose bit is 0 |
| `+0x0C` | W1 | make output | `gpio_mode(pin, 1)` (`0x13028B28`) |
| `+0x10` | W1 | make input | `gpio_mode(pin, 2/3/4)` |
| `+0x18` | W1 | drive high | `gpio_write(pin, 1)` (`0x13028722`) |
| `+0x1C` | W1 | drive low | `gpio_write(pin, 0)` |
| `+0x20` | R | input level | `gpio_read(pin)` (`0x13010904`) |
| `+0x24` | RW | interrupt enable | GPIO init `0x1300E964` |
| `+0x28` | R, W1C | interrupt status | GPIO interrupt handler `0x1300E434` |
| `+0x44`, `+0x48`, `+0x4C`, `+0x50` | RW | interrupt trigger type (edge/level, polarity; exact mapping open) | GPIO init |

To use a pin as GPIO, the driver sets pinmux function 3 (`0x1301091C(pin, 3)`). Input modes 3 and 4 also set pad bits 9:8
(`0xB0730100` + 4·pin) to `11` or `01`. **`11` (mode 3) is a pull-up** (confirmed 2026-11-13: all 23 matrix lines read high
with it; with `01` or no pull they read low, so `01` is probably a pull-down). Mode 0 restores pinmux code 8
(extended function 0). Pin 33 is refused by both GPIO functions. The GPIO clock is enabled with `0x30003CCE(0x0D, 1)`, and the
handler is registered on interrupt 23 (`0x30003354(0x17, handler, 0)`).

**Pin roles found so far** (static analysis; the function names are ours):

| Pin | Use | Evidence | Status |
|---|---|---|---|
| 2 | Input without pull, with a GPIO interrupt that enables wake-up on this pin (`0x13029DCA`) | main init `0x1302C7AE`, which also sets pad bit 15; the main loop's charge state (`0x1302D4BE`): low = on battery | **USB/charger power present**: supported by observation (M3 0.10, 2026-11-15: 1 with the cable, 0 without; [Battery voltage ADC](#on-silicon-m3-010-2026-11-15-1132-cable-in)) |
| 3 | **Per-key LED data**, pinmux code `0x2E` (IODMA output) | LED init `0x13028C02`: IODMA at `0xB0D00000`, clock `0x16`, interrupt 47, a buffer of `0x696` words at `0x3001C7E0` | Supported; WS2812-style GRB stream, format decoded statically ([below](#led-chain-and-iodma-fw-113-static-2026-11-15)) |
| 4 | LED enable, active high (hypothesis) | output, **low** in the LED init (`0x13028D0E`); high in the main loop (`0x1302D99C`); low after the LEDs are blanked (`0x13029CC8`). (Also `BOOT` on `JP1`.) | Hypothesis (corrected 2026-11-15: the init sets it low, not high) |
| 17 | Second enable, active high, used with the LEDs (probably their supply) | output, high in the LED init (`0x13028D1A`); low on "enter sleep" and "enter deepsleep" (`0x1301DB16`, `0x1301DC44`) | Hypothesis |
| 22, 23 | Probably **USB D+/D−** (pinmux function 1); wake-up is refused on them | `0x13010E90`, called right before both USB start-ups | Supported |
| 25 | Input with pull (mode 3) in main init; returned to mode 0 when the block at `0xB5000000` is shut down (`0x13028E48`) | read with pin 2 high: low = charge state "full" (`0x1302D4CE`) | **Charger "full" status, low = full**: supported by observation (2026-11-15: 0 with USB and full cells, 1 while charging and on battery) |
| 36, 41 | **Tilt motor**, the driver's two direction inputs (`U6` TC118S `INA`/`INB`, which side is which not traced): one carries a PWM while a tilt button is held, the other stays low. **41 = up, 36 = down** | vendor key functions `0x4F`/`0x50` start PWM on 41 or 36 while held, and stop it on release (`0x13020B40`, cases `0x46`/`0x47`); directions on silicon (M3 0.32, 2026-11-17) | Confirmed |
| 40, 43 | Tilt motor enables, active high, both set while the motor runs. Not on the TC118S (it has no enable pin): perhaps the motor supply (hypothesis) | same code | Supported |
| 0–1, 10–16, 18–21, 26–32, 34, 37, 38 | Key matrix | `kscan` configuration above | Confirmed |

The keymap places functions `0x50` and `0x4F` at key index (3,14) and (3,15), where the layout has no key. They are the two
dedicated tilt buttons to the right of the display, above the arrow keys: **(3,15) `0x4F` is the upper button, up; (3,14)
`0x50` the lower one, down** (confirmed on silicon with M3 0.32's key log, 2026-11-17). The dispatcher `0x13020B40`
switches on the function minus 9: `0x4F` → case `0x46` → PWM on pin 41, `0x50` → case `0x47` → PWM on pin 36. In the
vendor code the motor runs only while the button is held; we found no timer or end-stop check in that handler (relevant
for [wishlist](wishlist.md) T1). See [Tilt motor](#tilt-motor-2026-11-17).

**PWM.** `0x13029D0A(pin)` takes a free one of 8 channels (table at RAM `0x2000BBFC`, base `0xB0101000` + 0x1000·channel), sets
pinmux code `0x18` + channel, and reads the input clock with `0x30003F54(10)`. `0x13029080(pin, freq)` sets a period and a 90 %
compare value (from 1000 and 900 × clock / 10⁹). `0x13028F80`/`0x13028FF4` stop or free the channel.

### Tilt motor (2026-11-17)

**From the user (2026-11-17, with the producer's answer and a photo of the daughterboard, `work/pictures/20261113_163804.jpg`):**

- Two pistons lift the back of the case, but **only the left one has a motor**. The right one is passive (it stabilises).
  The user asked the producer whether the right one had been left unconnected by mistake; the answer was that this is
  normal for this model.
- On the daughterboard, **`M1` (top left) holds the motor's 2-wire cable (red, black). `M2` (top right) is fitted but
  empty.** Both are 3-position housings with two pins (from the photo). One driver `U6` serves both connectors, so they
  are probably in parallel (inference, not traced).
- **Buttons:** two dedicated buttons to the right of the display, above the arrow keys; the upper one raises the back.
- **No end stop:** with fw 1.13, holding a button at the end of travel keeps the motor **stalled** (humming, straining).
  The firmware is the only limit.
- **Travel** (measured with M3 0.32/0.33, 2026-11-17; same speed as fw 1.13, the user; the user's first guess was
  5 s): **up about 18 s, down about 15 s** of motor time. Up: 17000 + 851 ms to the top; 17789 + 72 + 399 ms with
  about 0.3 s of strain at the top. Down: 6000 + 6000 + 2672, 14879 and 15191 ms, released at flat by feel. Release
  times include the user's reaction.

**`U6` TC118S** (ChipSourceTek/Fuman datasheet V1.1): a single H-bridge, 2.4–7.2 V, 1.5 A continuous (1.8 A in the
absolute ratings), 2.5 A peak, R<sub>on</sub> ≤ 1.6 Ω, thermal shutdown with hysteresis. Pins: `INA` 2, `INB` 3, `VDD`
4, `OUTB` 5, `AGND` 6, `PGND` 7, `OUTA` 8. `INA`/`INB` have about 1 MΩ pull-downs. Logic: L L = both outputs Hi-Z
(standby, under 10 µA), H L = forward, L H = reverse, H H = brake (both outputs low). So with pins 36/41 floating or
low the motor coasts, whatever 40/43 do.

**The vendor's sequence** (fw 1.13; names ours):

- **Init** (`0x1301D9BE`, from the main init `0x1302CAC4` and on leaving sleep): pins 43 and 40 GPIO outputs, low; a PWM
  channel each for 41 and 36 (`0x13029D0A`: pinmux `0x18` + channel, the channel's clock rate as its frequency, so the
  prescaler is 0), both stopped. The PWM input clock (ID `0x0A`, register `+0xA0`, descriptor flags `0x3F`) is gated
  on by the timer init `0x13015738`; its source and dividers are not set by fw 1.13.
- **Button down** (`0x13021D0E`/`0x13021D6C`): 40 high, 43 high, then `0x13029080(pin)` on 41 or 36.
- **Button up** (`0x13021D3A`): both channels stopped (`0x13028F80`), then 40 low, 43 low.
- **Enter sleep / deep sleep** (`0x1301DB1E`, `0x1301DC4C` → `0x1301DA0E`): channels freed, 40/43 low, pins 41/36 back
  to pinmux code 8.
- **Holding both buttons** starts the second channel as well: both inputs PWM together, which the TC118S reads as
  brake while both are high (inference).

**PWM channel registers** (base `0xB0100000` + 0x1000 · (n + 1), n = 0–7; static, from the functions above):

| Offset | Use |
|---|---|
| `+0x00` | control: the set-up writes 8, then 1 (`0x130103F4`); bit 2 = PWM mode, bit 1 = run |
| `+0x08` | written 1 at start, 0 at stop (`0x130287D8`/`0x130287AC`); an interrupt enable? (hypothesis) |
| `+0x0C` | prescaler: input clock / channel frequency − 1 (0 for the motor) |
| `+0x10` | compare: input clock × 900 ns |
| `+0x14` | the counter (fw 1.13's 1 µs time base reads channel 0's, `0xB0101014`) |
| `+0x1C` | written 0 at start |
| `+0x20` | period: input clock × 1000 ns |
| `0xB0100004` | bit n set while channel n runs in PWM mode |

So the motor PWM has a **1 µs period (1 MHz) and a compare at 90 %** of it. `0x1302A666` is a 64-bit unsigned division
(`__udivdi3`) and `.insn 0xF0AA1577` the 32 × 32 → 64-bit multiply before it (inference from its use). At a 24 MHz input
the period is 24 and the compare 21 (87.5 %). Whether the output is high up to the compare or after it is not known: the
motor runs either way, so M3 copies the values.

**Not found yet:** the dot-matrix display (`0xFC000` holds a 16 × 12 RGB565 image; most likely 192 LEDs of the key LED
chain, [below](#led-chain-and-iodma-fw-113-static-2026-11-15)), the Esc/side/logo lights, and the chain order.

### LED chain and IODMA (fw 1.13, static, 2026-11-15)

Decompiled into `work/out/led-init.c`, `led-update.c`, `iodma-setup.c` (`tools/run-ghidra.sh C87Decompile.java`).

- **Set-up** (`0x13028C02`): clock ID `0x16` from the crystal (`0x30003842(0x16, 0)`, 24 MHz) and on; pin 3 to pinmux
  `0x2E`; block reset (`0x13026B30`: `+0x04`–`+0x18` = 0 except `+0x10` = 1, channel `+0x1004`–`+0x103C` = 0 except
  `+0x1010` = `0x3F`); interrupt 47 (`0x30003354(47, …)`); a descriptor at `0x20011DF4`: 4, mode 0, buffer
  `0x1C7E0` (SRAM offset; `0x3001C7E0`), `0x696` = 1686 words, and the per-word delay. Then pin 4 output low and pin
  17 output high.
- **Delay per sample:** 10¹² / f (`0xE8_D4A51000`, ps per clock), then (124 999 + …) / that − 1 (`0x1302A666` is a
  64-bit division; a custom instruction `0xC0A61577` in between is not decoded, probably rounding), clamped to
  `IODMA_DELAY_MAX` `0xFFFFF`. So about **125 ns per sample, 3 clocks at 24 MHz, register value 2** (inference).
- **Frame** (`0x13023D36`): **281 LEDs × 24 bytes** (`0x1A58` bytes = 1686 words). Per LED, **G, R, B**, each **MSB
  first**, one byte per bit: **`0x0F` for 1, `0x03` for 0**. Read as 8 samples per byte, least significant first
  (inference), a bit lasts 1 µs and is high for 500 ns (1) or 250 ns (0): the WS2812 protocol. The colours come from
  three 281-byte planes, R `0x2001AD36`, G `0x2001AE4F`, B `0x2001AF68`, indexed by chain position.
- **Start** (`0x13029A98`, interrupts off; returns at once while the previous transfer runs, flag `0x2000E304`): clean
  the buffer from the D-cache (`0x13010836`, `0x696 << 2` bytes); `+0x1004` = 0, `+0x04` = 0; `+0x08` = 4 << 1 | mode
  (8); `+0x14` = word count; `+0x18` = delay; `0x13023636` splits the buffer into up to 4 blocks of at most `0xFFFF`
  words: address and length into `+0x1018`/`+0x101C`, `+0x1020`/`+0x1024`, `+0x1028`/`+0x102C`, `+0x1030`/`+0x1034`
  (one block here); `+0x1038` = blocks − 1; `+0x103C` = `0x7FFF`; `+0x1008` = 0; `+0x0C` = 1; `+0x100C` = `0x3F`;
  then `+0x1004` = 1 and `+0x04` = 1. The interrupt-47 callback (`0x130232FE`) clears the busy flag `0x2001AD00`.
- **Chain order** (static, 2026-11-15, tables in fw 1.13; `work/out/led-fill.c`, `disp.c`): **0–4** a group of five
  that the effects always treat together (table `0x1304537C` = 0–4; lit white `0x50` when bit 1 of `0x2001AD02` is
  set, probably the host's Caps Lock bit; so probably the side or logo lights, hypothesis); **5–88 the 84 keys**;
  **89–280 the display**. 89 + 192 = 281, the whole chain.
  - **Keys:** `0x13048720`, 102 bytes = 17 columns × 6 rows of a TKL grid (byte `col · 6 + row`, `0xFF` = no key),
    left to right in each row, rows top to bottom. Read against [layout.md](layout.md) (inference from the row
    lengths and the gaps): Esc, F1–F12 = 5–17 (no LED in column 13), Ins/Home/PgUp = 18–20; `` ` `` … Bksp = 21–34,
    Del/End/PgDn = 35–37 (the nav cluster one row up, as on this board); Tab … `\` = 38–51; Caps … `'` = 52–63, Enter =
    64; LShift = 65, Z … `/` = 66–75, RShift = 76, Up = 77; LCtrl, LGui, LAlt = 78–80, Space = 81 (an effect gives it
    a colour of its own), RAlt, Fn, App, RCtrl = 82–85, Left/Down/Right = 86–88.
  - **Display:** `0x130482A0`, 192 × u16: pixel (row r, column c) of the 16 × 12 display is LED `89 + 16 · r + c`.
    Images are 24 bytes, 2 per row, bit c of the row's 16-bit word = column c (`0x1301CE68` draws one in a colour,
    `0x1301CBCE` from the font at `0x13050BA8`). Drawn with row 0 at the top and bit 0 on the left, that font reads
    correctly ("ESC", "F1" … "F11": the key labels the display shows), so LED 89 is the top left pixel (as far as fw
    1.13's images appear upright on the keyboard). **The images (rendered 2026-11-16 evening):** 96 of them, 0–95; 0
    = "ESC", 1–12 = "F1"–"F12", 17–26 = large digits 1–9 and 0, the rest key labels in 2–4 letters, arrows and
    symbols; from 96 on the bytes are no longer pictures. In flash they sit at image offset `0x4EBA8` of the update
    file (the font address minus `0x13002000`), so at `0xC6BA8` with fw 1.13 in bank B (checked in both flash dumps).
    M3 0.20 draws them from there (`led image N`).
  - Other tables: `0x13045294` = keys 22–31 (`1`–`0`), the battery gauge (green, yellow/red by level, a green wave
    while charging); `0x13048884`/`0x130489E4`, row sweeps for an effect; `0x13048420`, RGB triples of a colour wheel.
- In `emu-vendor.py` fw 1.13 only reaches the block reset, then stops on an XThead instruction the emulator lacks
  (`0x13010C1E`).
- **Our driver (M3 0.15, `firmware/src/led.rs`, console `led`; on silicon 2026-11-16):** the set-up and start above,
  with our frame (6744 bytes in `.bss`, its SRAM offset in `+0x1018`), `+0x1010` = `0x3F` cleared before each start,
  completion polled on `+0x1010` bit 0 (the vendor's interrupt-47 handler `0x13015546` reads bits 0–3 as "block
  done", 4 and 5 as other status, and clears them by writing 1) instead of the interrupt; pins 17 and 4 high from
  the first frame until `led off`, which sends a dark frame and drives both low (our start-up keeps them low);
  channels capped at `0x50`. `build-firmware.sh m3` checks the register end state against the vendor's start, the
  enables, and every byte of the frame (`emu-m3-led.txt`).
- **On silicon (2026-11-16, [analysis-log.md](analysis-log.md)):** with delay 2 (125 ns per sample) only some LEDs lit,
  at random; **with delay 3 (167 ns per sample, a 1 high for 667 ns) all of them did**, so 0.16 uses 3. Confirmed
  positions: 5 = Esc, 77 = Up, 81 = Space; display (0,0) top left, (0,15) top right, (11,0) bottom left. **LEDs 0–4
  are under one diffuser next to Esc, 0 at the top to 4 at the bottom** (user, by eye, 18:38). The block's done bit
  (`+0x1010` = `0x11`) came for every frame.

## USB controller: Synopsys DWC2 (confirmed)

The firmware contains the standard DWC2 core-reset and identification logic:
- It compares `GSNPSID` against `0x4F54300A` and `0x4F54430A` (core versions 3.00a and 4.30a).
- It writes `GRSTCTL` (offset `0x10`) bit 0 `CSFTRST` and waits for bit 29 `CSFTRSTDONE`, which is required from core 4.30a.
- It uses the OUT endpoint registers at offset `0xB00`.

The functions are at `0x3000664C`, `0x300091D0` and `0x1300E2CC` (vendor v1.13, current Ghidra layout; the old project had
`0x3000660C`, `0x30009190` and `0x3000E28C`, which convert to these as described under Memory map).

Consequence: Rust's `embassy-usb-synopsys-otg` (used by STM32 and ESP32-S2/S3), Zephyr's
`udc_dwc2`, and TinyUSB/CherryUSB DWC2 ports are all candidate drivers.

**Register base `0xB2000000`** (confirmed 2026-11-13): both USB start-up paths (`0x13011122`, `0x130107C4`) pass a
configuration structure that starts with `0xB2000000`. The suspend recovery (`0x130299A6`) then clears PCGCCTL bit 0, pulses
DCTL bit 0 (remote wakeup) while DSTS bit 0 (suspended) is set, and writes `0x103` to `0xB2100004`.

**Confirmed working (2026-11-13, our M1 firmware):** this prelude plus a generic DWC2 driver in slave mode enumerates at full speed with the internal PHY and a 24 MHz system clock.

**Bus reset and suspend behaviour (confirmed on the keyboard, 2026-11-13, M3 0.2–0.4):**

- GHWCFG2 = `0x228F7152`: NUMDEVEPS (bits 13:10) = 12, so endpoints 0–12 exist. GHWCFG1 = `0x02AA9554`: IN only on 1–6,
  OUT only on 7–12.
- EPENA of an IN endpoint survives a bus reset, and setting SNAK and EPDIS in the same write does not clear it. A transfer
  queued while the bus was suspended then stays queued after the host's reset, and the endpoint NAKs for ever
  (`DIEPCTL2` = `0x808E8020` seen). Stopping it needs SNAK, then waiting for DIEPINT INEPNE, then EPDIS, then EPDISD, as the
  DWC2 programming guide describes.
- The host's xHCI on the test PC is reinitialised on every resume from S3 (`xHC error in resume`), so every resume ends in
  one or more bus resets, sometimes in the middle of `GET_DESCRIPTOR`.

**Initialisation (2026-11-13).** The start-up paths (`0x13011122` and `0x130107C4`, the latter called from `0x1302881C`) first call
`0x13010E90` (USB clock ID `0x10` on, pins 22/23 to function 1, `0xB220000C` low byte = `0x47`), build the handle (`0x13026BC4`,
endpoint counts `6`/`6` from the bytes `06 06`), and run a core and device init (`0x1301040E`) that follows the structure of ST's
`USB_CoreInit`/`USB_DevInit` HAL code register for register:

- **PHY: interface type 3, as ST's "embedded HS PHY"** (UTMI+): GCCFG (`+0x38`) bit 16 cleared, GUSBCFG (`+0x0C`) PHY-select and
  ULPI bits cleared, bit 3 (16-bit UTMI+) set, GCCFG bit 23 set, then `0xB2100004 |= 3`. So the chip has an internal high-speed
  PHY, and `0xB2100000` is its wrapper (bits 0–1 enable it; `0x102`/`0x103` around suspend).
- **DMA on**: GAHBCFG (`+0x08`) `|= 0x26` (burst length and `DMAEN`).
- **High speed** (DCFG speed 0). No VBUS sensing: B-valid is overridden in GOTGCTL (bits 6, 7) and GCCFG bit 21 is cleared.
- Device interrupt mask GINTMSK (`+0x18`) = `0x803C3800` (RXFLVL `0x10` only without DMA, SOF `0x08` if enabled).
- **FIFOs** (`0x13026C88`): GRXFSIZ (`+0x24`) = `0x200` words; GNPTXFSIZ (`+0x28`) = 256 words at `0x200`; DIEPTXF1–6
  (`+0x104`…) = 256 words each, packed after it. That is `0x900` words (9 KiB) in total.
- Then the core is connected: GAHBCFG bit 0 (global interrupt) on, PCGCCTL bits 0–1 off, DCTL bit 1 (soft disconnect) off
  (`0x13028772`).
- **Interrupt 22** (`0x16`): `0x30003354(0x16, 0x3000664C, 0)`. The handler `0x3000664C` is the DWC2 interrupt handler.

The core runs at **high speed** (confirmed 2026-11-13: Linux logs `new high-speed USB device` for `36b0:2009`).
That is needed for 8 kHz polling.

## SPI flash controller: DWC_ssi (2026-11-14)

Decoded from the bootloader (`0x10000044` command with read, `0x100000D2` command with write, set-up at `0x100001EC`) and
the vendor app's `gx_nor`/SPI driver (set-up `0x3000585C`, transfer set-up `0x30002BD4`, FIFO transfer `0x30002A2A`, page
program `0x30005492`, 4 KiB erase `0x30005440`, read `0x30005A36`). The register layout and the values match Synopsys'
**DWC_ssi** (the newer SSI with XIP), not the older DW_apb_ssi: the transfer mode is in `CTRLR0` bits 11:10, and there is an
`SPI_CTRLR0` and an XIP register block.

| Offset | Register | Use seen |
|---|---|---|
| `+0x00` | `CTRLR0` | Bootloader: `0x407` (8-bit frames, transmit only) for commands that write, `0xC07` (EEPROM read: send, then receive) for commands that read. The app also sets bit 31 and the SPI mode in bits 9:8 (both 0 in effect). |
| `+0x04` | `CTRLR1` | Number of frames to receive − 1 |
| `+0x08` | `SSIENR` | 0 while the registers are changed, 1 afterwards |
| `+0x10` | `SER` | 1 (chip select 0) |
| `+0x14` | `BAUDR` | Bootloader: 4 for its first commands, then 2 for XIP |
| `+0x18` | `TXFTLR` | Bits 23:16 = how many frames must be queued before the transfer starts; the bootloader sets it to the data length |
| `+0x28` | `SR` | Bit 0 busy, bit 1 transmit FIFO not full, bit 2 transmit FIFO empty, bit 3 receive FIFO not empty |
| `+0x2C`, `+0x4C` | `IMR`, `DMACR` | 0 |
| `+0x60` | `DR` | Data, one byte per frame |
| `+0xF0` | `RX_SAMPLE_DLY` | 1 |
| `+0xF4` | `SPI_CTRLR0` | 0 for standard SPI commands |
| `+0x100`, `+0x104` | `XIP_INCR_INST`, `XIP_WRAP_INST` | `0xEB` (quad I/O read) |
| `+0x108` | `XIP_CTRL` | `0x28C09406` plus the address length |
| `+0x10C`, `+0x114` | `XIP_SER`, `XIP_CNT_TIME_OUT` | 1, `0xFF` |
| `+0x1000`, `+0x1004` | Version/configuration words | The app compares `+0x1000` with `0x30200`, `0x30100` and `> 0x30000`. Reads **`0x30300`** on the keyboard (confirmed M4 0.13, 2026-11-28). |
| `+0x1080` | **Chip-select control**, 2 bits per chip select | 1 = driven by the controller (XIP and the bootloader's commands); 2 = held low; 3 = held high. The app holds it low around a page program, so a transmit-FIFO underrun cannot end the command early, then writes 3 and 1 (`0x3000325E`, `0x300031FC`). Confirmed by our driver on the keyboard (2026-11-14). |
| `+0x1084` | Wrapper status (SSI disabled / XIP idle) | After `SR.BUSY == 0` and `SSIENR = 0`, the app's `ssi_disable` (`0x3000291C` → `0x300028F8`) checks `*(+0x1000) > 0x30000` and spins until `(*(0xA1001084) & 8) != 0` (else a 10-iteration delay). Reads `0x0` while enabled and sets bit 3 after `SSIENR = 0` on the keyboard (confirmed M4 0.13, 2026-11-28). Its `ssi_enable` (`0x3000292E`) just writes `SSIENR = 1` and returns. |

- **XIP reads are cached.** Before it copies from the XIP window `0x13000000`, the app invalidates every 32-byte data-cache
  line of the range with `th.dcache.ipa` (`0x1300E40E`). The app keeps a 4 KiB RAM copy of the sector it writes.
- The app's flash commands: `9F` JEDEC ID, `05`/`35` status, `06` write enable, `20` 4 KiB erase, `D8` 64 KiB erase, `02`
  page program (256-byte pages), `01` status write. At start-up (`0x30006088`) it reads the JEDEC ID, looks it up in a table
  of parts (the first entry is `p25q21u`), and sets the QE bit if it is clear.
- **Our driver** (`firmware/src/flash.rs`, 2026-11-14) follows the bootloader's register values: commands that read use
  EEPROM-read mode with the controller's chip select; commands that write use transmit-only mode with the chip select held
  low through `+0x1080`, like the app's page program. It saves `CTRLR0`, `CTRLR1`, `SER`, `TXFTLR`, `DMACR`, `SPI_CTRLR0`,
  `+0x1080` and `SSIENR` before every command and restores them afterwards, so XIP keeps working. It reads through the XIP
  window after `th.dcache.ipa`, like the app. It does not change `BAUDR` or the flash clock (clock ID 6 stays on the
  crystal in our firmware, so SCLK is probably 12 MHz).
- **On the keyboard (M4 0.2, 2026-11-14):** JEDEC ID `85 60 14` = Puya, `p25q80l` with 1 MiB in the vendor's part table.
  SR1 `00`, SR2 `02` (QE), SR3 `00`. At run time the controller holds the bootloader's values (`CTRLR0` `0xC07`, `BAUDR` 2,
  `XIP_CTRL` `0x28C09466`, `0xA1001080` = 1). Write enable sent with the chip select held low set WEL, write disable
  cleared it, and sector erase and page program through the same path worked and read back correctly through the XIP
  window. So the meaning of `0xA1001080` values 2 and 3 is confirmed in use.

### Executing from the XIP window (measured 2026-11-14, M4 0.3)

Our firmware runs code in place from `0x1302A000`+ (bank A) with the bootloader's XIP set-up (quad I/O read `EB`, flash
clock on the 24 MHz crystal, `BAUDR` 2) and the caches it enabled:

- An instruction-cache miss in XIP costs about 1190 CPU cycles at 160 MHz (7.5 µs) per 32-byte line; a data-cache miss
  about 1070. A cached line runs as fast as SRAM.
- SRAM code took the same time right after `th.icache.iall` as warm, so SRAM fetches do not go through the instruction
  cache, or never miss (hypothesis: SRAM is not cacheable, or tightly coupled).
- The remap unit's enable mask (`0xF0200000`) reads 0 at our start-up, after a reset from our own firmware through the
  ROM loader.
- Retiming the flash clock like the vendor (clock ID 6 on the PLL, `0x30003430`) should make misses cheaper: decoded
  below (2026-11-15), in M3 0.14 and M4 0.5, untested on silicon.

### The vendor's flash timing at 160 MHz (fw 1.13, static and emulated 2026-11-15)

fw 1.13 in `tools/emu-vendor.py` (`kbd-113-bankA.bin`, trace of `0xB0600080` and `0xA1000000`–`0xA1002000`), with
the decompiled `0x30003430` (`work/out/k1.c`) and `0x3000585C` (`work/out/m1b2.c`):

- **Clock ID 6** (`+0x80`) is the controller's input clock. `0x300040F4` sets its dividers to 1 and its source to the
  PLL with the CPU; `0x30003430` takes the source from the PLL state (`0x3000379C`), gates it on (`0x30003CCE(6, 1)`)
  and reads its rate (`0x30003F54(6)`, 160 MHz). Final value `0x90C0C001`. Under our firmware so far it stayed on the
  crystal: `0xA0000000` (24 MHz), so SCLK was 12 MHz.
- **`0x3000585C`** (re)initialises the controller with that input clock: the first commands at most 32 MHz (`BAUDR`
  6), JEDEC ID, status 1 and 3 (QE), then `0x30002940` sets SCLK to half the input clock (`BAUDR` = input / target,
  rounded up to even, at least 2): **`BAUDR` 2, SCLK 80 MHz**, which then also applies to its erase and program
  commands. XIP as the bootloader's: `XIP_CTRL` `0x28C09466`, `EB`, `XIP_SER` 1, `XIP_CNT_TIME_OUT` `0xFF`; also
  `+0xFC` = 0 and `+0x1080` = 0 (our firmware leaves the bootloader's 1 there; it works).
- **`RX_SAMPLE_DLY`** (`+0xF0`, `0x30002FF2`): `v` = ⌊f_MHz · 4 / 170 + 0.5⌋ half periods of the input clock (floats
  4.0, 1e6, 170.0, 0.5 at `0x3000B8F0`), written as `v >> 1` (whole periods, bits 7:0) | (`v` & 1) << 16 (half a
  period, DWC_ssi's SE bit): about 11.8 ns. At 160 MHz `v` = 4, so **2**; the bootloader leaves 1 at 24 MHz.
- **At run time** `0x300034A0(freq, on)` switches clock ID 6's source and sets the sample delay for a new rate
  (`0x300059EA`), so the vendor can retime the flash when the system clock changes (hypothesis: as the callback that
  `0x300040F4` calls around a clock change). A lower CPU clock for battery saving would need the same
  (`flash::set_input_clock`).
- **Our firmware since M3 0.14 / M4 0.5:** `clock::switch_to_160mhz` ends with clock ID 6 on the PLL (divider 1,
  `soc::clock_on`) inside `flash::set_input_clock(160, …)`, which disables the controller, lets the clock change, sets
  `RX_SAMPLE_DLY` 2 and enables it again; `BAUDR` stays 2. `build-firmware.sh m3` checks the end state against the
  vendor's in `emu-vendor.py`. Expected on silicon [inference]: an XIP line miss of about 1–1.5 µs instead of 7.5 µs.

## Clock controller (fw 1.13, 2026-11-13)

The early init (`0x30002604`) passes `0xB0600000` to `0x30003634`, which stores it as the clock-controller base. The API (names are
ours) takes a **clock ID**:

| Function | Use |
|---|---|
| `0x30003842(id, src)` | select the source in bit 0 of the ID's register (0 = 24 MHz crystal, 1 = PLL). For `kscan` (`0x17`), bit 0 = 0 gives a ~65 kHz low-power clock and 1 gives 24 MHz, and the argument is inverted (`src` 0 → bit 1, 2 → bit 0) |
| `0x30003A4E(id, div)` | set a divider (bits 13:8 or 21:16, each with an update-strobe pair of bits above it) |
| `0x30003CCE(id, on)` | gate the clock: bits 28–31 of the ID's register; IDs `0x25`–`0x2B` are single bits in `+0x28`, `+0x2C` or `+0x200` |
| `0x30003F54(id)` | return the frequency in Hz (24 MHz, or the PLL from `+0x14` divided by `+0x1C` and the ID's dividers) |

A 37-entry table at RAM `0x2000D5C4` (image offset `0xB5C4`) gives, per ID, the register offset (bits 19:8) and which fields exist
(bits 31:20). Examples: ID `0x00` → `+0x0C`, `0x0D` → `+0xAC`, `0x10` → `+0xC4`, `0x16` → `+0xE4`, `0x17` → `+0xE8`.

| ID | User | Status |
|---|---|---|
| `0x00` | system / CPU clock (`0x30003F54(0)`) | Supported |
| `0x06`, `0x07` | switched to the PLL with the system clock (`0x300040F4`); ID 6 also feeds the flash controller timing (`0x30003430`) | Supported for 6; 7 unknown |
| `0x08`, `0x09` | two instances configured with a baud-rate divisor (`0x13010DF4`), probably UARTs | Hypothesis |
| `0x0A` | input clock of the PWM channels | Supported |
| `0x0B` | watchdog at `0xB0000000`: register `+0xA4`, descriptor `0x3F0_A40B` in stage 2's table (`0x10010BE0`); stage 2 turns it on before its `reboot` | Supported (2026-11-16, [Watchdog](#watchdog-stage-2-static-2026-11-16)) |
| `0x0C` | eFuse/OTP reader at `0xB0C00000` (`0x3000B1FA`, `0x3000B308`) | Supported |
| `0x0D` | GPIO | Confirmed |
| `0x0E` | block at `0xB0720000` (switched off in `0x130286EE`) | Unknown block |
| `0x10` | USB | Supported |
| `0x16` | IODMA (per-key LEDs) | Supported |
| `0x17` | `kscan` | Confirmed |
| `0x19` | SAR ADC at `0xB0300000` (battery voltage), on in `0x1301AC96`, off in `0x13028E48`; register `+0xF4` | Supported (2026-11-15, [Battery voltage ADC](#battery-voltage-adc-fw-113-static-2026-11-15)) |
| `0x28` | gate bit 20 of `+0x2C`, switched on in the reset path `0x3000269A` | Unknown |

No separate reset API was found: the drivers reset their blocks themselves (e.g. DWC2 `GRSTCTL`).

### Clock frequencies and the start-up sequence (fw 1.13, 2026-11-13 late)

**PLL** (`+0x14`): bits 11:0 = N, bits 25:20 = M, bits 14:12 and 18:16 = two post-dividers P1, P2; bit 27 = PLL off, bit 26 =
bypass/update, bit 31 = locked. f = 24 MHz × N / M / (P1·P2) (getter `0x30003526`, setter `0x30003698`). The system clock
(ID 0) is either the 24 MHz crystal or the PLL divided by `+0x1C` bits 13:8 and the ID's own divider.

**Frequency switch** `0x300024C2(MHz)` → `0x3000742E` (core voltage) and `0x300040F4` (PLL and dividers). Supported values:

| MHz | N / M / P | ID 0 divider | Voltage level |
|---|---|---|---|
| 24 | crystal | – | 6 |
| 32, 48, 64, 96 | 20/1/15, 18/1/9, 24/1/9, 20/1/5 | 1 | 8 |
| 128, 144, 160 | 32/1/6, 18/1/3, 20/1/3 | 1 | 8 |
| 220, 240 | 55/3/1, 40/2/1 | 2 | 11 |

**The vendor runs at 160 MHz**: early init (`0x30002604`) first sets 24 MHz and then ends with `0x30007CAE`, which switches to
`0xA0` = 160 MHz. The low-power path (`0x13020668`) drops back to 24 MHz. Above 96 MHz, `0x300040F4` first checks a chip ID read from eFuse
(`(word0 & 0xFFFF) >> 4` must be `0x831`, and the low byte `0x10`–`0x13` or `0x15`); otherwise it limits the clock to 96 MHz.

**`mtime`** counts at the system clock: the OS tick (`0x30002568`, interrupt 7 = machine timer) adds `sysclk / 1000` to
`mtimecmp` (`0xE0004000`) for a 1 kHz tick. Supported (vendor computation), not measured. The vendor's millisecond delay
(`0x13010DA4`) uses a separate 1 MHz hardware timer instead (one of the channels at `0xB0101000`+, read through `0x30006EF4`).

**PMU / always-on block** (`0x3000730C`, run first in the reset path): `0xB0700000` and `0xB0710000` (`+0x04`…`+0x0C` reset/wake
reasons, `+0x2C`, `+0x78`…`+0x8C`). It reads 10 trim bytes from eFuse offset 15 (`0x3000B1FA`) and sets the core voltage to
level 6. A voltage level is three values from a table at RAM `0x2000BB4C` (level 6: `0x0C`, `0x2052`; level 8: `0x0C`, `0x3043`;
level 11: `0x0F`, `0x3043`), each adjusted by a trim:
- `0xB0700024` bits 16:12 (with a handshake on `0xB0710090`);
- `0xB0700020` bits 15:12 = level + trim;
- `0xB07100B8` = value | `0x10000`, written by `0x100021E0` right before a `wfi`, with only interrupt 11 enabled. This looks
  like a regulator mode change that completes during the `wfi`.

When raising the clock the vendor raises the voltage first; when lowering, it lowers the clock first.

**eFuse/OTP** at `0xB0C00000` (clock ID `0x0C`): `0x3000B308(offset, buf, len)` reads up to 32 bytes, one byte per command
(`+0x00` address in bits 8:4 and start bit 0, `+0x08` status, `+0x0C` data). Word 0 = chip ID, bytes 15–24 = PMU trims.

**Start-up order in the vendor reset path** (`0x3000269A`): FPU on (`mstatus.FS`), T-Head CSR `0x7E1` bit 2, CLIC set-up →
PMU init `0x3000730C` → clock init `0x30002604` (clock base, `+0x10` divider 2, `+0x08` bit 0 = 1 after a ready bit, OS tick) →
zero `.bss` (`0x2000E1E0`–`0x20015360`, `0x20018000`–`0x2001F238`) → gate `0x28` → remap → `0x30003430` (ID 6 source and divider,
then the flash controller `0xA1000000` timing) → drivers → `main`. The switch to 160 MHz happens in `0x30007CAE`.

**Interrupt numbers** (from the calls to `0x30003354(irq, handler, arg)`, which fills a 64-entry handler table at `0x2000DDF0`):
7 (early init `0x30002568`), 22 USB, 23 GPIO, 45 `kscan`, 47 IODMA, 53 (`0x130111EA`), 55 (`0x1301A97C`), 60 (radio,
`0x130326A8`), 63 (`0x1301A704`, block `0xB0720000`).

### The switch to 160 MHz in detail (fw 1.13, 2026-11-13 night)

Decompiled for our milestone M1b ([firmware/src/clock.rs](../firmware/src/clock.rs) follows it step by step). **Confirmed on the
keyboard 2026-11-13** by our M2 diag firmware: the sequence below took the CPU to 160 MHz, and USB then ran at high speed. Details:

- When our firmware starts, the **PLL is already running** (`0xB0600014` = `0xD0411055`: N 85, M 4, locked), left on by the
  ROM or the bootloader, while the CPU, flash, USB and ID 7 clocks run from the crystal. The vendor's early init switches it
  off first (`+0x14` bit 27); our firmware does the same before reprogramming it.
- Both regulator changes (`0xB07100B8` = `0x2052`, then `0x3043`) completed inside the `wfi`, after 1649 and 719 CPU cycles.
- `mtime` counts at the system clock: 24.0008 MHz before, 160.0008 MHz after, measured against `mcycle` (confirmed).
- eFuse word 0 (chip ID) is `0xD2138312`; it passes the vendor's check for more than 96 MHz.

- **Clock-ID descriptors** (table at RAM `0x2000D5C4`, one word per ID: ID in bits 7:0, register offset in bits 19:8, flags in
  bits 31:20). The flags say which fields exist: `0x01` source select (bit 0), `0x02` divider in bits 13:8, `0x04` divider in
  bits 21:16, `0x08`/`0x10` gate bits 28/29 are meaningful, `0x20`/`0x40` set bit 30/31 when the clock is gated on. Examples:
  ID 0 (CPU) `0x07B00C00`, ID 6 `0x05F08006`, ID 7 `0x05F08407`, ID `0x0C` (eFuse) `0x0340A80C`, ID `0x10` (USB) `0x0500C410`,
  ID `0x12` `0x0200CC12`.
- **Gate bits 28 and 29** are "on, from the PLL" and "on, from the crystal". `0x30003842` switches a source glitch-free: it
  sets both, changes bit 0, then clears the one that no longer applies (or both, if the clock was off). For ID 0 it also sets
  `0xB0600008` bit 8 and waits a few cycles.
- **Dividers** (`0x300035BA`): a 6-bit field holds divider − 1; the bit 7 above the field is pulsed before the write and the
  bit 6 above it after. `0x30003A4E` sets bit 29 around a divider change on a clock that is gated off.
- **PLL** (`0x30003698`): set bit 26, clear bit 27 (on), write M, N, P1, P2, wait for bit 31 (lock), clear bit 26, then set
  `0xB060001C` bit 28. For 160 MHz: N 20, M 1, P1 3, P2 1.
- **Order for 24 → 160 MHz** (`0x300024C2` → `0x3000742E`, then `0x300040F4`): core voltage to level 8, PLL, `0xB060001C`
  divider 1, ID 0 divider 1 and source PLL, ID 6 divider 1 and source PLL, ID 7 divider 1 and source PLL. The flash controller
  is retimed afterwards (`0x30003430`). The early init has already set the bus divider (`0xB0600010` bits 13:8 = 1, i.e. ÷2, for
  IDs `0x28`/`0x29`) and cleared the registers of IDs 6 and 7, so ID 7 stays gated off.
- **Core voltage** (`0x3000742E` with the table above). Raising: `0x300071B2(value)`, `0x30007178(level)`, then
  `0x3000728E(mode)`:
  - `0x300071B2`: `0xB0700024` bits 16:12 = value + trim A, bits 27:24 cleared, bit 26 set; if bit 20 was clear, bit 20 is set
    as well, then it waits for `0xB0710090` ≠ 0, writes 1 there, and sets `0xB0700018` bits 16:12 = trim B.
  - `0x30007178`: `0xB0700020` bits 15:12 = level + trim C.
  - `0x3000728E`: unless `0xB07100B8` already holds the mode, disable all registered interrupts, enable interrupt 11, and call
    `0x100021E0`. That routine runs from the `0x1000` view and writes mode | `0x10000` to `0xB07100B8`. It then executes
    `wfi`, invalidates the I-cache and cleans and invalidates the D-cache.
  - The PMU init at reset does the same for level 6 and then sets `0xB0700014` bits 14:12 = trim D + 2.
- **Trims** (eFuse bytes 15–24, read as `e[0..10]`): A = (`e[3]` & 31) − 14, B = (`e[7]` & 31) − 17, C = (`e[0]` >> 4) − 8,
  D = (`e[9]` >> 5) − 4. Each result is clamped to its field.
- **eFuse read** (`0x3000B1FA`): clock ID `0x0C` on; pulse `+0x00` bit 12; `+0x10` bits 8:0 = MHz × 10; wait for `+0x08`
  bit 8. Then per byte: wait for `+0x08` bit 0 to clear, put the address in `+0x00` bits 8:4, set bit 0, and wait for both to
  clear. `+0x08` bit 4 set means retry (up to 17 times). The byte is in `+0x0C`. Clock ID `0x0C` off.

## Reset and boot mode (fw 1.13, 2026-11-13 night)

Static analysis of the vendor app and the mask ROM, **confirmed on the keyboard on 2026-11-13** with our M2 diag firmware:
the soft reset re-enumerates within 1 s, and boot mode 3 starts the ROM USB loader (`a700:0002`) without `BOOT`.

- **Soft reset of the whole chip** (`0x130273F8`, the vendor HID command `0xF0` on the OTA channel, see below): disable
  interrupts, run the drivers' shutdown hooks, then write 3 to `0xB0700008`. Next, `fence`, `th.dcache.call`, `fence`, and set
  bits 1:0 of the T-Head CSR `0x7E1` to `10`, then spin. Ghidra's decompiler drops the store to `0xB0700008`; the disassembly
  shows it. CSR `0x7E1` reads `0x14` while running. **Writing bits 1:0 = `10` resets the whole chip (confirmed).**
- A second reset path (`0x1301AC4C`, used to enter the RF test mode) writes a configuration block to `0xB0710014` and
  `+0x60`…`+0x7C` and then writes 2 to `0xB0710000`. It looks like a power-down with wake-up and is not used by us.
- **`0xB0700008` is kept across that reset:**
  - The RF-test command `F1 02` sets bits 31:8 to `0x1234` (keeping the low byte) before the second reset path. `main`
    (`0x1302C642`) then reads `0xB0700008 >> 8` and starts the RF test mode if it is `0x1234`.
  - NationalChip's stage-2 loader writes 0 to it after a successful `download` ([xloader-protocol.md](xloader-protocol.md)).
  - `bootx`'s changelog (Chinese, read from `bootx.exe`) says: v1.12.10, "Sagitta: clear the boot_mode flag after programming";
    v1.12.11, "fix the reset button not working on Sagitta after programming".
- **The mask ROM reads the low 4 bits of `0xB0700008` as a boot mode** (confirmed: ROM dump read by our firmware,
  2026-11-13, kept in `work/rom/`; the decision function is at ROM `0x4B70`, the getter at `0x469E`). Interface 1 is the ROM's
  `uart0`, interface 3 its `usb` (names of the ROM's device objects):

  | Mode | ROM action |
  |---|---|
  | 0 | Normal: check `BOOT` (`~0xB0700000` bit 0, getter `0x4690`). Not held: boot from flash; if that fails, the loader on both interfaces. Held for ≥ 8 of 10 samples and then long enough: the loader on both interfaces (that is our `JP1` method). |
  | 1 | Boot from flash, retried until it succeeds |
  | 2 | Loader on UART only |
  | **3** | **Loader on USB only** (confirmed on the keyboard) |
  | 10 | Loader on both interfaces |
  | other | Boot from flash, retried |

  So the vendor's `0xF0` command is "reboot into the USB loader". It also explains the `bootx` changelog: a `boot_mode` left
  set after programming sends the chip back into the loader at every reset. The bootloader (`BINH`) does not read the
  register. The ROM writes progress codes to `0xB070000C` (`0x4628`: OR in bit n).
- It survives the soft reset (confirmed). Whether it also survives `RST` was not tested; the `bootx` changelog suggests it
  does. In our tests a successful stage-2 `download` always cleared it, and the chip then booted normally after `RST` or
  stage 2's `reboot`.
- **Vendor OTA channel:** the HID OUT handler `0x13010F92` (EP 8 OUT, interface 1, 64-byte reports, no report ID) passes each
  report to `0x1302739A`: first byte `0xF0` = the reset above; `0xFF`/`0xF1` = OTA messages for the OTA task; anything else is
  copied to a buffer for the settings code. The web driver has a command 240 = `0xF0` named `OTA_UPGRADE_PRE_CMD` ("upgrade
  preparation command"). It is sent only in its screen-OTA flow, framed as `AA F0` and addressed to the screen's own OTA
  device (VID/PID `0x1919:0x1919`), not to the keyboard (`KeyboardSettings-*.js`, `sendOtaUpgradeCommand0xf0`).
- **`0xF0` confirmed from the host (2026-11-13 22:55):** a 64-byte output report `F0 00 …` on interface 1 (hidraw, no report
  ID) made fw 1.13 reset into the ROM USB loader (`a700:0002`) within a second. Before the reset the handler sends a 1-byte
  input report `0x80` and waits 10 ms (disassembly at `0x130273F8`). Tool: `tools/vendor-loader.py`.

### Idle power-down with SRAM kept (fw 1.13, static, 2026-11-25)

fw 1.13 does not just `wfi` when idle. Whenever no wake lock is held and the next OS timer is more than 4 ticks away, it
powers the core down, keeps SRAM, and wakes through the reset handler. Read from the decompiled code (`work/out/deepsleep*.txt`,
Ghidra project `c87`); nothing here was tested on the hardware. The PMU bases are `*(gp-0x424)` = `0xB0710000` (AON,
as `0x3000728E` uses it for `+0xB8`) and `*(gp-0x420)` = `0xB0700000` (as `0x30007178` uses it for `+0x20`), both set in
`0x3000730C`.

- **Framework** (a NationalChip PM layer, names ours): the idle hook `0x1301A704` is registered in the idle-hook table
  (`0x1302F32C`, 4 slots at `0x2000E598`) by `0x1301AC24`, the last step of the reset path `0x3000269A`.
  - *Wake locks:* a list at `0x2000E3C4` of `{next, count, name}`. Register `0x1301B26E`, lock `0x30007524` (count + 1),
    unlock `0x30007546` (count − 1, not below 0), clear `0x1301B2A4`, remove `0x13029F6E`.
  - *PM devices:* a list at `0x2000E3C8` of `{next, suspend, undo, resume, …}`, registered with `0x1301B18E`.
  - *PM notifier:* `*0x2000E3D4` (set in `0x1302C7AE`), called with 2 (before suspend), 3 (suspend undone), 4 (power-down
    now) and 1 (resumed).
- **The idle hook `0x1301A704`**, interrupts off:
  1. If any wake lock count is non-zero: plain `wfi`, return.
  2. Notifier(2); each PM device's suspend. One returning < 0 undoes it (`0x1301A6E0`: the `undo` callbacks,
     notifier(3)) and returns without sleeping.
  3. The time to the next OS timer (`0x13030C08`, in OS ticks = ms; now = `0x1302F196`). If it is 4 ms or less
     (`0x13045254` = 4.0): undo and plain `wfi`. Else the **AON sleep timer at `0xB0720000`** (clock ID `0x0E` on,
     interrupt `0x3F` → `0x1300E4DC`) is set to wake after `(ms − 4) · 48000 · 8 / rc_period` counts (`0x13045258` =
     48000.0, `0x1304525C` = 8.0, `rc_period` = `*0x2000E3D0`, the AON RC oscillator period measured by the hardware
     frequency meter at `0xB0600300`: `0x1301A97C` starts it with `0xB0600304 = 0xB4000007`, and IRQ 55 `0x13015D22`
     latches `(0xB060030C & 0xFFFF) + 1` into `0x2000E3D0` at `0x13015D6A` — for a ~32 kHz RC oscillator, `rc_period`
     ≈ 12,000, giving ~32 ticks/ms, confirmed statically): `+0x0C` = 0, then bit 4 with `+0x20` = `0x8000` (if
     `0x2000BBE8 == 1`) or bit 2, `+0x08` = 0, two sync waits on `*0xB0720000` changing while setting `+0x0C |= 4`,
     `+0x04` = now + count, `+0x0C` bit 0 = 1 (enable). `0x2000BDA0` bit 2 records "timer wake".
  4. `0xB0700010` bit 8 and `0xB0700028` bit 20 (RF PA rail) cleared; the OS tick (interrupt 7) stopped (`0x1302F296`);
     the wake set-up in `0x2000BDA0`… written to AON `+0x14` and `+0x60`…`+0x7C` (`0x13026B08`); then a context save
     (`0x13030D48`, `0x1302A46C`) that calls the power-down `0x1301A9B8`.
  5. **Power-down `0x1301A9B8`:** notifier(4), **AON `+0x2C` |= `(0x10002180 & 0x3FFFF) | 0x80000000`** (bit 31 =
     warm-wake enable, bits 17:0 = SRAM offset of reset handler `0x10002180`), `th.dcache.call` flush (`0x13010820`),
     **AON `+0x00` = 2**, `wfi`, then spin. (Unless `0x2000BDA0` bit 5 is set, which only the BLE sleep path
     `0x1300F728` sets: then the BLE core's deep sleep is armed instead, `0xB0710044` and `0xB4000030` |= 5.)
     Compare software reboot `0x1301AC4C`, which also writes `AON +0x00 = 2` (with `AON +0x14 = 1`, `+0x60..+0x7C = 0`,
     and `AON +0x2C` bit 31 clear) to cold-boot through mask ROM and bootloader.
  6. After the wake (below): the OS tick advanced by the time the AON timer counted (`count · rc_period / 384000.0`,
     `0x13045260`), the AON timer stopped (`0x130286EE`), each PM device's resume, overdue OS timers run, notifier(1).
- **Wake-up bypasses mask ROM and bootloader completely (confirmed, 2026-11-25):** mask ROM (`work/out/rom.asm`,
  `0x140`→`0x47F6`) never reads `0xB071002C` (and would overwrite `0x20022000`–`0x20023D7C` if executed). With
  `0xB071002C` bit 31 set, hardware jumps directly to `0x1000_0000 | (0xB071002C & 0x3FFFF)` = `0x10002180` →
  `0x3000269A`:
  - **What survives:** SRAM (`0x20000000`–`0x20028000`, so `.data`, `.bss`, stack, and PMU eFuse trims stay intact), AON
    block (`0xB0710000`, including `+0x2C` and wake status), and the AON sleep timer (`0xB0720000`).
  - **What is reset and re-initialized in `0x3000269A` on wake reason 5:** FPU enable (`mstatus |= 0x2000`), CSR
    `0x7E1 |= 4`, CLIC (`0xE0800000`..), PMU init `0x3000730C` (its **very first write clears `0xB071002C` bit 31**;
    then latches/clears AON `+0x88`/`+0x8C`, `+0x78`/`+0x80`, `+0x04`/`+0x10`, `+0x08`/`+0x0C`/`+0x1C`/`+0x20`; skips
    eFuse trim reads on wake reason 5), early clock init `0x30002604` (gates all peripheral clocks off, re-runs
    `0x3000494C(8, 8)`, restores the saved CPU clock from 24 MHz via `0x300024C2`), **skips `.bss` zeroing**, re-inits
    XIP/SPI flash from SRAM (`0x30003CCE(40, 1)`, `0x300027E4`, `0x30003430`), re-enables I/D caches (`0x130108A0`,
    `0x1301085E`), re-inits `ht` (`0x13015738`), resets pad/pinmux (`0x13010A2C`: clears pad bit 3 across pins 0–44 and
    sets pins other than 10, 11, 24 to mode 8), restarts the RC frequency meter (`0x1301A97C`), and jumps via
    `0x1302F25E` → `0x13030270` back to the saved context in `0x1301A704`. The main-domain watchdog (`0xB0000000`, clock
    `0x0B`) is likewise reset/off across power-down.
- **What the drivers do around it (updated 2026-11-25):**
  - `kscan` (PM device `0x2000D658`, wake lock `kscan` at `0x2000E664`): suspend `0x13031E7A` sets pad bit 15 on the
    row pins (`0x13010AB4(pin, 1)` → `0xB0730100 + 4·pin |= 0x8000`); resume `0x13031F5C` re-initialises the block
    completely (clock `0x17` at 8 MHz, registers, DMA buffers, interrupt 45). Pin wake is configured by `0x1301AA26` →
    `0x13026CD0` (rejects pins 22, 23, 35; maps pins 0–21 to `AON +0x68`/`+0x24` bit `pin`, pins 24–38 and 40–44 to
    `AON +0x6C`/`+0x28` bit `pin − 24`, polarity bit 1 = active-low; master enable `AON +0x14` bit 1 = `0x02`, status
    `AON +0x04` bit 1 = `0x02`, clear `+0x10`/`+0x1C`/`+0x20`; also writes `1` to `0xB0730000 + 4·pin`; verified on
    silicon 2026-12-07 in M4 0.50).
  - **SmartRF link layer (`0x13031118`) and `app_kb` (`0x13020668` → `0x1301DA4E`) — confirmed statically (2026-11-25)
    that fw 1.13 does NOT power down between 100 ms connected SmartRF events:**
    - Decoding the app event callback `0x30008E46` (strings `0x130516B0`–`0x1305174C`) identifies the `SRF_EVENT_*`
      values: `0` = `PAIR_START`, `1` = paired, `2` = `PAIR_FAILED`, `3` = `CONNECTE_START`, `4` = `CONNECTE_CANCEL`,
      `5` = `CONNECTE_FAILED`, **`7` = `CONNECTED`**, **`11` = `DISCONNECTED`**, `15` = RX data.
    - In `0x30009BEA`, mask `0x89` (bits **0, 3, 7**) **locks** the `srf` wake lock (`0x30007524`), and mask `0x836`
      (bits **1, 2, 4, 5, 11**) **unlocks** it (`0x30007546`); no other caller unlocks `srf`. So the `srf` wake lock is
      held for the entire time SmartRF is pairing, connecting, or **connected**.
    - In `0x13020668` → `0x1301DA4E` (`"enter sleep!\n"` at `0x1301DB02` / `"enter deepsleep!\n"` at `0x1301DC30`): when
      the keyboard's idle timeout fires in 2.4 GHz mode (`844(gp) == 1`), `app_kb` clears its own wake lock (`gp+344`),
      turns off LEDs/IODMA and `kscan`, and calls **`User_24G_Mode_Disable` (`0x1301B4DE` → `0x13031532`)**, which
      sends a disconnect packet and triggers event 11 (`DISCONNECTED`) to release the `srf` lock. Only then does
      `0x1301A704` enter `AON +0x00 = 2`. On keypress wake (`"exit sleep!\n"` at `0x1301DB86`), it re-enables LEDs and
      `kscan` and calls **`User_24G_Mode_Enable` (`0x1301B3CC`)** to reconnect.
    - Consistently, the SmartRF PM device `0x2000D57C` resume (`0x13031B6C` → `0x13031A2E` → `0x130326A8` →
      `0x30004AA4(0, rate, 1)`) runs the **full synthesizer + I/Q calibration** on every wake and resets the SmartRF
      engine timer (`0x13031988`: `0xA02000A8 = 0xFFFFFFFF`), confirming it is designed for idle-disconnect wake rather
      than 100 ms connected intervals. (By contrast, BLE mode `844(gp) == 2` can enter `AON +0x00 = 2` between BLE
      connection intervals via `0x1301B2C6` / `0x1300F728`.)
  - The settings store (PM device `0x2000BE38`) writes its 8 KiB cache at `0xEE000` back to flash on suspend if dirty.
- **Implication for M3:** while connected on 2.4 GHz, fw 1.13 stays out of `AON +0x00 = 2` (it gates the PHY clock
  between transfers and uses `wfi`, and enters `AON +0x00 = 2` only after an idle timeout disconnects the 2.4 GHz link,
  waking on a keypress to reconnect). Step (a) in M3 0.45 (`radio gate on` + `power slow idle`) already goes *further*
  than fw 1.13 during connected 2.4 GHz intervals (dropping to 24 MHz, PLL off, and voltage level 6 between 100 ms
  events), while step (b) (`AON +0x00 = 2`) is the right mechanism for **long-idle sleep** (after minutes of inactivity,
  disconnecting the 2.4 GHz link and waking on keypress).

### Watchdog (stage 2, static, 2026-11-16)

From NationalChip's stage-2 loader (`work/nationalchip/v1139/sagitta_stage2.bin` at `0x10002800`, disassembly
`work/out/s2.asm`). fw 1.13 has no `lui` of `0xB0000` and was not searched further.

- **Base and driver state:** the driver's state at `0x20011BC4` holds the base `0xB0000000` as initialised data (image
  offset `0xF3C4`; the data view `0x2001xxxx` equals the load address `0x1001xxxx`, as `0x20011CBC` = `0xB0710000`
  shows). Clock ID `0x0B` (`0x100052F2(11, 1)`, the generic gate of `0x100033DA`), interrupt 40 (`0x10005866(40, …)`).
- **Registers** (the layout and the restart key `0x76` are DW_apb_wdt's): `0x10004AC8` (set-up) clears or sets `CR` bit 1
  (response mode) by its argument, picks the smallest `i` with `2^(16+i) / rate` above the timeout in ms / 1000, writes
  `TORR` = `i | i << 4` (or `0xFF`), then `CRR` = `0x76`; `0x10004B36` sets `CR` bit 0 (enable), `0x10004B44` clears it
  (stop), `0x10004B50` writes the restart key.
- **`reboot` command** (`0x1000AB28` → `0x10005DFE` → `0x10004B6A`): clock ID `0x0B` on, `CR` bit 0 and bit 1 cleared,
  `TORR` = 0 (`2^16` cycles), `CRR` = `0x76`, `CR` bit 0 set, then a spin. So a timeout in mode 0 resets the chip
  (inference: NationalChip's own reboot relies on it). The driver also clears the enable, which has no effect on the
  keyboard (below).
- **Our use (M3 0.17, `src/wdt.rs`):** mode 0, the rate measured against `mtime` at start-up, a timeout of at least 4 s,
  fed every 250 ms ([firmware/README.md](../firmware/README.md#crash-record-watchdog-and-alert-m3-017)).
- **On silicon (2026-11-16, M3 0.17):**
  - **Clock 24.0 MHz** (measured 23 999 969–24 000 469 Hz: the crystal): top 11 = 5592 ms, top 15 = 89.5 s.
  - **The enable does not clear:** `CR` still read `0x1` after our write of bit 0 = 0 (stage 2 clears it too, without
    effect here). So once enabled it runs until a reset.
  - **`CCVR` right after the enable and the restart** gave no usable value in 3 of 4 starts of the first 0.17 build
    (the rate came out as "not counting"); the watchdog then ran unfed at top 15 and reset the chip after 89.44 s,
    three times. Waiting until `CCVR` reads a loaded value before measuring fixed it.
  - **A watchdog reset keeps SRAM** (our crash record survived ours and stage 2's `reboot`). The start-up after it did
    not find the watchdog running (its clock gated again or `CR` bit 0 clear; not told apart). AON `+04`/`+78`/`+88`
    read `0x0`/`0x2`/`0x41` after a watchdog reset (soft reset `0x0`/`0x0`/`0x40`, power-on `0x1`/`0x2`/`0x17F`).
  - A soft reset (CSR `0x7E1`) did not leave it running either (no "found running" at the starts after `crash test
    trap`/`panic`).
  - **No watchdog in a ROM-loader session (static, 2026-11-16 evening):** nothing between the reset and the end of a
    `xloader.py` session can start it again. The mask ROM never addresses `0xB0000000` and gates on only clocks 1, 6,
    7, 10, 16 and 18 (its gate routine `0x44A6`, called only through `0x990`); BINH does not touch the clock block;
    stage 1's clock table (`0x20001CC0`, 11 entries) has no ID `0x0B`; stage 2 gates `0x0B` on only in `wdt init`
    (`0x10005D32`, its watchdog test command, entry `0x1000FBC0`) and `reboot` (`0x10005DFE`), and `xloader.py`
    sends `reboot` only as its last command. Since the starts after soft and watchdog resets never found it running
    and nothing between the reset and our start-up touches it, the reset itself stops it (gate or block reset; still
    not told apart). So the 89 s that `wdt::stop_for_loader` leaves are not a limit on a loader session (a write of
    bank A takes about 2 s, `work/xloader/20261116-175804-write.txt`). Inference from the code and the starts above;
    a direct check: no disconnect of `a700:0002` in `journalctl -k` while a loader session sits idle for 2 minutes.

## Battery voltage ADC (fw 1.13, static, 2026-11-15)

From the disassembly (`work/out/app113_flash.asm`) and Ghidra (`work/ghidra`). Nothing was run on the keyboard. The
only user of the ADC is the battery code: fw 1.13 has no other caller of its read routine `0x13010AE2` and no other
reference to its driver state (`0x2000ED9C`) or to `0xB0300000`/`0xA8000000`. So this ADC measures neither the NTC nor the
tilt motor current.

### Blocks and state

- **SAR ADC registers at `0xB0300000`, result FIFO at `0xA8000000`.** The driver keeps both bases in a struct at RAM
  `0x2000ED9C` (`+0` and `+4`, written in `0x1301AC96`). Function names and register meanings below are ours.
- **Clock ID `0x19`** (register `0xB06000F4`, descriptor flags `0x3F`: source select, dividers 13:8 and 21:16, gates 28/29,
  bit 30 set when on). The init calls `0x30003842(0x19, 0)` (24 MHz crystal), `0x30003A4E(0x19, 2)` and `0x30003CCE(0x19, 1)`.
  On the crystal the divider call writes bits 21:16 = 1 and bits 13:8 = 0, so the ADC clock is 12 MHz (inference from
  `0x30003C34`, which multiplies the two dividers). Gated on, bits 29 and 30 are set.
- **Interrupt 52** is registered with the handler `0x1300E326` (`0x30003354(0x34, …)`), but the interrupt mask
  (`+0x10`) stays 0 and the callbacks are null: **the vendor polls**.
- **No pad or pinmux set-up**: the init touches no pinmux, pad or GPIO register. The battery input is therefore an
  internal channel (inference: a `VBAT` input of the SoC).
- Flags (RAM): `0x2000E3C0` (`gp`+480) = initialised, `0x2000E3B8` (`gp`+472) = calibrated, `0x2000E3BC` (`gp`+476) =
  reference trim, `0x2000E104` (`gp`−220) = 1800.

### Init (first call of `0x1301AC96`, in this order)

1. Clock ID `0x19` as above.
2. `0xB5000038`: set bits 0, 2, 4 and 6, one read-modify-write each.
3. `0xB5000040`: bit 28 = 1, bits 26:24 = 1, bits 7:4 = 0, bit 0 = 1.
4. `0xB5000044`: bit 30 = 0, bit 28 = 1, bits 26:24 = 2, bits 7:4 = 3, bit 0 = 1.
5. `0xB500003C`: bit 24 = 1, bit 30 = 1.
6. FIFO `+0x0C` = `0x20`; SAR `+0x08` bit 4 = 0; FIFO `+0x04` bit 16 = 0; FIFO `+0x204` = 0.
7. SAR `+0x08`: bit 12 = 0, bits 16 and 0 = 1.
8. `0xB5000044` bits 23:16 = 1.
9. Register interrupt 52 (not needed for polling).
10. **Reference trim from eFuse** (`0x3000B1FA`, one byte each at offsets `0x1E` and `0x1D`): a 6-bit sign-magnitude
    value, magnitude = ((byte `0x1D` & 7) << 2) | (byte `0x1E` >> 6), sign = byte `0x1D` bit 3. The reference is
    **Vref = 1800 + trim** (mV, inference from the use below). A failed read gives trim 0. Our keyboard's eFuse (read by
    our console, 2026-11-13) has `0x09`, `0x06` there: trim −4, Vref = 1796 mV (computed).
11. **Self-calibration** (once per power-up; skipped with the log "sar cal failed, already caled" if the flag is set):
    two runs of 10 conversions on input 6 (slot `0x10F6`, slot time 40). Run A with SAR `+0x240` = `+0x23C` = 1 and
    `+0x244` = `+0x238` = 0; run B with the opposite. The expected codes are 24/25 and 1/25 of full scale:
    hi = round(⌊⌊Vref·24/25⌋·40950/Vref⌋ / 10) ≈ 3931, lo = round(⌊⌊Vref/25⌋·40950/Vref⌋ / 10) ≈ 164 (40950 = 4095·10).
    With the means A and B (rounded): **gain** = (hi − lo)·2048 / (A − B) (Q11, 2048 = 1.0) and **offset** =
    round(lo / (gain/2048) − B) (soft-float `__divdf3` `0x1302B27E`, `__subdf3` `0x1302B9C0`, rounding half away from
    zero). Then **SAR `+0x0C` = `0x10000000` | (gain & `0xFFF`) << 16 | (offset & `0x1FFF`)**, and the four switch
    registers go back to 0. The shutdown writes `+0x0C` = `0x08000000`, i.e. gain 1.0, offset 0, bit 28 clear, which
    supports the field layout. Inference: the hardware returns (raw + offset)·gain/2048 when bit 28 is set; this is the
    only formula for which the vendor's offset maps B to lo and A to hi. Inference: `+0x238`–`+0x244` switch input 6 to
    two internal reference levels.

### One conversion run (`0x13010AE2(config, buffer)`)

The config struct is `0x50` bytes: 16 slot descriptors (u16) at `+0x00`, mode `+0x20`, conversions per slot `+0x24`, a
value for SAR `+0x70` at `+0x28`, 16 slot times (u16) at `+0x2C`. The routine:

1. Mode 3 only: FIFO `+0x10` = `0xFE0` (a threshold, hypothesis). With mode ≠ 3 and count 0 it returns −2.
2. SAR `+0xB4` = conversions per slot; SAR `+0x70` = config `+0x28`; FIFO `+0x04` bits 1:0 = mode.
3. For each pair of slots i = 0…7: SAR `+0x30`+4i = slot 2i | slot 2i+1 << 16; SAR `+0x50`+4i = time 2i | time 2i+1 << 16,
   each time at least 4. **Slot descriptor**: bit 12 = enabled, bit 8 = differential (inference; with it set, equal inputs
   are rejected with −3), bits 3:0 and 7:4 = the two inputs (`0xF` as the second input in single-ended use).
4. SAR `+0x14` = `0x15` (clear status), SAR `+0xB8` = 1 (start).
5. Loop until done: while FIFO `+0x14` bit 8 is clear (not empty), store the halfword of FIFO `+0x18`; when the FIFO is
   empty and SAR `+0x14` bit 0 (done) is set, stop. There is no timeout.
6. SAR `+0x14` = 5. Returns the number of samples read.

### Battery reading (`0x1301AC96`, every call)

1. SAR `+0x26C` = 1 and `+0x270` = 1 (never cleared again; hypothesis: they connect the battery input).
2. One run in mode 0: **slot 0 = `0x10F8` (input 8, single-ended), 3 conversions, slot time 400**, all other slots off
   (time 4). The vendor also invalidates the D-cache lines of the stack buffer first (`0x13010836`), which a CPU read
   from the FIFO does not need.
3. **Result in mV = ((s1 & `0xFFF`) + (s2 & `0xFFF`))·Vref >> 11**, with s1 and s2 the second and third sample (the first is
   dropped). That is mean code × Vref × 4 / 4096, so **the battery input is scaled by 1/4** before a 0–Vref, 12-bit
   conversion (inference: an internal divider), about 1.76 mV per code at the battery. A failed run returns 0.

Confirmed from the code: this result is what the percentage table below uses, and that table only makes sense in mV of a
Li-ion cell (3115–3934). Not measured: the actual scale against a voltmeter.

### On silicon (M3 0.10, 2026-11-15 11:32, cable in)

Our firmware's copy of the recipe (`firmware/src/battery.rs`) ran on the keyboard. **Confirmed:**

- The init, the FIFO (`+0x14` bit 8 = empty, data at `+0x18`) and the done bit (SAR `+0x14` bit 0) behave as decoded:
  every run returned exactly the conversions asked for, with no timeout (0 failed readings).
- The FIFO words carry the code in bits 11:0 and 0 in bits 15:12 for a single slot 0 (`0x0a57 0x0a5d 0x0a5b`).
- eFuse trim −4, **Vref 1796 mV**.
- Self-calibration: means **A = 4020, B = 109** against the expected 3931 and 162, so the raw ADC spans about 3.8 %
  more codes than ideal (gain 1973/2048, offset +59). The codes read after it are corrected by the hardware
  (inference: they are close to each other and consistent with that gain, but the raw codes were not read).
- One reading (three conversions, slot time 400) takes **130 µs**; the set-up with eFuse and calibration 196 µs.
- Pins 2 = 1 and 25 = 0 with the cable in.

**Open: the result is 4646–4659 mV with the cable in**, above any Li-ion cell (4.2 V, 4.35–4.4 V for high-voltage
cells; the charger cannot hold the cell there). Codes about `0xA5A` = 2650 of 4096. Hypotheses:

- (a) **Input 8 sees a power-path or system node, not the cell.** With USB in, that node would sit at VBUS minus a
  diode or switch drop (5.0 V − about 0.35 V ≈ 4.65 V fits; `D7` on the power board is a candidate). On battery it
  would follow the cell minus a small drop. The vendor's code is consistent with this: while charging it only lets the
  shown percentage rise by 1 % per about 30 s, and its 100 % threshold (3934 mV) would be passed at once with USB in.
- (b) **The 1/4 scale is wrong.** Against it: the vendor's table is in the same units as this result, and its bands
  (1 % at 3115, 50 % near 3690, 100 % from 3934) have the shape of a Li-ion discharge curve in mV; with another
  scale (for example 1/3, which would make today's reading 3.49 V) the table would put 100 % at 2.95 V. The table
  only fits if the result is in mV, so the scale is probably right and the node is the question.
- The decisive test: a reading with the cable out (then the node should drop to the cell's voltage, 3.6–4.2 V).

**Cable-out test (2026-11-15 11:37–11:42): hypothesis (a) confirmed.** History entries (one a minute, mean of 4):
4659, 4645, 4649, 4651 mV with USB in (pins 2/25 = 1/0), then **4124, 4123, 4124, 4125, 4124 mV** with the cable out
(`usb suspended`, pins 0/1), and right after the replug 4452 mV (pins 1/1, charging). So:

- **With USB power in, input 8 is not the cell**: about 4.65 V with the charge full (pin 25 low) and about 4.45 V while
  charging (pin 25 high). Readings are the cell voltage only with the cable out (pin 2 low).
- **On battery: 4124 mV, steady within ±1 mV over 4 minutes** (full cells; the vendor's table gives 100 %). This is
  plausible for a full Li-ion cell, so the 1/4 scale is plausible too (not checked with a voltmeter).
- The keyboard has two 4000 mAh packs (left and right, user), most likely in parallel (8000 mAh), so one cell voltage.
- **Charger pins, supported by observation:** pin 2 high = USB power (1 with the cable, 0 without); pin 25 low = charge
  full (0 with USB and full cells, 1 on battery thanks to the pull-up, 1 while charging after the replug).

### Percentage (`0x13024584(n)`)

The ring of results (`0x200103E8`, n = 10 or 15) is averaged without one minimum and one maximum (sum / (n − 2)). The
table works on that mean v (mV); in the source it was probably v + 65 against thresholds 65 mV higher (the code adds 65
and compares with 3999). Lower ends of the bands:

| % | 100 | 99 | 98 | 97 | 94–96 | 89–93 | 75–88 | 66–74 | 62–65 | 58–61 | 55–57 | 52–54 | 49–51 | 45–48 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| v ≥ (mV) | 3934 | 3909 | 3887 | 3865 | 3845 | 3826 | 3805 | 3785 | 3766 | 3745 | 3726 | 3706 | 3685 | 3665 |

| % | 36–44 | 30–35 | 26–29 | 23–25 | 19–22 | 17–18 | 15–16 | 13–14 | 10–12 | 8–9 | 6–7 | 4–5 | 3 | 2 | 1 | 0 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| v ≥ (mV) | 3645 | 3625 | 3605 | 3585 | 3565 | 3546 | 3526 | 3505 | 3485 | 3465 | 3446 | 3341 | 3275 | 3195 | 3115 | – |

Within each band from 4 % to 96 % the value rises linearly with a band-specific slope and stays below the next band.
There is no other calibration: the eFuse trim only enters through Vref.

### When the vendor samples (main loop `0x1302D48C`–`0x1302DCC0`)

Times come from `0x13010C8A` = the 1 MHz timer (`0x30006EF4`) / 1000, i.e. milliseconds. The battery code is skipped while
`0x1302546A` returns 3 (flags `0x2000E55C`–`0x2000E55E`, set around the settings flash writes; meaning a hypothesis).

- **After start-up** (flag `0x20010406`, set in main init at `0x1302C960`): on battery (pin 2 low) one sample per pass
  once more than 8 ms have passed, 10 samples, then a percentage (n = 10). A change of 14 points or less keeps the stored
  percentage. Then normal mode. With USB power (pin 2 high) it goes to normal mode without sampling.
- **Normal mode**: every ≥ 49 ms it reads pin 2 and pin 25 (charge state `0x200103E7`: 0 battery, 1 charging, 2 full =
  pin 25 low and the percentage already 100). In state 2 the percentage is set to 100 and nothing is sampled. Otherwise
  every 4th tick (about 200 ms) one sample, and after 15 samples (about 3 s) a percentage (n = 15), on battery and while
  charging.
- **Smoothing**: on battery the shown percentage only falls, by 1 after 10 rounds (about 30 s) below it; while charging it
  only rises the same way. On battery, a result ≤ 1 % (or a shown value ≤ 1) for 5 rounds sets one low-battery flag, ≤ 3 %
  (or shown ≤ 4) for 5 rounds another (`0x200103E0`–`0x200103E3`). A changed percentage goes to `0x2000E12C`, to
  `0x13025484(11, 1)` (sets the save request `0x2001096C` of settings record 11, sector `0xFB000`, see
  [flash-map.md](flash-map.md)) and to `0x1301DD9C` (display, hypothesis).
- **Sleep**: both "enter sleep" and "enter deepsleep" (`0x1301DB1A`, `0x1301DC48`) call the shutdown `0x13028E48`: pin 25
  to mode 0, interrupt 52 off, the `0xB5000038`–`0x44` bits back, SAR `+0x08` = 0, `+0x0C` = `0x08000000`, `+0x28`,
  `+0xB8`, `+0x10` = 0, `+0x14` = all ones, FIFO `+0x04`/`+0x0C` = 0, SAR `+0x14C` = 0 then 1, clock ID `0x19` off, and
  all flags cleared. The next call after wake-up initialises and calibrates again.

### Battery status to the host: vendor command `AA 30` (static, 2026-11-17)

fw 1.13 answers a battery query on its vendor channel, and the dongle passes query and answer through. Confirmed from
the machine code (`work/out/app113_flash.asm`, `work/out/dongle0102_flash.asm`) and the web driver; **not yet sent to
either device**.

- **Keyboard dispatcher** (`0x1302564C`): copies the request from `0x2001B322` (64 bytes in USB mode, 32 in 2.4 GHz
  mode, by the work mode at `gp+844`). Byte 0 must be `0xAA` (else status 15). Byte 1 is the command. `0x10` (start
  comm) sets the session flag `+130` of `0x2001B320`; without it every other command answers status 15 in byte 7
  (`0x130256FA`). Commands `0x11`–`0x3F` go through the jump table at `0x13051B6C` (index = command − `0x11`).
- **Command `0x30`** (handler `0x13025DFA`): byte 8 = `gp−180` = `0x2000E12C`, the shown battery percentage; byte 9 =
  `0x200103E7`, the charge state (0 on battery, 1 charging, 2 full; [above](#when-the-vendor-samples-main-loop-0x1302d48c0x1302dcc0));
  then the common success path `0x130256CA` sets byte 7 = `0x55`. The other bytes echo the request.
- **Reply path** `0x13023AD6`: USB mode → interface 1 IN, 64 bytes (`0x13010FF6`); 2.4 GHz mode → the SmartRF raw path
  `0x3000756E`, 32 bytes, i.e. type `AA` ([below](#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)).
- **Dongle `0x0102`:** host OUT reports on interface 1 starting `AA` (other than `AA D0`) go to the keyboard
  unconditionally; an RF packet of type `AA` goes, unchanged, to `0x1300BDD8` (`0x1300BEDC` → `0x1300BFA0`), the
  interface-1 IN send that the `F0` handler also uses (`0x1300E554`; its reply was seen on the host 2026-11-14). The
  dongle's own periodic `AA D0` status reports share that endpoint.
- **Web driver** (`getBatteryStatus`, protocol versions ≥ 2): `CMD_START_COMM` = `0x10`, `CMD_GET_BATTERY_STATUS` =
  `0x30` (sent as `AA 30 00 00 <report size>`), `CMD_STOP_COMM` = `0x11`; it accepts the reply only with byte 1 = `0x30`
  and byte 7 = `0x55`, takes byte 8 (clamped to 100) as the percentage and byte 9 as the charge flag, retrying once after
  100 ms.
- **On silicon (2026-11-17 08:17, M3 0.23):** a host report `AA 10 00 00 20` on the dongle's interface 1 reached the
  keyboard in an answer as `02 AA 10 00 00 20 00 …` (M3's `radio`: last host data), so the dongle forwards it as the
  static analysis says, prefixed by the type `02` that fw 1.13's callback checks.
- Open: side effects of the session flags `+130`/`+139` (the settings-save path `0x13025484` checks `+139`), and what
  `0x11` clears.

### Read recipe for our firmware (derived, not yet tried)

1. Once: clock ID `0x19` from the crystal, ÷2, on; steps 2–8 of the init; Vref = 1800 + eFuse trim; then either the
   self-calibration, or `+0x0C` = `0x08000000` (gain 1.0, correction off, as the shutdown writes) and raw codes.
2. Per reading: SAR `+0x26C` = `+0x270` = 1; FIFO `+0x04` bits 1:0 = 0; SAR `+0xB4` = 3; `+0x70` = 0; `+0x30` = `0x10F8`,
   `+0x34`–`+0x4C` = 0; `+0x50` = `0x00040190`, `+0x54`–`+0x6C` = `0x00040004`; `+0x14` = `0x15`; `+0xB8` = 1.
3. Drain FIFO `+0x18` while `+0x14` bit 8 is clear, until SAR `+0x14` bit 0 is set and the FIFO is empty (with a
   timeout); SAR `+0x14` = 5.
4. mV = (s1 + s2)·Vref >> 11 from the 2nd and 3rd 12-bit samples.

## Radio (static analysis, 2026-11-14)

From fw 1.13 (Ghidra project `work/ghidra`), the dongle image 1.05 (a scan for `lui` constants), and public register
headers of CEVA's RivieraWaves IP. Nothing was run on the keyboard. Function addresses are fw 1.13.

**Everything is in the flash image.** The app calls only one mask-ROM routine (`0x4AC0`, from ten places), so the BLE controller and the SmartRF stack are code in the image, running on the main core. There is no
separate radio core or ROM stack.

**Three software parts:**

| Part | Where (approximate) | Evidence |
|---|---|---|
| BLE host: Apache NimBLE ("Apus NimBLE") | flash, among others `0x13017000`–`0x1301C000` | NimBLE pool and function names in strings; open source, Apache 2.0 |
| BLE controller (link layer), vendor or licensed code | flash `0x13032B36`–`0x13045000`, time-critical parts in SRAM `0x30004444`–`0x30004AA4` | The only code that uses the `0xB4000000` block; programs the exchange table (below) |
| SmartRF 2.4 GHz stack (NationalChip, `subsys/wireless/smartrf/src/srf_*.c`, "/SmartRF/GX83xx") | flash `0x13030F6A`–`0x13032AE4`; link layer in SRAM `0x3000993A`–`0x3000A960` | Assert paths `srf_afh.c`, `srf_link_layer.c`, `srf_link_layer_device.c`, `srf_mac.c`, `srf_phy.c`, `srf_transport.c` |

- **Controller ↔ host interface:** at start-up (`0x1301BD60`, task "gxble") the firmware registers two host callbacks
  with the controller, `0x1301A562` ("_ble_controller_send_evt_2_host") and `0x13017ADA` ("…_send_acl_2_host"), and a
  pool "gxbb_transport_pool". So the controller hands HCI events and ACL data to NimBLE through an internal HCI
  transport. The same function sets the BLE address: a key-value item `def_mac_addr`, else one derived from a chip
  value and a random number, stored on first use.
- **"gxbb fmw":** the strings "rf version is incompatible with gxbb fmw, please update rf lib" and "gxbb fmw need rf
  version min: …" (image offset `0x517B8`) have no code reference that Ghidra found. Their meaning is open.

**The BLE hardware is a CEVA RivieraWaves BLE core (strongly supported).** The registers the controller uses at
`0xB4000000` match the RivieraWaves 5.x register map at the same offsets (from headers in public vendor SDKs, e.g.
Beken's BK7231N SDK): `INTCNTL1`/`INTSTAT1`/`INTACK1` `+0x18/0x1C/0x20`, `ACTFIFOSTAT` `+0x24`, deep-sleep control,
status and clock corrections `+0x30/0x38/0x40/0x44`, `RADIOCNTL0/1` `+0x70/0x74`, the AES block `+0xB0`–`+0xC4`, the
timer targets `TIMGENCNTL`…`HMICROSECTGT2` `+0xE0`–`+0xF4`, `SLOTCLK`/`FINETIMECNT` `+0xF8/0xFC` and `ACTSCHCNTL` `+0x100`;
and in the BLE core block at `+0x800`: `RWBLECNTL`, `INTCNTL0`/`INTSTAT0`/`INTACK0`, `CURRENTRXDESCPTR`/`ETPTR`,
`DIAGCNTL`, `RADIOCNTL0`–`3`, `RADIOPWRUPDN0`, `RADIOTXRXTIM0/1`, `RFTESTCNTL`.

- `0x1304088C` programs an activity: it fills one of 16 entries (16 bytes each) of an event table with a 28-bit slot
  clock (raw timestamp), a fine timestamp counted down from 624 (`0x270 − x`, half-µs within a 625 µs slot), a
  control-structure pointer `(n · 0x74 + 0x158) / 4` (control structures of `0x74` bytes), a duration in half-slots or,
  with bit 15, in slots (`/ 0x271`), and 5-bit priorities; then it writes `index | 0x80000000` to `0xB4000100`
  (`ACTSCHCNTL`: start activity). This is the RivieraWaves exchange-table scheme.
- The version registers (`IP_VERSION` `0xB4000004`, `BLE_VERSION` `0xB4000804`) would name the exact core version. Read
  under our firmware (2026-11-14 08:32, approved), every address of the block tried (`+0x000`, `+0x004`, `+0x800`,
  `+0x804`, `+0x808`) returns `0x3130382A`, without a fault or hang: the value of an unclocked block.

### RivieraWaves BLE bring-up, IRQ, and Exchange Memory (fw 1.13, static + emulated, 2026-12-01)

From Ghidra decompilation of fw 1.13 (`work/ghidra`) and a full emulated BLE boot in `tools/emu-vendor.py`
(`work/emu-vendor/kbd-113-bankA.bin`, `0x2000E52C` poked to `2` at 231 120 insns, with the calibration `--read-seq`
models from `tools/compare-radio.py`). Nothing was run on the keyboard yet.

- **Clock, reset, and Exchange Memory base (`0x13044598`, confirmed: code + trace):**
  1. Wait for `(*0xB0600008 & 4) != 0`.
  2. `0xB0600104 = 1` (`CLK_RADIO_EN`).
  3. `0xB06000C0 = 0xF96000A1` (`CLK_RADIO`; SmartRF uses `0xFB6000A3`, differing in bits 25 and 1).
  4. `0xB4030008 |= 1`; `0xB4030010 = 0`.
  5. **`0xB40002B4 = em_base`** (`0x30000000` in fw 1.13, returned by `0x130111E4`). **Exchange Memory lives in SRAM**,
     not at `0xB4020000` (`0xB4020xxx` are modem/PHY registers shared with SmartRF).
- **Interrupt (`0x130111EA`, `0x130451FA`, confirmed: code + trace):**
  - **CLIC interrupt 53 (`0x35`)** is the BLE baseband IRQ. Its handler `0x130451FA` dispatches:
    - Common IP status (`0x130444A8`): reads `0xB400001C` (`INTSTAT1`), clears via `0xB4000020` (`INTACK1`), masks via
      `0xB4000018` (`INTCNTL1`, initialised to `0x0001800C`). Bit 15 = `ACTFIFO` (`0xB4000024`), bit 2 = `AES` done,
      bits 3/4/5/6 = hardware timers, bits 0/1 = sleep/wake.
    - BLE core status (`0x13032B7C`): reads `0xB4000810` (`INTSTAT0`), clears via `0xB4000814` (`INTACK0`), masks via
      `0xB400080C` (`INTCNTL0`, initialised to `0x0001001E`).
- **RF & modem init (`0x13044F86` + `0x30004AA4`, confirmed: code + trace):**
  - Copies the 40-byte BLE frequency table from `0x13053818` (`[2, 4, 6, ..., 80]`, i.e. `2 * (i + 1)` MHz above 2400 MHz)
    to `EM + 0x100`.
  - Writes ~30 BLE modem constants to `0xB40200EC`–`0xB40203CC` and 16 RivieraWaves radio-timing constants to
    `0xB4000070/74/2D8/338` and `0xB4000870`–`0xB400089C`.
  - Runs the **exact same** SRAM calibration routine `0x30004AA4` already ported to `firmware/src/radio.rs` (synthesizer
    calibration, I/Q calibration, `0xB403`/`0xB404`/`0xB406` setup), plus five `0xB40002E4`–`0xB4000320` writes.
- **BLE core init (`0x1303AD60`, `0x13043F8A`, confirmed: code + trace):**
  - Soft-resets BLE core (`0xB4000800 |= 0x80000000`, poll bit 31 clear) and common IP (`0xB4000000 |= 0x80000000`).
  - Sets `RWBLECNTL` (`0xB4000800`) = `0x00100607`, then sets bit 8 (`0x00100707`) to enable.
  - `CURRENTRXDESCPTR` (`0xB4000828`) = `0xD4` (`0xD4 * 4 = 0x350`), `ETPTR` (`0xB400082C`) = `0`,
    `WLCNTL` (`0xB4000930/934`) = `0x00040090` / `0x90` (4 entries at `EM + 0x240`),
    `RAL` (`0xB4000960/964`) = `0x0004009C` / `0x9C` (4 entries at `EM + 0x270`), PRNG seeds at `0xB4000968/96C`.
  - Slot clock read (`0x130438E4`): write `0x80000000` to `0xB40000F8` (`SLOTCLK`), poll bit 31 clear; low 28 bits =
    slot count (625 µs), `0x270 - (*0xB40000FC)` = fine half-µs within slot.
- **Exchange Memory map (`EM = 0x30000000`, word-addressed pointers in registers/descriptors are `offset >> 2`):**
  - `0x000`–`0x0FF`: Exchange Table (ET, 16 × 16 B)
  - `0x100`–`0x127`: Frequency Table (FT, 40 B: `2, 4, ..., 80`)
  - `0x138`–`0x157`: Hardware AES-128 input (16 B at `0x138`, `AESPTR` `0xB40000C4 = 0x4E`) and output (16 B at `0x148`);
    key in `0xB40000B4`–`0xB40000C0`, start with `0xB40000B0 |= 1` (`0x13044402`, `0x130438B8`).
  - `0x158`–`0x23F`: Control Structures (CS, `0x74` B each; CS0 at `0x158`, CS1 at `0x1CC`). Standard RivieraWaves 5.x
    offsets (`+0x00` format: `4` = legacy adv, `2`/`3` = conn; `+0x0E/+0x10` Access Address; `+0x12/+0x14` CRC init;
    `+0x18` HOPCNTL; `+0x1A` TX power; `+0x24` TX descriptor ptr; `+0x32` adv channel map; `+0x2E..+0x32` data channel map;
    confirmed in `0x1303BEC6` and `0x1303E536`).
  - `0x240`–`0x26F`: White List (4 × 12 B)
  - `0x270`–`0x34F`: Resolving Address List (4 × `0x38` B)
  - `0x350`–`0x40F`: RX Descriptors (6 × `0x20` B ring)
  - `0x410`–`0x4FF`: TX Descriptors (3 × `0x10` B per activity)
  - `0x500`+: TX/RX data buffers

**SmartRF (the 2.4 GHz link to the dongle):**

- Uses the `0xA0200000` block (registers up to `+0x19C`) and `0xA0208000`, plus the RF blocks `0xB4030000`/`0xB4040000`.
  The dongle image uses the same blocks (`0xA0200000` 42 `lui`s, `0xB4030000` 19, `0xB4040000` 16, `0xB4060000` 5) and
  `0xB4000000` only once; the keyboard uses `0xB4000000` 66 times. So `0xA0200000` belongs to SmartRF, `0xB4000000` to
  BLE, and the RF blocks are shared.
- PHY set-up (`srf_phy.c`, `0x13031A2E`) from a configuration in `.data` at `0x2000D53C` (fw 1.13 defaults: `4`,
  `0x555555`, `2`, `0xC8`, `9`, `0x618`): `0x555555` goes to `0xA0200058` (it is BLE's CRC initial value for advertising
  packets), field 3 (`2`) is probably the data rate in Mbit/s (the code computes `(rate + 63) / rate` µs, the time for 64
  bits), `0xC8` goes to bits 23:8 of `0xA0200074`. It logs `tx_rampup_us`, `preamble_bytes`, `txen_sync_offset_us`.
  Hypotheses, apart from the register writes.
- Adaptive frequency hopping (`srf_afh.c`, `0x13030F6A`): a 5-byte channel map (up to 40 channels) and a hop increment of
  5–16. Those are the parameters of BLE's channel selection algorithm #1, so SmartRF looks like a BLE-style link layer
  with its own pairing (key-value item `/srf/pair_info`) and events (`SRF_EVENT_PAIR_START`, `…_CONNECTED`, …).
- The dongle's strings name its chip "GX831x" ("GX831x KBD-MS-USB-Dongle") and its project `apps/RDM8312G4_C87`; it uses
  the same peripheral bases as the keyboard (USB `0xB2000000`, pinmux, SPI flash `0xA1000000`, clocks). Its ROM identifies
  as `Sagitta` (confirmed 2026-11-14), the keyboard's family. It has `srf_link_layer_host.c` where the keyboard has
  `srf_link_layer_device.c`.

**What this means for open firmware (assessment):**

- **BLE:** RMK needs a controller behind `bt-hci`. Options: (a) a new open link layer for a RivieraWaves core (large:
  exchange table, control structures, descriptors, the radio set-up); (b) the vendor's controller as a binary blob behind
  its internal HCI transport (not redistributable, and its interface is undocumented). Neither exists today.
- **2.4 GHz:** the protocol is NationalChip's own, BLE-like. Talking to the stock dongle means reimplementing SmartRF's
  link layer and pairing. The alternative is our own firmware on both sides: the dongle is probably a Sagitta-family chip
  with the same USB loader path. Dongle 1.05 has the keyboard's `0xF0` reboot-into-ROM-loader command on interface 1
  (static, not yet tried; see [Dongle firmware](#dongle-firmware-static-analysis-of-image-105-2026-11-14)).
- **Either way** the RF set-up (the `0xB4030000`/`0xB4040000` register sequences, partly in the SRAM function
  `0x30004AA4`, about 2.5 KB of code) has to be reproduced as register values.

### SmartRF on the dongle: bring-up, PHY and addressing (fw `0x0102`, 2026-11-14)

From the decompiled dongle firmware `0x0102` (Ghidra project `work/ghidra-dongle-0102`) and a run of it in
`tools/emu-vendor.py`, which logged every register write from reset into the RTOS idle loop. The emulator answers polled
registers with made-up values, so the order and constant values of the writes are real, while anything computed from a
register read (calibration results) is not. Addresses are `0x0102`'s.

**Radio clocks and interrupt (confirmed: code and trace):**
- PHY start (`0x130125F4`): `0xB06000C0` = `0xFB6000A3`, `0xB0600104` = 1, then `0xB4030008` |= 1. Stop
(`0x130125C0`): `0xA020000C` &= `0xFF800000`, `0xB0600104` = 0, `0xB06000C0` = `0xFF`. A helper (`0x3000B56A`) switches
between the saved value and the saved value & `0x521FFFFF`.
- So `0xB06000C0` is the radio's clock register (clock ID `0x0F` by the table's spacing; hypothesis). The keyboard's
  BLE block read a constant `0x3130382A` probably because this clock was off.
- Early start-up (`0x300045A4`, before the RTOS) writes `0xB4030050` (low nibble 1, bits 13:8 = 2), with `0xB06000C0`
|= `0xF00000FF` around the access.
- The SmartRF engine is **interrupt 60**, handler `0x3000B498`:
- status `0xA0200010`;
- acknowledge by OR-ing the status into `0xA0200014`;
- enables in `0xA020000C`: bit 5 (`0x20`) = transfer done (TX or RX), bit 8 (`0x100`) and bit 14 (`0x4000`) other events.

**RF init (`0x3000674C(mode, rate, calibrate)`, confirmed: code and trace).** SmartRF calls it with mode 0, its data rate
(2 or 4 Mbit/s) and calibrate = 1. In order:
1. A block of constants into `0xB402xxxx` (two sets: one for 4 Mbit/s on chips whose AON word `0xB07100CC` bit 0 is
 clear, one for everything else).
2. Synthesizer set-up in `0xB4040004`…`0xB4040278`, three registers = `0x7AA`.
3. **Synthesizer calibration per channel** (`0x30006158`):
 - 81 steps, channel 0–80;
 - each step writes the channel to `0xB4040098` bits 10:4 and starts with `0xB404028C` bit 10;
 - it waits up to 201 reads for `0xB40400A0` & `0x808` = `0x808`, then stores `0xB40400A0` bits 10:4 in a table;
 - a step whose flags were set within fewer than five reads, or never, is repeated on the same channel (a stale
   flag, hypothesis). The emulator's made-up flags trigger this, hence its many writes.
4. An I/Q or DC calibration over three (or five) settings, which reads 16 word pairs from `0xB40403C0`.
5. Fixed values into `0xB403012C`, `0xB4060004`…`0xB4060050`, `0xB4040260` = `0x283`.

The output power is a table of 24 rows (−25 to +9 dBm) whose code goes to `0xB403004C` bits 21:12.

**SmartRF engine set-up (`0x130125F4`, `0x130121DA` "srf_phy.c"; values from the trace):**

| Register | Value | Meaning |
|---|---|---|
| `0xA0200020` | `0x01000018` (2 Mbit/s; bit 25 for 4 Mbit/s) | data rate, mode |
| `0xA0200064`, `0x68`, `0x6C`, `0x78`, `0x12C`, `0x18C` | `0x17`, `0x13031301` then `0x05030501`, `9`, `0x10001`, `0xFF`, `0x30000` | timing (hypothesis) |
| `0xA0200054` | 4 | packet format bits 2:1 (hypothesis) |
| `0xA0200058` | `0x555555` | CRC initial value (as BLE advertising; hypothesis) |
| `0xA0200074` bits 23:8 | `0xFFFF` (dongle), `0xC8` (keyboard 1.13 default) | unknown |
| `0xA0200134` bits 7:0 | 0–80 (start: 24) | **channel**; setting it also loads the channel's calibration value into `0xB4040290` bits 6:0 |
| `0xA0200008`, `0x1C`, `0x14` | `0xC`, 2, `0x7FFFFF` | idle state, interrupt mask (hypothesis) |
| `0xA020000C` | `0x120` | start (bit 5 = done interrupt, bit 8 set by the RX/TX selector `0x130120CE`) |

The RX-done path (`0x3000A9A4`) reads `0xA0200114` (signal strength, hypothesis), `0xA020005C` and `0xA0200190` for the
packet's metadata.

**Reception (from the emulated run with `--efuse` and injected interrupts; confirmed: trace and code).**
- RX start (`0x3000A88A`):
  - the radio clock on;
  - `0xA0200004` = 1, `0xA0200008` = 1;
  - DMA: `0xA0208018` = buffer address & `0x0FFFFFFF` (`0x20013C80` → `0x00013C80`), `0xA020801C` = `0xFF` (maximum
    length), `0xA0208008` = 1, `0xA0208004` = 1.
- After the interrupt the handler acknowledges with `0xA0200014` = `0xFFFFFFFF` and stops the DMA (`0xA0208004` = 0).
- The callback packs the result into two words, which the link layer consumes as event 7:
  - the first word: `0xA0200114` bits 23:16 and 3:1;
  - flags in bits 27:24: bit 24 = NOT `0xA0200190` bit 0 (CRC good, hypothesis), bits 25–27 from status bits 2, 4
    and NOT 6;
  - the second word: `0xA0200190` bits 2:1 and `0xA020005C` (24 bits).
- **The paired dongle at rest** (pairing record present, eFuse model with a valid chip ID):
  - re-initialises the PHY at **4 Mbit/s** (`0xA0200020` = `0x02000018`);
  - enables pipe 0 with prefix `0x5D` (from `pair_info`) and pipe 6 with prefix `0xF4` (the low byte of the generator's
    second output, `0x81D7D4F4`) on base `0xF5D7F4F2` (`0xA020004C` = `0x41`);
  - sets **channel 4** and starts reception.
  - With "done without a valid packet" injected every 20 000 instructions for about 5 simulated seconds, it re-armed
    reception on channel 4 each time and never hopped. So the idle dongle waits on one channel, and the keyboard has to
    find it (hypothesis for the real timing).
- The keyboard's address under the vendor's formula is `0xF810E6BE`: the second word of the dongle's `pair_info`
  (confirmed: emulated with the keyboard's eFuse). The vendor's FNV-1a sign-extends each byte before the XOR (`char`),
  which only matters for bytes ≥ `0x80`. The pairing hash has none.

**Addressing (confirmed: code, the trace, and a computation).** The engine has a 32-bit base address and eight one-byte
pipe prefixes, as Nordic's Enhanced ShockBurst does:
- `0xA0200024` is the base address (`0x13012190`).
- `0xA0200028` + 4·n are the prefixes of pipes 0–7, only bits 7:0 used. Bit n of `0xA020004C` enables pipe n
(`0x1301219A`).
- **The pairing base address is the same for every device:** FNV-1a (32-bit) of the string `/SmartRF/GX83xx`, which is
`0xF5D7F4F2`. The trace shows exactly this value written to `0xA0200024`.
- A device's own address is FNV-1a over eFuse bytes 5–12, after a check that byte 1 is `0x83` (`0x13011DBC`, `0x1301258A`).
- A random generator is seeded with the pairing hash: x ← x · `0x19660D` + `0x3C6EF35F` (`0x13012566`, `0x1301256C`). Its
first output, `0xAFA0CFA9`, is stored as a context field.
- **`/srf/pair_info`** (20 bytes, KV store):
- the magic `0xF180D485`, then four words;
- the init accepts a record only with this magic;
- it enables pipe 0 with the low byte of the last word.
- The dongle's current record: `85 D4 80 F1` `BE E6 10 F8` `4A AC 31 ED` `A9 CF A0 AF` `5D 85 81 BA`.
- The first word is **the keyboard's address** (`0xF810E6BE`, FNV-1a over the keyboard's eFuse bytes 5–12 with
  sign-extended bytes, below; confirmed by emulation with the keyboard's eFuse).
- The second word is **the dongle's own address** (`0xED31AC4A`, from the dongle's eFuse; confirmed 2026-11-14 12:37 by
  probe 0.3, see below).
- The third word is the generator's first output (`0xAFA0CFA9`, confirmed by computation).
- The first and fourth words differ between the older and newer records, so they are set by the pairing exchange
  (the keyboard was re-paired; hypothesis).
- The keyboard's fw 1.13 contains the same strings (`/SmartRF/GX83xx`, `/srf/pair_info`, "read mac address failed",
`srf_link_layer_device.c`), so it presumably uses the same scheme from the device side.

Still open: whether the engine whitens on air, how the host adapts the channel map, and the PID rule (see the link
layer below).

**The keyboard's side (fw 1.13, emulated 2026-11-14).** `tools/emu-vendor.py` ran fw 1.13 from a flash image with the
keyboard's own settings sector (1.13 placed in bank A, because the emulator has no remap unit) and the keyboard's eFuse:
- **The work mode is a stored setting**, not a hardware switch: the byte `0x2000E52C` (0 = USB, 1 = 2.4 GHz, 2 = BLE)
  comes from the settings (log line "kvs_init : %s Mode"); Esc held at power-up forces USB. With it set to 1, the
  keyboard starts SmartRF.
- Same PHY as the dongle (2 Mbit/s first, then 4 Mbit/s; `0xA0200074` field `0xC8` instead of `0xFFFF`), channel 4, base
  `0xF5D7F4F2`, pipe 0 with prefix `0x5D`: the keyboard's own `pair_info` holds the same prefix as the dongle's.
- **Transmission** (`0x3000A742`–`0x3000A7AA`, confirmed by trace):
  - `0xA0200048` = 1 (bit n = transmit on pipe n; confirmed by the code `0x3000A73C`);
  - `0xA0200020` bits 23:16 = 20 (payload length), `0xA020018C` = `0x30001` (bits 2:1 = PID, bit 0 a flag; below);
  - DMA from SRAM: `0xA0208018` = buffer & `0x0FFFFFFF`, `0xA020801C` = 20 bytes, `0xA0208008` = 0 (memory to radio;
    1 for reception), `0xA0208004` = 1;
  - then `0xA0200004` = 0, `0xA0200008` = 2 (transmit; reception is 1 and 1).
- **The first packet** (20 bytes, emulated): `10 00 00 00 00 A0 86 01 00 E8 FD 0F 10 00 05 40 00 10 00 01`, the
  connect request (decoded below).
- With "done without a valid packet" injected, it sent nothing more for several simulated seconds. With an emulated
  connect response it connects and keeps a connection running (below).

### SmartRF link layer (fw 1.13 device, dongle `0x0102` host, 2026-11-14)

From the decompiled code of both sides (`srf_link_layer_device.c` in the keyboard, `srf_link_layer_host.c` in the
dongle) and from `tools/emu-vendor.py --srf-host`, which answers the keyboard's fw 1.13 the way the dongle's code does.
Addresses: keyboard fw 1.13 unless marked "dongle".

**The engine is ESB-like** (Nordic's Enhanced ShockBurst; confirmed: register use on both sides). The link layer hands
the engine a payload; the engine adds the address, a length and a 2-bit PID, and a CRC:
- transmit: `0xA0200020` bits 23:16 = payload length, `0xA020018C` bits 2:1 = PID and bit 0 a flag (the device sets it
  on its requests and data, the host clears it on its answers; meaning unknown), `0xA0200048` bit n = pipe n;
- receive: `0xA0200114` bits 23:16 = length, bits 3:1 = the pipe that matched; `0xA0200190` bits 2:1 = the received PID,
  bit 0 = the sender's flag from `0xA020018C` bit 0 (confirmed on air, below); `0xA020005C` = the received 24-bit CRC
  (the CRC initial value is `0x555555`; the host uses PID and CRC to drop duplicates).
- The interrupt handler (`0x3000B7E2`) reads the enables `0xA020000C` and the status `0xA0200010`, acknowledges by
  writing the status bits to `0xA0200014`, and calls: bit 5 = transmit or receive done, bit 14 = the timer (below),
  bit 8 = a call to `0x300049A2` (unknown). A reception counts as valid only if status bits 2, 4 and 6 are all set
  (both sides check this). On air, bit 2 turned out to be "CRC good" (bit 1 "CRC bad"); bits 4 and 6 were set on every
  received packet.

**Payload byte 0, the link-layer header** (confirmed: code of both sides):
- bits 4:0 = type: `0x10` control, `0x11` pairing, `0x12` data;
- bit 5: set by the data path when the queue had a packet (hypothesis: "more data");
- bit 6: set by the timer-driven send at the start of an event (`0x30009DB2(…, 2)`); the host raises its event `0xD`
  on it. On air (2026-11-14 13:47) the keyboard's empty keep-alive packets were `52` (bit 6 set) and its packets with a
  key report `12` (bit 6 clear), so the queued report path does not set it;
- bit 7: a radio mode flag (`0x2000D550` bit 9). The host copies the device's value into its own state, and both use
  it to choose the order of the transmit start (engine first, then DMA, or the other way round).

Control and pairing packets carry a 32-bit little-endian opcode in bytes 1–4.

| Packet | Bytes | Pipe, address | Content |
|---|---|---|---|
| Connect request (device) | 20 | pipe 0, base `0xF5D7F4F2` | `10`, opcode 0, then 15 bytes of link parameters (below) |
| Connect response (host) | 20 | pipe 0 | `10`, opcode 1, 15 zero bytes (dongle `0x130118B4`) |
| Disconnect request (device) | – | pipe 0 | `10`, opcode 2 |
| Disconnect response (host) | 5 | pipe 0 | `10`, opcode 3 (dongle `0x13011962`) |
| Pair request (device) | 25 | pipe 6, prefix `0xF4`, base `0xF5D7F4F2` | `11`, opcode 0, the device's address (`0x130316BC`), zeros |
| Pair response (host) | 25 | pipe 6 | `11`, opcode 1, then the 20-byte `pair_info` record (dongle `0x13011EB2`) |
| Data (both) | 1–35 | pipe 0, base `0xAFA0CFA9` | `12` with the flags above, then the payload |

- **Pairing:** the host builds the record from the request: magic `0xF180D485`, the device's address, its own
  address, the generator's first output, and **the XOR of those three words**; the low byte of that last word is the
  prefix of pipe 0 from then on. Confirmed for the dongle's record: `0xF810E6BE ^ 0xED31AC4A ^ 0xAFA0CFA9 = 0xBA81855D`,
  prefix `0x5D`. The device accepts the response only with opcode 1, the magic and its own address (`0x1303174C`), then
  stores the record.
- **The connect request's parameters** come from the keyboard's SmartRF configuration in `.data` (`0x2000BEA4`):
  - bytes 5–8: 100 000, the connection interval in timer ticks (below);
  - bytes 9–10: 65 000, the delay from the connect response to the first connection event, in ticks;
  - bytes 11–12: a 4-bit field (15) and an 8-bit field (16); the latter is the number of failed connection events that
    end the connection (`0x3000AB08`, event `0xE`; hypothesis for the 4-bit field);
  - byte 13: the current unmapped channel index (0), byte 14: the hop increment (5);
  - bytes 15–19: the channel map, 40 bits: `40 00 10 00 01` = channel indices 6, 20 and 32.
  The host stores all of them (dongle `0x3000A512`) and answers.
- **Connection events:** the device's engine timer starts the first event 65 000 ticks after the connect response and
  then one every 100 000 ticks. At the first event the device switches the base address to `0xAFA0CFA9` (the
  generator's first output, `0x3000AB08` event 6); at every event it hops, sends one data packet and waits for the
  host's answer, retransmitting up to 20 times (`0x30009E6A`).
- **Channel hopping is BLE's channel selection algorithm #1** over 37 indices (confirmed: code `0x300099DC`,
  `0x3000993A` and the emulated sequence): next = (current + hop) mod 37; an index outside the map is replaced by the
  (index mod used-count)-th used index. The index becomes an RF channel number (`0xA0200134` bits 7:0) as
  ((index >> 1) + 1) · 4 at 4 Mbit/s, index · 2 + 2 at 2 Mbit/s (`0x3000A644`). The emulated sequence with the
  keyboard's map: 16, 68, 44, 16, 44, 44, 16, … The keyboard's configured map uses only three indices; whether the
  dongle changes it is not known.
- **Receive timeout:** `0xA0200074` bits 23:8 are the time a reception waits for a packet, in µs (strong
  hypothesis: the dongle's `0xFFFF` matches the 65.5 ms after which its empty receptions ended on air; the keyboard's
  `0xC8` gives it 200 µs to hear an answer, which fits its request every 1352 µs). So a host has to start its answer
  within roughly 200 µs of the device's packet; the dongle does it in software (interrupt, link layer, `0x3000A7CE`).
- The dongle firmware sets three GPIOs around the radio (`0xB0200000` +`0x18` set, +`0x1C` clear; hooks registered at
  `0x1300E36A`): pin 13 while its radio interrupt runs, pin 8 while transmitting, pin 12 while receiving. They look like
  timing probes for a logic analyser, not an RF switch: receiving works without them (probe 0.3/0.4).
- **The timer** (confirmed: code): `0xA0200090` counts, `0xA02000A8` is the compare value (`0xFFFFFFFF` = off),
  `0xA0200094` the start of the last transmission, latched by the engine (confirmed on silicon 2026-11-15: M3 0.8's
  `radio log` reads it 4–5 µs after its own transmit start) and `0xA02000A4` the time of the last reception (latched after the preamble and address); status
  and enable bit 14. **It counts microseconds** (confirmed on air, below): the connection interval is 100 ms and the
  first event
  comes 65 ms after the connect response. The transport (`0x3000AB08`, keyboard; the host's is dongle `0x3000AD4E`)
  schedules the connection events on it. Its 1 ms and 20 ms schedules belong to connecting and pairing, not to data
  (confirmed: code): a connect request every 1 ms plus the 200 µs receive window (1352 µs on air) until 20 000 ticks
  of the OS tick (`0x1302F196`, the word at `0x2000E594`) have passed, a pair request every 20 ms for 60 000 ticks
  (the configuration at `0x2000BEA4`: `u16` 65 000 first-event delay, `u32` 100 000 interval, `u16` 60 000, `u16`
  20 000, then the word `0x010F0000` whose bits 27:20 are the 16 failed events). After that window the application
  gets event 5 (`SRF_EVENT_CONNECTE_FAILED`) and the requests stop. With a 1 ms tick the windows are 20 s and 60 s
  (hypothesis; on air the requests ran for at least 15 s and had stopped in later windows). Data does not use the
  transport at all (below).
- **Data and acknowledgements:** the device sends its queued report (or a 1-byte `0x52`, header only, when idle). The
  host answers every data packet with its own data packet (`0x12`, 1 byte when it has nothing queued). Both sides pass
  any payload after the header to the application (callback `0xF`).
- **The PID rule (confirmed on air, 2026-11-14 13:47; corrected 2026-11-15):** the device accepts an answer whose PID
  equals the PID it sent (`0x30009D28`) and then counts its PID up (0–3). The real dongle answers with the PID it
  stored last: it transmits its answer (dongle `0x3000A33C`–`0x3000A344`, PID = state bits 17:16) before it stores
  the received PID (`0x3000A3A8`–`0x3000A3C8`). So the answer to a packet new to it carries the *previous* PID, and a
  retransmission is answered with its own (confirmed on the keyboard 2026-11-15 with M3 0.9: every first answer had
  received − sent = +3, and the retransmission after it was always answered with the PID sent). Strict equality, as
  in fw 1.13's check, therefore costs a second transmission per packet; M3 0.9 since `2d74ba4` accepts the previous
  PID as well (`ok-previous-pid`). Whether fw 1.13 pays that second transmission on air is not checked. Our probe
  (`radio host`) and `--srf-host` answer with the received PID, unlike the dongle.
- **State machines** (handler tables keyboard `0x3000BB7C`, dongle `0x13013A40`, indexed by state): device 1 = paired,
  2 = not paired, 3 = pairing, 6 = connecting, 8 = connected, 9 = waiting for an answer; host 1–2 = idle, 3 = pair
  response sent, 4 = listening, 6 = connect response sent, 7 = reconnect, 8 = connected. The application callback
  (keyboard `0x30008E46`) prints `SRF_EVENT_PAIR_START` (0), `…_CONNECTE_START` (3), `…_CONNECTED` (7) and so on.
- **Dongle 1.05's host, connected (static, 2026-11-23; `work/ghidra-dongle`).** Host state table `0x3000BCD0` (state
  8 = connected: `0x3000A592`). The engine's RX and TX-done interrupts call the link layer synchronously (`0x3000ADB8`
  → callbacks `0x3000A006` (RX, event 7) and `0x30009FDE` (TX done, event 6, which restarts reception at
  `0x3000AC82`)).
  - *The PID rule* [C: `0x3000A6AA`–`0x3000A88A`]: the host keeps the last accepted PID and CRC, a flag "one stored"
    and a flag "my last answer went out". A data packet is **new** if nothing is stored yet, or if its PID is the stored
    one + 1 *and* the last answer went out; it is stored, its payload goes to the application (when longer than the
    header), and it is answered with the next queued host data or an empty `12`, under its own PID. A packet with the
    **stored PID** is a duplicate: answered with an empty packet, payload dropped. **Any other PID** (or + 1 while the
    last answer did not go out) is dropped **without an answer**. So unlike `0x0102`, an answer carries the PID
    received.
  - *Re-anchoring* [C: `0x3000A844`, transport `0x3000B188` event 13]: on every event packet (header bit 6), new or
    duplicate, and on the first valid packet after its own event, the next event is set to the reception's latch
    (`0xA02000A4`) + interval − `txen_sync_offset_us` (`gp+0x1A0`, from `0x130127B4`: (rate + 63) / rate +
    `0xA0200068` bits 31:24 + 5). So the dongle hops about when the device's next transmission *starts*, not ~80 µs
    after it like `0x0102` (which anchored on its own answer).
  - *Its event* [C: `0x3000A5FE`]: stop the engine (`0x3000ACD4`), hop (`0x3000AABC`), receive again (`0x3000AC82`);
    the timer then runs on by one interval (`0x3000B188` event 12). The stop is called only here (and once in the PHY
    start, `0x130128E6`), and the dongle is always receiving between events, so it stops a running reception at
    every event.
  - *The aborted flag, new in 1.05* [C, compared with `0x0102` on 2026-11-23]: 1.05's stop sets a flag (`gp+0x18D`)
    when the radio was busy, then calls the PHY's engine stop `0x130125D0` (abort command `0xC` to `0xA0200008`, then
    **all status bits acknowledged**, `0xA0200014` |= `0x7FFFFF`) and writes 3 to `0xA0200128`. The radio interrupt
    (`0x3000ADB8`) reads and clears the flag on its next run: in a reception it zeroes the status, so the packet counts
    as invalid and gets no answer (the state handler just receives again); in a transmission or while idle it only
    counts it (link-layer statistics `+0x20`, `+0x24`). `0x0102` has the same engine stop (`0x13011FDA`, same writes)
    but no flag: its stop `0x3000A8D8` and interrupt `0x3000A9A4` never invalidate a reception. Because the stop
    acknowledges every status bit right after the abort, the aborted reception very probably raises no interrupt of
    its own, so the flag stays set until the next real reception: the first packet after every dongle event. [H for
    the "no interrupt" step, which needs the hardware; it matches what we see: 0 of 24 000+ first tries answered with
    1.05 at any event delay from 0 to 3000 µs, about 60 % with `0x0102`.] Any keyboard firmware loses that packet,
    fw 1.13 too (next item); the keyboard's retry recovers it.
  - *When 1.05's event comes* [C: `0x130128BE`–`0x130128DA`, transport `0x3000B188`]: `txen_sync_offset_us` (`gp+0x1A0`)
    = the preamble and address bits at the rate, rounded up (((1 << `0xA0200020` bits 3:2) + 4) · 8 = 64 bits, 16 µs
    at 4 Mbit/s) + (`0xA0200068` >> 24) + 1 (6) + 4 = **26 µs**. Event 13 sets the compare to `0xA02000A4` − 26 +
    interval, event 12 to the old compare (`0xA02000A8`) + interval. So the dongle's event comes at about the device's
    transmit enable of the anchoring packet plus the interval [I: that the latch comes 26 µs after the sender's
    transmit enable is what the name says, not measured].
  - *fw 1.13 against 1.05* (static 2026-11-23, `work/out/kbd113_sram.asm` [C]; emulated, below): at its event (state 8
    event 8, `0x3000A412`–`0x3000A448`: engine stop `0x3000A87C`, hop, tries = 0, state 9, `0x30009DB2(…, 2)`) it sends
    the event's packet at once and nothing before it: the packet in flight unchanged, else the queue's head or the
    keep-alive `52`. The transmit-done interrupt starts the reception (`0x3000A03E` → `0x3000A82A`); when the 200 µs
    window ends without an accepted answer, the receive interrupt sends again at once (`0x30009F3E`–`0x30009F7E`, up
    to the 21st transmission). So its retry period is the transmission, 200 µs and the interrupts: about 258 µs on air
    (probe 0.6/0.7, above). Its packet leaves 55–64 µs after its compare (on air), which is timed from the same packet
    start as the dongle's event, so it comes about 60 µs after the dongle's stop, and between events it sends nothing
    in the last 171 µs before its compare (`0x3000AE6E`): its event packet is the first reception after the flag is
    set and is dropped [I: assumes the dongle listens again within the ~85 µs to the packet's sync word; if not, the
    first packet goes unheard and the resend is dropped instead]. fw 1.13's own stop `0x3000A87C` sets a similar flag
    (`gp+0x44D`), but nothing in its SRAM code reads it.
  - *Emulated* (2026-11-23, `tools/emu-vendor.py --srf-host-fw 105`, the model of the items above; `--time-scale 20
    --srf-time-scale 0.05`, 50 M instructions): fw 1.13 connected and kept the link for 22 events; in every one its
    first `52` was dropped, it sent the packet again 234–235 µs later (the model's transmission lasts 10 µs instead of
    about 44) and that was answered; no event failed. **So fw 1.13 loses its first packet at every event with dongle
    1.05 too, and pays one retry per event** (about 258 µs; M3 0.39: 311 µs). Against the `0x0102` model it also sent
    two packets per event, for another reason: the answer to a new packet carries the previous PID, which its strict
    check rejects, so it resent at once after that answer (about 46 µs later in the model; "The PID rule" above).
  - *On silicon with M3 0.40's lead* (2026-11-23, analysis-log.md 17:50–18:35): sending the event's packet once with
    no receive window before the first try raised the first tries answered from 0 to about 60 %, at any gap from 0 to
    200 µs. In the other ~40 % the try after the lead was lost too and the next answered, which matches the ~40 %
    unanswered first tries with `0x0102` (no flag): [H] in those events the first packet after the dongle's event is
    not received at all, so the flag survives to the second.

**Emulated (2026-11-14):** with `--srf-host` the keyboard's fw 1.13 sent the connect request, took the modelled answer,
reported `SRF_EVENT_CONNECTED`, and kept the connection: 4924 connection events in 25 million instructions, each an
empty data packet `52` with PIDs 0–3 in turn, on the hop sequence above, with every answer accepted.

**On air (2026-11-14 13:17, approved): the keyboard's connect requests, received by probe 0.4 on the dongle.** The
keyboard ran vendor 1.13 (bank B) in 2.4 GHz mode (Fn+4) on its battery; the dongle ran the probe from SRAM, so nothing
answered. `radio cal`, then `radio rx 4 f5d7f4f2 0:5d 6:f4` (receive only). Times below are real time: the probe
assumed a 24 MHz `mtime`, but the dongle runs at about 96 MHz in the loader (the host clock measured 5.0 s for a
"20 s" receive), so the probe's microseconds were divided by 4; probe 0.5 measures `mtime` against USB frames.
- About 7.5 s after the start (probably when the user began pressing keys) the keyboard started sending, and it was
  still sending the connect request at the end of the window, 15 s later: every 1352 µs (median; 1315–1388 µs),
  11 066 times, all on pipe 0 with PID 0. In two later short windows (2.5 s and 5 s) it sent once and not at all.
- The payload: `10 00 00 00 00 A0 86 01 00 E8 FD 0F 10 0A 05 40 00 10 00 01`, as emulated except byte 13 (the
  current unmapped channel index: 10 here, 0 in the emulator).
- **The engine's timer counts microseconds** (confirmed): 5 000 030 ticks in the host's 5.0 s, and 1351 ticks between
  two requests 1352 µs apart.
- **Status bits** (confirmed): a good packet gave `0x2175` (bits 0, 2, 4, 5, 6, 8, 13); a packet with bit errors in its
  payload gave `0x2173` (bit 2 clear, bit 1 set), so bit 2 = CRC good and bit 1 = CRC bad. With nothing received, the
  engine ends a reception after 65.5 ms (2^16 µs) with `0x40120` (bit 18 = timeout).
- **`0xA0200190` bit 0 was 1** on every good packet: the flag the keyboard sets in `0xA020018C` bit 0, not a CRC flag.
- **`0xA020005C` is the received CRC** (confirmed): it was `0x0073C1` for every copy of the request, kept that value
  when the payload had bit errors, and showed a single bit error itself once (`0x007381`).
- The payload arrives in the clear (identical to the emulated buffer); whether the engine whitens on air is unknown.
- Not seen: the pair request on pipe 6 (the keyboard is paired), any data packet (no connection without an answer).

**On air as the host (2026-11-14 13:47, approved): the keyboard connected to probe 0.6 on the dongle.** The keyboard ran
vendor 1.13 in 2.4 GHz mode on its battery; the dongle ran probe 0.6 from SRAM: `radio cal`, then `radio host 20`
(answer delay 20 µs, PID as received). The log (`work/probe-dongle-0.6-host-1347.txt`; its first two lines were lost
because the console tool stopped reading during the silent session) shows:
- **The connection works with our answers:** the connect response (20 bytes, opcode 1) was accepted; the first event
  came 65 ms later on the channel CSA #1 gives for the request's index, and then one event every 100.06–100.32 ms for
  the rest of the 20 s: 202 data packets answered, 6 events missed, the link never lost.
- **Hopping as decoded:** channels 44, 16, 68, 16, 68, 44, … from the request's index 10, increment 5 and map
  (indices 6, 20, 32).
- **Key reports** are data packets of 10 bytes: header `12`, then `0B` and an 8-byte boot-keyboard report (modifiers,
  reserved, six key codes), e.g. `12 0B 00 00 07 00 00 00 00 00` (key `D`), then `12 0B 00 00 00 …` (released). Idle
  events carry the 1-byte keep-alive `52`. Reports queued before the connection came 120 µs apart in the first event
  (packet, answer, next packet); afterwards each press and each release came at its own 100 ms event, so key latency was
  up to 100 ms. The cause is the probe, not its empty answers: the keyboard sends its reports between events, on the
  last event's channel, where 0.6 no longer listened (below).
- **Timing:** `0xA02000A4` latches at the start of a received packet: our answer started 20 µs after it for 1-byte
  packets (the configured delay) and 37 µs for 10-byte packets (the end of the packet; the software adds well under
  1 µs). A 1-byte answer took 44 µs from the transmit start to "done". The keyboard accepted answers that started right
  at the end of its packet.
- **Afterwards the keyboard did not reconnect to the real dongle by itself** (reported by the user, 13:56): after the
  dongle was replugged with its vendor firmware, typing did not work until the keyboard's power switch was turned off
  and on (and the dongle replugged once more); then it worked, fast and stable. Why is open: the keyboard should give
  the link up after 16 failed events and send connect requests again, which the real dongle answers. In the emulator
  it does exactly that (below). A plausible cause is the 20 s connect window above: if the real dongle was not back
  within 20 s of the link loss, the keyboard reported `CONNECTE_FAILED` and stopped asking (hypothesis; what restarts
  the requests after that is not decoded).
- **Typing through the real dongle is fast** (the user, 13:56), unlike the 100 ms steps through probe 0.6. Explained
  below: the dongle listens on the event's channel until its next event; probe 0.6 did not.
- **Channel 68 was poor:** all 6 missed events and all 15 bad receptions (status `0x2173`, CRC bad, visible bit errors)
  were on channel 68, while 16 and 44 had none. Wi-Fi near 2468 MHz or a weak calibration there (hypothesis); the real
  dongle may avoid it by changing the channel map.

**Between events, and what the dongle's answers carry (static and emulated, 2026-11-14 afternoon).**
- **The keyboard sends a report at once, between events, on its current channel** (confirmed: code). Its
  `srf_send_data` (`0x30009CC4`) queues the payload as type `0x12` (queue `0x2001367C`, `0x3000AEAA`) and calls the
  link layer with event 5. In the connected state (`0x3000A390`) event 5 goes to `0x3000A4D6`: if the next timer
  compare is at least 171 µs away (`0x3000AE6E`: `0xA02000A8 - 0xA0200090 >= 171`), it transmits the queued packet
  at once (`0x30009DB2`), without hopping. A missing or wrong answer (event 7) takes the same path, so the keyboard
  retries until it is answered or the next event is within 171 µs; an accepted answer also sends the next queued
  packet at once. Only what is still queued at the event goes with the event's packet. The `0x13031532` path (control
  opcode 2, the disconnect request) uses the same queue and event.
- **The dongle listens on the event's channel until its own next event** (confirmed: code). After every answer it
  restarts reception on the same channel (`0x3000A88A`, the vendor's 65.5 ms receive timeout restarts it again). It
  hops only on its transport's timer (`0x3000AD4E`: event `0xC` → link-layer event 8 → hop and receive), set to
  `0xA0200094` + the interval, and set again from the same register when a packet with header bit 6 (an event's first
  packet) arrives (event `0xD`). Which time `0xA0200094` holds after a reception is not known. So the dongle hears
  reports sent between events at once. **Our first transmission after its event time was never answered** (observed
  2026-11-15 with M3 0.8, 126 events, times from the dongle's event time ≈ our anchor + the answer's +79..82 µs +
  100 000): first tries 96–435 µs after it all failed; second tries 216–556 µs after it were answered in 68 events
  and failed in 58 (mostly on channels 44 and 68); every try later than 556 µs (51 third tries, 591–835 µs) was
  answered. Not a fixed hop time (hypothesis): first tries failed even at 380–435 µs, when second tries at about
  220 µs were answered elsewhere. First tries before about 104 µs ended at the end of our 200 µs window, later ones
  about 118 µs after they started, which fits a reception that we rejected. M3 0.9 counts why each try fails (`radio`,
  `radio log`); analysis-log.md.
- **Probe 0.6 listened only 1 ms after an event's packet** and then waited on the next event's channel, so a report
  sent between events was retried in vain until the next event and went out there: 100 ms steps. Since the hop
  sequence often repeats a channel (16, 44, 16, …), some reports got through early by chance. Probe 0.7 stays on the
  event's channel until 1 ms before the expected next event. Against the `--srf-device` model, which now sends
  reports the way the keyboard's code does, the key latency (report to answer) was mean 58 ms, max 166 ms with 0.6,
  and mean 181 µs, max 187 µs with 0.7 (one emulated second, 8–10 reports).
- **What the dongle's answers carry** (confirmed: code, dongle `0x0102`): its answer queue `0x200112A4` (enqueue
  `0x3000AEB0`) is filled by its `srf_send_data` (`0x30009FAA`, type `0x12`), called from the USB task's loop
  (`app_usb.c`, `0x1300F938`) for messages of type 0, 1 and 2 (the payload starts at the message's byte 2; which USB
  transfers become these messages is not decoded), and by `0x13011D5C`, a control packet with opcode 2 (disconnect
  request). The answer to a data packet (`0x3000AF2A`) takes the queue's head, or the 1-byte header `12` if it is
  empty; header bit 5 is set when it came from the queue. A queued answer stays queued until the keyboard's next
  packet shows a new PID (`0x3000AF20`). The keyboard's callback `0x30008E46` event `0xF` handles the payloads by byte
  0: 0 stores byte 1 at `0x2001AD02` when it changed (hypothesis: the host's keyboard LED state); 1 with a non-zero
  byte 1 calls `0x1301B57C(0x0808)` and sends a disconnect request; 2 copies the rest to `0x2001B322` once and sets
  `0x2000E518`. None of this changes the keyboard's timing.
- **Link loss and return, emulated** (`--srf-host-off`, fw 1.13 connected at about 106 s of engine time): with the
  host deaf from 115 s, the keyboard retried each event 20 times, gave the link up (application event `0xB`,
  "Disconnect CONNECT", then `0x13031406`, event 3 `CONNECTE_START`) and sent connect requests on channel 4; when the
  host came back (at 125 s, and in a second run at 300 s) it connected again at once (event 7) and kept the link. In
  the emulator the OS tick runs about 160 times slower than the engine's µs timer, so the 20 s connect window above
  was never reached there. The emulator's link-loss timing is not the real one either: each modelled transmission
  lasts `--srf-delay` instructions (4 ms of engine time at `--time-scale 20`).

**On air as the host, probe 0.7 (2026-11-14 14:26, approved).** Same set-up as at 13:47 (keyboard on vendor 1.13 in
2.4 GHz mode, `radio cal`, `radio host 20`, SHA-256 `bc07aef0…842a`; log `work/probe-dongle-0.7-host-1426.txt`):
- **Confirmed on air: the keyboard sends its reports between events.** After the queued burst in the first event, all
  29 key reports came as `r` entries 11–97 ms after the event's packet, on that event's channel, and were answered
  at once; no event packet carried a report. A press and its release were typically 100–130 ms apart, i.e. the
  user's own timing, not the event grid.
- 192 events answered, 7 missed (4 on channel 16, 3 on 68), 36 bad receptions (16 each on 16 and 68, 4 on 44). A
  report received with a CRC error was retried by the keyboard and answered 0.5–2 ms later.
- Three `r` entries were a 1-byte `52` 0.16–1.1 ms after the event's packet: the keyboard resending its event
  packet, probably because our answer was lost.

**Our port (2026-11-14, offline):** `firmware/src/radio.rs` reproduces the whole SmartRF PHY start: the radio clock, the
vendor's early `0xB4030050` step, the mode-0 RF set-up, the synthesizer and I/Q calibrations, the packet engine, the output
power and the channel, plus the address, pipe and reception steps. It follows the machine code access by access; the
decompiler merges repeated writes to one register, so it was not used for the order.
- Run in `tools/emu-vendor.py` with the same models of the status registers, the start writes the same 92 040 registers
  and values in the same order as the vendor firmware (`tools/compare-radio.py`, part of every probe build).
- This holds for both of the dongle's starts: the first at 2 Mbit/s (transmit direction) and the paired one at 4 Mbit/s
  (receive direction, compared by hand with the eFuse model).
- The comparison found two porting mistakes: a register the vendor writes twice (`0xB4040290`, clear then set), and the
  direction bits.
- Deliberate differences: bounded waits where the vendor waits for ever (synthesizer repeats, the I/Q measurement), and
  `set_address` writes the base address and the pipe mask outright instead of the vendor's separate steps.

**The keyboard's radio start (emulated, 2026-11-14 afternoon).** fw 1.13 runs the same SmartRF start as the dongle
(the same register sequence), twice: at boot at 2 Mbit/s, and at 4 Mbit/s when it enters 2.4 GHz mode, both on
channel 24 in the transmit direction (`0xB4060004` bit 10 clear, `0xA020000C` = `0x20`). The differences from the dongle:
- the early step writes `0xB4030050` with (8, 8) (the call at `0x30002654`) instead of (1, 2);
- the receive timeout is `0xA0200074` = `0xC800` (200 µs, `0x13031ABC`);
- the output power comes from its own table at `0x13046A8C` (function `0x1301B1DE`): 24 rows of 6 bytes, each with the
  dBm, a word for `0xB0700028` bits 16:12 and the code for `0xB403004C` bits 21:12. At +9 dBm (field 19, code 15) it
  writes `0xB0700028` = `((old & 0xFFFE0FFF) | 19 << 12) & 0xF0FFFFFF | 0x04100000` (`0x04113000` from 0 in the
  emulator). What the register controls is unknown (hypothesis: the PA supply). There is no `0xB070002C` write;
- at boot, when AON `0xB071002C` bit 29 is set, the keyboard also sets `0xB06000C0` = `0xF12000A1`. This is not ported:
  the PHY start rewrites the register.

Confirmed by `tools/compare-radio.py keyboard`: both of M3 0.7's starts equal the vendor's write for write (92 040
writes each, `0xB0700028` included).

**The keyboard's pairing record** (confirmed: the 2026-11-13 dump `work/xloader/flash-1.bin`): `/srf/pair_info` is in
the vendor's KV store (EasyFlash `KV40`, `0xEE000`–`0xF0000`, two 4 KiB sectors; the record is at `0xEE07F`). It holds
the same 20 bytes as the dongle's: magic `0xF180D485`, keyboard `0xF810E6BE`, dongle `0xED31AC4A`, generator
`0xAFA0CFA9`, check `0xBA81855D`. The KV format:
- a sector header of 16 bytes (`EF40` at +4);
- the records follow it unaligned, each with a 24-byte header: the status byte at +0 (`0xBF` written, `0xEF` deleted,
  `0xFF` unused, i.e. the end of the sector), `KV40` at +4, the `u32` total length at +8, a `u32` CRC at +12, the `u8`
  name length at +16 (plus 3 pad bytes), the `u32` value length at +20; then the name and the value.
- In the dump, sector 0 holds `boot_times` (`0xBF`), `/srf/pair_info` (`0xBF`) and three `Switch_Mode` records: two
  deleted (`0xEF`) and the newest written (`0xBF`).

**Our device role, emulated (M3 0.7, 2026-11-14).** `firmware/src/srf.rs` (`srf::Device`, polled from M3's loop) with
the keyboard's values in `firmware/src/radio.rs` (`Board::Keyboard`). How it was tested: `tools/emu-vendor.py
--srf-host`, with M3 0.7 in bank A of the keyboard dump and time scale 1 (1 µs per instruction). The model answers every
transmission whatever the channel or timing, so this checks the protocol logic only. M3 ran at 24 MHz there, because the
emulator refuses the 160 MHz switch.
- **Design:**
  - at most one exchange (about 0.3 ms of busy-waiting) per pass of the loop;
  - connect requests 1 ms apart for 20 s, then it waits for a key press;
  - connection events on a strict 100 ms grid of the engine's µs timer, starting 65 ms after the response time;
  - reports go at once between events while the next event is at least 1 ms away (the vendor's bound: 171 µs);
  - events that passed while the loop was elsewhere are hopped over and count as failed;
  - an 8-entry report queue (when full, the newest entry is replaced);
  - the receive buffer is 32-byte aligned. The data cache is cleaned before a transmission (`th.dcache.cpa`), cleaned
    and invalidated before a reception (`cipa`), and invalidated after it (`ipa`).
- **Start-up:** the self-test was poked at 1.0 M instructions, and the two starts took about 1.2 M instructions. M3 read
  the pairing record from the KV store (prefix `0x5D`, base `0xAFA0CFA9`). The model answered the first connect
  request at instruction 2 228 315.
- **Connected:** the first event came 65 ms after the response. Hopping from index 0 went 16, 68, 44, 16, 44, 44, 16,
  68, …, the same as the vendor's emulated sequence. Keep-alives were `52` with PIDs 0–3.
- **Before the dongle went deaf at 3.8 s:**
  - 16 events were answered and none failed;
  - 14 test reports were answered between events (on the last event's channel), none at events;
  - from queueing to the answer took 663 µs on average, 400 µs of which are the model's fixed delays;
  - event packets went out 0.7–2.2 ms after their grid time (one emulated loop pass at 24 MHz). This is not
    representative of the keyboard.
- **Dongle deaf from 3.8 s to 6.3 s:** each event was retried 20 times. After 16 failed events the link was lost, and
  M3 sent connect requests on channel 4, about 1.94 ms apart in emulation. The first request after the dongle came back
  connected, and 12 more events followed by 8 M instructions.
- The probe's `compare-radio.py dongle` comparison is still equal. The probe's emulated host-role latency rose to a
  mean of 231 µs and a maximum of 239 µs (was 181/187; hypothesis: the added cache instructions run in the emulator's
  instruction helper).
- **Sizes and hashes:** M3 0.7 is 60 938 bytes in SRAM plus 10 104 bytes of `.xip`, ABIN image SHA-256
  `da97d826…1923`; the probe is 62 264 of 62 512 bytes, SHA-256 `4c81e34e…16cf`.
- **Untested on silicon:**
  - the answer turnaround (we start the reception in software, right after our packet);
  - the `cpa`/`cipa` encodings (only `ipa` is proven, by `flash.rs`);
  - the polling loop's jitter under USB load at 160 MHz.
- **Known limits:**
  - `radio on` blocks the loop for both calibrations (about 50 ms each on the dongle);
  - the channel map is fixed;
  - host data (LED state, a disconnect request) is only recorded;
  - there are no media keys over the radio and no pairing (the vendor's KV record is needed);
  - the build's test forces GINTSTS to 0, so USB activity is not exercised together with the radio.

**Event timing, re-anchoring and the PID rule (static, 2026-11-14 evening; M3 0.8).** From `work/out/kbd113_sram.asm`
and `work/out/dongle0102_sram.asm` (objdump of the SRAM code) and the probe 0.6/0.7 on-air logs.

*Keyboard fw 1.13, transport `0x3000AB08`* (confirmed: code). Accessors: `0x3000A6BC` reads `0xA0200094`, `0x3000A6D0`
`0xA02000A4`, `0x3000A6E4` the counter `0xA0200090`, `0x3000A6DA` the compare `0xA02000A8`; `0x3000A70C` writes the
compare. Interval at -80(s0) (100 000), first-event delay at -84(s0) (65 000), failure limit in bits 27:20 of -72(s0) (16).
- event 7, connect response (`0x3000ABE8`): compare = `0xA02000A4` + 65 000;
- events 6 (first event, also sets the connection address) and 12 (timer, `0x3000AB56`, `0x3000AB62`): link-layer
  event 8 (hop and transmit) runs **first**, then compare = `0x94` + interval;
- event 13, answered (`0x3000ACF6`): failures = 0, compare = `0x94` + interval (`0x3000AD0C`), then link-layer event 5;
- event 14, failed (`0x3000ABB8`): failures + 1; within the limit compare = `0x94` + interval and event 5, beyond it
  event 4 (link lost).

So fw 1.13 reads `0x94` only after its own transmit start and after the answer or the final failure.

*Keyboard link layer* (confirmed: code; state table `0x3000BB7C`, state 8 = `0x3000A390`, 9 = `0x30009E6A`). A flags
word at +8 holds the PID (bits 17:16), "in flight is the queue's head" (18), "packet in flight" (21), "in flight has
header bit 6" (22), tries (byte 9).
- state 8 event 8 (`0x3000A40C`): hop (`0x30009A66`, `0x3000A644`, `0x300099DC`), clear the tries, state 9, send with
  `0x30009DB2(…, 2)`;
- `0x30009DB2`/`0x3000AF4E`: with bit 21 set the buffer is resent **unchanged** (flag `0x10` skips the header
  rewrite) under the same PID, the queue's head if bit 18, else the keep-alive buffer `0x2000D5A0`; otherwise fresh
  content: the queue's head or the keep-alive, with header bit 6 at an event (so a fresh report at an event is `52 0B`);
- state 9 event 7: PID check `0x30009D28`; accepted → `0x30009D6A` pops the queue if bit 18, PID + 1, clears bits
  8–15, 18, 21, 22 (mask `0xFF9800FF`), then event 13; else after the 21st transmission (`0x30009F42`, tries > 19) the
  event fails (`0x3000A006`, mask `0xFF7F00FF`: the in-flight bits stay) → event 14; otherwise resend;
- between events (state 8, `0x3000A492`/`0x3000A50C`): an accepted packet with bit 22 raises event 13 too
  (`0x3000A584`), i.e. re-anchors;
- connect (`0x3000A0A8`) and link loss (`0x3000A5B2`): mask `0xFF1000FF`, i.e. PID 0, nothing in flight; the queue stays;
- per-channel counters: answered + 1 at `0x3000A562`, failed + 1 at `0x3000A4C4`.

*Dongle `0x0102`, transport `0x3000AD4E`* (confirmed: code). Accessors `0x3000A726` (`0x94`), `0x3000A73A` (`0xA4`),
`0x3000A74E` (`0x90`), `0x3000A766` (compare).
- event 12, timer (`0x3000ADF6`): failures + 1, link-layer event 8 first, then compare = **now** (`0x90`) + interval;
  link lost when failures exceed the limit (`bgeu` at `0x3000AE0E`);
- event 13 (`0x3000ADAA`): failures = 0, compare = `0x94` + interval;
- events 7/8: `0x94` + the first-event delay.

*Dongle state 8* (`0x3000A24E`, table `0x13013A40`): event 8 (`0x3000A2B2`) idles the engine (`0x3000A8D8`), hops
(`0x30009D98`, `0x3000A6A6`, `0x30009D0E`) and starts receiving (`0x3000A88A`). So its receive window opens at its own
event time, with **no early side**. It keeps receiving on that channel until its **next** event, whether or not it
heard the event: a timed-out or bad reception (`0x3000A2CC`) and the end of each answer (event 6, `0x3000A2D8`) restart
reception there (timeout `0xFFFF`). A data packet is answered first (`0x3000AF2A`, called at `0x3000A344`); only then,
if its header has bit 6, event 13 follows (`0x3000A3DA`–`0x3000A3F2`). So the dongle re-anchors on every event packet
it answers, reading `0x94` after its own transmit start. The failure counter counts timer events without a bit-6 packet.

*Dongle duplicate check* (`0x3000A35E`–`0x3000A374`, confirmed: code): the payload goes to the application only if
both the PID and the CRC differ from the stored ones; the packet is answered in any case. PID and CRC are stored for
every packet (`0x3000A3A8`–`0x3000A3C8`). No reset of the stored PID was found in the SRAM code, so it probably
survives a reconnect (inference). New content under a PID the dongle already accepted is therefore lost.

*A newer SDK's host transport in the keyboard image* (`0x3000AD30`, unused by the keyboard): event 13 sets
compare = `0xA4` − `gp[1120]` + interval, where `gp[1120]` (written at `0x13031B5A`) is the air time of the preamble and
address bytes at the bit rate plus `(0xA0200068 >> 24) + 1 + 4` µs; event 12 = the current compare + interval. So
`0xA4` latches after the preamble and address, and a host re-times its events from the start of the device's packet.

*On air* (probe 0.6/0.7 logs, the probe's `0xA4` times): fw 1.13's event packets came 100 054–100 064 µs or
100 308–100 323 µs apart, plus steps of about 258 µs (its retry period), never shorter. A strict grid would need
intervals below 100 000 to compensate. In three events the event packet was resent and the resend answered (161, 514
and 1134 µs after the first). The next event came 100 058–100 314 µs after that **answered resend**, not after the
first try. So fw 1.13 anchors on its answered transmission, and `0x94` latches the start of the last transmission
(inference from code and timing; M3 0.8's `radio log` shows it on silicon). Unexplained: in probe 0.7 the first event
packet came at 65 026 µs, about 200 µs earlier than `0xA4` + 65 000 predicts.

**M3 0.8 and 0.9 follow these rules** (`firmware/src/srf.rs`): next event = start of the event's last transmission +
100 000 + the event delay (0.8: 150 µs; 0.9: `EVENT_DELAY_US` = 850 µs by default, set with `radio delay`; fw 1.13's
packets left 55–64 µs after its compare, and the dongle hops only after its answer to our packet). It uses its own
transmit-start time, not `0x94`, which it only logs. The same packet stays in flight under the same PID until answered,
at events and between events. After each connect the PID is 0 and the first packet is a keep-alive. An event packet
answered between events re-anchors. 21 transmissions per event.

**Reports over the link and how the dongle forwards them (static, 2026-11-15).** From the machine code of both sides
(`work/out/kbd113_sram.asm`, `work/out/dongle0102_flash.asm`) and the dongle image's report descriptor.
- *Keyboard fw 1.13* (confirmed: code). Its report state at `0x2001B3C0` holds the boot report (+0..7), dirty flags
  (+8: bit 0 boot, 1 NKRO, 2 system, 3 consumer, 4 mouse), the NKRO report (+10 modifiers, +11.. bitmap, byte =
  usage >> 3), the system usage (+41, little-endian), the consumer usage (+43, little-endian) and the mouse report
  (+45..49: buttons, X, Y, wheel, pan). Key entries of type `0x20` set the system usage (`0x1301CAB4`, called at
  `0x3000858C`) and of type `0x30` the consumer usage (`0x1301CAF4`, `0x30008514`), from the entry's bytes +58/+59 (low,
  high). A key goes into the boot report's six slots; only when they are full and NKRO is on (`0x2000C1EA`) into the
  bitmap (`0x30007618`). The flush `0x30007EB8`, called only from the key-event paths, sends each dirty part through
  `0x30007CB6(type, data, length)`. That function switches on the work mode `0x2000E52C`. In USB mode it sends report
  ID 6 NKRO (31 bytes), 2 mouse (5), 4 consumer (2) and 3 system (2), and the boot report on its own interface. In
  2.4 GHz mode, when not connected, it starts connecting (`0x13031406`) and keeps the report dirty. Otherwise it
  passes `srf_send_data` (`0x30009CC4`) the type byte and the payload (`0x30007D74`–`0x30007DEE`).
- **The payloads after the header `12`:**

  | Byte 1 | Bytes | Content | Dongle (`0x1300BEDC`) forwards to |
  |---|---|---|---|
  | `0B` | 9 | boot keyboard report (8 bytes) | interface 0 (`0x30009292`) |
  | `0C` | 17 | NKRO: modifiers + bitmap bytes for usages `0x00`–`0x77` (16 of the 31 bytes) | interface 2, ID 6, 31 bytes, the rest zero |
  | `0D` | 6 | mouse: buttons, X, Y, wheel, pan | interface 2, ID 2 |
  | `0E` | 3 | **consumer usage**, 16-bit little-endian, 0 = released | interface 2, **ID 4** |
  | `0F` | 3 | system-control usage, 16-bit little-endian | interface 2, ID 3 |
  | `AA` | 32 | vendor (web-driver replies, from the raw path `0x3000756E`) | interface 1 (`0x1300BDD8`; inference) |
  | `A7` | 2 | sent about every 900 ms while connected and `0x2001B3A2` is set (`0x1302D2C0`) | dropped |

  The dongle dispatches on byte 1 (jump table `0x13013244` for `0C`–`0F`); `0x300091D2(report ID, data, length)` puts a
  message for interface 2's IN endpoint together; other types are logged as errors (confirmed: code).
- **The dongle's interface-2 report descriptor** (image `0x0102` file offset `0x113E0`, 211 bytes; confirmed): ID 2
  mouse, ID 3 system control (usages `0x01`–`0xB7`), ID 4 consumer control (16-bit array, usages `0x001`–`0x2A0`,
  logical minimum 1), ID 6 NKRO (modifiers + 240-bit bitmap for usages `0x00`–`0xEF`, LED output), ID `0x3F` vendor
  (63 bytes). So every consumer usage of the default Fn layer (`0x070`, `0x06F`, `0x223`, `0x18A`, `0x192`, `0x183`,
  `0x0B6`, `0x0CD`, `0x0B5`, `0x0E2`, `0x0EA`, `0x0E9`) reaches the host through the dongle, and NKRO keys above
  `0x77` do not.
- Not checked dynamically: fw 1.13 in the emulator, with its report state poked after the connection, sent nothing,
  because nothing called the flush (the emulator does not drive the key matrix).
- **Disconnect** (confirmed: code of both sides). fw 1.13 leaves 2.4 GHz mode through `0x1301B4DE` → `0x13031532`, which
  queues type `0x10` with the opcode word 2 like a report (`0x3000AEAA`; `0x3000AF4E` adds header bit 6 at an
  event). So the packet is `10 02 00 00 00`. The dongle, connected, sends a type-`0x10` packet to `0x3000A402`. For
  opcode 2 it calls `0x13011962`, which answers `10 03 00 00 00` (5 bytes). Then it raises transport event 9
  (`0x3000A496`), whose effect was not followed. Control packets skip its PID/CRC duplicate check (the type branch at
  `0x3000A30A` comes first).

**M3 0.9 sends** `12 0B` + the boot report and `12 0E` + the consumer usage (`srf::Report`). When it leaves the radio
(Fn+5, `radio off`) it sends releases of both, then the disconnect request, and accepts the disconnect response
without checking its PID ([firmware/README.md](../firmware/README.md#24-ghz-through-the-vendor-dongle-m3-08-09)).

**Probe 0.3 on the dongle (2026-11-14 12:37, approved; RAM only, no flash write).** Entered through
`sudo tools/vendor-loader.py --dongle`, run with `tools/xloader.py run work/fwbuild/ctrl87-probe.bin` (SHA-256
`357b7021…6b85`), then `tools/c87-console.py --serial probe efuse "radio regs" "radio cal" "radio regs" "radio off"`;
a replug brought the vendor firmware back. Results (confirmed on silicon):
- **The dongle's eFuse:** `12 83 60 D1 0D 6A C2 76 8F 2C AE 33 8B 28 B2 77 2D 8C 8E BA 84 6A 70 60 8E 80 80 B0 00 01 8B
  7F` (byte 1 = `0x83`, a valid chip ID). FNV-1a over bytes 5–12 with sign-extended bytes gives `0xED31AC4A`, **the second
  word of `pair_info`**. So `pair_info` holds the keyboard's address (`0xF810E6BE`), then the dongle's own
  (`0xED31AC4A`), the generator's first output, and the word whose low byte is pipe 0's prefix. (Without sign extension
  it would be `0x126DD84A`.)
- **AON `0xB07100CC` = 2:** bit 0 is clear, so the dongle takes the I/Q search for settings 3 and 4 and the
  "bit 0 clear" constant set at 4 Mbit/s, the path the port follows.
- **The whole start ran without a timeout:** `radio cal` (4 Mbit/s, receive direction, channel 24) took 209 ms by the
  probe's clock, which is about 52 ms of real time (the probe assumed a 24 MHz `mtime`; the dongle runs at about 96 MHz
  in the loader, measured at 13:17, below); synthesizer 0 timeouts, 0 repeats, 0 given up; I/Q 0 timeouts. The
  bounded waits that the emulator needed are therefore not hit on real silicon.
- **Synthesizer calibration values** (`0xB40400A0` bits 10:4) fall smoothly from 67 at channel 0 to 49 at channel 80,
  by one step every two to four channels:
  `67 67 67 66 66 66 66 66 65 65 65 65 64 64 64 64 | 62 62 62 62 62 61 61 61 60 60 60 60 60 60 59 59 | 59 58 58 58 58
  58 58 57 57 57 56 56 56 56 56 56 | 55 55 55 54 54 54 54 54 54 53 53 53 53 53 52 52 | 52 52 52 51 51 51 51 50 50 50
  50 50 49 49 49 49 | 49` (channels 0–15, 16–31, …, 80).
- **The channel register loads the calibration value:** with channel 24 set (`0xA0200134` = `0x9F18`), `0xB4040290`
  reads `0x4BC`; bits 6:0 = 60, the value calibrated for channel 24.
- After the start the engine reads `0xA0200020` = `0x02000018` (4 Mbit/s), `0xA020000C` = `0x120`, `0xA0200058` =
  `0x555555`, `0xA0200068` = `0x05030501`, `0xA020018C` = `0x30000`, and `0xB4060004` = `0x420` (bit 10, the receive
  direction), as written.
- The I/Q results: settings 0–2 each give 16 word pairs between `0x61` and `0x89`; settings 3 and 4 settle at about
  `0x73`/`0x6B`. The final words are in `0xB40400DC`–`0xB404010C`.
- **`0x3130382A` is the value of an unclocked block** (confirmed): with the radio clock off (`0xB06000C0` = `0xFF`,
  `0xB0600104` = 0), every word of `0xB4030000`, `0xB4040000` and `0xB4060000` reads `0x3130382A`; with it on
  (`0xFB6000A3`, 1) they read real values. The SmartRF engine `0xA0200000` and its DMA `0xA0208000` read 0 when the clock
  is off, so they are not behind this clock. The keyboard's `0xB4000000` (BLE) reading is therefore an unclocked block,
  and `0xB06000C0` is a candidate for its clock too (hypothesis).
- With the clock on, `0xB4030000` and `0xB4030004`, which the start does not write, read `0x65D26579` and `0x826E0264`
  (an ID or version, hypothesis); `0xB4030008` reads `0xC3FF0201` (the start only sets bit 0). `0xB403012C` reads
  `0x42132211`, the value written for AON bit 0 clear (`0x42102211 | 3 << 16`, low nibble = the last I/Q setting).
- `radio off` set `0xB06000C0` = `0xFF` and `0xB0600104` = 0 again.

## Key combinations (printed quick-start card)

The card in the box (Korean text) lists:

| Combo | Card text | Meaning |
|---|---|---|
| Fn + Shift + I | 원클릭 웹 드라이버 실행 | "One-click web driver launch". Opens the vendor web driver. |
| Fn + (key drawn with a red mark) | 키 입력 맵핑 기능 ON / OFF | "Key input mapping ON/OFF". Exact key and function unclear from the drawing. |

**Work-mode keys of vendor fw 1.13** (not on the card; used 2026-11-14): **Fn+4 = 2.4 GHz mode** (with the dongle),
**Fn+5 = wired mode "with factory settings"** (the user's description; the code shows only the mode change). The mode
is stored (`0x2000E52C`, see
[SmartRF on the dongle](#smartrf-on-the-dongle-bring-up-phy-and-addressing-fw-0x0102-2026-11-14)). **In 2.4 GHz mode fw 1.13 does
not enumerate on USB at all** (confirmed 2026-11-14 15:2x: no `36b0:2009` with the cable in, so
`tools/vendor-loader.py` finds no hidraw node); switch to wired mode first.

**How fw 1.13 selects and switches the work mode** (static, 2026-11-15; confirmed: code unless marked):
- **At power-up** (`0x1302C642`) it reads the KV record `Switch_Mode`, 3 bytes, into `0x2000E52C`–`E`: the mode (0 USB,
  1 2.4 GHz, 2 BLE), the BLE channel, and the previous mode. Values above 2 become 0. When the record is missing it
  writes zeros. Esc held: USB, without storing it ("ESC Switch_Mode USB"). Mode 1 starts SmartRF (`0x1301B3CC`:
  connect if paired, else "2.4G No pair" and `0x1303148E`, probably pairing). Mode 0 starts USB (`0x1301B504`). The
  USB stack starts only there and in the wake-up path `0x1301DCBE` for mode 0, hence no enumeration in 2.4 GHz mode.
- **The keys:** the Fn layer's 1–5 hold vendor functions `0x34`–`0x38`. Their handler `0x13020B40` (switch on
  function − 9) calls `0x13025484(0x0D…0x11)`, which sets request bytes `0x20010974`–`0x20010978`. Functions
  `0x34`–`0x37` also keep a held flag (`0x2001B472`–`75`; probably for a long press, e.g. pairing, not followed).
- **The main loop** (`0x1302D524`–`0x1302D57A`) turns the requests into `User_Switch_Mode_Change` (`0x13029DFC`): Fn+1/2/3
  = (BLE, channel 1/2/3), **Fn+4 = (2.4 GHz, keep the channel)**, **Fn+5 = (USB, keep the channel)**. These are its
  only callers. The same mode again only logs "Repet". Otherwise it shuts down the old transport (2.4 GHz:
  `0x1301B4DE`, the disconnect request above), stores `Switch_Mode` (`0x13011FD8`, the KV set) and calls `0x1301AC4C`.
  That function disables interrupts, runs shutdown hooks, writes 2 to `*0x2000DDBC` and spins, as after the OTA's KV
  erase. So a mode change is stored and the chip restarts (the restart is a strong inference).
- **USB plug and unplug do not change the mode.** The sleep and wake-up paths (`0x1301DB16`, `0x1301DB86`) only stop
  and restart the current mode's transport. The main loop reads pin 2 and pin 25 (`0x1302D4BE`–`0x1302D4CE`) only for
  the charge state `0x200103E7`: 0 = on battery (pin 2 low), 1 = charging, 2 = full (pin 25 low); the battery
  percentage is `0x2000E12C` (from the SAR ADC, see [Battery voltage ADC](#battery-voltage-adc-fw-113-static-2026-11-15)).
  So pin 2 is very likely "USB/charger power present" (inference; not measured).
- **The stored value:** `Switch_Mode` = `00 00 01` (USB, previous 2.4 GHz) in the dumps of 2026-11-13 and 2026-11-14
  13:12. After that the user pressed Fn+4, then Fn+5, under 1.13, so it is most likely still USB (inference; no later
  dump).

**M3 0.9** does not write the flash, so it stores no mode. It starts with the radio as its key output when the
pairing record is there, and Fn+4 / Fn+5 switch the output until the next reset, without a restart
([firmware/README.md](../firmware/README.md#24-ghz-through-the-vendor-dongle-m3-08-09)).

The power switch (slide type) is under the magnetic cover next to the display. **With the switch on, the battery keeps
the SoC running when USB is unplugged** (confirmed 2026-11-14 08:33 under M4 0.4: a replug did not restart the chip).
**With USB unplugged, switching it off cuts the SoC's power** (confirmed 2026-11-14 13:14: the keyboard sat in the ROM
loader with boot mode 3; after USB out, switch off for about 5 s, switch on and USB in, it booted our RMK image, so the
power loss had cleared boot mode 3).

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
- **`RF1`** label at the board edge next to the SoC and `JP1`: an inverted-F PCB trace antenna fed from `U2` through matching network `C10`, `L2`, `C11`, `L3`, `C12` behind a ground-stitching via fence (confirmed from 2026-12-02 PCB photos; shared by 2.4 GHz SmartRF and BLE).
- **Programming header `JP1` (1×6 plated through-holes, unpopulated),** located directly beside the Spacebar hot-swap socket (`K1` nearby) and the Spacebar LED (`LED82` on silkscreen = firmware chain index 81; `LED81` = LAlt = index 80; `LED80` = LGui = index 79). Remove the Spacebar switch before clamping a pogo clip onto `JP1`. Labels confirmed:

  | Pin | Label |
  |---|---|
  | 1 | `3V3` |
  | 2 | `GND` |
  | 3 | `RST` |
  | 4 | `BOOT` |
  | 5 | `RX` |
  | 6 | `TX` |

- **Unpopulated push-button footprints:** `BOOT` (2-pad SMD switch next to `JP1`, with resistors `R13`–`R15` nearby) and `RST` (`K2`, 2-pad SMD switch between `U2` and `LED81`/LAlt, confirmed from 2026-12-02 photos). So the board was designed for a "hold BOOT at reset" entry. It starts a USB loader (see [`JP1` behaviour](#jp1-behaviour-confirmed-2026-11-13)).
- Together, this is an **in-system-programming interface**: hold `BOOT` while toggling `RST`. It is
  **not** SWD/JTAG. The loader it starts talks **USB**, not UART (see below).
- **Per-key LEDs (`LEDxx` on silkscreen, 1-indexed relative to firmware key indices; e.g. `LED81` = LAlt, `LED82` = Spacebar):** 4-pad reverse-mount addressable RGB LEDs (SK6812MINI-E-style, GRB order; confirmed from photos). With the bottom-side silkscreen upright below each LED, visible traces on `LED70`→`LED71` suggest top-right (`\` tick mark) and bottom-left are the two power rails (vias nearby), top-left is `DOUT`, and bottom-right is `DIN` (hypothesis until verified with a multimeter).

- **SOP-8 `U4`:** **not flash.** It sits with a 3.3 µH inductor (`L5`, marked `3R3`), a feedback
  divider (`RA7`–`RA10`), `CA1`/`CA2` and a diode, so it is a **DC-DC converter**, e.g. a boost for the LEDs (hypothesis).
- No separate SPI flash chip has been seen. The flash is probably inside the SoC package (hypothesis). It answers as a Puya
  P25Q80L, 1 MiB (JEDEC ID `85 60 14`, 2026-11-14, [SPI flash controller](#spi-flash-controller-dwc_ssi-2026-11-14)).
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
- **`U6`: `TC118S`** (SOP-8, marked `TC118S CSC41T1`): a single-channel brushed **DC motor driver** (H-bridge) for the
  tilt motor on `M1` ([Tilt motor](#tilt-motor-2026-11-17), datasheet facts there). Its two direction inputs come from
  the SoC over the FPC (pins 36/41).
- `U5` (SOT-23-6, marked **`LP5314 AFT2`**): **LowPowerSemi LP5314, an over-voltage and over-current protection
  switch** for the USB input (datasheet LP5314-01: OVP/OCP IC), **not a charger** (identified 2026-11-18 from the
  marking). So no charger IC sits on this board: the charger is on the main PCB (not yet seen), and whether the SoC
  can stop charging (wishlist B4) depends on how it is wired there.
- `D7` (marked `K14`): diode. `EC5`: 100 µF 6.3 V bulk capacitor.
- `M1`, `M2`: 3-position connectors with two pins each. `M1` holds the cable of the **only tilt motor** (the left
  piston); `M2` is empty by design (the producer, 2026-11-17).
- `PH1`, `PH2`: 3-pin battery connectors labelled `B-`, `N`, `B+`. `N` is probably an NTC thermistor.
  There are **two battery packs**. The plugs sit very tightly; the user could not pull them without risking the
  board-side receptacles (2026-11-13). Use `JP1` `RST` to reboot instead.

### Display module (user's photos, 2026-12-01)

Photos `work/pictures/20261201_203402.jpg` and `20261201_203450.jpg` (not committed).

- **`C87-LED-V02`:** a removable module holding the 16 × 12 LED matrix (chain LEDs 89–280), buttons `K1`, `K2`, `K3`
  (the display button and, by position, probably the two tilt buttons; matrix `(3,12)`, `(3,14)`, `(3,15)`, inference),
  the slide switch `S1` (the power switch under the magnetic cover), `DA5`, and `DA2`. On its underside, `P4` is a
  2 × 5 contact-pad connector with a round magnet at each end. Its 10 pins are soldered through to the front, where the
  joints are covered with a clear coating.
- **`C87-LEDPOGO-V02`:** a small board in a cutout of the main PCB, under the module, with 2 × 5 spring-loaded pogo
  pins and two magnets that meet `P4`. How it connects to the main PCB is not seen (inference: the 2 × 5 header in a
  cutout from the third-party video above). Everything the module does (LED data and supply, buttons, power switch) has
  to pass through these 10 pins and the magnets. The pinout is unknown.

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
