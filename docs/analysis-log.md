# Analysis log

## 2026-10-31 – first look (read-only)

- USB identity read from Windows: `36B0:2009`, product `Ctrl 87`, three HID interfaces.
- Downloaded the vendor web-driver bundle and found the device table, update files and protocols.
- Downloaded keyboard firmware 1.13 and dongle firmware 1.05. Strings show RT-Thread, NimBLE
  ("Apus NimBLE"), SmartRF 2.4G, and project path `apps/RDM8312B4_C87`.
- The keyboard stopped responding to key presses once. Re-seating the USB-C plug **on the
  keyboard side** fixed it. The user later found a 3-minute sleep setting and a wake problem,
  which firmware 1.13 appears to fix.

## 2026-11-01 – image format, update protocol, Ghidra

- ABIN header decoded:
  - payload CRC-32 and header CRC-32 confirmed;
  - load address `0x10002000`;
  - no signature.
- Corrected an earlier assumption. The CTRL87 updates **in-application** (keyboard-8k
  protocol `FF 64`/`FF 68`/`FF 70`), not through the `0x33FF` IAP bootloader. That one is used by other products.
- Ghidra 12.2 headless setup:
  - payload imported at `0x10002000`;
  - byte-mapped alias at `0x30002000`;
  - SRAM at `0x20000000`.
- Reset handler found at `0x10002140`:
  - `gp = 0x2000E1A0`, `sp = 0x20027EC0`;
  - CLIC mode;
  - `mtvt = 0x10002000`;
  - executes `th.icache.iall`, so the core is a T-Head XuanTie.
- `lui` survey: frequent bases at `0xA02…`, `0xB0…`–`0xB5…`, `0xE000…`/`0xE080…`, `0xF000…`, and rodata at `0x1304…`–`0x1305…`.
- **USB controller is Synopsys DWC2** (`GSNPSID` checks `0x4F54300A`/`0x4F54430A`, `GRSTCTL` soft-reset sequence).

## 2026-11-01 (cont.) – step 1: where does an update get written?

Goal: find where the vendor app writes a new image, and what the boot stage checks.

- Decompiled the flash driver. The low-level NOR primitives are at image offset `0x3B98`
  (erase+program) and `0x39F6` (read). The wrappers are `FUN_10024cde`/`FUN_1001a656`
  (program) and `FUN_10023b22` (read).
- **Exhaustively xref'd the erase/program primitive. Every resolved caller writes only to the
  config region `0xEE000`–`0xFD000`:**
  - `0xEE000`–`0xF0000`: EasyFlash KV store (settings).
  - `0xF0000+`: 64-byte append-log records (keymap/per-key config).
  - `0xFA000`: `AA 55` config block. `0xFD000`: lighting/profile records.
- **No caller programs the ~334 KiB image region.** So the app does not stage/write the image
  with a primitive reachable by direct xref.
- **The app never validates the ABIN image.** The `"ABIN"` magic constant `0x4E494241` is
  absent from the image, and no header-CRC code was found. The boot stage must do that check.
- **No flash read-out command exists** in the vendor HID protocol (version query returns small
  fixed buffers only).
- Documented the flash map in [flash-map.md](flash-map.md).

**Conclusion (important):** the recovery behaviour lives in the **boot stage** (flash
`0x00000`–`0x02000`), which is in no file we have and cannot be read over USB. A guaranteed way
back to stock therefore needs a **hardware flash dump before any custom flashing**. Updated
[safety.md](safety.md) accordingly.

## 2026-11-01 (cont.) – quick-start card and a PCB photo

- Quick-start card: Fn+Shift+I opens the web driver. Fn+(marked key) toggles "key input
  mapping". There is no bootloader or recovery combo. The URL is referenced from the key handler `FUN_10007fca`.
- A frame from a third-party review video shows a diode matrix, per-key LEDs, an FPC cable to
  another board, a 2×5 pin header, and four round pads that may be test points. See
  [hardware.md](hardware.md). The frame is not stored in the repo, for copyright reasons.
- The case is not open yet. The user needs a Phillips screwdriver of about size PH0–PH2.

## 2026-11-01 (cont.) – full-resolution PCB photos

- Read the 1×6 header next to the QFN: `3V3 GND RST BOOT RX TX` (RST/BOOT medium confidence). It is a
  UART ISP header, not SWD/JTAG.
- The SOP-8 `U4` is a DC-DC converter (3.3 µH inductor `L5`), not flash.
- QFN marking is still unreadable. Retakes requested.
- Planned next probe (read-only): passive UART listen on the board's TX at power-on.

## 2026-11-01 (cont.) – phone photos: chip identified

- **SoC marking: `RDM8312B4`** (`U2`), lot `N26MAY26`. It matches the firmware path `apps/RDM8312B4_C87`.
- 24.000 MHz crystal `Y1`, and an `RF1` label at the board edge (antenna feed?).
- Header `JP1` labels confirmed: `3V3 GND RST BOOT RX TX`. There is also an **unpopulated `BOOT` button footprint**.
- USB/power daughterboard: USB-C, FPC `CON1`, motor connectors `M1`/`M2`, and two battery connectors
  `PH1`/`PH2` (`B- N B+`). Battery: 2 × 4000 mAh.

## 2026-11-12 – feature wishlist

- Wrote down the features we want in [wishlist.md](wishlist.md). These include battery reporting and charge
  limiting, tilt protection, display and lighting, and the wireless modes. Each item notes the hardware facts it depends on.
- Hypothesis: no USB-PD controller has been seen on the daughterboard, so the port should draw only
  5 V from any compliant USB-C charger. Not checked yet (CC resistors).
- Many wishlist items depend on the radio. RMK supports BLE only on chips with a usable BLE
  controller, and the `RDM8312B4` is not one of them. A wired-only first version is likely.

## 2026-11-12 – UART probe equipment

- A CP2102 USB-UART module and a pogo-pin PCB clip arrived for the passive listen on `JP1`.
- Added [tools/uart-listen.py](../tools/uart-listen.py). It is a read-only serial logger that can sweep baud rates.
- The development host is now Linux (Fedora Atomic). The `cp210x` driver is built in.
- First passive listen (GND + `JP1` pin 6 `TX` → adapter RXD, 115200 baud, three runs with power cycles):
  **0 bytes**. Two later runs (pin assignment unclear) also gave 0 bytes. Caveat: the logger did not
  yet set `INPCK`. Without it, the Linux `cp210x` driver does not enable event mode, so breaks and
  framing-error bytes are dropped. "No transitions at all" is therefore likely, but not proven.
  The logger now sets `INPCK` and prints the driver's frame/overrun/parity/brk counters. (`cp210x` does
  not count ordinary received bytes.)
- Loopback test (adapter `TXD`↔`RXD` jumpered, keyboard not connected, 115200 baud): all bytes echoed
  back. The adapter, driver and logger work, so the silence comes from the keyboard side. Not yet
  determined whether the cause is bad clip contact, the wrong pin, or a vendor firmware that does not print.
- After rewiring (adapter RXD → `JP1` pin 6), one run caught a short burst: 8 bytes in ~150 ms
  (`00 00 00 ff 00 dd 00 fc`). The `00` bytes came about every 38 ms, with no framing errors counted. The user's
  action at that moment is unknown, so this may be a power-on glitch, clip contact, or data at another baud
  rate. The logger now supports timestamped markers (Enter) so that events can be correlated.
- Controlled run with markers: **nothing at power-on**. About 3 s after the `off` marker, i.e. at
  **power-off**, came the same pattern: `00 fe 00 ff 00 fc 00 fe 00 90`, a `00`+byte pair every ~37 ms.
  A second power-on also gave nothing. Hypothesis: each pair is one character at a **lower** baud rate
  (at 115200, a long start bit reads as `00`, and the rest of the character as a second byte), sent
  as the supply decays or at shutdown. Next step: repeat at lower rates. Note: cheap (possibly
  counterfeit) CP2102s lack event-insertion mode, so the driver's framing counters may stay at 0 on this module.
- Sweep 57600/38400/19200/9600, with one power cycle per rate:
  - 57600: one dense ~16 ms burst of ~60 unreadable bytes about 3.4 s after power-on (the user was
    adjusting the clip during this run), plus the familiar `00`-pair pattern twice (once with the marker `av`).
  - 38400, 19200, 9600: **nothing at all**, not even at power-off.

  That **weakens the "lower baud rate" hypothesis**. A real character at those rates would have shown up. The bursts are more
  likely electrical transients or clip contact. So far there is **no evidence that the vendor firmware
  prints anything** on `JP1` TX. The clip setup is mechanically unstable (tight internal cable, tilt
  pistons detached), so results are not yet trustworthy.
- **Important correction (power state):** in all runs the keyboard was "powered on" by plugging USB
  into the same PC, with the batteries connected and the power switch off (the switch is not reachable
  with the case open this way). The keyboard enumerated on USB only once (19:24:30, while the CP2102 was not
  wired to the clip). Yet the user saw key presses arrive in the terminal during the wired runs. They came
  through the **2.4 GHz dongle** (`36b0:2002`, plugged in all day), not the cable. Conclusions:
  - The SoC **was running** with the CP2102 wired to `JP1` pin 6 and GND. The clip did not hold it in reset.
  - **No UART output during normal operation, including key presses** (at 115200; at 57600 only
    unreadable bursts). The vendor firmware is probably silent on this pin at runtime (still a hypothesis).
  - We have probably **never captured a cold boot**. The keyboard seems to keep running on battery with
    the switch off and/or disconnected, so plugging USB in likely only starts charging. Whether there is a
    boot banner is still unknown. A true power-on needs the batteries disconnected (`PH1`/`PH2`) and power from USB only.
  - The `00`-pair bursts at unplug are probably transients from the charger or rail.
- Planned next: a stable connection (a pin header pressed or soldered into `JP1`) and a cheap logic analyser
  (sigrok/PulseView) to see the real waveform on the pins. A multimeter is needed to measure idle levels
  (TX driven or floating, BOOT polarity) before any active BOOT/RST experiment.

## 2026-11-12 (cont.) – Ghidra on Linux: why `JP1` is silent

- Moved the static analysis to the Linux host: `tools/fetch-vendor-firmware.sh`, `tools/run-ghidra.sh`,
  Ghidra 12.2 + Temurin JDK 25 (both SHA-256-checked).
- **The vendor app's printf is an empty stub** (`FUN_3002f102`: spills the varargs and returns 0). It
  is the only function that receives format strings (70 call sites, found with the new `C87FormatCallees.java`).
  This includes the boot banner in `main` (`0x3002c602`) and the CPU exception dump. No baud-rate
  constants were found. **Conclusion: the app never prints on the UART.** That explains the silent `JP1` TX. The
  bursts at USB unplug are electrical, not data. A cold-boot listen can therefore only show output from the
  boot stage or a ROM loader, which run before the app.
- Evaluated "REA" (`morluto/rea`, MCP bridge to Ghidra/Hopper). It is not usable here: its docs say raw
  RISC-V images and raw flash load profiles are not supported, and its RISC-V lane accepts only ELF with known ISA
  extensions (not XThead). The link the user found (`NabilRFG12/Reverse-Engineer-anything`) is an unofficial copy.
- Found a fourth flash view at `0x4D000000` (calls `0x4D00xxxx` = function entries at `0x3000xxxx`).
  Added it to `C87Setup.java`; `main`'s clock-query calls now decompile.

## 2026-11-13 – looking for a software reboot

- Goal: restart the SoC without unplugging the batteries. Candidate from the user: hold Fn+Esc for about 5 s
  (factory reset).
- Static search was **inconclusive**. The main key handler (`0x30007fca`) dispatches through XThead
  indexed loads and jump tables that Ghidra decodes as `custom0`, so the long-press path is not readable.
  The OTA "dfu finish, reboot..." path (`0x3002712a`) sends an `FF 70` report and then calls a 200-tick
  delay; the actual reset mechanism was not found. No self-loop after a reset-register write was found
  either (10 `j .` sites checked: all are fatal-error halts).
- Plan: test empirically. With the USB cable in and wired mode on, a chip reboot shows up in the host kernel log as a USB
  disconnect followed by a new enumeration.
- **Result: Fn+Esc (held ~5 s, 16:22–16:23) does not reboot the SoC.** The keyboard looked as if it restarted,
  but the kernel log shows no USB disconnect or re-enumeration, and the device kept USB device number 7 (enumerated at 16:21:21).
  A chip reset would drop the DWC2 controller and the D+ pull-up, which the host always detects. Fn+Esc is a
  settings reset inside the running app.

## 2026-11-13 (cont.) – `JP1` RST works; `BOOT` low at reset starts a USB loader

- The battery plugs `PH1`/`PH2` are too tight to pull without risking the board-side receptacles, so we reset
  through `JP1` instead (handover options C and D, approved by the user step by step). Setup: pogo clip on `JP1`,
  CTRL87 on USB in wired mode, CP2102 `RXD` on one `JP1` pin with no adapter `GND` wire (the common ground runs through
  the PC). Monitoring: `journalctl -kf` plus `tools/uart-listen.py` at 115200.
  No resistor was at hand, so the pins were shorted to `GND` directly.
- **`RST` (pin 3) is an active-low reset input (confirmed).** A ~0.3 s tap to `GND` (pin 2) resets the SoC. The kernel log
  shows `USB disconnect` (17:36:11.74) and re-enumeration as `36b0:2009` about 1.0 s later; the LEDs blink. Repeated at
  17:39:54 with the same result. Nothing else is lost; the app comes back with its settings.
- **No UART output at reset**, at 115200 on pin 6 (`TX`) and on pin 5 (`RX`): 0 bytes, not even framing errors
  or breaks. That means no line activity at any baud rate, unless the pin had no contact; contact on these pins
  cannot be verified without a meter. The normal boot path (ROM → boot stage → app) therefore prints nothing.
- **Holding `BOOT` (pin 4) at `GND` while tapping `RST` starts a USB loader (confirmed, 17:53:53).** The LEDs stay off,
  and the host sees a new device. Values read passively from the descriptors the kernel had cached in sysfs:

  | Field | Value |
  |---|---|
  | VID:PID | `a700:0002` |
  | `bcdDevice` | `0x0110` |
  | Strings | manufacturer `X`, product `X-Loader`, serial `0001` |
  | Speed | high speed (480 Mbit/s), `bMaxPacketSize0` 64 |
  | Configuration | 1 configuration, self-powered (`0xC0`), 100 mA |
  | Interface | 1 interface, class `0xFF/0x00/0x00` (vendor-specific), no kernel driver bound |
  | Endpoints | bulk OUT `0x07` and bulk IN `0x81`, 512 bytes each |

  UART pin 6 stayed silent in this mode as well.
- **The way back works:** release `BOOT`, tap `RST` again, and the keyboard re-enumerates as `36b0:2009`, firmware 1.13
  (17:55:29). Nothing was sent to the loader.
- Neither "X-Loader" nor the VID/PID pair occurs in the vendor keyboard or dongle images. The loader is therefore in the boot
  stage (flash `0x0000`–`0x2000`) or in mask ROM. Which one is unknown.
- Side finding: the vendor app also enumerates at **high speed** (`new high-speed USB device`). That answers the
  open HS/FS question for the DWC2 core.

## 2026-11-13 (cont.) – who makes "X-Loader"?

- The vendor web driver (`focuslab.rdmctmzt.com`, main bundle and 36 chunks, fetched into `work/webdriver/`) uses only
  WebHID (`navigator.hid`), never WebUSB. It contains no `a700` and no "X-Loader", so it cannot talk to the loader.
- **VID `0xA700` belongs to NationalChip's boot ROM (confirmed).** Their USB download tool `bootx`, published as source in Rokid's
  YodaOS (`framework/libs/ota/bootx/usb_slave.hpp`, Apache-2.0), defines `LEO_VID 0xa700`, `LEO_PID 0x0001` for
  GX8008/GX8010/GX8012. The udev rule in `help.txt` uses the same IDs. `0xA700` is not in the public `usb.ids`.
- So the die is very likely NationalChip, and the loader is very likely in mask ROM, not in the boot stage. PID `0x0002` and
  "X-Loader" are found nowhere public: probably a newer ROM generation (hypothesis).
- The `0x0001` protocol is summarised in [hardware.md](hardware.md#jp1-behaviour-confirmed-2026-11-13). Key point:
  the ROM can report info and status and can load and run a 32 KiB RAM image (CRC-32 trailer). It **cannot read flash
  by itself**; NationalChip's dump command runs in a closed stage-2 blob.
- Not effectively searched: CSDN, 51CTO and gitee (the search engines blocked automated queries).

## 2026-11-13 (cont.) – first query to the loader: no answer

- New tool `tools/xloader-probe.py` (usbfs, standard library; later replaced by `tools/xloader-dump.py`). It could send only the `bootx` query opcodes
  `0xE1` GET_STATUS and `0xE0` GET_INFO, in the 31-byte `USBC` wrapper with the fixed tag and an IN data stage. Access comes from
  the udev rule `tools/udev/70-ctrl87-xloader.rules` (`TAG+="uaccess"`). On Bazzite, `/etc/udev/rules.d` is writable as root.
- Approved by the user. In loader mode (`a700:0002`, freshly reset each time):
  - 18:13:46: GET_STATUS. The 31-byte frame was accepted on bulk OUT `0x07`, but bulk IN `0x81` returned nothing
    within 2 s (`ETIMEDOUT`).
  - 18:14:40, after a new reset into the loader: GET_INFO. Same result: frame accepted, no answer.
  - The loader did not reset or disconnect. Releasing `BOOT` and tapping `RST` returned to firmware 1.13 (18:15:18).
- **Conclusion: the `a700:0002` loader does not answer `bootx`'s `USBC` query frames.** Either the framing or the
  opcodes differ in this ROM generation, or it waits for something else first (e.g. a control request on EP0, or a data
  upload). No further transfers until there is a better protocol hypothesis.

## 2026-11-13 (cont.) – app calls into the boot stage

- New Ghidra script `C87FlowsInto.java` lists call/jump targets in an address range. Run over `0x0`–`0x10002000`
  (`work/out/flows-low.txt`), it finds:
  - **One real jump into the boot stage:** `FUN_300451a2` clears `mstatus.MIE` (`FUN_30011158`), calls a stub
    that returns `-1`, and then jumps to the fixed address **`0x10000180`**. Its only caller is
    `FUN_300449b4`, a three-pool memory allocator, which calls it with `0xf2f2f2f2` when allocation fails. So `0x10000180` is a
    boot-stage entry point (probably its reset path) that the app uses as a fatal-error restart. It is not a jump into the loader.
  - Six calls to `0x00004AC0` come only from the `0x13xxxxxx` read-only-data alias, i.e. data disassembled as code.
    They are not real ROM calls.
- No call from the app into a mask-ROM address was found. The app gives no hint of the loader's protocol, which is
  only in the boot stage or the ROM, and neither is in any file.

## 2026-11-13 (cont.) – chip family Sagitta; NationalChip's bootx targets `a700:0002`

- A second web search (research agent) found NationalChip's **Sagitta (GX831X) keyboard/mouse SDK docs**.
  - They describe our `ABIN` header field by field.
  - They describe our flash layout: a 4 KiB bootloader, 4 KiB `bootenv`, and A/B app banks from `0x2000`.
  - They describe our OTA frames (`FF 64/68/70`).
  - Sagitta USB is HS-capable OTG.

  So `RDM8312B4` is very likely a Sagitta part (strong hypothesis; no Sagitta datasheet is public).
- NationalChip's public share (`yun.nationalchip.com`) has **`bootx` v1.13.9** (Windows x64, with symbols). Static analysis with `objdump`:
  - `is_interesting()` matches `a700:0002`.
  - `GetStatus` sends exactly our 31-byte frame, then waits for the answer with no timeout.
  - `Boot::SendBoot` (USB path): it uploads 32 KiB with `WRITE10` (CRC-32 at `+0x7FF8`), checks `GetStatus == 1`, then runs. So the ROM probably stays silent
    to queries before an upload. That fits our timeouts.
  - The embedded `sagitta_boot` (73,168 bytes) is the RAM flash tool. It has a NOR part table and supports `dump`.
  - Details are in [hardware.md](hardware.md#jp1-behaviour-confirmed-2026-11-13).
- **Consequence:** the vendor's own tool can most likely dump the whole flash, including the boot stage, from RAM through the `JP1` loader.
  Paths: run `bootx.exe -m auto -t u -c "dump 0 <size> flash.bin"` on Windows (WinUSB driver for `a700:0002`), or
  reimplement the USB sequence on Linux from the static analysis. Both send code to the chip and need explicit approval.
- Open: whether `dump` writes anything (the changelog mentions clearing a `boot_mode` flag after programming), and the
  flash size.

## 2026-11-13 (cont.) – the Sagitta ROM protocol, reconstructed from bootx

- Imported `bootx.exe` v1.13.9 into Ghidra (`work/ghidra-bootx`). It has COFF symbols and DWARF.
- `Boot::SendBoot` (the CBW path) handles only LEO/Grus boot files (chip IDs `0x8008`/`0x8010`/`0x8002`). The Sagitta goes through
  `bootcommand_nt` and `dev_process_*`. That protocol is unframed ASCII over the raw bulk endpoints (`HELLO`/`HI`/`GO`, `INFO`, `ID`,
  `START`/`HEAD`/`BODY`, `BOOT`, `SPL`, `GET_VERSION`, `SPL_CONFIG`, `DOWNLOAD_STAGE2`/`GOON`, `SUCC`/`FAIL`). So our `USBC` frames
  were never valid for this ROM. Full description: [xloader-protocol.md](xloader-protocol.md).
- `sagitta_boot` is a `toob` container: stage 1 (`0x2800` bytes at `0x20000000`, zlib CRC-32) and stage 2 (`0xF5B0` bytes at
  `0x20002800`, byte sum). Both checksums verified against the header. Name in bootx's chip table: `Sagitta`.
- Stage 2 (Ghidra, base `0x10002800` with an SRAM alias at `0x20002800`):
  - The `dump` handler `0x1000AC96` only probes and reads.
  - The unlock/erase/program calls are only in the download handlers `0x1000A5C0`/`0x1000A77A`.
  - The flash probe sends `0x9F` and reads SR2 (`0x35`). The rest is not decoded because of XThead instructions.
- New tools:
  - `tools/fetch-sagitta-boot.py` downloads the zip, pins it by SHA-256, and extracts the loader by container search plus its SHA-256.
  - `tools/xloader-dump.py` has `probe` and `dump` modes. It passed a simulated-device test; it is not yet run on the keyboard.
  - `tools/xloader-probe.py` is removed (its LEO framing does not apply).
- **Probe on the keyboard (approved, 18:47:26): the protocol is confirmed.** Steps and results:
  - `HELLO` → `HI`, then `GO`.
  - `INFO` → `ACK`, `04`, `01 00 FF FF`, `SUCC`.
  - `ID` → `ACK`, `07`, **`Sagitta`**, `SUCC`.

  Nothing was uploaded. The RDM8312B4 is a NationalChip **Sagitta** (confirmed by its own boot ROM).

## 2026-11-13 (cont.) – first full flash dump

- Approved by the user: `tools/xloader-dump.py dump 0 0x100000` at 18:48:56. Repeated at 18:50:14 after a new reset into the ROM.
  - The full upload sequence ran as described in [xloader-protocol.md](xloader-protocol.md). Stage 1 reported version `02 00 00 00`.
  - 1 MiB read in about 0.36 s; the device confirmed the CRC-32 (`SUCC`).
  - **Both dumps are identical**: SHA-256 `a569e3d76299732ab596aa2806f75627b0f2f226431dc750a504be640a4f9969`, CRC-32 `0x5CF38C65`.
  - Stored in `work/xloader/flash-1.bin` and `flash-2.bin` (git-ignored; vendor code).
- Released `BOOT` and tapped `RST`. The keyboard came back as `36b0:2009`, firmware 1.13 (18:50:44). The user confirmed
  that keys and settings work as before.
- **Content (confirmed from the dump):**
  - `0x00000`: bootloader, magic `BINH` (4 KiB). Boot-stage SHA-256 over `0x0`–`0x1000`:
    `c42b59d6c098068369aa9cf657ffc0f58014b27f12328d08ba8b6b9ff6408948`.
  - `0x01000`: `bootenv`, magic `BENV`, version 1, bank A `0x2000`, bank B `0x78000`.
  - `0x02000`: **bank A**, `ABIN`. It holds the factory firmware: build time 2026-06-16, payload `0x4FD90` bytes, valid
    payload CRC, `bin_boot_ver` 0.
  - `0x78000`: **bank B**, `ABIN`. It holds firmware 1.13: payload byte-identical to the vendor file, `bin_boot_ver` 1.
    The OTA rewrote `bin_boot_ver` (the file has `0x0A9925C3`) and the header CRC.
  - Erased (`0xFF`) areas: `0x51DD0`–`0x78000`, `0xC99A4`–`0xEE000`, `0xF9180`–`0xFB000`, `0xFD180`–`0x100000`.
  - Config/KV regions as already known from `0xEE000`.
- Consequences:
  - The earlier "8 KiB boot stage" is really a 4 KiB bootloader plus 4 KiB `bootenv`.
  - The OTA writes the inactive bank, as the Sagitta SDK describes. The factory firmware is still present in bank A.

## Open questions

Highest priority first:

1. **Restore path:** the full flash is dumped and verified. Writing it back uses the same ROM and loader (stage-2 `download`).
   That path is implemented in bootx but not yet by us, and it is untested. Next: reconstruct `dev_process_stage2_cmd_download`, and decide
   how to test a write safely (e.g. rewrite an erased sector only, with approval).
2. **Bootloader analysis:** dumped (2026-11-13). Analyse `BINH` at `0x0` for the bank selection and the exact `ABIN` checks
   (CRC only? chip ID?).
3. **Flash:** total size and the exact low-level NOR erase/program register sequence (the
   primitives call into code we mapped at image offset `0x3B98`/`0x39F6`; trace their register use).
4. **USB:** DWC2 base address, PHY, FIFO configuration. (The app runs at high speed, confirmed 2026-11-13.)
5. **Key matrix:** GPIO block, and which pins are rows and columns.
6. **Peripherals:** GPIO, pinmux, clocks/reset, timers, UART console, SPI/I2C for the display and LEDs, tilt-motor driver.
7. **Chip identity:** the exact NationalChip part. Read the package marking.
8. **Ghidra:** add a SLEIGH language for the T-Head XThead custom-0 instructions (now `custom0*`).
9. **Wishlist-driven hardware questions** (see [wishlist.md](wishlist.md)):
   - Charger IC (is `U5` `LP5314` the charger?). Can the SoC enable or disable charging, and read a charge-status pin?
   - Battery voltage sensing: which ADC channel, and the divider ratio. Is the NTC (`N` pin) wired to the SoC or only to the charger?
   - CC pull-down resistors on the USB-C port.
   - Tilt mechanism: end-stop switches, a position sensor, or motor current sensing?
   - The display driver and bus, the per-key LED type, and how the Esc LED is driven.
   - Radio: can BLE and 2.4 GHz be driven without the vendor's proprietary stacks?
