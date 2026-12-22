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

## 2026-11-13 (cont.) – write path and bootloader, offline

- Backup: `flash-1.bin` copied to `~/Documents/ctrl87-backup/` (SHA-256 checked).
- New tool `tools/rv-disasm.sh`: GNU binutils 2.47 for RISC-V in a podman container, with `-march` including the XThead
  extensions. It decodes the `th.*` instructions where Ghidra stops at `custom0`. The flatpak LLVM has no RISC-V target.
- **Stage-2 command table** at `0x1000FA70` (28-byte entries): `download` → `0x1000B262` → `0x1000AF2C(flash 0)`, `dump` →
  `0x1000AF1E` → `0x1000AC96(flash 0)`. The table's short help texts for the two are swapped. The earlier candidates
  `0x1000A5C0`/`0x1000A77A` are the `serialdown` paths (they frame with `~sta~`/`~fin~`).
- **`download` (`0x1000AF2C`)**, confirmed by disassembly:
  1. Probe the flash, unlock write protection (`ops+72`), and check the size (`ops+56`, type 3).
  2. Erase the whole range (`0x1000953C`: start rounded down, end up to 4 KiB; `D8` for aligned 64 KiB, else `20`).
  3. Send `READY`. Then per 8 KiB block: `START`, receive, program, `FINSH`. On a program error, send `ERROR`.
  4. Compare the host's CRC-32 with the CRC of the received data. On success, write 0 to `0xB0700008`.

  bootx's host side (`dev_process_stage2_cmd_download`) matches. The shell loop (`0x1000AB3C`) answers every command with
  `SUCC`, or `FAIL` + length + reason, and then waits for the next one.
- The write-protect unlock (`0x100068F4`) is a read-modify-write of SR1/SR2 with per-vendor masks. It is non-volatile, and
  it keeps QE.
- **Bootloader `BINH`** (dump `0x0`–`0x1000`, disassembled at `0x10000000`):
  - `BINH` has a 24-byte header and a CRC-32 over `0x18`–`0xFFB` at `0xFFC`. `BENV` has a CRC-32 over `0x000`–`0xFFB` at `0xFFC`.
    Both were confirmed by computation.
  - At boot it sets the flash QE bit if clear, and configures quad XIP (`EB`).
  - It checks `BENV` and both banks. A bank needs `ABIN` magic, header CRC and payload CRC; there is no chip-ID or signature check.
  - It boots the valid bank with the higher `bin_boot_ver` (`0x24`); a tie goes to A. It copies `hdr[0x1C]` bytes from the bank
    start to `0x10002000`, stores the bank offset at `0x10002038`, and jumps to `hdr[0x14]`.
  - With a bad `BENV` or no valid bank, it hangs. There is no recovery mode.

  Details: [flash-map.md](flash-map.md#boot-flow-bootloader-binh-confirmed-by-disassembly-2026-11-13).
- **Correction:** the copied block starts with the `ABIN` header, so the app runs with its header at `0x10002000` and its
  payload at `0x10002040`.
  - Disassembling bank B that way shows `hdr[0x14]` = `0x10002180` is the real reset handler.
  - That handler sets `gp = 0x2000E1E0`, `sp = 0x20027F00`, `mtvt = 0x10002040`.
  - The Ghidra project `work/ghidra` (payload at `0x10002000`) is therefore `0x40` low for all code addresses. Earlier notes
    are left as they are; [hardware.md](hardware.md#memory-map) explains the conversion.
- **Tool:** `tools/xloader-dump.py` renamed to `tools/xloader.py`. It has new `write` and `restore` modes:
  - Only 4 KiB-aligned ranges are accepted, and `0x0`–`0x2000` is refused without `--allow-boot-area`.
  - Both modes read back and compare.
  - `restore` rewrites only differing sectors.

  `tools/test_xloader.py` tests them against a simulated stage 2 that has sector-erase and NOR AND-programming semantics.

## 2026-11-13 (cont.) – first writes: sector write and restore through the ROM loader

All steps were approved by the user. The USB cable was secured, and the keyboard was in the ROM loader (`a700:0002`).

- **H3, 19:43:25:** `tools/xloader.py write 0xD0000 work/xloader/test-4k.bin --yes`.
  - The device erased and programmed the 4 KiB test pattern in 44 ms and accepted the CRC-32 `0x93836BFA` (`SUCC`).
  - A `dump` in the same session matched byte for byte. This confirms that the stage-2 shell runs several commands per session.
  - After `BOOT` was released and `RST` tapped, the keyboard enumerated as `36b0:2009`, fw 1.13 (19:44:16).
- **H4, 19:45:15:** `tools/xloader.py restore work/xloader/flash-1.bin --range 0xD0000:0xD1000 --yes`.
  - It read the sector, found it different from the backup, rewrote it (`SUCC`) and verified it.
- **Full dump, 19:46:04:** `work/xloader/flash-3-after-h4.bin`, SHA-256 `6cff51c0…d06735`. It equals the backup except for 60 bytes
  at `0xF0040`–`0xF007F`, which were all `0xFF` in the backup. That is one new 64-byte record in the settings append-log
  (`0xF0000`), written by the app between the backup (18:50) and now. Our writes touched only `0xD0000`.
- **Consequences:**
  - The `download` protocol as reconstructed works on the hardware.
  - The way back is verified for sector-sized writes; a whole-bank rewrite uses the same path but has not been exercised.
  - [safety.md](safety.md) updated.

## 2026-11-13 (cont.) – new Ghidra layout, bank remap traced, first test image built

- **Bank remap traced** (objdump of 1.13 with its header at `0x10002000`):
  - Early init (`0x3000269A` → `0x3000275C`) calls the getter `0x300096D0`, which returns `0x10002000`.
  - It reads word `0x38` there (the bank offset that the bootloader stored), divides it by `0x76000`, and calls `0x300027E4`.
  - `0x300027E4` takes a free entry (of 8) in the remap unit at `0xF0200000`. It writes virtual `0x13002000`, physical
    `0x13002000` + index × `0x76000`, and size `0x76000`, then sets the entry's enable bit.
- **Where the code runs:**
  - The two banks differ from offset `0x4C`, and this code runs before the remap. So `0x3000xxxx` cannot be raw flash.
    It is where the SRAM copy executes.
  - `auipc` calls from it land in `0x1300xxxx` (flash code).
  - The old "fourth window" `0x4D00xxxx` and the `0x2D`/`0xF3` targets were all artefacts of assuming the wrong PC.
  - Memory map rewritten in [hardware.md](hardware.md#memory-map), including how to convert old addresses.
- **Ghidra re-imported:**
  - `tools/run-ghidra.sh --import` now loads the whole update file at `0x13002000`.
  - `C87Setup.java` maps the SRAM copy at `0x30002000` (code) and at `0x10002000`/`0x20002000` (not executable), and also
    marks the first `0xC1E0` bytes of the flash view as not executable. Without that, auto-analysis disassembles the same
    bytes at addresses where their PC-relative targets are wrong. It also derives `gp` from the reset code and creates
    functions for all 80 vector entries.
  - Result: 1455 functions. The only flow targets outside mapped memory are mask-ROM routines (`0x4000` page) and one in the
    bootloader area.
  - The old project is kept as `work/ghidra-v1-payload`. `C87RodataOffset.java` is removed (its question is answered).
    `C87StringRefs.java` now also scans `lui`/`addi` pairs, because Ghidra creates no references for them.
- **Coverage limit:** Ghidra stops flow at XThead instructions (e.g. `th.lrbu` at `0x1302D16A`). The rest of such functions
  stays undisassembled; for example the code that logs `"ota is running"` at `0x1302D198`. A SLEIGH extension would fix it.
- **USB descriptors:**
  - The string table sits at image offset `0xB420` (in the SRAM copy): "Language", `RDMCTMZT`, `Ctrl 87`, `199712170414`, …
  - The device descriptor is just before it, at `0xB40C`: `36B0:2009`, `bcdDevice 0x0113`.
  - iProduct `"Ctrl 87"` is at flash image offset `0x4FA44`.
- **New tool `tools/abin.py`** (with `tools/test_abin.py`): header info, the bootloader's checks, `build` (whole-string
  replacement, `bin_boot_ver`, CRC recomputation, padding), and `select` (the bootloader's bank choice for a flash image).
  - On `flash-1.bin` it predicts bank B, as observed.
  - Built `work/xloader/c87-0113-dev-bankA.bin`: 1.13 with iProduct `C87-dev`, `bin_boot_ver` 2, padded to `0x52000` bytes.
    Only the two CRCs, `bin_boot_ver` and those 7 bytes differ from the vendor file.
  - `select --bank-a` predicts that bank A boots with it.

## 2026-11-13 (cont.) – first own image boots from bank A

Approved by the user. The USB cable was secured, and the keyboard was in the ROM loader.

- 20:01:26: `tools/xloader.py write 0x2000 work/xloader/c87-0113-dev-bankA.bin --yes`.
  - Erase and program of `0x2000`–`0x54000` (`0x52000` bytes, through 64 KiB blocks and 4 KiB sectors) took 2.5 s. `SUCC`.
  - The read-back matched (SHA-256 `a527ab71…17e176` = the file).
- `BOOT` released and `RST` tapped. At 20:02:02 the kernel log shows `36b0:2009 Product: C87-dev`, `Manufacturer: RDMCTMZT`,
  and all HID interfaces (keyboard, mouse, system and consumer control). The user confirmed the keyboard works.
- **Confirmed by this:**
  - A whole-bank write through the ROM loader works.
  - An image we built (patched string, recomputed CRCs) passes the bootloader.
  - The bootloader picks the bank with the higher `bin_boot_ver` (A: 2 over B: 1).
  - The app's remap works for bank A: the patched string lies in the flash part, at image offset `0x4FA44`.
  - The `0x34` field, unchanged here, is not needed for the bank choice.
- **Way back, 20:03:31 (approved):** `tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes`.
  - It found exactly `0x2000`–`0x54000` different, so the app wrote nothing into bank A while it ran from there.
  - It rewrote that range in 2.5 s and verified all of bank A. The SHA-256 `75602b08…392d79` equals the backup's bank A.
  - After the reset (20:04:10) the keyboard enumerated as `Ctrl 87`, `bcdDevice 1.13`, booted from bank B again.
- The restore path is now verified on the keyboard for a single sector and for a whole bank, in both directions.

## 2026-11-13 (cont.) – Ghidra language for T-Head, key matrix, USB base

- **Survey (objdump):** the app uses about 2700 XThead instructions of 33 kinds, led by `th.extu` (757), `th.lrw` (469),
  `th.lrbu` (226) and `th.mula` (178).
  - Ghidra's stock language decodes them as `custom0*` placeholders without data flow. For example, `th.extu` became
    `custom0.rs1`, which never writes `rd`.
  - The 29 real disassembly stops were almost all opcode `0x77`: the RISC-V P extension, draft 0.9.x. Ghidra's
    `riscv.rv32p.sinc` uses major opcode `0x3F` and reads one-operand sub-opcodes from bits 19:15 instead of 24:20.
    Most of its instructions are `unimpl`.
- **P instructions identified** from funct7/funct3 (same values as Ghidra's table) and their use in the firmware:
  - `add64`/`sub64` on register pairs, for example `mtimecmp` += delta at `0x1300252C`;
  - `mulr64` before calls to `__udivdi3`-like helpers;
  - `umar64`;
  - `minw` (with `0x7FFFFFFF`);
  - `wexti` after `li aN+1,0`;
  - `insb a3,a5,0`: the CLIC `cliccfg` = `(CLICINFO >> 20) & 0x1E`;
  - `swap8` on a big-endian halfword;
  - `clz32` in a `31 - clz(x & -x)` pattern;
  - `pkbb16`.
- **New language `RISCV:LE:32:thead`** ([tools/ghidra-thead](../tools/ghidra-thead/README.md)):
  - It adds SLEIGH semantics for XThead (encodings taken from GNU as 2.47) and for the P subset.
  - It installs next to Ghidra's own files and compiles without conflicts.
  - `test_lang.py` checks 232 cases: disassembly text and emulated results against Python reference models. All pass.
    Three deliberately wrong expectations (a value, memory, a disassembly text) are caught.
- **Re-import with the new language:**
  - Bad instructions went from 29 to 2; both are overlap conflicts, not unknown encodings.
  - The early init now decompiles cleanly, including the `insb` and the bank remap call.
  - `C87PostAnalysis.java` adds 91 functions (1562 in total). These are tail-jump targets, such as `main` at `0x1302C642`
    ("Keybaord Demo App: %s", entered by `j` from `0x1302F20A`), and pointer-table entries with a stack prologue.
    The `"ota is running"` code is now in function `0x1302C7AE`.
- **Address conversion confirmed:** the old DWC2 functions `0x3000660C` and `0x3000E28C` convert to `0x3000664C` and
  `0x1300E2CC`, which are exactly the functions that the new project finds comparing GSNPSID.
- **Key matrix** (confirmed by static analysis of 1.13; [hardware.md](hardware.md#key-matrix-from-the-apps-kscan-configuration-fw-113)):
  - Hardware key-scan block `kscan` at `0xB0800000`, interrupt 45. Init function `0x13032176`; its 20-byte configuration is at
    `0x130490D0`.
  - Mode 0 (rows × columns), **7 rows** on pins 38, 37, 34, 32, 31, 30, 29, and **16 columns** on pins 16, 11, 10, 14, 15, 26,
    27, 28, 18, 19, 20, 21, 13, 12, 1, 0.
  - The interrupt handler `0x13032020` reports scan code = row × 16 + column to the callback `0x30007C6A`.
- **Pinmux:** `0xB0910000` + 4·pin (function in bits 2:0; 4 = extended) and `0xB0900000` + 4·pin (extended function).
  There are 45 pins. Pad configuration is at `0xB0730100` + 4·pin.
- **USB:** the DWC2 register base is **`0xB2000000`**; both USB start-up paths pass it in their configuration structure.
  `0xB2100000` is a USB-related control block (`+4` = `0x102`/`0x103` around suspend and resume).

## 2026-11-13 (cont.) – keymap, GPIO, board pins, USB init, clocks; firmware plan

All offline (static analysis of 1.13). Nothing was sent to the keyboard.

- **Scan code → key index** ([layout.md](layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13)):
  - The `kscan` callback `0x30007C6A` maps scan codes through a 128-byte table at `0x2000C204`. The table only swaps columns
    8–15 (8→15, 9→14, 10→13, 11→12, 12→8, 13→9, 14→10, 15→11), so the firmware's key index is again row × 16 + column.
  - The vendor's 6 × 21 `index` is not used for the keymap. The web driver's `row`/`col` match the firmware's key index for 66
    of the 84 keys.
  - Debounce `0x130223BA` (eager press, delayed release) and the key handler `0x3000800A`: 4 layers of 128 × 3-byte entries,
    pointer table `0x130452FC`; entry types `0x10` keyboard, `0x30` consumer, `0x50` vendor function.
  - Default layers at `0x2000A2DC`; the live layers in flash `0xF1000`–`0xF4000` equal them in the backup. All 84 keys appear
    once in layer 0. Row 6 is empty. Fn+Esc is vendor function `0x33`, which logs `KYE_RESET`.
  - New tool [`tools/c87-keymap.py`](../tools/c87-keymap.py) prints the matrix and the layers from the vendor file and a dump.
- **Settings records** ([flash-map.md](flash-map.md#settings-records-0xf00000xfd000-fw-113-confirmed-2026-11-13)): loader
  `0x13024AD6`, one 4 KiB sector per record type from `0xF0000` to `0xFC000`, with a per-type end-offset counter.
- **GPIO** ([hardware.md](hardware.md#gpio-and-board-pins-fw-113-2026-11-13)): ports at `0xB0200000`/`0xB0201000`, registers for
  direction, set/clear output, input level and interrupts; GPIO = pinmux function 3; interrupt 23; clock ID `0x0D`.
- **Board pins:** LED data on pin 3 through an IODMA block (`0xB0D00000`), LED power on 4 and 17 (hypothesis), tilt motor
  PWM on 36/41 with enables on 40/43 (vendor functions `0x50`/`0x4F` at key index (3,14)/(3,15), probably the tilt
  buttons), USB D+/D− probably on 22/23, an input with wake-up on 2. PWM channels at `0xB0101000`–`0xB0108000`.
- **USB init** ([hardware.md](hardware.md#usb-controller-synopsys-dwc2-confirmed)): `0x1301040E` follows ST's DWC2 HAL;
  internal high-speed UTMI+ PHY (type 3), DMA on, no VBUS sensing, RX FIFO `0x200` words, 7 TX FIFOs of 256 words,
  interrupt 22, handler `0x3000664C`. `0x13010E90` (clock ID `0x10`, pins 22/23, `0xB220000C`) runs before every start.
- **Clocks** ([hardware.md](hardware.md#clock-controller-fw-113-2026-11-13)): controller at `0xB0600000`; API for source,
  divider, gate and frequency with a 37-entry ID table; IDs mapped for GPIO, USB, IODMA, `kscan`, PWM and others.
  Interrupt numbers of all registered handlers listed. `0xB0720000` is a sleep timer (interrupt 63), not a watchdog; the
  bootloader enables no watchdog.
- **Toolchain check:** the GNOME SDK's clang has no RISC-V backend; its `rustc` knows `riscv32imafc-unknown-none-elf` but has
  no prebuilt `core`. The vendor code uses the A and F extensions.
- **New Ghidra scripts:** `C87PeriphRefs.java` (peripheral addresses per function) and `C87CallArgs.java` (call sites with the
  instructions before them).
- **Plan** for a first own firmware: [firmware-plan.md](firmware-plan.md).

## 2026-11-13 (cont.) – clock frequencies, PMU, eFuse; toolchain and M1 firmware (offline)

Nothing was sent to the keyboard.

- **Clocks** ([hardware.md](hardware.md#clock-frequencies-and-the-start-up-sequence-fw-113-2026-11-13-late)):
  - PLL at `0xB0600014`: f = 24 MHz × N / M / (P1·P2). The frequency switch `0x300024C2` supports 24–240 MHz from a table.
  - The vendor starts at 24 MHz and switches to **160 MHz** (N 20, M 1, P 3) at the end of its early init. `mtime` counts at
    the system clock (1 kHz OS tick = `sysclk / 1000`).
  - Above 96 MHz the vendor checks a chip ID from eFuse first (`0x831x`).
- **PMU** at `0xB0700000`/`0xB0710000`: core voltage levels 6 (24 MHz), 8 (32–160 MHz) and 11 (220/240 MHz), with eFuse trims;
  a regulator mode change through `0xB07100B8` completes during a `wfi`. Raised before the clock, lowered after it.
- **eFuse/OTP** reader at `0xB0C00000` (clock ID `0x0C`): chip ID in word 0, PMU trims at bytes 15–24.
- **Toolchain:** `tools/rust-env.sh` (podman, Rust 1.100, `riscv32imafc-unknown-none-elf`), `tools/build-firmware.sh`.
- **`tools/abin.py wrap`** (with tests): ABIN header for a raw binary that runs entirely from SRAM.
- **Firmware M1** ([firmware/](../firmware/README.md)): Rust, `embassy-usb` with `embassy-usb-synopsys-otg` behind a small
  wrapper that does the Sagitta USB prelude, core reset and PHY set-up. 24 MHz, no interrupts (busy polling), full speed on the
  internal HS PHY, pins 4/17/40/43 driven low. 16 KiB image, reproducible build.
- **Emulator smoke test** `tools/emu-firmware.py` (Unicorn): the image starts, writes the expected register sequence and settles
  in its USB polling loop. Not a test of USB itself.

## 2026-11-13 (cont.) – M1: our own firmware enumerates over USB

Approved by the user. USB cable secured, keyboard in the ROM loader.

- 21:13:23: `tools/xloader.py write 0x2000 work/fwbuild/ctrl87-fw-abin.bin --yes` (SHA-256 `23c8a486…2fa608`, commit
  `78442dd` + the HID protocol handler). Erase and program in 0.17 s; read-back verified.
- After `RST` (21:13:47): `new full-speed USB device`, `1209:0001`, `Product: CTRL87 M1 (test)`, `Manufacturer: ctrl87 open
  firmware`, and `hid-generic … USB HID v1.10 Keyboard`. The descriptors (`lsusb -v`) are as built: boot keyboard, EP 1 IN,
  8 bytes, 1 ms. No disconnects or resets during about a minute.
- **Confirmed by this:**
  - An image linked with our own layout boots: entry through the `0x1000` view, code at `0x3000`, data at `0x2000` (all SRAM
    views of the same memory), `.bss` and stack at `0x2000xxxx` up to `0x20027F00`.
  - The USB prelude (clock ID `0x10`, pins 22/23 function 1, `0xB220000C`, PHY bits, `0xB2100004`) plus a generic DWC2 driver
    (`embassy-usb-synopsys-otg`, slave mode, no DMA) works on this core with the internal PHY in full-speed mode at a 24 MHz
    system clock.
  - `mcycle` counts (the start-up delay ends). Nothing (watchdog or otherwise) reset the chip within a minute.
- **Way back, 21:15:03:** `tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes` rewrote the 4
  differing sectors; bank A verified equal to the backup (SHA-256 `75602b08…392d79`). At 21:15:26 the keyboard enumerated as
  `Ctrl 87`, `bcdDevice 1.13`, high speed, from bank B.

## 2026-11-13 (cont., night) – reset and boot mode, the 160 MHz sequence, M2 diag firmware (offline)

Nothing was sent to the keyboard.

- **Soft reset found** ([hardware.md](hardware.md#reset-and-boot-mode-fw-113-2026-11-13-night)):
  - The vendor HID OTA handler `0x1302739A` (EP 8 OUT, interface 1) treats a report starting with `0xF0` as "reboot". It writes
    3 to `0xB0700008` and sets bits 1:0 of the T-Head CSR `0x7E1` to `10`. The decompiler dropped the store; the disassembly at
    `0x13027420` shows it.
  - A second reset path (`0x1301AC4C`, RF test) writes 2 to `0xB0710000`.
- **`0xB0700008` survives the reset:**
  - The app reads bits 31:8 for its RF test flag (`0x1234`).
  - NationalChip's stage 2 writes 0 there after programming.
  - The `bootx` changelog, decoded from UTF-8 in `bootx.exe`, says "Sagitta: clear the boot_mode flag after programming"
    (v1.12.10) and "fix the reset button not working after programming" (v1.12.11).
  - Hypothesis: boot mode 3 makes the mask ROM start the USB loader without `BOOT`. If true, the flash loop needs no clip.
- **The 160 MHz sequence decoded in full** ([hardware.md](hardware.md#the-switch-to-160-mhz-in-detail-fw-113-2026-11-13-night)):
  - clock-ID descriptors and flags;
  - glitch-free source switching with gate bits 28/29;
  - the divider strobes and the PLL programming;
  - the PMU voltage functions with their eFuse trims;
  - the regulator change in `wfi` with only interrupt 11 enabled, running from the `0x1000` view;
  - the CLIC enable bytes;
  - the eFuse read sequence.
- **Pads:** the pad set-up clears bit 3 on every pad and gates clock ID `0x12` on; GPIO input modes 3/4 write pull bits `11`/`01`.
- **M2 diag firmware** ([firmware/README.md](../firmware/README.md)), built and passing the emulator smoke test (40 KiB):
  - GPIO matrix scan in both directions with pull calibration, layer-0 HID reports and a CDC-ACM console;
  - console commands: register dumps, eFuse, mask-ROM read with fault recovery, `hs` (M1b at run time), `reboot`, `loader`;
  - host tool `tools/c87-console.py`.

## 2026-11-13 (cont., 21:57–22:20) – M2 diag on the keyboard: matrix, high speed, soft reset, clip-free flashing

Approved by the user (all steps of the handover plan); cable secured.

- **21:57, M2 diag 0.2 into bank A** (`JP1` loader): it enumerated as `1209:0001` with a HID keyboard and `ttyACM0`, and the
  keys typed the right letters. The console sent its start-up line but never received anything.
- **Cause: one-way USB endpoints.** GHWCFG1 = `0x02AA9554`: endpoints 1–6 are IN only, 7–12 OUT only. `embassy-usb` had put the
  CDC OUT endpoint on EP 1. The vendor (OUT 7–9) and the ROM (OUT `0x07`) avoid this. Our USB wrapper now picks endpoint numbers
  from GHWCFG1 (CDC OUT is EP 7). It also re-arms OUT endpoints with EPENA after each packet, which `embassy-usb-synopsys-otg`
  0.4.0 omits (fixed upstream later). Two more `JP1` writes (0.3 at 22:06 and 22:12) got the console working.
- **Read-only results:**
  - eFuse chip ID `0xD2138312`;
  - `mtime` = system clock (24.0008 MHz);
  - DWC2 core 4.30a, FIFO `0x9C8` words;
  - the PLL is already on at start (`0xD0411055`);
  - mask ROM dump `0x0`–`0x10000` → `work/rom/` (code up to `0xC000`; SHA-256 `c2b759bb…`).
- **M2:**
  - pull mode 3 is a pull-up;
  - all 29 test presses were seen only when the columns drive (diode direction: drive columns, read rows);
  - key indices match the layout.

  F7 and comma read as held, probably pressed by the table while the keyboard lay upside down with the clip on; both
  released at times during the test.
- **ROM boot decision** (`0x4B70`): `0xB0700008 & 15`:
  - 0 = `BOOT` pin / flash;
  - 1 = flash with retry;
  - 2 = UART loader;
  - 3 = USB loader;
  - 10 = both loaders.
- **22:16:50 `reboot`:** CSR `0x7E1` = `…10` resets the whole chip; re-enumeration after ~1 s.
- **22:17:01 `loader`:** `a700:0002` appeared without `BOOT`. The 0.3 image with the M1b fix (PLL off first) was written from
  there. After `RST`, `0xB0700008` read 0, cleared by the `download`.
- **22:18:34 `hs` (M1b):**
  - Linux logged `new high-speed USB device`;
  - `sysclk` 160 MHz and `mtime` 160.0008 MHz;
  - `0xB07100B8` = `0x3043`; both regulator changes finished inside the `wfi`.
- **Console echo:** right after the port opens, the host tty echoes the firmware's output back until raw mode is set (about 100
  one-byte packets). The firmware (0.4) now holds output until DTR has been up for 100 ms; the tool no longer clears HUPCL.
- **22:19:53, first flash cycle without `JP1`:** `loader`, then `xloader.py write … --yes --reboot` (new: stage 2's `reboot`).
- **22:20:31, way back without `JP1`:** `loader`, then `restore --range 0x2000:0x78000 --yes --reboot`. 11 sectors rewritten;
  bank A verified equal to the backup (SHA-256 `75602b08…`). Vendor 1.13 boots (`Ctrl 87`, `bcdDevice 1.13`, high speed).

## 2026-11-13 (cont., 22:35–) – M3 firmware (offline) and the vendor debounce

Nothing was sent to the keyboard.

- **Vendor debounce, from the disassembly** ([layout.md](layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13)):
  - `0x130223BA` reports a press at once.
  - On the first closed scan it sets the release countdown from the setting `0x2000C1EE` (`0x28`/`0x30`/`0x38`/`0x40`; the
    backup has 1 = `0x30`). On every later closed scan it reloads `0x38`, so the setting only matters for one-tick presses.
  - The main loop `0x1302C7AE` runs it when its time function `0x30006EF4` has advanced by more than `0x7C`. Hypothesis: the
    unit is microseconds, so the tick is 125 µs and the release delay 7 ms.
- **Default Fn layer transcribed** ([layout.md](layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13)): consumer usages on
  F1–F12, PrtSc/ScrLk/Pause on `, . /`, and 34 vendor-function entries (not decoded).
- **M3 firmware** ([firmware/README.md](../firmware/README.md#behaviour-of-m3)), built (48 KiB) and passing the emulator smoke
  test. The emulator has no eFuse, so it only covers the full-speed fallback.
  - Scan: columns drive, rows read; press at once, release after 7 ms.
  - Keymap: layers 0 and 1, with the action chosen at press time.
  - USB: a boot keyboard (interface 0); NKRO bitmap and consumer control with report IDs (interface 1); the CDC console.
    NKRO is used unless the host selects the boot protocol or the console says `nkro off`.
  - Start-up: 160 MHz and high speed, with a full-speed fallback.
  - Remote wake-up offered.
  - Interrupt `bInterval` clamped to 1–16, valid at both speeds (the CDC notification endpoint asked for 255). HID polls every
    125 µs at high speed.
  - If the host enumerates at full speed although high speed was offered, the session is rebuilt with full-speed descriptors
    (found in review: the descriptors are built before the speed is known).
  - Console lines up to 512 bytes; the key event log is off by default; the `hs` command is gone.
- The layer and report logic was checked on the host with a throwaway harness: Fn layer, the layer kept per key, consumer
  fallback, 6-key rollover against NKRO. The report descriptor was checked with `hid-tools`: report 1 is 30 bytes, report 2
  is 3 bytes.

## 2026-11-13 (cont., 22:50–23:20) – M3 on the keyboard; vendor `0xF0` confirmed; column pads corrected

Approved by the user; cable secured. The keyboard was assembled; `JP1` was not used.

- **22:55, vendor `0xF0` from the host:** `sudo tools/vendor-loader.py` (new) sent the 64-byte report `F0 00 …` to interface 1
  of fw 1.13. `a700:0002` appeared within a second. So the vendor → loader step needs no clip either.
- **22:55:35, M3 0.1 into bank A** (`xloader.py write … --yes --reboot`, SHA-256 `9856c7f5…`):
  - Linux: `new high-speed USB device`, two HID keyboards (interfaces 0 and 1), `ttyACM0`, no descriptor warnings;
  - `lsusb -v`: EP 1 IN (8 bytes) and EP 2 IN (32 bytes) with bInterval 1, CDC EP 3 IN bInterval 16, bulk EP 7 OUT / EP 4 IN
    with 512 bytes, Remote Wakeup;
  - console: the 160 MHz switch at start-up worked; HID in report protocol with NKRO; rows idle `0x7f`; boot mode 0 after the
    `download`.
- **Wrong column pads for key-index columns 8–15:** the user's key test, with the key event log, showed I, O, P, [, ], \ as
  columns 15, 14, 13, 12, 8, 9 (likewise on every row), and Fn landed on Left. Key-index column *c* is the *c*-th pad of the
  vendor's `kscan` pin list (16, 11, 10, 14, 15, 26, 27, 28, **18, 19, 20, 21, 13, 12, 1, 0**). The column reordering table at
  `0x2000C204` must not be applied to the pads (hypothesis: it undoes the order in which the `kscan` block reports columns
  8–15). The M2 test had only covered columns 0–7. Fixed in the firmware, `tools/c87-keymap.py`,
  [layout.md](layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13) and [hardware.md](hardware.md).
- **23:13, M3 0.2 written without `JP1`:** `c87-console.py loader`, then `xloader.py write … --yes --reboot` (SHA-256
  `d8b8ea70…`). The whole cycle took about 3 s.
- **M3 0.2 key test (user, with a 5-minute key log):**
  - all keys tried typed correctly: 335 presses on 76 positions, none on an empty or vendor-function entry;
  - Fn+F10/F11/F12 (mute, volume) showed the GNOME OSD; Fn+, (PrtSc) opened the screenshot tool;
  - 8 keys held at once (`a s d f j k l ;`) all appeared, so NKRO works;
  - the user found it responsive, with no double or lost presses.

  Not covered yet: F5–F9 (no press in either log after the fix), the other Fn functions, the boot protocol (BIOS), remote
  wake-up, the full-speed fallback, and battery charging.
- **Remote wake-up, first attempt (about 23:20): inconclusive.** The PC did not wake on a key press, but the kernel log has no
  `PM: suspend entry` at all, so the system probably never suspended. The root hub `usb3` still had `power/wakeup` =
  `disabled` afterwards (the device `3-3` and the xHCI controller `0000:0b:00.0` are `enabled`). Repeat with the root hub
  enabled and a confirmed suspend.

## 2026-11-13 (cont., 23:25–23:55) – M3 checks; two DWC2 driver hangs after a resume, fixed in M3 0.4

Approved by the user, cable secured. Every flash went through the console's `loader` command; `JP1` was not used.

- **F5–F9 (M3 0.2, key log):** usages `0x3E`–`0x42`, correct. Every other key was tried again; all correct.
- **Fn+F1–F12 (key log):** consumer usages `0x070`, `0x06F`, `0x223`, `0x18A`, `0x192`, `0x183`, `0x0B6`, `0x0CD`, `0x0B5`,
  `0x0E2`, `0x0EA`, `0x0E9`, as in the vendor's layer 1. The user saw the browser and the calculator open, and found the rest
  as intended. Fn+`.` and Fn+`/` were not pressed.
- **Remote wake-up with M3 0.2 (23:33):** `usb3/power/wakeup` = `enabled`, `systemctl suspend` (S3, "deep"). A key on the
  CTRL87 woke the PC, but **the keyboard then sent no more key reports**. The kernel log shows `xHC error in resume, USBSTS
  0x401, Reinit` / `root hub lost power or was reset`, so the host reset every device (`reset high-speed USB device`). The
  console still worked and the matrix still counted presses. `DIEPCTL2` read `0x808E8020`: EPENA and NAKSTS set, one packet
  pending in `DIEPTSIZ2`. A report written while the bus was suspended stayed queued through the host's reset, the endpoint
  NAKed for ever, and every later write waited for EPENA to clear.
  - Cause: `embassy-usb-synopsys-otg` 0.4.0 stops an IN transfer by setting SNAK and EPDIS together. The core obeys EPDIS
    only once the NAK is effective (DIEPINT INEPNE), so EPENA stays set; a bus reset does not clear it either. Upstream fixed
    this after 0.4.0 (`abort_in_endpoint`, not released yet).
  - Fix in M3 0.3 (`firmware/src/usb.rs`): before the driver handles a bus reset, and when an endpoint is disabled or stalled,
    stop any queued IN transfer with SNAK → INEPNE → EPDIS → EPDISD, and flush its FIFO; clear a suspend that is still
    pending at the reset (also from upstream).
- **Remote wake-up with M3 0.3 (23:41):** it woke the PC, but the keyboard then **did not enumerate at all**
  (`device descriptor read/64, error -110`, `Device not responding to setup address`, also after the host's port power
  cycle), and the PC's resume took 66 s. Replugging the cable brought it back.
  - Cause (matches upstream's fix `b2021e017`, 2026-11-06, not released): `embassy-usb` does not poll the bus during a
    control transfer. When the host resets the bus in the middle of one (it reset 4 times during `GET_DESCRIPTOR` here), a
    stage that waits for EPENA or for an OUT packet waits for ever, so the reset is never handled and the device keeps its
    old address.
  - Fix in M3 0.4: our wrapper ends the control stages (`data_in`, `data_out`, `accept`, `accept_set_address`) when USBRST
    is pending. Upstream also ends them on a new SETUP; that flag is private in 0.4.0.
  - M3 0.4 also logs bus events with a millisecond time stamp in the console, and only aborts endpoints the core has
    (GHWCFG2 NUMDEVEPS = 12).
- **Remote wake-up with M3 0.4 (23:52): works.** The PC woke on a key press, the host again reinitialised the xHCI and reset
  the bus, and the keyboard kept working. Console log: `suspend` → `remote wake-up` → `suspend` → `reset: stopped the transfer
  queued on IN 2` → `bus reset, high speed` (twice).
- **Replugging restarted the chip (observation, 23:47):** after the replug, the console showed the start-up lines again and
  the scan counter matched 19 s of uptime, so the SoC lost power when the cable was out. So, at least in the switch position
  of that moment (unknown to the user), the SoC runs from USB power only. `AON` (`0xB0710000`) `+04`/`+78`/`+88` read
  `0x1`/`0x2`/`0x17F` after that start, against `0x0`/`0x0`/`0x40` after a soft reset; they may record the reset or wake-up
  cause (hypothesis).
- **Full-speed fallback:** not testable; the PC has no USB 1.1 hub (every port is on an xHCI root hub).
- **Battery charging:** not checked; there is no charge indicator without our own display driver.

## 2026-11-14 (00:00–00:30) – M4: RMK 0.9 with Vial on the keyboard

- **Code structure:** the firmware crate is now a board-support library (`rt`, `soc`, `clock`, `matrix`, `keymap`, `usb`,
  `console`) with two binaries: M3 (`src/bin/m3`) and M4 (`src/bin/rmk`, feature `rmk`). `tools/build-firmware.sh m3|rmk`.
- **M4 0.1:** RMK 0.9.0 from crates.io (`vial`, `host_lock`; no storage, no defmt), driven by `embassy_futures::block_on` in
  the same busy-polling loop as M3; no executor and no interrupts. M3's scan and debounce publish RMK `KeyboardEvent`s. The
  vendor's layers 0 and 1 are converted to RMK actions; layers 2 and 3 are transparent. RMK's `UsbTransport::builder`
  takes our CDC console as an extra class, so `loader` still works. RMK 0.9 has no NKRO and no consumer usage `0x183`.
- **SRAM end confirmed (00:00, console `peek`, read only):** `0x20027F00`–`0x20027FFF` holds random RAM contents,
  `0x20028000`–`0x2002FFEF` repeats `0x40024421`, `0x2002FFF0` faults, `0x20030000`+ repeats other words. So SRAM is
  `0x20000000`–`0x20028000` (160 KiB). The first 8 KiB still held the bootloader (`BINH` vector table at `0x20000000`, its
  stack remnants up to `0x20001FFF`).
- **Fitting RMK into SRAM:** the first build left only 6 KB of stack at the deepest point of the emulated start-up (the RMK
  future is 17.6 KB, all on the stack). Fixed with a separate cargo profile `release-rmk` (`opt-level = "z"`, M3 keeps
  `"s"`) and by moving the 8 KiB log ring into the bootloader's 8 KiB (`.lowram`, zeroed by `_start`). Now 22 KB are left.
  The emulator reports the keyboard's GHWCFG1–4, idle-high rows and the deepest stack pointer.
- **Esc at start-up → ROM loader** (both builds): a recovery path that does not need the console. Checked in the emulator:
  with every key closed, the firmware writes 3 to `0xB0700008` and resets.
- **00:08:25, M4 0.1 written** (approved; `c87-console.py loader` from M3 0.4, then `xloader.py write … --yes --reboot`,
  SHA-256 `4741cbbd…`). It enumerated at high speed as "CTRL87 RMK (test)", serial `vial:f64c2b3c;rmk:0.9.0`, with the
  boot keyboard, the mouse/consumer/system-control interface, the Vial interface and the CDC console. The console worked.
- **Typing (user):** normal text, modifiers and the Fn-layer media keys work.
- **Vial (00:15, `tools/vial-probe.py`, read only, after the user installed `tools/udev/70-ctrl87-vial.rules`):** VIA protocol
  `0x0009`, Vial protocol 6, our keyboard ID, the downloaded definition equals `vial.json`, unlock keys Esc and Enter, 4
  layers, and layers 0 and 1 match the vendor's (Fn = `MO(1)`, `0x5221`).
- **Remote wake-up under RMK (00:19):** the PC woke on a key press and the keyboard kept working. Console log: `suspend` →
  `remote wake-up` → `suspend` → `reset: stopped the transfer queued on IN 1` (RMK's keyboard endpoint) → two bus resets.
  So the EPENA fix is needed for RMK too.
- **Esc at start-up (00:20):** the user unplugged the cable, held Esc and plugged it in: `a700:0002` appeared, so the chip
  restarted on the replug and our start-up code chose the loader. Then the same RMK image was written again (approved,
  `xloader.py write … --yes --reboot`, verified) to clear boot mode 3; it booted with `b0700008` = 0.
- **Vial editing (00:25, user):** vial.rocks in Chromium (a Flatpak) found "CTRL87 RMK (test)", showed the layout, and a
  changed key worked at once.
- **BIOS/UEFI (00:30, user):** after a PC restart, Del on the CTRL87 (M4 0.1) entered the firmware set-up, and the arrow keys
  and other keys worked there. So RMK's boot keyboard on interface 0 works in boot protocol on this PC's UEFI (high speed,
  our endpoint numbers).

## 2026-11-14 (00:35–01:20) – flash driver and keymap storage for M4 (offline)

- **SPI flash controller decoded** ([hardware.md](hardware.md#spi-flash-controller-dwc_ssi-2026-11-14)): a DesignWare
  DWC_ssi (transfer mode in `CTRLR0` bits 11:10, `SPI_CTRLR0` at `+0xF4`, XIP registers from `+0x100`). From the bootloader's
  two command routines and the vendor app's driver (`0x30002BD4`, `0x30002A2A`, `0x30005492`, `0x30005440`, `0x30005A36`).
  New: `+0x1080` is a chip-select control word (1 = controller, 2 = held low, 3 = held high); the app holds the chip select
  low around a page program. The app reads the XIP window after `th.dcache.ipa` on every 32-byte line (`0x1300E40E`).
- **Free flash:** in the backup, `0xFE000`–`0x100000` is erased and no flash-offset constant in 1.13 points there; `0xFA000`
  is erased but is a vendor record sector; `0xFD000` holds data. The record loader `0x13024AD6` covers `0xF0000`–`0xFC000`.
- **RMK's storage does not fit** (built and measured): with `storage` the image grew from about 113 KB to 150 KB of code and
  data, and the stack need from about 18 KB to 27 KB (`main` 16.6 KB plus an 8.7 KB poll frame), against 152 KiB of SRAM.
  `build-std` with `optimize_for_size` and `panic = immediate-abort` saved 14.5 KB, not enough. The user chose a small
  keymap-only store of our own (option A) over code in XIP (option B, later) or squeezing (option C).
- **Flash driver** (`firmware/src/flash.rs`) and **keymap store** (`firmware/src/bin/rmk/store.rs`, M4 0.2), see
  [firmware/README.md](../firmware/README.md#settings-storage-m4-04). Partition: the last 32 KiB of the boot bank (user's
  choice; bank A `0x70000`–`0x78000`). A `KeyAction` encodes to at most 10 bytes with postcard (`MaxSize`), so a full
  snapshot (at most 3.86 KB with the header) always fits into one sector; the default keymap takes 813 bytes.
- **Console:** `flash` (JEDEC ID, status registers, controller registers, a write-enable/disable test), `keymap`,
  `keymap save`, `keymap reset`; `info` shows a stack watermark (`_start` paints the free stack). The log ring shrank to
  3.75 KiB to make room for the record buffer in `.lowram`.
- **Emulator:** `tools/emu-firmware.py` now models the XIP window and a SPI NOR behind the DWC_ssi registers, lets `mtime`
  run, and can poke a request byte. Tests run: 40 forced saves from the backup image (all succeeded; the ring wrapped;
  only `0x70000`–`0x78000` changed; the next start loaded record 40), a corrupted newest record (record 39 loaded), an
  unknown boot bank (no write, save refused), bank B (partition `0xE6000`), and `keymap reset` (all 8 sectors erased, the
  next start used the defaults). `build-firmware.sh rmk` runs a save-and-reload test on every build.
- **Stack:** the emulated start-up of M4 0.2 leaves about 6 KB of stack unused (0.1: 22 KB), because the image is 14.5 KB
  larger (driver, store, postcard). The watermark in `info` will show the real margin after Vial use on the keyboard.
- **Review fix:** a header with an intact magic but a length between the largest record (3840) and the sector size (for
  example a header whose program was interrupted) made the start-up panic before the CRC check, so the keyboard would have
  hung on every start. Such headers now end the sector's scan; `build-firmware.sh rmk` checks it (the old code did not
  settle in the emulator, the fixed one loads record 1).

## 2026-11-14 (01:18–01:23) – M4 0.2 on the keyboard: flash driver and keymap storage work

All steps approved by the user, cable secured.

- **01:18:44, loader** from M4 0.1 (`c87-console.py loader`). Its log ring still held an earlier event: at 447 s after its
  start (about the time of the BIOS test) a bus reset at **full speed**, then a suspend 6 ms later and a high-speed reset 3 s
  later. So some host phase (probably the PC's restart) reset the port at full speed without enumerating there.
- **01:18:53, M4 0.2 written** to bank A (`xloader.py write 0x2000 … --yes --reboot`, SHA-256 `d38ced48…3e0e`, verified).
  It enumerated at high speed as before.
- **`flash` (read only, apart from write enable/disable):** JEDEC ID **`85 60 14`**: Puya, the vendor's part table names it
  `p25q80l` with size `0x100000` (table entry at image offset `0xB710`), so the flash is **1 MiB**. SR1 `00` (no block
  protection), SR2 `02` (QE set), SR3 `00`. Controller as the bootloader left it: `CTRLR0` `0xC07`, `BAUDR` 2,
  `RX_SAMPLE_DLY` 1, `XIP_CTRL` `0x28C09466`, `0xA1001080` = 1. **Write-enable test ok:** SR1 `02` after `06`, `00` after
  `04`. So a command sent with the chip select held low through `0xA1001080` reaches the flash, and XIP kept working.
- **01:19:14, `keymap save`:** the first flash write by our own firmware. It erased `0x70000`, programmed record 1 (813
  bytes) and verified it; `peek 13070000` showed the `C87K` header and the encoded Esc, F1, F2, ….
- **Vial (user, 01:20):** CapsLock changed to Win. After 2 s the firmware saved record 2 (814 bytes, at `0x70000` +
  `0x344`). The user unplugged and replugged the cable (01:20:59–01:21:05): the chip restarted, the log said
  `keymap: stored record 2`, and the changed key was still there.
- **Stack watermark:** 5596 of 25684 bytes never used after start-up and enumeration; 4960 after the Vial session and a
  restart. The emulator's start-up path left 6340.
- The stored keymap (CapsLock = Win) stays; `keymap reset` was not run.

## 2026-11-14 (01:30–) – code in XIP, stage 1 (M4 0.3, offline)

The user chose to move code to flash in stages (option B), starting with code that runs only on events or at start-up.

- **Image and linker:** `.xip` output section at image offset `0x28000` (VMA `0x1302A000`, LMA `0x1002A000`), listed
  first in `link.x` so that its patterns win over `.text.*`. lld accepts `INCLUDE` inside an output section; `build.rs`
  adds `link/<app>/` to the search path per binary. `abin.py wrap --copy-end` copies only the SRAM part.
- **Section names** are `.text.<v0-mangled symbol>`. Globs must allow for v0 back-references: `xip::Cold<…>` appears as
  `3xipINtB2_4Cold`, not `3xip4Cold`. Generic functions of other crates instantiated inside a crate end in that crate's
  name (`copy_from_slice_impl::<u8>` ending in `_10serde_core`), so `*10serde_core*` also moved a function that
  `console::Line::write_str` uses; the patterns now require a module after the crate (`*_10serde_core2de*`, …).
- **Inlining:** `#[inline(never)]` on an async fn only affects the constructor; its state machine is still inlined into
  the caller's poll. `xip::Cold` wraps a future in a `poll` of its own. `run` and `Store::open` were inlined into `main`,
  so `main` now calls `xip::early_start` (SRAM) and then `main_xip` (XIP).
- **`tools/check-xip.py`:** static call graph from the disassembly (direct jumps, `auipc`/`lui`+`addi` before `jalr`,
  the SRAM `0x1000` view, `jr t0` returns of the machine outliner). Roots: `_trap`, `xip::early_start`,
  `soc::system_reset`, the four flash command functions and `clock::switch_to_160mhz` (only that one may use `core::fmt`'s
  indirect calls). On its first run it found the `copy_from_slice` case above. Moving `flash::wait_ready` to XIP as a test
  failed the build, as it should.
- **Flash writes block** (no yield while the flash is busy), because other tasks may now run from XIP.
- **Review fixes:** (1) `block_on(run(..))` and the whole session (select, join, console task, USB interrupt polling,
  store polling) had been inlined into `main_xip`, so the hot loop ran from XIP; the session is now polled through
  `xip::Hot`, whose `poll` is in `.sram.text.hot` (`#[link_section]` works on generic functions), and the checker
  requires it in SRAM. `xip::Cold` likewise uses `.xip.text.cold` instead of a name pattern (a pattern on `Cold` also
  matched `Hot<…Cold…>`). (2) A timeout in `erase_sector`/`program` after the command had started returned into
  `Store::save` (XIP) while the flash could still be busy; errors now wait from SRAM until the flash is idle, and reset
  the chip after 10 s.
- **Sizes (M4 0.3):** SRAM code 84 KB (0.2: 114 KB), XIP 33 KB; the emulated start-up leaves about 36 KB of stack unused
  (0.2: 6 KB). M3 has only its console commands (`xip::Cold`) and the cache probe in XIP (9 KB).
- **Emulator:** writes the whole image into the flash model at the boot bank. Bank B: `early_start` writes boot mode 3 and
  resets (the window shows a different image). The keymap save/load test passes.

## 2026-11-14 (01:55–02:00) – M4 0.3 on the keyboard: code runs from XIP

All steps approved by the user, cable secured. The work up to here was committed first (`3a24965`).

- **01:56:16, M4 0.3 written** to bank A (from M4 0.2's `loader`; SHA-256 `0ba0bce3…a435`, verified). It enumerated at high
  speed and loaded the stored keymap (record 2). So the bootloader copies only the SRAM part, and code at `0x1302A000`+
  runs in place from flash.
- **`xip`:** the window shows our image; the remap unit's enable mask (`0xF0200000`) reads 0. 1 KiB of code (32 lines)
  right after `th.icache.iall`: **38461 cycles from XIP, 274 warm**; from SRAM 267 and 267. So an instruction-cache miss
  in XIP costs about **1190 cycles (7.5 µs at 160 MHz)** with the flash clock on the crystal, a warm line is as fast as
  SRAM, and SRAM code is not affected by the instruction-cache invalidate (it is not cached, or does not need to be). Data:
  4 KiB through the window after `th.dcache.ipa` 136922 cycles (about 1070 per line), warm 5132.
- **`info`:** 35100 of 55636 stack bytes never used (0.2: 5596 of 25684); the polling loop makes about **27300 passes/s**
  (5850 cycles, 37 µs per pass). There is no measurement of 0.2 to compare with. Since SRAM code does not compete for
  the instruction cache, the few XIP lines run on every pass (the `block_on` loop and `run`'s dispatch in `main_xip`)
  should stay cached.
- **User test:** typing, modifiers and media keys as before. Vial changes were saved as records 3–7 (record 5 needed the
  erase of sector 1, so an erase ran through the blocking SRAM path from XIP code); the user noticed no pause while
  editing. After a replug (01:59:05–01:59:10) the firmware loaded record 7 and the change was there. The stack watermark
  after the session: 34464 bytes unused.

## 2026-11-14 (06:15–) – 2.4 GHz dongle descriptors (read only)

The user plugged in the dongle and turned on the keyboard's power switch (and Bluetooth on the PC). The keyboard runs M4 0.3,
which does not use the radio, so no link was expected. Nothing was sent to the dongle or the keyboard.

- From sysfs: `36b0:2002`, `bcdDevice` `0x0102`, high speed, class `0xEF/02/01`, serial `199712170414`, three HID
  interfaces at 8 kHz (boot keyboard; `0xFF60`/`0x61` 32-byte raw HID; mouse, system, consumer, NKRO keyboard and a
  63-byte vendor report `0x3F` on page `0xFF00`). Details in [hardware.md](hardware.md#24-ghz-dongle-usb-identity-confirmed-read-from-linux-sysfs-2026-11-14).
- Both vendor report descriptors are byte-identical to ones in the dongle image 1.05.
- The web driver selects `0xFF00`/1 collections for its own protocol and has a separate QMK path for `0xFF60`/`0x61`.
- The dongle's hidraw nodes are root-only on this host.

## 2026-11-14 (06:20–) – loop-rate comparison build, and RMK's own storage (M4 0.4, offline)

The user was away; nothing was sent to the keyboard.

- **All-SRAM build:** `tools/build-firmware.sh rmk --all-sram` (`CTRL87_ALL_SRAM=1` in `build.rs`, empty
  `link/sram/xip-sections.x`, version suffix ", all SRAM"). M4 0.3 links that way: SRAM code 109 KB, 10 KB of stack left
  at the emulated start-up. The normal 0.3 build is still byte-identical to the image on the keyboard (`0ba0bce3…a435`).
  Both images are kept in `work/fwbuild/` for a measurement of the loop rate with `info` (0.3 from XIP: about 27300
  passes/s).
- **RMK 0.9 storage, read in its source:** sequential-storage map with one item per key and setting, uncached (every
  lookup scans all items); at start-up `Storage::new` erases the whole range and writes the defaults unless an item
  `StorageConfig` with `enable` and the current `BUILD_HASH` exists. RMK 0.9's `build.rs` computes `BUILD_HASH` from
  `git rev-parse` (here "unknown") and the current time, so the storage is reset whenever the `rmk` crate is recompiled
  from scratch; RMK's main branch now hashes its commit and features instead. A read error at start-up erases the storage;
  `reboot_keyboard` does nothing on RISC-V (so VIA's EEPROM reset erases without a reboot). Vial's bulk keymap write uses
  `try_send` on the 4-entry flash queue and drops changes when it is full; single-key changes wait.
- **M4 0.4:** RMK's storage on the 32 KiB partition through `store::Partition` (`NorFlash`: read 1, write 4, erase 4 KiB);
  a keymap record of 0.2/0.3 becomes the default keymap for a new storage (migration, once). Console: `keymap` (partition,
  migration, flash operations at start-up and since, errors, keymap CRC) and `keymap reset`; `keymap save` is gone.
  XIP patterns for sequential-storage, `rmk::storage`, our adapter and the keymap loading; the storage task is polled
  through `xip::Cold`. SRAM code 84.6 KB (0.3: 83.5 KB), XIP 58 KB (33 KB); emulated stack margin 24.7 KB (35.8 KB).
- **Emulator (each build):** erased flash: 8 sectors erased, 1161 writes, about 62000 reads, no error, about 6.5 KB used;
  second start: no erase or write, about 22000 reads, the same keymap CRC; a test keymap record (sequence 7) with a
  half-programmed header after it: migrated, the new storage holds that keymap (CRC of the record payload); a start on
  the migrated flash reads it back without writing.
- **Cached reads:** the adapter reads through the data cache without invalidating each line (`flash::read_cached`). All
  partition writes go through `erase_sector`/`program`, whose read-back invalidates and reloads the written lines, and the
  partition is invalidated once at start-up. A review found that their error paths (a timeout after the command
  started, a read-back mismatch) returned before the whole range was reloaded; they now invalidate the range on any
  error. Without this, every small read would cost a line fill (about 7 µs, measured
  with 0.3), about 0.15 s per start. The emulator does not model the cache; this rests on the reasoning above and needs
  the keyboard test (the keymap CRC and Vial changes after a replug).
- Not on the keyboard yet.

## 2026-11-14 (07:00–) – radio, static analysis (fw 1.13 and dongle 1.05)

Offline only. Details in [hardware.md](hardware.md#radio-static-analysis-2026-11-14).

- Only one mask-ROM routine is called by the app (`0x4AC0`); the BLE controller and SmartRF are code in the image.
- Register blocks by user: `0xB4000000` only by the BLE controller (66 `lui`s in the keyboard, 1 in the dongle);
  `0xA0200000`/`0xA0208000` by SmartRF (both images); `0xB4030000`/`0xB4040000`/`0xB4060000` by both (`C87PeriphRefs`
  over `0x80000000`+, and a `lui` scan of the dongle image).
- **`0xB4000000` is a CEVA RivieraWaves BLE core:** every offset the controller uses matches the RivieraWaves 5.x IP and
  BLE-core register maps in public vendor SDK headers (`ACTSCHCNTL` `+0x100`, timer targets `+0xE0`–`+0xF4`, AES
  `+0xB0`–`+0xC4`, BLE core at `+0x800`, …); `0x1304088C` fills a 16-entry exchange table (625 µs slots, half-µs fine
  timestamps, `0x74`-byte control structures) and starts the activity through `+0x100`.
- The controller hands HCI events and ACL data to NimBLE through two callbacks registered in `0x1301BD60` ("gxble").
- SmartRF PHY defaults (`.data` `0x2000D53C`): `0x555555` to `0xA0200058` (BLE's advertising CRC initial value), a data
  rate of probably 2 Mbit/s; AFH with a 5-byte channel map and a hop increment of 5–16 (BLE channel selection #1
  parameters). The dongle has `srf_link_layer_host.c`, the keyboard `srf_link_layer_device.c`; the dongle's chip is
  "GX831x" (`apps/RDM8312G4_C87`) with the keyboard's peripheral bases.
- Assessment: no open path to BLE without a new RivieraWaves link layer or the vendor blob; 2.4 GHz needs either a
  SmartRF-compatible link layer or our own firmware on the dongle too.

## 2026-11-14 (08:23–08:34) – on the keyboard: loop rate without XIP, M4 0.4 (RMK's storage), RivieraWaves registers

All steps approved by the user, cable secured, Vial layout backup saved. The power switch was on.

- **08:23:03, baseline (M4 0.3, XIP):** 27340 passes/s (5852 cycles per pass).
- **08:23:14, M4 0.3 all-SRAM written** (`2cd40aa4…a0e0`, verified): 28540, 28230, 28180 passes/s (about 5650 cycles).
  So code in XIP costs about 3 % of the loop (about 200 cycles per pass). Stack: 9212 bytes never used. Record 7 loaded.
- **08:23:42, M4 0.4 written** (`d1fa42e1…e8fe`, verified), enumerated at high speed 3.5 s later. Log: `keymap: migrating
  record 7 of M4 0.2/0.3`, `storage: 8 sectors erased, 1161 writes, 63327 reads, 0 errors in 2955 ms; keymap crc
  0f2fba5a`. That CRC is the default keymap's (the same as in the emulator): record 7 was 813 bytes long like the default
  record 1 (the CapsLock = Win record 2 was 814), so the user had probably reverted the change during the 0.3 test.
  Vial showed CapsLock as `0x39`. Loop rate 29670 passes/s (faster than 0.3, which polled its own store task); stack
  24644 bytes never used.
- **Vial (user):** CapsLock → Win, and J → `TD0` (tap dance). No pause noticed. `keymap`: 20 writes, 1239 reads, no
  error; stack 24196 bytes never used.
- **RivieraWaves registers (`reg`):** `0xB4000000`, `+0x004`, `+0x800`, `+0x804`, `+0x808` all read `0x3130382A`, and the
  chip kept running. So the block answers every read with one constant while it is (probably) not clocked; the version
  needs the block's clock, which our firmware does not enable.
- **Replug (08:33:01–08:33:06):** the chip did **not** restart: the counters and `383 OUT packets` continued. With the power
  switch on, the battery keeps the SoC running when USB is unplugged (on 2026-11-13 and 2026-11-14 night a replug did
  restart it; the switch position then is not recorded).
- **08:33:38, `reboot`:** `storage: 0 sectors erased, 0 writes, 21912 reads, 0 errors in 236 ms; keymap crc fab27864`; no
  migration; Vial shows CapsLock = Win (`0xE3`) and J = `TD0` (`0x5700`). So RMK's storage keeps the keymap and the tap
  dance across a restart, and the cached reads make a normal start 236 ms (the emulator, which has no cache cost model,
  reported 715 ms at its slower instruction rate). Whether the TD0 behaviour itself is right was not checked.
- The keyboard stays on M4 0.4.

## 2026-11-14 – 2.4 GHz dongle: update path and ROM loader access (static)

Offline only. The work covered the web driver's dongle module and the dongle image 1.05 (Ghidra project
`work/ghidra-dongle`). Nothing was sent to the dongle or the keyboard. Details are in
[update-protocol.md](update-protocol.md#dongle-iap-the-24-ghz-dongle-0x36b00x2002) and
[hardware.md](hardware.md#dongle-firmware-static-analysis-of-image-105-2026-11-14).

- **Web driver, dongle-iap** (`DongleFirmwareUpgradeModal`):
  - The driver picks it by dongle PID, ahead of the "键盘8K" protocol field.
  - It uses the keyboard-8k FF 64/FF 68/FF 70 protocol with 28-byte chunks, in 32-byte reports with report ID 0 on
    interface 1 (`0xFF60`/`0x61`).
  - There is no boot command and no re-enumeration, and the driver does not check the file header.
  - The driver offers the update only while no keyboard is linked, and afterwards asks the user to re-pair.
  - This settles the earlier guess: the "28-byte variant" in the update modal is this component, and the driver's channel
    to the dongle is interface 1, not report `0x3F` on interface 2.
- **Dongle 1.05, OTA receiver:**
  - Status codes `00`–`03`, errors `80`–`85`.
  - It writes to the other bank (`0x2000` ↔ `0x20000`, `0x1E000` bytes each), checks the magic, both CRCs and the length
    (no chip ID or version), and sets `bin_boot_ver` to 1 in the new bank and 0 in the old one.
  - It then erases the KV store `0x3E000`–`0x40000` and resets through the PMU.
- **Dongle 1.05, interface 1 command `0xF0`:** the same reboot into the ROM USB loader as the keyboard's (3 →
  `0xB0700008`, CSR `0x7E1` bits 1:0 = `10`; `0x1300E8B4`/`0x1300E934`). Other interface-1 reports are answered locally
  (`AA D0`, `AA D1`, `CC`/`DD`) or forwarded to the keyboard over RF. Interface 2 OUT data is dropped. (Corrected later the
  same day: other `AA xx` are forwarded unconditionally, and non-`AA` reports only in one link state; see
  [hardware.md](hardware.md#dongle-firmware-static-analysis-of-image-105-2026-11-14).)
- **Flash layout** of the dongle: boot `0x0`–`0x2000`, bank A `0x2000`–`0x20000`, bank B `0x20000`–`0x3E000`, KV
  `0x3E000`–`0x40000`; the app assumes 256 KiB. The "16 KiB boot stage" read from the load address `0x10004000` was wrong:
  those 16 KiB are SRAM.
- **Chip:** "GX831x", `apps/RDM8312G4_C87`. It is very probably the keyboard's die (Sagitta): the same ROM CRC routine,
  SRAM top, peripheral map, boot contract and boot-mode register.
- **Correction:** the plugged-in dongle reports `bcdDevice 0x0102`, while 1.05's descriptor has `0x0105` and another product
  string. So it does not run 1.05, but probably 1.02. The handler addresses above are for 1.05.
- **Proposed first experiment** (done at 09:18–09:24 with the user's approval; see the next entry):
  1. Send `0xF0` on interface 1.
  2. Run `tools/xloader.py probe`.
  3. Run `dump 0 0x40000` twice.
  4. Unplug and replug the dongle.

  No writes. `tools/vendor-loader.py --dongle` was added for step 1.

## 2026-11-14 (09:18–09:24) – on the dongle: ROM loader entry, probe and two dumps

Approved by the user, who ran the commands. Keyboard on our firmware (no radio); dongle in a direct port (bus 3, port 2).
Nothing was written. Times from the kernel log and `work/xloader/20261114-09*.txt`. Details in
[hardware.md](hardware.md#dongle-flash-and-installed-firmware-dump-2026-11-14) and [safety.md](safety.md#24-ghz-dongle-read-path-and-sector-write-and-restore-verified-2026-11-14).

- **09:18:14, `sudo tools/vendor-loader.py --dongle`:** it printed the input report
  `80 d0 00 00 18 00 00 55 01 b0 36 20 02 00 ef be ad de …` (32 bytes, the rest `ef be ad de` repeated). So the handler's
  one-byte `0x80` goes out as a full 32-byte report with stale buffer content behind it; it looks like an earlier `AA D0`
  reply with byte 0 overwritten (VID/PID bytes `b0 36 20 02` at 9–12, then `0xDEADBEEF` fill; hypothesis). The kernel log
  shows `a700:0002` "X-Loader" in the same second. **The installed firmware (`0x0102`) has the `0xF0` handler too.**
- **09:18:41, `probe`:** `INFO` `01 00 ff ff`, `ID` `Sagitta` (as on the keyboard).
- **09:19:00, `dump` in the same ROM session:** 20 `HELLO`s without `HI` ("no HI from the ROM"). The ROM answers only one
  session per start, so a replug was needed.
- **09:19:48 replug:** back as `36b0:2002` `0x0102` at 09:19:53, not the loader. **Boot mode 3 does not survive power loss**
  on the bus-powered dongle: a replug is a safe exit, and no write is needed.
- **09:20:31 `0xF0` again, 09:20:44 `dump 0 0x40000`** → `work/xloader/dongle-flash-1.bin`: CRC-32 `0xB0727148`, SHA-256
  `8d46244ebed4b58ae8141a61711eca58363d5cd4cb0dbcbb998eef20dbebb6cf`, stage 1 version `02 00 00 00`, about 0.1 s.
- **09:22:32 replug** (back as `36b0:2002` at 09:22:37), **09:22:54 `0xF0`, 09:23:34 `dump 0 0x80000`** →
  `work/xloader/dongle-flash-2-512k.bin` (CRC-32 `0x80B99A05`, SHA-256 `b5bf29a8…9a8c`). The first 256 KiB are identical to
  dump 1. Every 8 KiB block above `0x40000` equals the KV block `0x3E000`–`0x40000`: not a mirror of offset 0, not erased.
  So **the flash is 256 KiB**, and a read past the end returns the last 8 KiB block again (stage 2 or the chip; hypothesis).
- **09:24:09 final replug:** back as `36b0:2002` `0x0102`, `wireless 2.4G Dongle`, three HID interfaces bound to `usbhid`,
  no `a700:0002`.
- **Dump content** (`tools/abin.py select`, a sector scan and string search):
  - `BINH` at `0x0`; `BENV` at `0x1000`, CRC valid, bank A `0x2000`, bank B `0x20000`.
  - Bank A: valid `ABIN`, boots. Build time `0x6A31015E` (2026-06-16 07:55:10 UTC), payload `0x11D0C`, `bin_boot_ver`
    `0x0A31015E`, copy length `0x86C0`, field `0x34` `0x00100005`; strings `apps/RDM8312G4/…` (no `_C87`), `Dongle Ver:
    1.0.0`, `Jun 16 2026`, `wireless 2.4G Dongle`; device descriptor at `0x9AC8` with `bcdDevice` `0x0102`.
  - Bank B: no `ABIN` header, invalid. `0x14000`–`0x26288` holds the remnant of NationalChip's factory test firmware
    (`bbt_boot_tool`, `GOLDEN_RF_*`, `PMU_*_TEST`, `FLASH_TEST`, the chip list `GX8310B3`, `GX8312A3`/`B3`/`G`,
    `GX8313…`, `GX8315…`, `@@@Sagitta:` messages). **So Sagitta is the GX831x family** (confirmed by strings); that the
    keyboard's `RDM8312B4` is a GX8312B and the dongle's `RDM8312G4` a GX8312G is a hypothesis.
  - `0x27000`–`0x3E000` erased. The KV store `0x3E000`–`0x40000` holds `boot_times` and four `/srf/pair_info` records:
    **the pairing lives in the KV area that the vendor OTA erases** (confirmed).
- Both dumps are copied to `~/Documents/ctrl87-backup/` (SHA-256 in its `SHA256SUMS`).

## 2026-11-14 – dongle write path and installed firmware, offline

Static analysis only; nothing was sent. Details in [xloader-protocol.md](xloader-protocol.md#flash-driver-details-stage-2)
and [hardware.md](hardware.md#installed-firmware-0x0102-compared-with-105-static-2026-11-14).

- **Stage-2 flash path** (confirmed by disassembly):
  - The probe (used by both `dump` and `download`) sends `9F` and looks the ID up in a 31-row part table. An unknown ID
    fails with `spi flash probe failed`; there is no fallback. The earlier note that "the unlock fails for an unknown
    chip" was imprecise.
  - The probe sets QE only if it is clear.
  - Every `download` rewrites SR1/SR2 (`01`), clearing only protect bits (masks `9C`/`41`) and keeping QE.
  - The range is checked against the table's size, then sectors are erased with `20` (or `D8` for aligned 64 KiB).
  - The flash handle is at `0x20011A3C`, not `0x20011A40`.
  - No command reports the JEDEC ID over USB.
- **Read past the end explained:** stage 2 ignores the failed read and resends the last block. So the dongle's part has a
  table size of exactly `0x40000`: **P25Q21U (`85 40 12`) or GT25Q20D (`C4 40 12`)**.
- **The dongle's `BINH` is byte-identical to the keyboard's.** It sets QE at boot and writes no protect bits.
- **Installed firmware `0x0102` vs 1.05:**
  - The same flash layout, OTA and `F0` sequence, with extra PMU writes before the reset.
  - Only `AA D0` is answered locally, with the raw link state.
  - The `F0` acknowledgement's tail is the previous periodic `AA D0` report left in the 32-byte TX buffer.
  - 1.05 adds `txen_sync_offset_us` to SmartRF.
  - Correction to the 1.05 notes: other `AA xx` are forwarded unconditionally.
- Test plan for the first write: `work/out/dongle-write-test-plan.md`.

## 2026-11-14 (09:50–10:10) – on the dongle: first write and restore (sector 0x30000)

Approved by the user, who ran `sudo tools/vendor-loader.py --dongle` and the replugs; `tools/xloader.py` ran from the
session. Dongle in bus 3 port 2, keyboard on our firmware. Logs `work/xloader/20261114-095049-dump.txt`, `-095154-write.txt`
and `-100917-restore.txt`; times from the kernel log.

- **09:50:49, pre-check `dump 0 0x40000`:** CRC-32 `0xB0727148`, identical to the backup (`cmp`: no difference). So the KV
  store had not changed.
- **09:51:54, `write 0x30000 work/xloader/dongle-test-4k.bin --flash-size 0x40000`:**
  - The plan line was `0x30000..0x31000 (bank B; flash size 0x40000)`.
  - `download 196608 4096 8192` took 42 ms (status write, erase, program), with `SUCC` and CRC-32 `0x166F7583`.
  - The read-back matched (SHA-256 `4056ccd3…646e`).
- **10:08:54, after the replug:** `36b0:2002` `0x0102` `wireless 2.4G Dongle`, all three interfaces on `usbhid`. **The
  dongle boots after a stage-2 download.**
- **10:09:17, `restore work/xloader/dongle-flash-1.bin --flash-size 0x40000`:**
  - The full read found only `0x30000..0x31000` different.
  - The rewrite took 42 ms (CRC-32 `0xF154670A`).
  - The full read-back equals the backup (SHA-256 `8d46244e…b6cf`).
- **10:11:05, final replug:** `36b0:2002` `0x0102`, all three interfaces on `usbhid`.
- **Consequences:**
  - The dongle's way back is verified at sector level, as the keyboard's was on 2026-11-13.
  - The 42 ms per sector matches the keyboard's Puya part (44 ms), so P25Q21U is likely (hypothesis).
  - `tools/xloader.py`'s closing message now says whether a download cleared the boot mode; before, it said "nothing
    written" even after a write.

## 2026-11-14 (10:30–) – a way to run our own code on the dongle without writing flash (offline)

The safest next step for the dongle: run code of ours from SRAM through the ROM loader, so its flash (and with it the
vendor app's `0xF0` loader entry) is never touched. Nothing was sent to the dongle or the keyboard.

- **Stage 1 disassembled** (`work/out/s1.asm`; [xloader-protocol.md](xloader-protocol.md#stage-1)):
  - after `DOWNLOAD_STAGE2` it always jumps to `0x10002980`, stage 2's entry (`0x10000190`), even after an error;
  - the load address the host sends is not checked;
  - the data is checked only by a byte sum (`0x100007F0`).

  So a RAM image whose entry point is stored at `0x20002980` runs in place of NationalChip's stage 2.
- **The mask ROM writes data at `0x20023D48`–`0x20023D60`** (ROM `0x4794`), above the images. We keep images within
  NationalChip's stage-2 range (`0x20002800`–`0x20011DB0`), which is known to load safely.
- **RAM probe** (`firmware/src/bin/probe`, linked by `firmware/link-ram.x`, 43.5 KB, ends at `0x2000D3A0`):
  - records the USB-related registers as the ROM left them;
  - soft-disconnects the ROM's `a700:0002`;
  - enumerates as `1209:0001` at full speed with the console only, leaving the clocks as they are.
  - The console's `efuse`, `flash`, `xip`, `scan` and `log` are off in it (`App::KEYBOARD_IMAGE`).
- **`tools/emu-firmware.py --ram 0x20002980 --allow-writes …`:** the probe settles in its USB polling loop. Its 35
  peripheral writes are all in the USB start-up: DCTL, the USB clock register, pinmux 22/23 and the pad bit `0xB0700010`,
  the PHY, the wrapper and the DWC2. `build-firmware.sh probe` fails on any write outside these ranges.
- **`tools/xloader.py run`:** stage 1 unchanged, then the image through `DOWNLOAD_STAGE2` to `0x20002980`. It refuses
  `ABIN` images and images past `0x20011DB0`. Offline tests against a fake stage 1 pass (`tools/test_xloader.py`, 9 tests).
- M3 and RMK still build and pass the emulator checks; their images changed only through the console code.
- Unknown on the dongle (hypotheses until the probe has run):
  - whether its USB is on pins 22/23 with PHY value `0x47`, as on the keyboard. The `0x0102` image never loads
    `0xB2200000` with `lui`;
  - whether full speed works at the ROM's clocks.

  Either failing only means no `1209:0001`; a replug restores the dongle.

## 2026-11-14 (10:43–10:45) – on the dongle: the RAM probe runs from SRAM

Approved by the user, who ran `sudo tools/vendor-loader.py --dongle` and the replug. `tools/xloader.py run` and
`tools/c87-console.py` ran from the session. Dongle in bus 3 port 2; the keyboard ran M4 0.4 (also `1209:0001`, on
`ttyACM0`). Log `work/xloader/20261114-104356-run.txt`; times from the kernel log.

- **10:43:51:** `0xF0` → `a700:0002` X-Loader (high speed), as before.
- **10:43:56, `run work/fwbuild/ctrl87-probe.bin`** (SHA-256 `974f070d…ae60`, `0xAA20` bytes):
  - stage 1 version `02 00 00 00`;
  - `DOWNLOAD_STAGE2` with load address `0x20002980`, answered `SUCC` (byte sum checked);
  - `a700:0002` disconnected at once.
  - **Stage 1 jumps to `0x10002980` regardless of the load address (confirmed on hardware).**
- **10:43:57:** `1209:0001` "Sagitta RAM probe (test)", serial `probe`, full speed, `cdc_acm` → `ttyACM1`.
- **`info` (read only), the dongle's state as the ROM left it:**
  - sysclk 24 MHz, `mtime` = sysclk;
  - DWC2 GSNPSID `0x4F54430A`, GHWCFG1–4 `0x02AA9554 0x228F7152 0x09C806E8 0xDA10BA20`, **identical to the keyboard's**;
  - DCFG `0x08120190` (DSPD 0: the ROM enumerated at high speed), GUSBCFG `0x50002C08`, GAHBCFG `0x1`, GCCFG `0`;
  - pinmux 22 and 23 both `0` (our USB prelude sets function 1); PHY register `0xB220000C` = `0x88` (we write
    `0x47` to its low byte); wrapper `0xB2100004` = `0x103`; `0xB0700010` = `0x000BA110`; USB clock `0xA0000000`;
  - boot mode `0xB0700008` = 3, `0xB0700004` = 3;
  - polling loop about 10170 passes/s; 103 KB of stack never used.
- **Mask ROM read through the probe** (`rom`, `work/rom/dongle-rom-0-10000.bin`, not committed): **byte-identical to the
  keyboard's** (SHA-256 `c2b759bb…625f`).
- **10:44:51–10:44:58, replug:** the dongle came back as `36b0:2002` `0x0102`, all three interfaces on `usbhid`.
- **Consequences:**
  - Code of ours can run on the dongle without any flash write, and a replug ends it. That is the path for bringing up
    USB and then the radio there.
  - The same mask ROM and the same USB core configuration as the keyboard: our board support's USB code works on the
    dongle unchanged.
  - That the ROM's USB works with pinmux code 0 on pins 22/23 and PHY `0x88` is unexplained (hypotheses: the USB pads do
    not go through the pinmux, or function 0 is USB too).
- Tool fixes made during the session:
  - `xloader.py run` waited for any `1209:0001` and found the keyboard; it now waits for serial `probe`.
  - `c87-console.py` refuses to guess when several `1209:0001` consoles are present, and has `--serial`.

## 2026-11-14 (11:15–12:35, cont.) – the dongle's radio bring-up and SmartRF addressing (emulated and static)

Nothing was sent to the dongle or the keyboard.

- **`tools/emu-vendor.py`:** runs a vendor image from a flash dump in Unicorn and logs its peripheral writes.
  - `tools/thead_exec.py` executes the XThead and P instructions and the T-Head CSRs that Unicorn lacks. 221 vectors
    from `test_lang.py` (XThead encoded by binutils) and an `th.ipush`/`th.ipop` round trip pass
    (`tools/test_thead_exec.py`).
  - Polled registers get made-up answers.
  - A small CLIC model delivers the timer and software interrupts, so RT-Thread schedules.
- **The dongle firmware `0x0102` ran from reset to its RTOS idle loop** in about 3 million instructions (about 1.5 min).
  The run passed the clock set-up, the cache enable (`0xF0100000`), USB and the whole RF init, then started SmartRF reception.
- **Decompiled with the trace as a guide** ([hardware.md](hardware.md#smartrf-on-the-dongle-bring-up-phy-and-addressing-fw-0x0102-2026-11-14)):
  - the radio clock (`0xB06000C0` = `0xFB6000A3`, `0xB0600104` = 1);
  - interrupt 60 for the SmartRF engine;
  - the RF init with a synthesizer calibration over channels 0–80 and an I/Q calibration;
  - the SmartRF engine's register values, the channel register `0xA0200134`;
  - the addressing scheme: a 32-bit base address plus eight one-byte pipe prefixes, as in Enhanced ShockBurst.
- **The pairing base address is `0xF5D7F4F2` = FNV-1a32(`/SmartRF/GX83xx`)** (confirmed: computed, and the value the
  trace shows written to `0xA0200024`). It is the same for every dongle and keyboard.
  - A device's own address is FNV-1a over eFuse bytes 5–12.
  - The third word of the dongle's `/srf/pair_info` (`0xAFA0CFA9`) is the first output of the vendor's random
    generator seeded with the pairing hash (confirmed by computation).
  - The keyboard fw 1.13 has the same strings.
  - The keyboard's address by the eFuse formula (`0x6A2B1FBE`) is not in the dongle's `pair_info`. (Corrected in the
    next entry: the vendor sign-extends bytes; the keyboard's address is `0xF810E6BE`, the record's first word.)
- Next:
  - read the dongle's eFuse through the probe, and check whether a `pair_info` word is its own address;
  - decode the packet format, the hopping (`srf_afh.c`) and the pairing exchange;
  - port the RF init to the probe for a receiver on the pairing address.

## 2026-11-14 (cont.) – the dongle in its paired idle state (emulated)

Nothing was sent to the dongle or the keyboard. `tools/emu-vendor.py` fixes and additions:
- loads and stores executed by `thead_exec` now reach the peripheral hooks. Before, `th.srw`/`th.lrw` accesses were
  missing from the traces, and the flash and eFuse models never saw them;
- polling detection only counts reads that follow each other closely, and never answers the CLINT. Before, the timer
  handler's `mtimecmp` read was "answered" and the RTOS tick broke;
- a register answered for a polling loop gets its value back when other code reads it. Before, the PLL register stayed
  inverted, the CPU clock read 0 and the tick period was 0;
- `--efuse` (a model of the reader), `--watch` (calls, arguments and return values), `--irq` (periodic interrupts with
  register presets), `--time-scale`.

Findings ([hardware.md](hardware.md#smartrf-on-the-dongle-bring-up-phy-and-addressing-fw-0x0102-2026-11-14)):
- The flash driver and the KV store need a valid chip ID in eFuse (byte 1 = `0x83`, byte 0 = `0x1x`). With the
  keyboard's eFuse bytes as a stand-in, the KV store reads `pair_info` and the dongle reaches its paired idle state.
- **The keyboard's SmartRF address is `0xF810E6BE`**, the first word of the dongle's `pair_info`. The vendor's FNV-1a
  sign-extends each byte (`char`), so an earlier hand computation (`0x6A2B1FBE`) was wrong.
- The paired idle dongle listens at 4 Mbit/s on channel 4:
  - base address `0xF5D7F4F2`;
  - pipe 0 with prefix `0x5D` (`pair_info`), pipe 6 with prefix `0xF4` (the generator's second output);
  - the receive DMA goes to SRAM, at most 255 bytes.
  - With injected "done without a packet" interrupts it re-armed on channel 4 for about 5 simulated seconds and never
    hopped.
- The RX-done callback's result words are decoded down to their register sources; the packet format itself is not yet.

## 2026-11-14 (cont.) – RAM probe 0.2: the RF set-up and synthesizer calibration, ported and compared (offline)

Nothing was sent to the dongle or the keyboard.
- `firmware/src/radio.rs` ports the radio clock, the early `0xB4030050` step, the mode-0 RF set-up and the synthesizer
  calibration of channels 0–80 from the dongle firmware's machine code. Ghidra's decompiler merged strobes such as
  `|= 0x100; &= ~0xF0; |= 0x40; &= ~0x100` into one write and dropped some writes of `0xB4040010` in the calibration
  loop, so the port follows the assembly.
- Probe 0.2 has `radio cal`/`cal4`/`off`/`regs` and `efuse` (read only).
- `tools/emu-vendor.py` gained `--ram`/`--image`/`--poke` (to run the probe), `--read-seq` (one status-register model
  for both runs) and advances `mcycle` with `--time-scale`.
- **`tools/compare-radio.py`:** our sequence equals the vendor's: 1027 writes, same registers, values and order. A
  wrong constant was caught at write 39. The check runs in every `build-firmware.sh probe`.
- The probe's emulated radio self-test only writes the radio blocks, the radio clock and the USB start-up registers
  (`--allow-writes`).
- Next on the dongle (needs approval):
  - run probe 0.2;
  - `efuse` (is `pair_info`'s second word, `0xED31AC4A`, the dongle's own address?);
  - `radio regs` before and after `radio cal`;
  - the 81 calibration values from real silicon.

## 2026-11-14 (cont.) – RAM probe 0.3: the whole SmartRF start and a receiver (offline)

Nothing was sent to the dongle or the keyboard.
- `firmware/src/radio.rs` now covers the vendor's whole SmartRF PHY start:
  - the I/Q calibration: a measurement for settings 0–2, then a one-step search per gain step for settings 3 and 4,
    unless AON `0xB07100CC` bit 0 is set;
  - the end of the RF init and the packet engine set-up;
  - the output power (+8 dBm, also `0xB070002C` = 1) and the channel;
  - the address and pipe set-up and the reception (DMA into SRAM, status bit 5, acknowledgement).
- **The start equals the vendor's in the emulator:** 92 040 writes, registers, values and order identical. That holds
  at 2 Mbit/s (the dongle's first start; in every probe build) and for the paired dongle's start at 4 Mbit/s (by hand,
  with the eFuse model and the 2 Mbit/s start before it).
- The comparison found two mistakes before it passed:
  - the vendor writes `0xB4040290` twice (clear, then set);
  - the direction bits `0xB4060004` bit 10 and `0xA020000C` bit 8 are set in the paired start.
- `tools/emu-vendor.py --no-answer`: our code reads registers through one shared helper, which looked like polling,
  so the radio blocks are now excluded from answered polls in both runs. The status registers the calibrations wait on
  get fixed read sequences (`--read-seq`).
- Probe 0.3 commands: `radio cal [4|2] [rx|tx]`, `radio rx CH BASE P:X... [S]`, `radio off`, `radio regs`.
- Not known: whether the engine acknowledges received packets by itself (Enhanced ShockBurst does). If it does, the
  probe answers the keyboard in the dongle's place, which is what the dongle would do anyway.
- Next on the dongle (needs approval): run probe 0.3, `efuse`, `radio cal`, then `radio rx 4 f5d7f4f2 0:5d 6:f4` while
  the keyboard sends over 2.4 GHz. That needs vendor firmware on the keyboard; with our RMK image the keyboard has no
  radio.

## 2026-11-14 (cont., until 12:35) – the keyboard's first SmartRF packet (emulated)

Nothing was sent to the dongle or the keyboard. `tools/emu-vendor.py` ran the keyboard's fw 1.13: a flash image from the
keyboard's dump with 1.13 in bank A (no remap unit in the emulator), the keyboard's eFuse, JEDEC `85 60 14`.
Emulator additions:
- unknown peripheral pages are mapped on first access (the keyboard uses a block at `0xA8000000`; its status
  `0xA8000014` was preset to `0x101` so that a start-up read loop ends);
- the flash model handles the vendor driver's receive-only quad reads (`0x6B` with the address as one word, TMOD 2),
  the data-register window `0x60`–`0xEC`, and chip select through SER/SSIENR. The vendor's quad page program is
  logged and dropped, not decoded;
- `--dump-tx` prints each transmission's DMA buffer, channel and address registers; the final register dump helps
  find stalls.

Findings ([hardware.md](hardware.md#smartrf-on-the-dongle-bring-up-phy-and-addressing-fw-0x0102-2026-11-14)):
- The work mode is the stored byte `0x2000E52C` (0 = USB, 1 = 2.4 GHz, 2 = BLE). Poked to 1 after the settings were
  read, the keyboard started SmartRF.
- It uses the same set-up as the dongle: 4 Mbit/s, channel 4, base `0xF5D7F4F2`, pipe 0 prefix `0x5D`.
- The transmit sequence is decoded down to the registers.
- The first packet is 20 bytes: `10 00 00 00 00 A0 86 01 00 E8 FD 0F 10 00 05 40 00 10 00 01`.
- Without an acknowledgement it sent nothing more.
- Next:
  - the packet's fields, from the keyboard's link layer (`srf_link_layer_device.c`) and the dongle's RX handling;
  - an emulated acknowledgement, to follow the connection further;
  - on hardware, with approval: probe 0.3 as a receiver while the keyboard runs vendor firmware.

## 2026-11-14 12:36–12:38 – probe 0.3 on the dongle: eFuse, the radio start on silicon

Approved by the user. The dongle only; nothing was written to its flash, and the keyboard was not touched.
- 12:37:19 `sudo tools/vendor-loader.py --dongle` (run by the user): `a700:0002`.
- 12:37:25 `tools/xloader.py run work/fwbuild/ctrl87-probe.bin` (SHA-256 `357b7021…6b85`, probe 0.3 as committed in
  `39ab08f`): stage 1 ran it; `1209:0001` serial `probe` enumerated.
- `tools/c87-console.py --serial probe efuse "radio regs" "radio cal" "radio regs" "radio off"` (output in
  `work/probe-dongle-0.3-1237.txt`, git-ignored).
- 12:37:52 replug: the dongle came back as `36b0:2002` with the vendor firmware.

Findings ([hardware.md](hardware.md#smartrf-on-the-dongle-bring-up-phy-and-addressing-fw-0x0102-2026-11-14)):
- **`pair_info`'s second word `0xED31AC4A` is the dongle's own address** (confirmed: FNV-1a with sign-extended bytes
  over the dongle's eFuse bytes 5–12, read on the dongle). The record is: magic, keyboard address, dongle address,
  generator output, a word whose low byte is pipe 0's prefix.
- AON `0xB07100CC` = 2 (bit 0 clear), the path the port takes.
- The whole SmartRF start (4 Mbit/s, receive, channel 24) ran in 209 ms without a single timeout or repeat. The
  synthesizer values fall smoothly from 67 (channel 0) to 49 (channel 80).
- Setting the channel loads its calibration value into `0xB4040290` bits 6:0 (confirmed: 60 for channel 24).
- **`0x3130382A` is what an unclocked block reads** (confirmed): the RF blocks `0xB4030000`/`0xB4040000`/`0xB4060000`
  read it with the radio clock off and real values with it on. The SmartRF engine reads 0 instead, so it is clocked
  separately. This supports the reading of the keyboard's BLE block (2026-11-14 08:32) as unclocked.
- Next: decode the 20-byte packet and the acknowledgement offline (step 2 of the handover plan).

## 2026-11-14 (cont., afternoon) – the SmartRF link layer, and a connection in the emulator (offline)

Nothing was sent to the dongle or the keyboard. Static analysis of `srf_link_layer_device.c` (keyboard fw 1.13) and
`srf_link_layer_host.c` (dongle `0x0102`): both are state machines with a handler table indexed by the state (keyboard
`0x3000BB7C`, dongle `0x13013A40`); Ghidra had missed most handlers, which are only reached through these tables.

Findings ([hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)):
- **The engine is ESB-like:** the payload gets an address (32-bit base + 1-byte prefix), a length, a 2-bit PID and a
  24-bit CRC from the hardware; the RX registers for length, pipe, PID, CRC error and CRC are identified.
- **Payload byte 0 is a link-layer header:** type `0x10` control (opcodes 0–3: connect and disconnect, request and
  response), `0x11` pairing, `0x12` data, plus three flag bits.
- **The keyboard's first packet is the connect request:** opcode 0, the connection interval (100 000 ticks), the
  delay to the first event (65 000), a failure limit (16 events), the hop state (index 0, increment 5) and the channel
  map (indices 6, 20, 32). The host answers with opcode 1 in a 20-byte packet sent by software.
- **Pairing:** the host builds `pair_info` from the request; the fourth word is the XOR of the device address, the
  host address and the generator word (confirmed: `0xBA81855D`), and its low byte is the data pipe's prefix (`0x5D`).
- **Connections use base address `0xAFA0CFA9`** (the generator's first output, the same for every pair, since the
  generator is seeded with the fixed pairing hash), pipe 0, and hop with BLE's channel selection algorithm #1 over 37
  indices; index → RF channel ((i >> 1) + 1) · 4 at 4 Mbit/s.
- The engine has a compare timer (`0xA0200090`/`0xA02000A8`, status bit 14) that starts the connection events.
- Open: the PID rule (the dongle's code seems to answer with the previous packet's PID, while the keyboard requires
  its own); the timer's unit; whitening; the meaning of status bits 2, 4 and 6.

`tools/emu-vendor.py --srf-host` models the dongle's answers and the engine's timer and status register. The keyboard's
fw 1.13 connected (`SRF_EVENT_CONNECTED`) and kept the connection for 4924 events in 25 million instructions: one
empty data packet `52` per event, PIDs 0–3 in turn, channels 16, 68, 44, 16, 44, 44, 16, … (checked by hand against
the algorithm). Model choice: the host echoes the PID it received. A first version overwrote the status register from
the timer and lost a "transmit done"; the status bits are now set and cleared (write-one-to-clear) separately.
- Next: on hardware, with approval, the probe as a receiver on the connection address while the keyboard runs vendor
  firmware (step 3 of the handover plan); it should show the connect request on channel 4 and then the data packets on
  `0xAFA0CFA9`/`0x5D` on channels 16, 44 and 68.

## 2026-11-14 13:07–13:25 – the keyboard on vendor 1.13 again, and its connect requests on air

All steps approved by the user; Vial layout backup saved, cable secured.
- Offline first: `tools/abin.py select` on a flash image with RMK in bank A and bank A's first sector erased predicts
  bank B (vendor 1.13). The RMK image ends at `0x39000`, so RMK's storage at `0x70000` is not touched, and the vendor
  app only writes `0xEE000`–`0xFD000` (flash-map.md).
- 13:11 `tools/c87-console.py loader` (M4 0.4 → ROM loader), 13:12 `tools/xloader.py dump 0 0x100000
  work/xloader/flash-rmk04.bin` (SHA-256 `4940c020…bf21`, copy in `~/Documents/ctrl87-backup/`): the state before the
  switch, RMK 0.4 in bank A with the user's Vial settings, bank B equal to the original backup.
- A `write` in the same loader entry got no `HI`: **the keyboard's ROM also answers one session per entry**, and stage 2
  did not answer a new command after the dump either. Nothing was written.
- 13:14 **power-cycle with the switch** (USB out, switch off about 5 s, on, USB in): the keyboard booted RMK, so the
  switch cut the power and cleared boot mode 3 (safety.md, hardware.md).
- 13:14 `c87-console.py loader`, then `tools/xloader.py write 0x2000 work/xloader/ff-4k.bin --yes --reboot`: one
  sector of `0xFF`, verified; the keyboard came back as `36b0:2009` fw 1.13 (bank B). The user switched it to 2.4 GHz
  (Fn+4) on its battery and typed through the dongle.
- 13:16 dongle: `sudo tools/vendor-loader.py --dongle`, `tools/xloader.py run work/fwbuild/ctrl87-probe.bin` (probe 0.4,
  SHA-256 `d2bd0dfe…d230`), then `radio cal` and `radio rx 4 f5d7f4f2 0:5d 6:f4 90` while the user pressed keys and
  Fn+4 (output `work/probe-dongle-0.4-rx-1317.txt`); two short timed receives; a replug brought the dongle back, and
  typing through it worked again.

Findings ([hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)):
- **The probe's clock was 4× off on the dongle:** a receive the probe timed as 20 s took 5.0 s on the host clock, so the
  dongle runs at about 96 MHz in the loader, not the 24 MHz the probe assumed. All times are corrected below; the 12:37
  start took about 52 ms, not 209 ms. Probe 0.5 (offline, not yet run) measures `mtime` against USB frames.
- **The engine's timer counts microseconds:** the connection interval is 100 ms, the first event 65 ms after the
  response, and an empty reception ends after 65.5 ms (2^16 µs, status bit 18).
- **The keyboard's connect requests:** 11 066 received in 15 s, one every 1352 µs, pipe 0, PID 0, the payload as
  emulated except the hop index (10).
- Status bit 2 = CRC good, bit 1 = CRC bad; `0xA0200190` bit 0 is the sender's flag (`0xA020018C` bit 0), not a CRC
  flag; `0xA020005C` is the received CRC (`0x0073C1` for this request).
- Next: the probe as a host. It has to answer the connect request within the keyboard's receive window (the keyboard
  repeats every 1.35 ms) and then follow the connection; that answers the PID rule and shows the data packets of key
  presses. Needs transmitting from the probe (new code, offline first, then approval).

## 2026-11-14 13:32–13:45 – probe 0.6: the SmartRF host role (offline)

Nothing was sent to the keyboard or the dongle.
- **Receive timeout:** `0xA0200074` bits 23:8 are, by all evidence, the receive timeout in µs: the dongle's `0xFFFF`
  equals the 65.5 ms after which empty receptions ended on air, and the keyboard's `0xC8` (200 µs) fits its connect
  request every 1352 µs. A host must therefore answer within about 200 µs.
- The dongle's radio hooks only toggle three GPIOs (pins 8, 12, 13: transmit, receive, interrupt); probably timing
  probes, not an RF switch.
- `firmware/src/radio.rs`: transmission (`tx_start`, the vendor's `0x3000A7A0` + `0x3000A7CE`), `done_poll`,
  `set_rx_timeout`, and the hop state (`Hop`: CSA #1 remap and advance, `rf_channel`).
- **Probe 0.6, `radio host [S] [DELAY] [prev]`:** a blocking session that answers the connect request (20 bytes,
  opcode 1, pipe 0, PID 0, flag 0), switches to `0xAFA0CFA9`, follows the hops on the engine's µs timer (first event
  65 ms after the answer, then every 100 ms, an event counted as missed 10 ms after its time, the link given up after
  16 misses), answers each data packet with `12` (PID as received, or `prev`), listens 1 ms more on the event's channel
  for further packets, and logs everything to RAM (700 entries), printed after the session.
- **`tools/emu-vendor.py --srf-device`** models the keyboard for a host image. The probe's host self-test connected and
  answered 11 events in one emulated second on the right channels (44, 16, 44, 44, 16, 68, …), each answer about 120
  instructions after the packet (about 1.3 µs at 96 MHz). It is part of every probe build now.
- The probe image is 62 200 bytes of the 62 512 that stage 1 is known to load safely: there is little room left.
- Next, with approval: run `radio host` on the dongle while the keyboard (vendor 1.13, 2.4 GHz) is near; this answers
  the PID rule and shows key reports on air.

## 2026-11-14 13:46–13:52 – the keyboard connects to probe 0.6 on the dongle

Approved by the user. The keyboard ran vendor 1.13 in 2.4 GHz mode on its battery. Nothing was written to either flash.
- 13:46 `sudo tools/vendor-loader.py --dongle`, `tools/xloader.py run work/fwbuild/ctrl87-probe.bin` (probe 0.6, SHA-256
  `a38658f1…5df5`), then `radio cal` (it measured `mtime` at 95 997 660 Hz; the start took 56.7 ms) and `radio host 20`
  while the user typed; the log was read afterwards (`work/probe-dongle-0.6-host-1347.txt`). A replug brought the
  dongle back, and typing through it worked.
- **The keyboard connected to the probe and stayed connected** for the whole 20 s: connect response accepted, first
  event after 65 ms, then one event every ~100 ms on the CSA #1 channels, 202 data packets answered, 6 events missed.
- **PID rule answered:** answering with the received PID is accepted, and the keyboard counts its PID up.
- **Key reports seen on air:** `12 0B` + an 8-byte boot-keyboard report; idle keep-alives are `52`. With our empty
  answers, presses and releases came one per 100 ms event.
- `0xA02000A4` latches at the start of a packet; our answers started 20–37 µs after it and were all accepted.
- Channel 68 had all the misses and CRC errors.
- Details in [hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14).
- 13:56, reported by the user: after the session the keyboard did not work through the replugged real dongle until
  its power switch was turned off and on (and the dongle replugged again); then it worked fast and stable. So (a) a
  `radio host` session leaves the keyboard in a state it does not leave by itself (safety.md now says to power-cycle it),
  and (b) the real dongle gets low latency where our empty answers gave 100 ms steps.
- Next: what the real dongle puts into its answers or exchanges after the connection (latency, and probably the reason
  the keyboard did not recover); then SmartRF in our keyboard firmware (handover).

## 2026-11-14 14:00–14:25 – why the real dongle is fast: reports between events; probe 0.7 (offline)

Nothing was sent to the keyboard or the dongle. Details in
[hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14).
- **Confirmed (code):** the keyboard's `srf_send_data` (`0x30009CC4`) queues a report and raises link-layer event 5;
  in the connected state that transmits it at once on the current channel, unless the next event is within 171 µs,
  and retries until answered. The dongle restarts its reception on the event's channel after every answer and hops
  only on its own event timer, so it hears these reports at once. Probe 0.6 hopped 1 ms after each event's packet:
  that, not its empty answers, gave the 100 ms steps.
- **Confirmed (code):** what the dongle's answers carry: its answer queue is filled from its USB task (messages of type
  0, 1, 2) and by a disconnect request; the keyboard's event `0xF` handler stores byte 1 for type 0 (LED state,
  hypothesis), sends a disconnect request for type 1, and copies type 2 once. Nothing there changes the timing.
- **Confirmed (code):** the transport's 1 ms and 20 ms schedules are the connect and pair requests, limited to 20 000
  and 60 000 OS ticks (`0x2000BEA4` configuration); then `SRF_EVENT_CONNECTE_FAILED` and no more requests. With a 1 ms
  tick, 20 s (hypothesis); a candidate for why the keyboard did not come back to the replugged dongle after the 13:47
  session.
- **Emulated:** `tools/emu-vendor.py --srf-host-off` (new) makes the modelled dongle deaf for a while. fw 1.13 gave
  the link up, sent connect requests and reconnected at once when the host returned (after 10 s and after 185 s). The
  OS tick runs about 160 times slower than the engine timer in the emulator, so the 20 s window was not reached. A
  pitfall found on the way: without `--no-answer a0200000-a0210000` the emulator "answers" the SmartRF status
  register as polled while the keyboard retries, and the link layer derails (it looked like the keyboard went silent).
- **`--srf-device` sends key reports like the keyboard's code** (at once, between events, on the last event's
  channel) and prints the key latency. Probe 0.6 against it: mean 58 ms, max 166 ms. **Probe 0.7** stays on the
  event's channel until 1 ms before the next event: mean 181 µs, max 187 µs. The probe build now requires at least 4
  answered reports and a maximum latency under 10 ms. Probe 0.7 is 62 160 bytes (0.6: 62 200) of the 62 512; image
  SHA-256 `bc07aef0…842a`.
- Next, with approval: probe 0.7 on the dongle with the keyboard typing (as at 13:47), then power-cycle the keyboard;
  if it again does not come back, note how long the real dongle was away.

## 2026-11-14 14:26–14:27 – probe 0.7 on the dongle: reports between events confirmed on air

Approved by the user. The keyboard ran vendor 1.13 in 2.4 GHz mode; the user entered the dongle's loader
(`sudo tools/vendor-loader.py --dongle`), then `tools/xloader.py run work/fwbuild/ctrl87-probe.bin` (0.7, SHA-256
`bc07aef0…842a`) and `tools/c87-console.py --serial probe info "radio cal" "radio host 20" --log 45` while the user
typed (`work/probe-dongle-0.7-host-1426.txt`). Nothing was written to either flash.
- **All 29 key reports after the first event came between events** (11–97 ms after the event's packet, on its
  channel) and were answered at once; none waited for an event. This confirms the code reading on air.
- 192 events answered, 7 missed; bad receptions were spread over channels 16 and 68 (16 each) and 44 (4), so
  channel 68 is not singled out this time. Corrupted reports were retried and answered within about 2 ms.
- Afterwards the dongle was replugged after about 7 s and the keyboard power-cycled before typing; it worked. The
  recovery without the power cycle remains untested.
- What is typed during a `radio host` session never reaches the PC (the probe does not forward reports to USB).

## 2026-11-14 (cont., offline) – M3 0.7: the SmartRF device role (emulated)

Nothing was sent to the keyboard or the dongle. Details in
[hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14) ("The keyboard's radio
start" and "Our device role, emulated") and [firmware/README.md](../firmware/README.md#24-ghz-through-the-vendor-dongle-m3-08-09).
- **The keyboard's radio start (emulated):** fw 1.13 runs the dongle's SmartRF start twice, at 2 Mbit/s at boot and at
  4 Mbit/s when it enters 2.4 GHz mode, both on channel 24 in the transmit direction. It differs from the dongle in
  three places: the early step (8, 8) (`0x30002654`), the 200 µs receive timeout (`0x13031ABC`), and the output power
  from its own table (`0x13046A8C`, `0x1301B1DE`). At +9 dBm that sets `0xB0700028` bits 16:12 to 19, clears bits
  27:24 and sets bits 26 and 20 (`0x04113000` from 0); it writes nothing to `0xB070002C`. What `0xB0700028` controls
  is unknown (hypothesis: the PA supply). `radio.rs` has these values as `Board::Keyboard`.
- **`tools/compare-radio.py` has two modes now:** `dongle` (the probe, as before) and `keyboard`, which compares both
  start windows of a trace of ours with the vendor's 1.13 (bank A dump), write for write. The trace ranges now include
  `0xB0700028`. Result: M3 0.7's two starts equal the vendor's (92 040 writes each). An older trace without
  `0xB0700028` fails at write 92 016 of window 1, as expected.
- **The pairing record in the keyboard's KV store** (confirmed: `work/xloader/flash-1.bin`): `/srf/pair_info` is at
  `0xEE07F`, in EasyFlash `KV40` format, and holds the same 20 bytes as the dongle's. The record format and status
  bytes are in hardware.md.
- **M3 0.7** (`firmware/src/srf.rs`; `radio on|off` on the console) reads that record, connects to the dongle and sends
  the boot report of the held keys between events, as the vendor does. In `tools/emu-vendor.py --srf-host` (1 µs per
  instruction; the model checks neither channel nor timing; M3 at 24 MHz):
  - connected at instruction 2 228 315 (prefix `0x5D`, base `0xAFA0CFA9`) and hopped as the vendor (16, 68, 44, …);
  - 16 events and 14 test reports between events answered, with no failures, before the model went deaf at 3.8 s;
    from queueing to the answer took 663 µs on average (400 µs of it the model's delays);
  - the link was lost after 16 failed events (20 tries each), reconnected at the first request after 6.3 s, and 12
    more events followed by 8 M instructions.
  `tools/build-firmware.sh m3` now runs this and the start comparison.
- **Images:** M3 0.7 is 60 938 bytes in SRAM plus 10 104 bytes of `.xip`, ABIN SHA-256 `da97d826…1923`. The probe is
  62 264 of 62 512 bytes, SHA-256 `4c81e34e…16cf`. Its dongle comparison is still equal. Its emulated host-role latency
  went from 181/187 µs (mean/max) to 231/239 µs (hypothesis: the new cache instructions run in the emulator's
  instruction helper).
- **Open risks before a hardware test:**
  - the answer turnaround on silicon;
  - the `th.dcache.cpa`/`cipa` encodings (only `ipa` is proven, by `flash.rs`);
  - the polling loop's jitter under USB load at 160 MHz (in the emulator, event packets went out 0.7–2.2 ms late at
    24 MHz);
  - `radio on` blocks the loop for both calibrations (about 50 ms each on the dongle);
  - the channel map is fixed;
  - host data (LED state, a disconnect request) is only recorded;
  - no media keys over the radio, and no pairing;
  - the test forces GINTSTS to 0, so USB and radio activity together are not exercised.
- Next, with approval: M3 0.7 in bank A of the keyboard, connected to the vendor dongle ([handover.md](handover.md)).

## 2026-11-14 15:2x–15:40 – M3 0.7 on the keyboard with the real dongle: connects, but drifts out of sync

Approved by the user.
- **Wired mode first:** `sudo tools/vendor-loader.py` failed with "no hidraw node for interface 1 of 36b0:2009". In
  2.4 GHz mode (Fn+4) fw 1.13 does not enumerate on USB at all (no `36b0:2009` in `lsusb` or sysfs, nothing in the
  kernel log since 13:15). The user switched to wired mode with **Fn+5** ("wired mode with factory settings";
  [hardware.md](hardware.md#key-combinations-printed-quick-start-card)); then `vendor-loader.py` worked.
- **15:29:** `tools/xloader.py write 0x2000 work/fwbuild/ctrl87-m3-abin.bin --yes --reboot`: M3 0.7 (SHA-256
  `da97d826…1923`) into bank A, `0x2000`–`0x2D000`, verified by read-back (CRC-32 `0x4B0E514D`; log
  `work/xloader/20261114-152913-write.txt`). It came up as `1209:0001`: high speed, 160 MHz, polling loop about
  28 000 passes/s. RMK 0.4's image in bank A is overwritten; its storage at `0x70000` and bank B (vendor 1.13) are
  untouched.
- **`radio on` with the real dongle** (first time our firmware talks to it): the pairing record was read from the KV
  store (device `f810e6be`, host `ed31ac4a`, base `afa0cfa9`, prefix `5d`); connected after 4 requests. The dongle
  sends host data `00 01` once per connect (type 0, byte 1 = 1; probably the LED state, hypothesis). **So the answer
  turnaround and the cache instructions work on silicon** (confirmed: the dongle accepts our answers).
- **The link is unstable, in a regular cycle of about 8 s:** after each connect about 37–41 events are answered,
  interleaved with failures, then 16 fail in a row → link lost → 100–180 connect requests → connected again.
  Counters at `radio off`: connects 42, events 1313 ok 1390 failed (0 skipped), reports 86 at events 558 between
  (195 replaced), retries about 107 600, link losses 41, engine timeouts 0, latency mean 234 ms, max 2.66 s.
- **Typing through the dongle:** the text arrives, but laggy, in bursts, and some characters repeat many times. Most
  likely the PC's auto-repeat, because releases arrive hundreds of ms late (hypothesis), not true duplicates.
- **Leading hypothesis: timebase rate mismatch** (unconfirmed). The dongle's host transport (`0x3000AD4E`) schedules
  its events from `0xA0200094` + interval, so in practice it does not re-anchor on our packets. Our engine µs timer on
  the keyboard (under our 160 MHz clock set-up) may run about 100–150 ppm off, so we drift out of the dongle's window
  after a few seconds. On the dongle in the ROM loader, probe 0.4 measured the engine timer correct to about 6 ppm.
- `radio off` at about 15:40; the keyboard types over USB with M3 0.7.
- **Found afterwards (static):** two causes for the unstable link.
  - *No re-anchoring:* fw 1.13 sets each next event as read(`0xA0200094`) + 100 000 (`0x3000A6BC` → `0x3000A70C`),
    read after every transmit start and again after the answer; its events on air came every 100.06–100.32 ms, never
    exactly 100.00, so `0xA0200094` probably latches a transmit or receive moment and both sides re-anchor on every
    exchange (inference). M3 0.7 keeps a strict grid from the connect response, which falls out of step with the
    dongle; that fits the 8 s cycle. The timer-rate theory is not ruled out (measure against `mtime` and USB frames).
  - *PID reuse* (confirmed: `srf.rs`): `event_try` chooses the content on every try, so a keep-alive and a report can
    go out under the same PID (also between events after an unanswered event). The dongle (`0x3000A24E`) drops a
    packet whose PID equals the last accepted one but still answers it, and M3 then removes the report from its
    queue. A lost release makes the PC auto-repeat the key: the repeated characters.
- Next: re-anchor every event, one content per PID, a keep-alive first after each connect, and diagnostics (`radio
  timer`, `radio log`) ([handover.md](handover.md)).

## 2026-11-14 (cont., offline) – M3 0.8: re-anchoring, one content per PID, diagnostics

Nothing was sent to the keyboard or the dongle. Static details, with addresses, in
[hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14) ("Event timing,
re-anchoring and the PID rule").
- **Confirmed (code):** fw 1.13 sets each next event to `0xA0200094` + 100 000, read after the event's transmit start
  and again after the answer (transport event 13) or the final failure (event 14). A packet stays in flight unchanged,
  under the same PID, until it is answered, across failed events too. The PID is set to 0 at every connect and link
  loss. 21 transmissions per event.
- **Confirmed (code):** the dongle opens its receive window at its own event time, with nothing early, and listens on
  that channel until its next event. It re-anchors (`0x94` + interval) on every event packet (header bit 6) it answers,
  after its answer's transmit start. It drops the payload of a packet whose PID or CRC equals the last one's, but
  answers it.
- **On air (probe 0.6/0.7 logs, re-read):** fw 1.13's next event follows its **answered** transmission by 100 058–100 314
  µs, also when that was a resend, and intervals are never below 100 054 µs. So it anchors on its answered
  transmission, and `0xA0200094` latches the last transmit start (inference).
- **Why 0.7 failed (emulated, final model):** `tools/emu-vendor.py --srf-host` now models the dongle as its code
  reads: window `0:next`, re-timed by any bit-6 packet (tx anchor), 20 µs assumed latency for unanchored events, link
  lost after more than 16 missed events. Vendor 1.13 at 0.05 µs/instruction holds the link at 0 and ±150 ppm (55
  events answered, 0 missed). M3 0.7 loses it about every 3.7 s: 4 connects, 29 events answered, 53 missed, 3 losses
  in 12 s. The trigger is a repeated hop channel (44, 44): 0.7's next packet arrives about 20 µs before the dongle's
  event time, the dongle re-times on the old channel and stays one hop behind. So the model reproduces the failure
  and its mechanism, with a cycle about twice as fast as the hardware's 8 s. The PID bug is **not** shown offline:
  with 10 % answer loss 0.7 had 18 duplicate-PID drops, all same-payload retries, 0 lost key reports. The risk is
  real by the code, but rare with the self-test's typing.
- **M3 0.8** (`firmware/src/srf.rs`, `src/radio.rs`, `src/bin/m3/main.rs`):
  - next event = start of the event's last transmission + 100 000 + 150 µs (`EVENT_DELAY_US`). It uses its own
    transmit-start time and only logs `0x94`;
  - one content per PID, at events and between events;
  - a keep-alive first after each connect, with the PID at 0 as in fw 1.13;
  - an event packet answered between events re-anchors;
  - console: `radio log` (the last 64 events) and `radio timer` (engine timer and `mtime` against USB frames, in ppm);
    `radio` shows events per channel.
- **Emulated** (`--srf-time-scale 0.05`, about the silicon's loop timing):
  - `tools/build-firmware.sh m3` passes against the default model (window `0:next`, tx anchor): connected, 14 events
    and 12 reports between events answered before the dongle went deaf, the link lost after 16 events, reconnected,
    15 more events. Event packets came +158 to +454 µs after the model's event time. The two radio starts still equal
    vendor 1.13's (92 040 writes each).
  - Earlier interim model, every variant held the link with 49 of 49 events answered and all 42 test reports
    delivered: windows `0:1000` and `0:100000`, rx and tx anchors, turnaround 60 µs, `--srf-latch compare`, ±150 ppm,
    and losses of 10 % and 30 % each way, with no report lost to a duplicate-PID drop.
  - Only a strict-grid host (`--srf-host-anchor grid`) loses 0.8 (+150 µs and jitter per event). The dongle's code
    rules that out.
- **Images:** M3 0.8 is 64 266 bytes in SRAM (copy `0xFB60`) plus 13 224 bytes of `.xip`, ABIN `0x2C000` bytes (bank A
  `0x2000`–`0x2E000`), SHA-256 `a66627a6…e5f5`. M3 0.7 was 60 938 + 10 104. The radio console commands run through
  `xip::cold`; without that, the console's command state machine fell out of XIP into SRAM (about 11 KB).
- **Open risks:**
  - the 150 µs margin against the dongle's hop latency on silicon (if short, the first try is lost and the second
    re-anchors);
  - `0x94`'s meaning (the `latch` column of `radio log` will show it);
  - the timer rate (`radio timer`);
  - after a failed event 0.8 retries the in-flight packet continuously between events, as fw 1.13 does;
  - an event packet without bit 6 (a report still in flight from between events) does not re-anchor the dongle.
- Next, with approval: flash M3 0.8 and check `radio log` and `radio timer` ([handover.md](handover.md)).

## 2026-11-15 05:57 – M3 0.8 on the keyboard with the real dongle: the link holds

Approved by the user for this session: enter the loader, write M3 0.8 to bank A, and the radio commands below. Nothing
else was sent to the keyboard or the dongle. Console logs in `work/console/20261115-0557*`.
- **Commands** (2026-11-15, CET): image SHA-256 checked first (`a66627a6…e5f5`); 05:57:15 `tools/c87-console.py
  loader` (from M3 0.7, radio off); 05:57:18 `tools/xloader.py write 0x2000 work/fwbuild/ctrl87-m3-abin.bin --yes
  --reboot`; 05:57:29 `info`; 05:57:30 `"radio on" --log 5`; 05:57:35 `"radio timer"`; wait 10 s; 05:57:46 `"radio
  log"`; 05:57:50 `"radio"`. The radio was left on.
- **Write:** log `work/xloader/20261115-055719-write.txt`, `0x2000+0x2c000`, CRC-32 `0xDF0BDBB8`, read back: `verify
  OK: 0x2000..0x2e000 matches (SHA-256 a66627a6eb4158f80efda1d9277bfa95ced7980f821a35adc380c06e592ae5f5)`. The
  keyboard re-enumerated as `1209:0001`; `info`: `M3 0.8; sysclk 160000000 Hz`.
- **Polling loop:** 20 370 passes/s (7854 cycles per pass) with the radio on, against about 28 000 at 0.7 with the
  radio off. Inference: the retries' busy-waits.
- **Connect:** pairing record read as at 0.7; connected after 3 requests.
- **`radio timer`** (verbatim):
  ```
  radio timer: 1000125 us of USB frames; engine timer 1000107 us (-17 ppm), mtime 160015632 ticks at 160000799 Hz (-32 ppm); engine against mtime +14 ppm
  ```
- **`radio`** after about 20 s (verbatim):
  ```
  radio on: Connected, channel 16, 0 reports queued; pairing record: device f810e6be, host ed31ac4a, base afa0cfa9, prefix 5d
    connects 1, requests 3, events 205 ok 0 failed (0 skipped), reports 0 at events 0 between (0 replaced), retries 312, link losses 0, windows over 0, engine timeouts 0, latency mean 0 us max 0 us, host data 1; last host data: 00 01
    events per channel (ok/failed): ch 16 (index 6) 73/0 ch 44 (index 20) 72/0 ch 68 (index 32) 60/0
  ```
- **`radio log`** (167 entries, the last 64 shown): all 64 `E` (no `F`, `B`, `S`); tries 2 in 30, tries 3 in 34,
  never 1; `latch` +4 or +5 µs throughout; `answer` +79 to +82 µs; `late` mostly 26–39 µs (median 32), outliers
  84, 123–138 and 312–325 µs; `anchor` +711..714 (28), +433..436 (17), +118..121 (10), +396/397 (4).
- **Confirmed (silicon):** `0xA0200094` latches the transmit start (`latch` +4/+5 µs); the earlier inference holds.
- **Finding (observed):** the first try of an event is never answered. The answered try is the 2nd (+433..435 µs,
  mostly channel 16) or the 3rd (+711..714 µs, channels 44 and 68), a few at +118..121. So `EVENT_DELAY_US = 150` is
  too short for the dongle's hop. Inference: its hop plus synthesizer settling takes longer than about 180 µs after its
  event time, and longer on some channels. The link still holds because both sides re-anchor on the answered try.
  Candidate fix: about 750 µs (not built).
- **Untested at 05:57:** key reports over the radio; typed at 05:58–06:03 (below).

## 2026-11-15 06:03 – typing through the dongle with M3 0.8

Approved: `tools/c87-console.py "radio"` and `"radio log"` only (logs `work/console/20261115-060343-radio*.txt`); the
radio stays on.
- **The user's report (subjective):** "very responsive, none of the earlier problems, works as well as the factory
  firmware over the dongle". Distance not tested: the USB cable was still plugged in.
- **Confirmed (counters, 06:03:43, verbatim):**
  ```
  radio on: Connected, channel 68, 0 reports queued; pairing record: device f810e6be, host ed31ac4a, base afa0cfa9, prefix 5d
    connects 1, requests 3, events 3713 ok 0 failed (0 skipped), reports 25 at events 1293 between (0 replaced), retries 6886, link losses 0, windows over 0, engine timeouts 0, latency mean 274 us max 1589 us, host data 1; last host data: 00 01
    events per channel (ok/failed): ch 16 (index 6) 1305/0 ch 44 (index 20) 1304/0 ch 68 (index 32) 1104/0
  ```
  So about 6 min with 0 failed events, 0 link losses, one connect; 1318 key reports, 98 % between events; latency mean
  274 µs, max 1.6 ms (0.7: mean 234 ms, max 2.66 s). `radio log` (3721 entries, last 64): all `E`, tries 2 in 38, 3 in
  26: the first try is still never answered (`EVENT_DELAY_US`).
- **Daily use, from the code (static):**
  - the radio never starts by itself: `RADIO_ON` is `false` at boot (`firmware/src/bin/m3/main.rs:58`) and is set only
    by `radio_on()` (`:98`), called from the console's `radio on` (`:284`) and the emulator's self-test (`:551`, only
    when `SRF_SELFTEST` is poked). After any reset or power cycle the keyboard types over USB until `radio on` again;
  - after a link loss (16 failed events in a row, `srf.rs:55`, `:684–691`) it reconnects by itself (`connect()`, a new
    20 s window, `srf.rs:61`, `:515–521`). If no answer comes in 20 s it reports `ConnectFailed` and stops
    (`srf.rs:526–531`); the next key press calls `wake` (`main.rs:530–534`, `srf.rs:483–487`), which connects again;
  - while the radio is on, both USB HID interfaces send empty reports (`hid_on`, `main.rs:584`) and a key press does
    not request USB remote wake-up (`main.rs:520`); USB stays up for the console. Media keys go only over USB
    (`main.rs:7–9`), so they do nothing while the radio is on. `radio off` (`main.rs:103`) returns typing to USB.
  - Whether unplugging the cable resets the chip (and so turns the radio off) is not known: the keyboard runs from its
    battery (inference: it keeps running).

## 2026-11-15 (offline) – M3 0.9: event delay and try diagnostics

Nothing was sent to the keyboard or the dongle. Inputs: `work/console/20261115-055729-radio-log.txt` and
`20261115-060343-radio-log.txt` (M3 0.8, 64 `radio log` entries each).
- **Arithmetic (from the logs):** in every one of the 126 `E` entries that follow an `E` entry, `due` = the previous
  entry's anchor (`due` + `late` + `anchor`) + 100 000 + 150, as the code says. The dongle's event time is taken as
  D = previous anchor + previous `answer` (79–82 µs) + 100 000: the dongle re-anchors on `0x94` after its own
  transmit start, and our `0xA4` latches after its preamble and address, so the true D is a few µs earlier. A try's
  time after D is r = 150 + `late` (+ the try's offset) − previous `answer`. A timed-out retry takes about 279 µs
  (`anchor` +433 → +711 and +118 → +397), so the 2nd try of a 3-try event was at the answered time − 279.
- **Per channel (r in µs after D; observed):**
  - ch 16 (45 events): try 1 failed at 96–435; try 2 answered in 44 (224–556); one try 2 failed (230), its try 3
    answered (509);
  - ch 44 (43 events): try 1 failed at 98–382; try 2 answered in 10, failed in 33 (227–556); tries 3 answered;
  - ch 68 (38 events): try 1 failed at 97–396; try 2 answered in 14, failed in 24 (228–545); tries 3 answered.
  Every try later than r = 556 (51 third tries on channels 44 and 68, 591–835) was answered; the earliest answered try
  was at 216. Answered and unanswered tries overlap between 216 and 556 on every channel.
- **Not a fixed hop time (inference):** first tries failed at r 380–435 too (when `late` was about 310), while second
  tries at r about 220–235 were often answered. First tries before r ≈ 104 took 433 µs (our 200 µs window timed out);
  later first tries took about 118 µs, about the time a received answer ends (`answer` +80 plus the packet), which fits
  a reception that we rejected (CRC, PID or type; the log could not tell). After a 433 µs first try, the 2nd try at
  r ≈ 535 failed on channels 44 and 68 in 31 of 33 events, while after a 118 µs first try (with `late` < 60) the 2nd
  try at r 216–235 succeeded in 26 of 32 (ch 16 17/18, ch 44 7/11, ch 68 2/3). So the event delay may not be the
  only cause.
- **M3 0.9** (`firmware/src/srf.rs`, `firmware/src/bin/m3/main.rs`; built, emulator only):
  - the event delay is a field of `srf::Device` (`event_delay`, `set_event_delay`, 0–`EVENT_DELAY_MAX_US` = 20 000),
    default `EVENT_DELAY_US` = **850 µs** (was 150): the first try then goes 876–900 µs after anchor + interval
    (`late` 26–50), r ≈ 796–820, in the range where all 51 later tries were answered and 240 µs after the last
    unanswered try seen. Console `radio delay [US]` shows or sets it (not stored). Above about 1000 µs the
    between-events window would reach past the dongle's hop;
  - each data packet transmission is classified (`srf::Try`): `ok`, `tx-timeout`, `rx-timeout` (status bit 18),
    `rx-engine-timeout`, `crc` (status bit 1), `invalid` (the last status kept), `pipe`, `type`, `pid` (counted by
    received minus sent PID). Counts for all transmissions and for an event's first only (`srf::TryStats`, kept out of
    `Stats`, which the polling loop copies every pass) are a new line of `radio`; each `radio log` entry shows its
    event's first try (`first: rx-timeout`, `first: pid(got 2)`, …). `LogEntry` stays 16 bytes: `latch` is now an
    `i8` (saturated at ±127; it read +4/+5 on silicon);
  - `VERSION` "M3 0.9". `tools/build-firmware.sh m3` passed: image `work/fwbuild/ctrl87-m3-abin.bin`, `0x2C000` bytes
    (bank A `0x2000`–`0x2E000`, as 0.8), SHA-256 `c6bbcc345b768ea8040314b6b76610c20177d00dfab5cad67c1592b9328c63e8`;
    `.xip` 14768, `.text` 52784, `.rodata` 8632, `.data` 3584, `.bss` 164 bytes; radio link check passed (0 retries
    before the modelled dongle went deaf); the radio starts still equal the vendor's write for write. The modelled
    dongle saw the first event-start packets +839 to +1073 µs after its event time (mean +892).
- **To check on the keyboard (needs approval):** flash 0.9, `radio on`, then `radio` and `radio log`: whether first
  tries are now `ok`, and if not, why (`first:`); `radio delay N` to try other delays without flashing.

## 2026-11-15 (offline) – report types over SmartRF, the vendor's mode switching; M3 0.9: radio at start-up, Fn+4/Fn+5, media keys

Nothing was sent to the keyboard or the dongle. Static analysis of fw 1.13 (`work/ghidra`, `work/out/kbd113_sram.asm`,
`app113_flash.asm`) and dongle `0x0102` (`work/out/dongle0102_*.asm`, the image's report descriptor); details with
addresses in [hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14) ("Reports over
the link") and [hardware.md](hardware.md#key-combinations-printed-quick-start-card) ("How fw 1.13 selects and switches
the work mode").
- **Report types (confirmed: code of both sides):** after the header `12`, byte 1 is the type: `0B` boot report,
  `0C` NKRO (16 bytes: modifiers + usages `0x00`–`0x77`), `0D` mouse, `0E` consumer usage (16-bit little-endian), `0F`
  system control, `AA` vendor (32 bytes), `A7` a 1-byte heartbeat the dongle drops. The dongle's dispatcher
  `0x1300BEDC` sends `0B` to interface 0 and `0C`/`0D`/`0E`/`0F` to interface 2 as report IDs 6/2/4/3; its consumer
  report takes usages 1–`0x2A0`, so all Fn-layer media keys pass. fw 1.13 in the emulator, with its report state
  poked, sent nothing (only its key-event paths call the flush), so this was not checked dynamically.
- **Disconnect (confirmed: code of both sides):** `10 02 00 00 00` from the keyboard (`0x13031532`), answered
  `10 03 00 00 00` by the dongle (`0x3000A402` → `0x13011962`), which then raises transport event 9 (not followed).
- **Mode switching in fw 1.13 (confirmed: code):** `Switch_Mode` (KV, 3 bytes: mode, BLE channel, previous mode) is
  read at power-up; Esc held = USB without storing; Fn+1–5 = vendor functions `0x34`–`0x38` → requests →
  `0x13029DFC`: BLE 1–3, 2.4 GHz, USB; a change is stored and followed by `0x1301AC4C` (a restart; strong
  inference). USB plug/unplug does not change the mode; pin 2 (probably USB/charger power) and pin 25 feed only the
  charge state. The stored mode is USB in every dump (`00 00 01`) and most likely still is, so M3 does not use it.
- **M3 0.9, continued** (`firmware/src/srf.rs`, `firmware/src/bin/m3/main.rs`, `firmware/src/keymap.rs`; built,
  emulator only):
  - `srf::Report` (`Keyboard([u8; 8])` → `12 0B` + 8 bytes, `Consumer(u16)` → `12 0E` + the usage); a full queue
    replaces the newest entry of the same kind. The scan queues the consumer usage on every change, as the boot report.
  - One key output, RAM only: `RADIO_OUTPUT` (key reports over the radio, USB HID empty) apart from `RADIO_ON` (radio
    running). Start-up: `switch_output(radio)` after the Esc check and the clock switch, before `run_session` (the USB
    pull-up): the radio if `PairInfo::from_kv` finds the record, else USB. Fn+4 (`VENDOR_OUTPUT_RADIO` `0x37`) /
    `radio on` and Fn+5 (`VENDOR_OUTPUT_USB` `0x38`) / `radio off` switch at runtime; the current output again does
    nothing. To USB: releases (keyboard and consumer) queued, then `Device::close`: the queue drains, the disconnect
    request goes out, the answer (type `0x10`, opcode 3, PID not checked) or 300 ms or a link that is not up ends it
    with `Event::Closed`, and the radio goes off. `radio`/`info` show `output: … (since …)`.
  - Self-test: `SRF_SELFTEST` = 1 keeps a radio started at start-up (no second start), every third test press is the
    consumer usage `0xE9`; 3 switches to USB like Fn+5. `tools/emu-vendor.py --srf-host` prints the accepted payload
    types; `tools/build-firmware.sh m3` adds `--poke <SRF_SELFTEST>=3@95000000` and requires at least 2 `0x0e`, the
    switch and `radio: closed, disconnect answered`.
  - **`tools/build-firmware.sh m3` passed:** `work/fwbuild/ctrl87-m3-abin.bin`, `0x2C000` bytes (bank A
    `0x2000`–`0x2E000`), SHA-256 `d78fc79cf1faf50255c2b09fc39fff4e881e811736f147e00be44166791aa4e7`; `.xip` 14928,
    `.text` 54664, `.rodata` 9036, `.data` 3616, `.bss` 168 bytes. Smoke test (erased flash): `output: stays USB
    (start-up): no /srf/pair_info record …`, settled in the USB polling loop. Radio link: `output: radio (start-up)`;
    14 events and 12 test reports between events before the modelled dongle went deaf; link lost, connected again,
    5 more events; payload types `0x0b 22, 0x0e 11`; `output: USB (self-test)`, then `radio: closed, disconnect
    answered` (host: `disconnects 1`). The two radio starts still equal the vendor's write for write.
- **To check on the keyboard (needs approval):** flash 0.9; after the start `radio` shows `output: radio (since
  start-up)` and typing works through the dongle without `radio on`; Fn+F10–F12 (mute, volume) work through the
  dongle; Fn+5 types over USB (and the dongle stops), Fn+4 back.

## 2026-11-15 06:39–06:50 – M3 0.9 on the keyboard: radio at start-up, Fn+4/Fn+5, media keys; the dongle's PID lag

Approved by the user (each flash separately).
- **06:39, 0.9 (`d78fc79c…a4e7`):** `tools/c87-console.py loader`, then `tools/xloader.py write 0x2000
  work/fwbuild/ctrl87-m3-abin.bin --yes --reboot`; verify OK `0x2000..0x2E000`. It came up as `1209:0001`, `M3 0.9`,
  `output: radio (start-up)`, connected after 3 requests without `radio on`; polling loop 30 670 passes/s with the
  radio on (0.8 with 150 µs: 20 370). Console logs `work/console/20261115-0639*`–`0645*`.
- **The user tested (confirmed):** Fn+F10–F12 media keys work through the dongle; Fn+5 types over USB (`output: USB
  (Fn+5)`, then `radio: closed, disconnect answered; radio off`); Fn+4 goes back to the radio (connected after 4
  requests). Done twice, 0 failed events.
- **The try diagnostics showed the PID lag (confirmed: hardware and dongle code):** first tries were either
  `rx-timeout` (62 of 132) or `pid` with received − sent = +3 (70 of 132), and *every* data packet had exactly one
  `pid` (+3) answer followed by an `ok` on the retransmission. The dongle transmits its answer with its stored PID
  (`0x3000A33C`–`0x3000A344`) and stores the received PID only afterwards (`0x3000A3A8`–`0x3000A3C8`), so a new
  packet's answer carries the previous PID; the `ok` on the retransmission shows the first had arrived. So the
  150 → 850 µs change did not cause the earlier 2nd/3rd tries; this did. fw 1.13's check (`0x30009D28`) also wants
  equality (inference: it pays the same second transmission). Fix `2d74ba4`: accept the previous PID too
  (`Try::OkPrevious`, `ok-previous-pid`).
- **06:48, 0.9 with the fix (`641ae0c0…e015`):** flashed the same way, verify OK. 650 events, 0 failed; first tries
  `ok-previous-pid` 394, `rx-timeout` 256, no other result; retries 259 (0.4 per event, was about 1.5–2.5).
- **The remaining first-try `rx-timeout`s depend on the channel, not the delay:** per 64 events with `radio delay`
  400, 850 and 2000 µs (the due times moved by the delay, so it took effect): channel 16 16–19 of about 23 events,
  channel 44 5–6 of 23, channel 68 2–4 of 18, nearly identical at every delay. The retransmission about 277 µs later
  is answered. Hypothesis: interference or a weak synthesizer setting on channel 16 (it also had many CRC errors on
  2026-11-14 at 14:26); not timing. The delay stays at 850 µs.
- Open: why channel 16's first try is not heard; whether fw 1.13 pays the PID lag on air; the emulator's `--srf-host`
  and probe `radio host` answer with the received PID, not the dongle's previous one.

## 2026-11-15 06:55–07:10 – first-try misses follow the hop, not channel 16; tuning ahead; emulator PID lag

- **Offline, from the 06:48–06:50 logs:** sorted by the hop before the event, first tries went unanswered after
  16 → 44 in 21 of 21 events, 44 → 16 in 61 of 76, 16 → 68 11 of 69, 68 → 16 1 of 13, 68 → 44 0 of 62. So it is
  the jump between RF channels 16 and 44, at any event delay. Hypothesis: our synthesizer, set right before the
  first packet, settles slowly on that jump.
- **`c4283b6`:** the synthesizer is set to the next event's channel when the between-events window closes (about
  1.8 ms before the first packet); `radio tune [on|off]` to compare. **`3af07d3`:** `--srf-host` answers with the
  dongle's stored (previous) PID; M3 passes the build check (58 such answers, 2 harmless keep-alive drops); vendor
  1.13 in the model keeps the link and retransmits each packet once, about 46 µs later (so fw 1.13 pays the PID lag
  too, cheaply; inference from the model).
- **07:03, flashed with approval** (`d5207fa6…dc80`, verify OK, log `work/xloader/20261115-070306-write.txt`). A/B in
  20 s windows (`work/console/*-tune-ab.txt`), about 200 events each:

  | `radio tune` | first try missed | events failed |
  |---|---|---|
  | on | 103 (52 %), 111 (56 %) | 16, 18 |
  | off | 156 (78 %), 153 (77 %) | 12, 18 |

  Tuning ahead helps the first try consistently. But in both modes the conditions were much worse than at 06:48
  (then 40 % first-try misses and 0 failed events in 650, now 77 % with tune off and about 8 % failed events, no link
  loss); failed events now show 21 unanswered tries over about 7.7 ms, then an answer between events. Hypothesis:
  more 2.4 GHz traffic in the room this morning. Kept: tune on (default).
- Open: what changed between 06:48 and 07:05 (listen on the channels with the probe; the user's Wi-Fi); whether the
  16 ↔ 44 effect is ours (synthesizer) or the dongle's.

## 2026-11-15 (offline) – M3 idle sleep finished: review, fw 1.13's idle, emulator check

- **Review of the WIP `a6f88f80`:** complete and consistent with its docs (`power.rs`, `rt::sleep_until`,
  `srf::Device::next_deadline`, `wfi` in `emu-vendor.py`). One change (`dd2540c`): after the between-events window
  closed and tuning ahead was done, `next_deadline` returned a past time, so the loop busy-polled the last 1.3 ms
  before every event (about 1.3 % of the time); it now wakes 300 µs before the event.
- **How fw 1.13 idles** (static): its idle hook `0x1301A704` (registered at `0x1301AC24` through `0x1302F32C`)
  disables interrupts, sums a list at `gp+484` (probably wake locks, inference), and if that is non-zero restores
  `mstatus` and executes `wfi` (`0x1301A730`), which its 1 kHz OS tick (interrupt 7) ends. Otherwise it takes a
  deeper path (`0x1301A750`, not followed); `0x1301A9B8` writes a resume address (`0x10002180` | bit 31) to
  `0xB071002C` (the base `*(gp-1060)`, which `0x130021E0` uses for `0xB07100B8`) before its `wfi` (`0x1301AA08`).
  The three `wfi` sites are `0x130021E8` (regulator change), `0x1301A730` and `0x1301AA08`. Our sleep is the light
  one, with `mstatus.MIE` = 0 (as the PMU wait, which woke on interrupt 11 on silicon; a machine-timer wake-up with
  `MIE` = 0 is not yet tested on silicon). CSR `0x7E1` (the vendor's reset path sets bit 2) reads `0x14` under our
  firmware (`info` in `work/console/`), so `wfi` runs in the same CPU mode as the vendor's tick-woken idle (inference:
  bits 3:2 would select T-Head's low-power mode).
- **`build-firmware.sh m3` passed** and now requires time slept in `wfi`: 2512 sleeps, 43.5 M of 100 M emulated
  instructions in `wfi` (the run includes start-up, two radio starts and the dongle's deaf period); radio link check
  and radio comparison as before; first event packets +857 to +1123 µs after the modelled dongle's event time (the WIP
  build: +878 to +1051). Image `0x2D000` bytes (bank A `0x2000`–`0x2F000`), SHA-256 `3aea5969…c723`.

## 2026-11-15 10:52–10:57 – the idle sleep on the keyboard

- **Before** (M3 0.9 tune ahead, `info`/`radio`): 6690 events ok, 2 failed; loop 31 530 passes/s with USB active.
- **10:52, flashed with approval** (`3aea5969…c723`, verify OK, log `work/xloader/20261115-105238-write.txt`). After
  the start `power` showed `auto`, 88 017 passes in the start-up wait, then `USB host active`; no CLIC interrupt
  enabled; radio timer rate 160 018 `mtime` ticks per ms (measured, nominal 160 000).
- **`power test 10` (cable in):** 9950 sleeps in 10 s, early wake-ups 0, latest wake-up 0 µs after its time
  (**confirmed: the machine timer ends `wfi` with `mstatus.MIE` = 0 on silicon**); 65.3 % of the first 504 ms in
  `wfi`; the console worked throughout; `power: test over, back to auto`; radio 269 events, 0 failed.
- **Cable out about 64 s (`power auto`), the user typing and using media keys:** the log shows `usb: suspend` at the
  unplug (**confirmed: pulling the cable looks like a suspend**) and `suspend`, `bus reset` ×2 at the replug. Sleeps
  went from 9950 to 73 736 (about one per ms), 33.4 % of the 124.6 s since the previous status in `wfi`, i.e. about
  65 % while unplugged (inference: the rest of the window was awake with USB active). Radio since the flash: 1501
  events ok, 0 failed, 3 reports at events and 536 between, latency mean 125 µs, max 746 µs. The user: no
  difference while typing, media keys work.
- **Where the awake time goes** (inference from the code): `matrix::scan` busy-waits `SETTLE_US` = 15 µs for each of
  16 columns, about 240 µs per 1 ms scan, plus a pass of about 32 µs (5074 cycles). A sleep during those waits, a
  shorter settle, or the `kscan` hardware would raise the share in `wfi`.
- Open: the battery saving itself (needs the battery voltage ADC), and the current at 160 MHz in `wfi`.

## 2026-11-15 (offline) – the battery voltage ADC of fw 1.13 (static)

Nothing was sent to the keyboard or the dongle. Details and a read recipe in
[hardware.md](hardware.md#battery-voltage-adc-fw-113-static-2026-11-15).

- **The battery is measured by a SAR ADC at `0xB0300000`** with a result FIFO at `0xA8000000` (confirmed by the driver
  `0x1301AC96` / `0x13010AE2` and the log string "[SAR DRV]sar cal failed, already caled"). Clock ID `0x19` (crystal,
  ÷2), interrupt 52 registered but unused (the vendor polls). `0xB5000000` `+0x38`–`+0x44` are switched with it
  (hypothesis: analog enables); this answers the old "possibly ADC/charger" note on `0xB5000000`.
- **Battery channel:** slot descriptor `0x10F8` = input 8 against `0xF`, single-ended, 3 conversions, the first dropped.
  No pad or pinmux set-up, so an internal input (inference: `VBAT`).
- **Conversion (confirmed from the code):** mV = (s1 + s2)·Vref >> 11, i.e. code × Vref × 4 / 4096, Vref = 1800 + a signed
  6-bit eFuse trim (bytes `0x1D`/`0x1E`). The 1/4 scale is an inference (internal divider). Before the first reading
  the driver self-calibrates once per power-up on input 6 (expected codes 24/25 and 1/25 of full scale) and writes
  gain (Q11) and offset to SAR `+0x0C`.
- **Percent:** a trimmed mean of 10 (after start-up) or 15 samples through a 29-band table, 100 % from 3934 mV, 1 %
  from 3115 mV. Sampling about every 200 ms, a new percentage about every 3 s; the shown value moves by at most 1 % per
  about 30 s (down on battery, up while charging); "full" (pin 25 low) at 100 % stops sampling. The percentage
  is saved in settings record 11 (`0xFB000`), which answers that record's meaning in [flash-map.md](flash-map.md).
- **Nothing else uses this ADC** in fw 1.13: no NTC, no motor current. The SAR is shut down on "enter sleep" /
  "enter deepsleep" and re-initialised (and recalibrated) at the next reading.
- Next: a read-only `battery` console command in our firmware (Phase B), then logging the voltage with the cable out
  to compare `power off` with `power auto`.

## 2026-11-15 (offline) – M3 0.10: battery voltage and a history in RAM

Nothing was sent to the keyboard or the dongle; built and checked in the emulators only.

- **`src/battery.rs`** (library): fw 1.13's battery reading as decoded
  ([hardware.md](hardware.md#battery-voltage-adc-fw-113-static-2026-11-15)): clock ID `0x19` through the existing clock
  helpers (`clock::sar_clock_on`: crystal, ÷2, gate with bit 30), the `0xB5000038`–`0x44` steps and the SAR/FIFO init
  in the vendor's order, Vref = 1800 mV + the eFuse trim (`soc::efuse_read` of bytes `0x1D`/`0x1E`), the vendor's
  self-calibration (integer arithmetic, rounded like the vendor's double), and the reading (three conversions of input
  8, the first dropped, mV = (s1 + s2)·Vref >> 11). Every run is bounded (2 ms on `mtime`; `Timeout`, `Stuck`,
  `Count`). Deviations: a calibration with the means out of order is not written (`Order`), and the reference switches
  go back to 0 after a failed run. The vendor's percentage table is in `battery::percent` (its exact bands and slopes).
  Pins 2 and 25 become GPIO inputs exactly as in fw 1.13's main init (`gpio_mode(2, 2)`, `gpio_mode(25, 3)`, via the
  new `soc::gpio_mode_input`); its pad bit 15 and wake-up interrupt on pin 2 are left out.
- **M3 0.10** (`src/bin/m3/battery.rs`): `battery` (one reading with codes, vendor %, time taken, reference, trim,
  calibration, pins 2/25, history state) and `battery history [clear]`; the history takes an entry every 60 s from the
  polling loop's first pass (mean of 4 readings; time since start-up, power mode, share of time in `wfi` since the entry
  before, USB state, key output, pins), 1024 entries (17 h, 12 KiB in `.bss`). Readings wait for the radio: only when
  `next_deadline` is at least 5 ms away. RMK is unchanged (SRAM is tight there; M3 only).
- **The keyboard's eFuse** (bytes `0x1D` = `0x09`, `0x1E` = `0x06`, read by our console on 2026-11-13) gives trim −4, so
  Vref = 1796 mV (computed; confirmed only in the emulator, which uses those bytes).
- **Emulator:** `tools/emu-firmware.py` now models the SAR ADC and its FIFO; `build-firmware.sh m3` requires the first
  history entry to read 3919 mV with gain 2085 and offset −39 (calibration codes 3900/200, battery code 2230, a junk
  first conversion and a tag in bits 15:12 that must be ignored). One reading cost about 384 emulated instructions
  (16 µs at the emulator's 24 MHz `mtime`, about 2.4 µs of CPU at 160 MHz), the set-up with calibration about 2540; the
  conversion time itself is unknown until the keyboard runs it (inference: about 100–150 µs for three). In
  `emu-vendor.py` (SAR not modelled) the readings fail with `Stuck` and the radio link, sleep and SmartRF comparison
  checks still pass. `build-firmware.sh rmk` passes unchanged.
- `mcycle` in the emulator follows the host's clock (about 100 000 cycles between two reads three instructions apart),
  so timeouts on `mcycle` (`soc::wait_until`) end at once there; the battery code times with `mtime`.
- Image `0x2D000` bytes (bank A `0x2000`–`0x2F000`), SHA-256 `6dff489eaac5d23c7cfa47d6b7f717f491c5c4075af56bf0ab93e454e0446140`.
- Next: on the keyboard (approval needed), `battery` with the cable in, then the drain with `power off` and `power auto`
  ([handover.md](handover.md)).

## 2026-11-15 11:32 – M3 0.10 on the keyboard: battery readings with the cable in

Flashed with the user's approval at 11:32 (verify OK, SHA-256 `6dff489e…6140`, log
`work/xloader/20261115-113159-write.txt`). Cable in, radio on.

- **Start-up log:** `battery: 4659 mV (4 of 4 readings), history started; vref 1796 mV (eFuse trim -4), calibration gain
  1973/2048 offset 59 (means 4020 and 109, expected 3931 and 162), set-up 196 us; one reading 130 us`.
- **`battery`:** `4651 mV, 100 % … codes 0x0a57 0x0a5d 0x0a5b (the first is dropped); 130 us`, later `4646 mV … codes
  0x0a58 0x0a58 0x0a5a; 131 us`; `pins: 2 = 1, 25 = 0`.
- **History:** entry 0 at 0 s 4659 mV `usb none`, entry 1 at 60 s 4645 mV `usb active`, pins `10`, 4 of 4 readings each;
  65 deferrals for the radio, 0 failed readings.
- **Radio unaffected:** 110 events ok, 0 failed, 0 link losses. Polling loop 27 660 passes/s.
- **Confirmed on silicon:** the recipe works as decoded (FIFO empty bit, done bit, exact sample counts, 12-bit codes
  with 0 in bits 15:12), Vref 1796 mV, the calibration means (the raw ADC spans about 3.8 % more codes than ideal),
  130 µs per reading (three conversions, slot time 400), 196 µs set-up. The 2 ms timeout has a wide margin.
- **Open: 4.65 V is above any Li-ion cell.** Hypotheses ([hardware.md](hardware.md#on-silicon-m3-010-2026-11-15-1132-cable-in)):
  (a) with USB in, input 8 sees a power-path node (VBUS minus about 0.35 V), not the cell; (b) the 1/4 scale is wrong,
  which the vendor's table argues against (its bands only look like a Li-ion curve in mV). The decisive test is a
  reading with the cable out (next, by the user).
- **The loop rate (static look):** 27 660 passes/s now against 31 530 measured before (M3 0.9 tune ahead, `c4283b6`,
  before the idle sleep) is about 4.5 µs (about 720 cycles) more per pass. The battery poll on its usual path (no
  entry due) is about 25 instructions in the inlined loop (`0x300093E4`–`0x30009438` of this image): one `mtime` read
  (three CLINT loads), a critical section, a `RefCell` check and a 64-bit compare. That is roughly 100 cycles or less,
  under 2 % of a pass, so it cannot explain 12 % (inference). The comparison also spans the idle-sleep commit
  (`power::idle` on every pass since `dd2540c`, also cheap on its path with USB active: another `mtime` read, a
  critical section, an early `UsbActive` return), and different conditions (connection state, console traffic during
  `info`). No rate was recorded for the 10:52 build with USB active, so the cause is open. To separate them without a
  rebuild: `info` several times under the same conditions with `power off` and `power auto`, radio on and off.

## 2026-11-15 11:37–11:42 – cable-out test: the battery reading is the cell only without USB

The user pulled the cable at about 11:37 (`[206900 ms] usb: suspend`) and replugged at about 11:42 (`[518075 ms] usb:
suspend`, `[518255 ms] bus reset`). `battery history` (one entry a minute, mean of 4 readings):

```
    0      0 s  4659 mV  wfi   0.0 %  auto  usb none       out radio  pins 10  ok 4
    1     60 s  4645 mV  wfi   0.0 %  auto  usb active     out radio  pins 10  ok 4
    2    120 s  4649 mV  wfi   0.0 %  auto  usb active     out radio  pins 10  ok 4
    3    180 s  4651 mV  wfi   0.0 %  auto  usb active     out radio  pins 10  ok 4
    4    240 s  4124 mV  wfi  36.1 %  auto  usb suspended  out radio  pins 01  ok 4
    5    300 s  4123 mV  wfi  65.0 %  auto  usb suspended  out radio  pins 01  ok 4
    6    360 s  4124 mV  wfi  65.1 %  auto  usb suspended  out radio  pins 01  ok 4
    7    420 s  4125 mV  wfi  65.1 %  auto  usb suspended  out radio  pins 01  ok 4
    8    480 s  4124 mV  wfi  65.1 %  auto  usb suspended  out radio  pins 01  ok 4
```

Right after the replug: `battery: 4452 mV, 100 % …; codes 0x09ec 0x09eb 0x09ea; 130 us`, `pins: 2 = 1, 25 = 1`.
Power: 309 930 sleeps, 0 early wake-ups. Radio since the flash: 5317 events ok, 0 failed, 930 reports, latency mean
137 µs, max 1410 µs, 0 link losses. History: 320 deferrals for the radio, 0 failed readings.

- **Hypothesis (a) confirmed** ([hardware.md](hardware.md#on-silicon-m3-010-2026-11-15-1132-cable-in)): with USB power
  in, input 8 sits at about 4.65 V (charge full, pin 25 low) or about 4.45 V (charging, pin 25 high, just after the
  replug). Only readings with the cable out are the cell voltage.
- **On battery: 4124 mV**, steady within ±1 mV over 4 minutes (full cells; the vendor's table gives 100 %). The 1/4
  scale is plausible; it is not checked with a voltmeter.
- **Charger pins supported by observation:** pin 2 = USB power, pin 25 low = charge full (`10` with USB and full,
  `01` on battery, `11` charging after the replug).
- The two 4000 mAh packs (one left, one right, user) are most likely in parallel (8000 mAh), so this is one cell voltage.
- **For the drain comparison:** only entries with `usb suspended`/`none` and pin 2 low count. Five minutes are flat at
  full charge, so runs of several hours are needed. On battery the history shows 65 % of the time in `wfi` (`power auto`).

## 2026-11-15 (offline) – M3 0.11: quick matrix scan, more time in `wfi` (built offline, not flashed)

Goal: a larger share of the time in `wfi` on battery without changing key behaviour. On the keyboard (0.10, cable
out) about 65 % of the time is in `wfi`; most of the rest is `matrix::scan`'s settle busy-wait, 16 columns × 15 µs
per 1 ms scan. Three options were weighed:

- **Chosen: a quick check while no key is down** (`src/matrix.rs` `rows_closed`). All 16 columns are driven low at
  once for one settle time (15 µs, as for one column) and the rows read once. With columns driving and rows reading
  (confirmed 2026-11-13, [hardware.md](hardware.md#key-matrix-from-the-apps-kscan-configuration-fw-113)), a closed
  key pulls its row low through its diode whatever the other keys do, so all rows high means that the per-column
  pass would find no key closed; it is skipped, and so is the debounce, since with no key down there is no release
  countdown to advance. While a key is down (debounced, including the 7 ms release countdown), a scan is the
  per-column pass alone, exactly as before: same settle, same debounce, same pass timing, so the radio's timing with
  keys held is unchanged too. The first scan that sees a press costs 15 µs more (the check, then the pass). Lines are
  still only driven low against pull-ups, so no two outputs can fight (16 at once instead of one). The scan period
  stays 1 ms; the rows are now read about 15 µs after the scan starts instead of 15–240 µs, so a press is not seen
  later. `src/matrix.rs` is shared with M4 (RMK): its scan gets the same check; RMK does not sleep, so there it only
  shortens the idle polling pass.
- **Not done: sleeping in `wfi` during each settle.** After the quick check an idle scan busy-waits 15 µs per 1 ms,
  so this would add at most about 1.5 % (less the cost of setting up and leaving the sleep: CLINT and CLIC writes
  around each `wfi`). It would pay only while keys are held (16 sleeps of 15 µs per scan), and it needs care: an early
  wake-up would shorten the settle (so a check of the time and a busy-wait for the rest), the shared matrix code would
  need `power.rs`'s conditions, and the radio must not be delayed (a settle sleep ends at the same `mtime` as the
  busy-wait, so the worst case is the existing 16 × 15 µs = 240 µs inside the radio's `WAKE_EARLY_US` of 300 µs, plus
  the wake-up latency, measured below 1 µs on the keyboard). Not worth the risk for now.
- **Not done: the vendor's `kscan` block** (`0xB0800000`). It would need its register layout (open question 2) from
  the init function `0x13032176`, the interrupt handler `0x13032020` and the configuration at `0x130490D0`, its clock
  ID and pinmux functions (`0x26`–`0x2D`, `0x3A`–`0x40`, function 2), its scan timing and debounce settings, a model in
  the emulators, and tests on silicon. Its interrupt could end a `wfi` on a key press, so the loop could sleep longer
  than 1 ms while idle (inference). Several sessions.

**Results (offline):**

- `tools/build-firmware.sh m3` and `tools/build-firmware.sh rmk` pass (smoke tests, battery check, radio link against
  the modelled dongle, radio comparison with fw 1.13, RMK storage). The emulator's GPIO inputs read all high, so every
  scan there is quick.
- **Emulator, radio run** (`emu-vendor.py --srf-host`, 100 M instructions; 0.10 from the same build script): steady
  1 ms passes awake 6215 → 3493 instructions, in `wfi` 74.7 % → 85.8 % of a pass; the whole run 43.3 M → 49.2 M
  instructions slept (2503 → 2652 `wfi`). Link counters as before (14 events and 12 reports between events before the
  dongle goes deaf, 26 events ok at the end); connect requests while the dongle is deaf 332 → 378, since a shorter
  pass reaches each request's time sooner (`REQUEST_GAP_US` counts from the previous request's end).
- Expected on the keyboard with the cable out: about 85–88 % in `wfi` instead of 65 % (inference: 225 of the about
  350 µs awake per ms are gone).
- `scan` now also shows the quick scans; with no key held they should be nearly all scans. `VERSION` = `M3 0.11`.
  Image `0x2D000` bytes, SHA-256 `3260c441b14200ce7c12d023613c95fb340386a6a2bcf292113811de93769907`
  (`work/fwbuild/m3-0.11/`). The 0.10 image that runs on the keyboard is kept in `work/fwbuild/m3-0.10/`
  (`6dff489e…6140`, unchanged).
- **Not flashed:** the battery runs A and B use 0.10. Test after both runs, with approval: flash 0.11; with the cable
  in, `scan` (rows idle `0x7f`, quick ≈ scans while nothing is held), `log on`, then type fast (a paragraph), roll
  over (several keys pressed and released overlapping, e.g. `asdf` as a chord and rolling `jkl;`), hold a key in each
  of a few columns (0, 7, 15) for a few seconds and check that only that key logs and repeats, Fn layer (Fn+F1–F12
  media keys, Fn+4/Fn+5), Shift/Ctrl held with letters; `scan` again (`down:` empty when nothing is held). Then cable
  out for a few minutes (`power auto`), replug, `power` and `battery history`: the share in `wfi` with the cable out,
  and `radio` for failed events.

## 2026-11-15 (offline, static) – how fw 1.13 drives the `kscan` controller

Details in [hardware.md](hardware.md#the-kscan-controller-fw-113-static-2026-11-15); decompiles in
`work/out/kscan-dec*.txt` (not committed). Nothing was sent to the keyboard (battery run A was running).

- **Confirmed from the code:** init `0x13032176` (from `main` at `0x1302C938`) with speed 6, filter 10.0, callback
  `0x30007C6A`; clock ID `0x17` = 24 MHz ÷ 3 = 8 MHz; the register values of `0x1303254A` (line masks `+0x24` =
  `0x00FFFF7F`, enable `+0x28` bit 0, a DMA part at `+0x1004`–`+0x103C` with 4 buffers of 32 bytes at `0x200136C0`);
  interrupt 45 → `0x3000B798`, which handles the DMA status `+0x1010` (buffers full, partial) and the status `+0x1C`
  (bit 16: read the row status words from `+0x3C`).
- **Events:** one byte each, scan code = (byte >> 5) · 16 + (byte & `0x1F`); a toggle is accepted at most every
  10 000 ticks of the 1 MHz timer per key, then `0x30007C6A` and the vendor's debounce `0x130223BA`.
- **Scan rate (inference):** the period table is in ms; speed 6 = **one scan every 20 µs** on chips with low ID byte
  `0x12`/`0x13` (ours), at most 0.125 ms (8 kHz) on others; 7 lines of about 2 µs per scan.
- **Power:** a wake lock `kscan` is held while a key is down; the idle hook (`0x1301A704`) sums exactly that lock list
  (`0x2000E3C4`). So fw 1.13 sleeps lightly while a key is down and may sleep deeper otherwise; the PM device sets pad
  bit 15 on the 7 rows on suspend (wake-up, inference) and re-initialises the block on resume (`0x13031F5C`).
- **For us:** with the block running, interrupt 45 could end our `wfi` on a key event and the 1 ms scan timer could go,
  so the loop would sleep until the radio's next deadline. Needed: the init, DMA buffers, polling the DMA status in
  the loop, an emulator model. Open: the timing fields `+0x08`–`+0x14`, `+0x38`, `+0x18`; which lines the block drives;
  toggle vs level events; the block's own current at 20 µs vs a slower period.

## 2026-11-15 15:50– (offline) – `kscan` in the emulator and M3 0.12 with `scan hw` (not flashed)

Nothing was sent to the keyboard (battery run A still running, cable out since 11:48).

- **The WIP of 12:28 builds:** `build-firmware.sh m3` (radio starts still equal fw 1.13's) and `rmk` pass with the
  moved D-cache helpers and the clock ID `0x17` code.
- **fw 1.13's set-up traced** (`emu-vendor.py --trace`, keyboard dump with 1.13 in bank A, eFuse of the keyboard): the
  order is per line pad bit 15 cleared then the pin function (rows, then columns in pin-list order), clock ID `0x17`
  (source, settle wait, ÷3, gates), the block registers as in hardware.md, `+0x18` bit 16 cleared, interrupt 45
  enabled, `+0x1004` = 1 and `+0x28` bit 0. Its pad set-up writes 0 to every pad early (`0x13010A50`), and pad 16
  (column 0) gets pull mode 4 (`0x13028B28(16, 4)`) before `kscan` starts; so under fw 1.13 the matrix lines have no
  pull except pad 16. The DMA buffer addresses (`+0x1018` + 8 · i) are SRAM offsets (`0x000136C0`), as `0x13032176`
  computes them (an address in `0x1000_0000`–`0x3FFF_FFFF` keeps only bits 27:0).
- **A model of the block in `emu-vendor.py` (`--kscan`)**, read from fw 1.13's driver: events as bytes into the DMA
  buffers, status bits, the position register, the row words on `+0x18` bit 16, interrupt 45; plus the µs timer
  `0xB0101014`. **Checked against fw 1.13's own driver:** with keys 18, 28, 31 pressed and 18 released, and key 32
  tapped for 2 ms (inside its 10 ms toggle filter), its key table `0x2001B594` ends with 28 and 31 set and its keys-down
  count `0x2000E660` = 2; it read the row words after each batch (`0x13032020`) and handled partial buffers.
- **M3 0.12 (offline):** `src/kscan.rs` (the set-up as fw 1.13's, pads saved and restored, events and row words read
  from the polling loop), `src/matrix.rs` (modes `gpio`/`hw`, switch once no key is down; the debounce shared and in
  µs: a release 7 ms after the last closed observation, which equals the old 7 scans for the GPIO scan),
  `rt::sleep_until(at, wake)` (interrupt 45 enabled in the CLIC during the `wfi`), `power.rs` (no 1 ms wake-up with the
  block, sleeps of at most 100 ms, a count of sleeps that interrupt 45 ended), console `scan hw [vendor|up|none]` /
  `scan gpio`. `clock::bus_mhz` for `+0x103C`.
- **Emulator checks** (now in `build-firmware.sh m3`): M3 switches to the block (`SCAN_SELFTEST`), three scripted keys
  with a 1 ms bounce come out as `key (1,2)`, `(1,12)`, `(1,15)` down and up once each (kscan columns 2, 11, 8 through
  the vendor's column table), and 8 idle sleeps were ended by interrupt 45. `tools/compare-kscan.py`: the block's 29
  register writes and clock ID `0x17`'s 23 writes equal fw 1.13's in order and value (buffer addresses and `+0x103C`
  aside), and the pads and pin functions are equal at the enable. `build-firmware.sh rmk` passes too (stack margin at
  the deepest point 18.5 KB, was 23 KB: the shared console and matrix code grew).
- **Open, for the keyboard:** everything the model assumes (toggle events, the row-word report, the partial-buffer
  delay, interrupt 45 ending `wfi` without a handler, the pulls), the block's current, and the share in `wfi`.

## 2026-11-15 11:48–16:31 – battery run A (`power off`) on M3 0.10

Started 11:47:55 with `power off`, `battery history clear`, `battery` (cable in, charging, pins `11`); the user pulled
the cable at about 11:48 (power switch on) and replugged at about 16:31 (`[17984935 ms] usb: bus reset`). Read at
16:32:00 with `tools/c87-console.py "battery history" battery power radio`; no reset during the run (up 18 000 s, 284
entries). Copy of the console output: `work/console/run-a-power-off-20261115.txt`.

```
    0    960 s  4498 mV  wfi   0.0 %  off   usb active     out radio  pins 11  ok 4
    1   1020 s  4492 mV  wfi   0.0 %  off   usb active     out radio  pins 11  ok 4
    2   1080 s  4129 mV  wfi   0.0 %  off   usb suspended  out radio  pins 01  ok 4
    …
  283  17940 s  4087 mV  wfi   0.0 %  off   usb suspended  out radio  pins 01  ok 4
```

`tools/battery-report.py`: 282 entries on battery in one segment, t 1080–17940 s (4:41), **4129 → 4087 mV**, vendor
table 100 → 100 %, wfi 0.0 % throughout; **slope −7.3 ± 0.1 mV/h** (281 entries, first excluded), simple −9.0 mV/h
(the first 10 minutes fall faster, 4129 → 4122, most likely relaxation after charging, hypothesis); 13.6 h per 100 mV.

- **After the replug:** `battery` 4358 mV, pins `11` (USB power, charging: pin 25 high); 0 failed readings, 1875
  deferrals for the radio, one reading 130 µs (max 131 µs).
- **`power`:** off; 1.3 % in `wfi` since start-up (all from before 11:48), 0 early wake-ups.
- **Radio over the run** (counters since start-up at 11:32): 1 connect, 0 link losses, 0 engine timeouts; events
  171 738 ok, 4196 failed (2.4 %; ch 16 2409, ch 44 1628, ch 68 159); key reports 78 at events and 5354 between, 0
  replaced; latency mean 497 µs, max 69.6 ms; first tries: 83 368 `rx-timeout`, 92 442 `ok-previous-pid`, 101 CRC.
  About 5400 reports means roughly 2700 key presses, so light use (inference from the counters). The user: light
  office use in the first hour, even less after that.
- **For run B:** compare over a common voltage range, e.g. `--from-mv 4087 --to-mv 4122` (the Li-ion curve is flat
  near full, so the slope in mV/h only compares at equal voltages). Run A started from a charge that had not reached
  pin 25 low; run B should start full (pins `10`) and runs about as long with similar use.

## 2026-11-15 16:35–17:00 – while charging: M3 0.12 rebuild check, the loop rate under `power off`/`auto`, radio on/off

- **Rebuild check of M3 0.12 (offline):** `tools/build-firmware.sh m3` at `6271fbf` passes (radio starts equal the
  vendor's, the kscan checks and `compare-kscan.py` as before) and gives the same image: SHA-256
  `82ae95ff9a57b76124fa8ccb90e6d624111682cb0ff1daf815055729df95d197`, 188 416 bytes (`0x2E000`); `abin.py` predicts
  bank A boots.
- **Loop rate on the keyboard (M3 0.10, cable in and charging, radio on and connected, no keys down):** `info` measures
  the passes in 100 ms while the console task waits in the loop. `power off`: 28 240, 28 240, 28 240, then 28 150,
  28 250 passes/s (about 5665 cycles per pass); `power auto`: 27 680, 27 670, 27 570 (about 5790 cycles). So
  `power auto` costs about 2 % (about 120 cycles per pass) even when it does not sleep (USB host active). The drop
  from 0.9's 31 530 (measured before the idle sleep was added) to 0.10's 27 660 is about 10 % under `power off` and
  the other 2 % under `auto`.
- **Radio on/off (`power off`, 16:50):** radio on 28 100, 28 050; after `radio off` (the console closes the link, the
  dongle answers the disconnect, the key output goes to USB) **19 460, 19 430, 19 450 passes/s (about 8225 cycles per
  pass, +2530)**; after `radio on` (connected after 3 requests, 0 failed) 28 140, 27 980. So the radio's own poll is
  cheap; the cost is on the USB side. **Cause (code, `bin/m3/main.rs`, `boot_reports`/`shared_reports`):** with USB
  as the key output (`hid_on()`), both tasks rebuild their reports on every pass to compare them with the last one sent:
  `nkro_report()` and `boot_report()` walk all 96 `held` entries in `keyboard.rs` (`modifiers()` once more), about 200
  iterations per pass. With the radio as the output they compare constants. It affects only USB mode (cable in, so no
  battery cost); a pass of about 51 µs instead of 35 µs does not delay keys noticeably against the 1 ms scan
  (inference). A fix: rebuild the reports only when a scan changed `keys` (a generation counter). Not done.
- **The 10 % under `power off` (static, 0.10 image `6dff489e…`):** 0.10 adds a fifth future to the session's `join`
  (`idle`), polled on every pass: `battery::poll` (inlined at `0x300093E4`–`0x30009438`: one `mtime` read = three
  CLINT loads, a critical section, a `RefCell` check, a 64-bit compare) and `power::idle` (another `mtime` read and
  critical section, `Err(Off)`, a counter). Roughly 60–80 instructions and 6 CLINT loads for +590 cycles, so
  either the CLINT loads are slow (some tens of cycles each) or the instruction cost per pass is higher than counted
  (hypothesis; `auto` adds about 120 cycles for its few checks, one of them a 32-bit division in `ticks_per_us`).
  Settling it needs a measurement build (`mcycle` around the `idle` task, or `mtime` read in a loop), so after run B.

## 2026-11-15 17:00 (offline) – M3 0.13: USB reports only on change, `power cost` (built, not flashed)

- **USB report tasks** (`bin/m3/main.rs`, `keyboard.rs`): `Keyboard` counts its events (`changes()`); `boot_reports`
  and `shared_reports` rebuild their reports only when `(changes, hid_on, nkro_active)` moved since the last pass, and
  start from scratch after a failed write as before. Follows from the radio on/off measurement above (USB as the
  output: 19 450 instead of 28 100 passes/s).
- **`power cost`** (`power.rs`): cycles per call, mean of 1000 calls from the console task with an empty run taken
  off, of an `mtime` read, a critical section, an atomic load, a 32-bit division, `battery::poll` and the idle sleep's
  decision (`Power::decide`, split out of `Power::idle` so the loop and the measurement run the same code). For the
  +590 cycles per pass under `power off` since 0.9.
- `tools/build-firmware.sh m3` passes (radio starts equal the vendor's, SmartRF and kscan checks, stack 43.9 KB above
  `.bss`); image `work/fwbuild/m3-0.13/ctrl87-m3-abin.bin`, SHA-256
  `a020c654addb44209e688f3ee77334fdf068e1dcf6c245c57392dfb22c418dec`, `0x2E000` bytes. The emulator has no USB host, so
  the report change is unchecked until it runs on the keyboard (test in the handover, item 3).

## 2026-11-15 17:20–17:50 (offline) – RMK 0.9.0 patched: a fixed storage `BUILD_HASH`, the reboot on RISC-V

- **Upstream (checked today):** the latest release is still 0.9.0 (2026-08-27); `main` (`c77d468`, 207 commits since)
  replaces the time-based hash by one of RMK's commit and features, so every RMK update resets the storage there, and
  its changelog lists several breaking API changes for the next release. `reboot_keyboard` has no RISC-V branch on
  `main` either. Decision with the user: stay on 0.9.0 with a patch; move once 0.10 is released.
- **The keyboard's storage** (`work/xloader/flash-rmk04.bin`, `0x70000`): `StorageConfig` at `0x7000F` holds
  `BUILD_HASH` `0x308d1ad9` (postcard varint), the value of the `rmk` build of 2026-11-14 00:43. The build of 17:00
  today still wrote it (incremental), so the storage was safe until a clean rebuild.
- **`firmware/patches/rmk-0.9.0.patch`:** `build.rs` takes `BUILD_HASH` from `RMK_BUILD_HASH` (set to `0x308d1ad9` in
  `firmware/.cargo/config.toml` `[env]`, the build fails without it); `boot::reboot_keyboard` calls the application's
  `ctrl87_rmk_reboot` on RISC-V (`src/bin/rmk/main.rs`: `soc::usb_disconnect`, `soc::system_reset(None)`); the to-do in
  VIA's `EepromReset` became a note (the storage task's `Reset` erases and then calls `reboot_keyboard`, so the missing
  RISC-V branch was the only gap; `QK_CLEAR_EEPROM` and a failed storage read at start-up use the same call).
  `tools/build-firmware.sh` unpacks `rmk-0.9.0.crate` (SHA-256 `b6e673c9…06ec`, as in `Cargo.lock`) into
  `work/rmk-0.9.0`, applies the patch and redoes it when the patch changes; `Cargo.toml` `[patch.crates-io]` points there.
- **Checked:** the first build compiled `rmk` from scratch at the new path, which with the published crate would have
  given a new hash; RMK's new storage in the emulator holds `0x308d1ad9` at `0x7000F` (`emu-flash-migrated.bin`); the
  storage checks pass (set-up, read back, migration); `reboot_keyboard` calls `ctrl87_rmk_reboot` (`0x3000F372`, SRAM),
  which calls `usb_disconnect` and `system_reset`; `check-xip` passes; RMK image `04c1bd74…5fe7`. M3 0.13 builds to the
  same image as before (`a020c654…8dec`). The reboot itself is unchecked: the emulator reaches none of its callers (a
  read error at start-up makes `Storage::new` set up a new storage without a reboot), so the test is on the keyboard
  (Vial: `Reboot` and `QK_CLEAR_EEPROM` keys).

## 2026-11-15 17:50–18:40 (offline) – the flash clock: fw 1.13's timing decoded, M3 0.14 and M4 0.5

- **fw 1.13 emulated** (`emu-vendor.py kbd-113-bankA.bin`, trace of `0xB0600080` and the controller): clock ID 6 ends
  at `0x90C0C001` (PLL, dividers 1, gated on); `0x3000585C` runs its first commands with `BAUDR` 6 (at most 32 MHz),
  then sets `BAUDR` 2 (SCLK 80 MHz) and `RX_SAMPLE_DLY` 2, and XIP as the bootloader has it (`XIP_CTRL`
  `0x28C09466`, `EB`); `+0xFC` and `+0x1080` = 0. The delay is ⌊f_MHz · 4 / 170 + 0.5⌋ half periods (floats at
  `0x3000B8F0`; `0x30002FF2` writes `v >> 1 | (v & 1) << 16`). `0x300034A0` retimes at run time for another clock.
  Our firmware on the keyboard (logs): `+0x80` `0xA0000000` (crystal), `baudr 2`, `rx_dly 1`, so SCLK 12 MHz, which
  fits the measured 7.5 µs per XIP line (about 84 SCLK cycles for an `EB` read of 32 bytes; inference).
- **M3 0.14, M4 0.5:** `flash::set_input_clock(mhz, switch)` (SRAM: controller disabled, `switch`, delay, enabled
  again); `clock::switch_to_160mhz` calls it last with clock ID 6's divider 1, source PLL and `soc::clock_on`
  (`CLK_FLASH`), and logs `flash clock 160 MHz, rx delay 0x2`. The first emulated run started from `+0x80` = 0 and
  ended with the clock gated off (`0x00C0C001`), because `select_source` keeps a gate only if one was on; the explicit
  `clock_on`, as the vendor's `0x30003430` does, fixes that whatever the start value.
- **Check in `build-firmware.sh m3`** (`emu-m3-clock.txt`): with the registers as the bootloader leaves them on the
  keyboard and the clock-ready bit and PLL lock answered (`--read-seq`; the polling heuristics did not answer our
  `wait_until` loops), clock ID 6 is only written while the controller is disabled, and the end state equals fw
  1.13's: `0x90C0C001`, `RX_SAMPLE_DLY` 2, `BAUDR` 2, enabled. The other emulated runs do not reach the switch (no
  eFuse in `emu-firmware.py`; `+0x08` not ready in the others).
- Images: M3 0.14 `work/fwbuild/m3-0.14/ctrl87-m3-abin.bin` `4116f3c5…38a9` (`0x2E000` bytes); M4 0.5
  `work/fwbuild/rmk-0.5/ctrl87-rmk-abin.bin` `e6eda94f…1102` (`0x37000` bytes, with the RMK patch; storage checks
  pass; bank A boots). Untested on silicon; the Esc check runs before the clock switch, so a bad flash timing still
  leaves the ROM loader reachable.

## 2026-11-15 18:50– (offline, static) – the LED stream: IODMA and the WS2812 frame of fw 1.13

Details in [hardware.md](hardware.md#led-chain-and-iodma-fw-113-static-2026-11-15). Decompiled `0x13028C02` (set-up),
`0x13029A98` (start), `0x13023636` (block list), `0x13023D36` (frame), `0x13029C0E` (blanking): one IODMA transfer of
1686 words on pin 3, 281 LEDs × 24 bytes, G-R-B MSB first, `0x0F` = 1 and `0x03` = 0, about 125 ns per sample (3
clocks of the 24 MHz IODMA clock; inference from the delay formula). 281 = 87 + 192 + 2, so the 16 × 12 display is
most likely on the same chain (hypothesis). Correction: the LED init sets pin 4 **low** and pin 17 high; pin 4 goes
high in the main loop (`0x1302D99C`). fw 1.13 in `emu-vendor.py` stops at `0x13010C1E` (an XThead instruction the
emulator lacks) after the block reset, before the first transfer. Next: the chain order (which position is which key
or pixel), then a driver in M3 (`led` console command) checked against these register writes, tested with the cable
in.

**Step 2, the chain order (static):** `0x13048720` (17 × 6 grid, byte `col · 6 + row`) puts the 84 keys on LEDs 5–88,
row by row, left to right; `0x130482A0` (12 × 16 u16) puts the display on 89–280, `89 + 16 · row + column`; the
effects treat 0–4 as one group (`0x1304537C`), lit white with bit 1 of `0x2001AD02` (probably Caps Lock). 5 + 84 + 192
= 281: **the display is on the key LED chain** (supported by the tables; on silicon still open). fw 1.13's font at
`0x13050BA8` reads correctly with row 0 at the top and bit 0 on the left ("ESC", "F1" … "F11").

**Step 3, M3 0.15 (offline):** `firmware/src/led.rs` (clock ID `0x16` on the crystal, the vendor's block reset, pin 3
to `0x2E`, pins 17 and 4 high on first use; the frame of 281 × 24 bytes in `.bss`; the vendor's start sequence; done
polled on `+0x1010` bit 0, which the interrupt-47 handler `0x13015546` treats as "block 0 done"; `led off` sends a dark
frame and drops the enables), console `led` in M3. `build-firmware.sh m3` (`emu-m3-led.txt`, `LED_SELFTEST`): the
IODMA registers end as the vendor's start leaves them (with our frame's SRAM offset), pins 4 and 17 go high, and all
6744 frame bytes match the encoding with LED 5 = `0x10 0x20 0x30`, LED 280 = `1 2 3`, the rest dark. The first run
failed only in the check itself (`--dump` takes a hex length). Image `45e44da0…7d70`; stack 34.2 KB above `.bss` (0.14:
43.9 KB; the frame is 6.7 KB). Untested on silicon: whether the LEDs light, the sample timing, the chain order.

## 2026-11-15 17:12–2026-11-16 05:13 – battery run B (`power auto`) on M3 0.10

Started 17:12:40 with `power auto`, `battery history clear`, `battery` (full: pins `10`); the user pulled the cable
(power switch on) and replugged at about 05:13 (`[63663023 ms] usb: bus reset`). Read at 05:13:09 with
`tools/c87-console.py "battery history" battery power radio`; no reset (up 63 669 s, 721 entries). Copy:
`work/console/run-b-power-auto-20261115.txt`. Use: the user typed until about 20:40 and shut the PC down then, so the
last 8.5 h were idle; the dongle stayed powered and connected all night (0 link losses).

```
    0  20460 s  4128 mV  wfi   0.0 %  auto  usb suspended  out radio  pins 01  ok 4
    1  20520 s  4127 mV  wfi  62.6 %  auto  usb suspended  out radio  pins 01  ok 4
    …
  720  63660 s  4066 mV  wfi  65.1 %  auto  usb suspended  out radio  pins 01  ok 4
```

`tools/battery-report.py A B --from-mv 4087 --to-mv 4122`:

| run | mode | mV/h (4087–4122 mV) | h per 100 mV | mean wfi |
|---|---|---|---|---|
| A (4:41, light use) | `off` | −7.1 ± 0.1 | 14.0 | 0.0 % |
| B (12:00) | `auto` | −5.3 ± 0.0 | 18.9 | 65.0 % |

Over the whole run B: 4128 → 4066 mV, −4.4 mV/h (22.8 h per 100 mV). **Split at 20:40** (a least-squares fit of
`battery-report.py --csv`, not a tool option): typing 17:13–20:40 −6.3 mV/h (4127 → 4098), idle 20:40–05:13 −3.8
mV/h (4099 → 4066; −4.0 within 4087–4122). So `power auto` saves about 25 % against run A over the same voltage
range, but B's range mixes typing and idle, and A had light use throughout: the saving with equal use lies between
about 15 % (B typing, −6.0 within the range, vs A) and 45 % (B idle vs A) (inference; the voltage curve is not
linear, so the two halves sit on different parts of it). The `wfi` share stayed at 65.1 % whether the user typed or
not: the matrix scan's settle delays dominate, not the radio or the keys (0.11's quick scan and the `kscan` block
target that).

- **After the replug:** `battery` 4240 mV, pins `11` (charging); 0 failed readings, 2941 deferrals for the radio.
- **`power`:** auto; 65.0 % in `wfi` since the last status, 0 early wake-ups; passes awake: USB host active 16.8 M,
  radio busy 8.9 M, next wake-up too close 0.39 M.
- **Radio** (counters since the `radio on` at about 16:50): 1 connect, 0 link losses, 0 engine timeouts; events
  443 428 ok, 1840 failed (0.4 %); reports 151 at events and 7411 between (about 3800 key presses), 0 replaced; latency
  mean 1.3 ms, max 151 ms; host data 17 times, last `00 01`.

## 2026-11-15 20:40 – 2026-11-16 05:33 – PC suspend aborted with the radio connected: not the keyboard

The user: the PC wakes again at once from suspend, as if the keyboard kept sending something; also during run A.
From `journalctl` (no root needed):

- **2026-11-15 20:40:58** (run B, radio connected, cable out): `PM: suspend entry (deep)` → `Wakeup pending. Abort CPU
  freeze` → `xhci_hcd 0000:0b:00.0: xHC error in resume, USBSTS 0x411`. USBSTS bit 4 (PCD, port change detect) is set;
  the successful resumes of 2026-11-14/15 log `0x401` there. So a port on the controller `0b:00.0` changed while the
  PC was suspending: a device signalled resume (inference). systemd then tried `s2idle`, which fails on this PC for
  another reason (`amdgpu … BIOS has not been configured for suspend-to-idle`, `-22`).
- **2026-11-15 07:30:25 and 07:30:52** (M3 0.9, radio connected since 07:03): the same `Wakeup pending` abort twice;
  07:31:24 and 07:31:42 slept 12 s and 8 s.
- **2026-11-14 18:40 and 20:39** (keyboard on USB, radio off since 15:40): both suspends held (the second until 05:48).
- On `0b:00.0`: the vendor dongle 3-2 (`36b0:2002`, `power/wakeup` enabled), a Logitech receiver 3-4 (enabled), a
  `04b4:0101` HID keyboard 3-6 (enabled), our keyboard 3-3 when cabled (enabled), AURA and Bluetooth (disabled).

Every failure so far had our radio connected and every success had it off (hypothesis: the dongle signals a remote
wake-up for traffic from our keyboard while the host suspends). Our side sends key reports only on a change
(`bin/m3/main.rs`, scan task) and otherwise the keep-alive `52` at each 100 ms event, as fw 1.13 does while connected
(`srf.rs`). Whether fw 1.13 drops the link after an idle timeout (so that the dongle sees nothing during a host
suspend) is not decoded. The mouse receiver is the other candidate. Test without suspending the PC: runtime-suspend
only the dongle (`power/control` = `auto`, needs root) and watch `runtime_status` with `radio on` and after `radio
off`.

**2026-11-16 05:20–05:30, first attempt:** with `power/control` = `auto` on the dongle (3-2, set by the user), it
stayed `active` for 25 s with `radio on` and 20 s after `radio off` (0 ms suspended). Cause on the host side: all
keyboards show Num Lock lit (`input2::numlock` = 1; GNOME's `numlock-state` = true, none of the keyboards has the
key), and `usbhid` refuses runtime suspend while an LED is on unless `usbhid.ignoreled` = 1 (0 here). So no result
yet; next: `ignoreled` = 1 (root), then the same two windows.

**05:29–05:32, with `usbhid.ignoreled` = 1 (set by the user):** the dongle runtime-suspended at once and stayed
suspended 20 s with `radio off` and **30 s across `radio on`** (connected after 3 requests, 267 events answered,
host data `00 01` once; 0 resumes, `wakeup_count` 0). So neither the connect nor the keep-alives wake it. One key
press (Enter, about 05:32:07) resumed it at once (`resuming` → `active` within 10 ms) and it suspended again 10.7 s
later, as it should. The runtime test therefore does not reproduce the S3 aborts; open: what differs in a system
suspend (input during the 4 s of device suspend, e.g. the mouse or a key release; or the dongle itself), next to test
with a real suspend with the radio connected and no input.

**05:33, real suspend with the radio connected (with the user's approval):** `systemctl suspend` from the shell at
05:33:16, nobody touching mouse or keyboard: `PM: suspend entry (deep)` → `Preparing to enter system sleep state S3`
→ `Low-level resume complete`, **no `Wakeup pending`**, USBSTS `0x401` on both controllers (no PCD). The PC slept
about 20 s until the user woke it by hand. The keyboard stayed connected through it (0 link losses; host data 2 → 9).
**So the radio's link and keep-alives do not stop S3.** The 20:40 abort most likely came from input during the
device suspend: the user suspended from GNOME's menu with the mouse, and the Logitech receiver (3-4) has
`power/wakeup` enabled on the same controller (inference; the journal does not name the source). The 07:30 aborts
fit the same pattern (not checked). Test settings that last until a reboot or replug: `usbhid.ignoreled` = 1, dongle
`power/control` = `auto`.

**Side observation, not reproduced:** after that `radio off` (about 05:21, key output to USB over the cable), the
user found at 05:23 that the Ctrl87 did not type once he had unplugged the Leopold (3-6, 05:23:10); replugging the
Ctrl87's cable (05:23:35, no firmware reset, up 64 415 s) fixed it. The kernel log shows nothing for 3-3 between those
times and the firmware's log nothing before the cable pull. Whether it typed between 05:21 and 05:23 is unknown. A
second `radio on` / `radio off` at 05:27 typed fine over USB. Open.

## 2026-11-16 05:36–05:56 – M3 0.13 on the keyboard: key test, USB reports, `power cost`, cable out

**Flashed 05:36, with approval, cable secured** (log `work/xloader/20261116-053630-write.txt`): `c87-console.py
loader`, `xloader.py write 0x2000 work/fwbuild/m3-0.13/ctrl87-m3-abin.bin --yes --reboot`: download and read-back
verify OK (`a020c654…8dec`, `0x2000`–`0x30000`), boot mode back to 0. Start-up log: rows idle `0x7f`, 160 MHz, radio
connected after 4 requests. `info`: **41 580 passes/s with the radio as output** (0.10: about 27 660), 3848 cycles
per pass; stack 43.9 KB never used.

- **Key test (GPIO mode, radio output, log on 05:36:51–05:41:51; the user: all normal):** fast typing, rollover
  (`asdf` chords, `jkl;`), held Esc / a middle key / a right-hand key, Shift/Ctrl with letters, a media key: 329
  presses and 329 releases logged, columns 0–14 seen; `scan` afterwards: 316 807 scans, 275 810 quick, `down:` empty.
- **USB reports (new in 0.13; the user, by eye):** after Fn+5, typing over USB normal; **`info` with USB as the output:
  60 150 passes/s, 2660 cycles per pass** (0.10: 19 450; expected about 28 000: the reports are no longer rebuilt on
  every pass and the quick scan is in too); `nkro off` (boot report): rollover, modifiers and a media key normal;
  `hid off`: nothing typed arrived; `hid on` again. Fn+4 / Fn+5 three times each way with a key held: every switch
  closed cleanly (`disconnect answered`, connected after 3–4 requests); the held key's repeat paused under a second
  and went on. Expected: the old output releases the key and the new one reports it pressed, so the host's repeat
  restarts after its delay (inference from `output_usb`/`output_radio` and the reports built from the key state).
- **`power cost`** (`power off`, three runs, cycles per call): `mtime` read 13, critical section 12, atomic load 7,
  32-bit division 8, `battery::poll` 88, the power decision 148 (off). So 0.10's `idle` future costs about 240
  cycles per pass, not the whole +590 seen from 0.9 to 0.10; the rest stays unexplained, and with 0.13's loop at
  41 580 passes/s it no longer matters (inference).
- **Cable out 05:50–05:55 (`power auto`, radio output, the user typed some):** `wfi` per minute 32.5 % (partial),
  77.0, 78.9, 81.4 % (typing), then **91.5 and 91.4 %** (idle); 0.10 was 65 % either way, the emulator predicted
  85.8 %. Battery 4102 → 4094 mV over 5 min (too short for a slope). Radio since 05:49: 3821 events ok, 184 failed
  (4.6 %, 161 of them on channel 16), 0 link losses, latency mean 3.5 ms, max 64.5 ms.

## 2026-11-16 06:02 – M3 0.14 on the keyboard: the flash clock at 160 MHz

**Flashed 06:02, with approval** (same cable session as 0.13): `loader`, `xloader.py write 0x2000
work/fwbuild/m3-0.14/ctrl87-m3-abin.bin --yes --reboot`: download and read-back verify OK (`4116f3c5…a9`). Start-up
log: `flash clock 160 MHz, rx delay 0x2`; radio connected after 3 requests. `flash`: JEDEC `85 60 14`, SR1/2/3 `00
02 00`, `baudr 0x2`, `rx_dly 0x2`, write-enable test ok. **`xip`: 1 KiB (32 lines) cold 6013 cycles = about 188 per
line** (before about 1190; expected 160–240), warm 493; SRAM 269/269; 4 KiB through the window cold 25 428, warm
5130. `info`: 43 240 passes/s with the radio as output (0.13: 41 580; the hot code is in SRAM, so most likely
start-up noise, inference), stack 43.6 KB never used. The user typed two sentences and a media key: normal.

## 2026-11-16 06:06–06:15 – the `kscan` block on silicon (M3 0.14, `scan hw`): works on the first try

With approval; nothing written to flash. **06:06:57 `"log on" "scan hw 60" --log 75`:** the switch waited for no key
down, then `scan: hw`; the user typed over the whole keyboard (rows 0–5, chords, a held key, fast taps; the user: as
usual): **320 presses and 320 releases** logged as `key (r,c)` with the right key codes, key-index columns 0–13 and 15
(14, the arrow keys, not pressed), and `scan: gpio` by itself after 60 s. `scan` afterwards: kscan 616 events, 0 bad
bytes, DMA reports 19 full / 584 partial, **row-word reports 391, 0 keys corrected**, other status bits 0, `down:`
empty. So the column table, the row order and the DMA event decoding from fw 1.13 are right on silicon, and the row
words come.

- **`scan hw 120` + `power test 60` (cable in, no keys):** 92.8 % in `wfi` over 64 s, 1189 sleeps, 0 interrupt-45
  wake-ups (nothing pressed).
- **`scan hw 600`, cable out 06:10:33–about 06:15 (`power auto`, radio output; the user typed a paragraph with Shift
  and Caps Lock for 2–3 minutes, then left it idle; as usual):** `wfi` per minute **98.6, 98.9, 99.0 %** (0.13 in GPIO
  mode: 77–81 % typing, 91.5 % idle; 0.10: 65 %). 469 presses in this period; 1797 sleeps ended early by interrupt
  45; kscan 1608 events in all, 0 bad bytes, 1297 row-word reports, 0 keys corrected. Radio since 06:02: 7116 events
  ok, 85 failed (1.2 %), 0 link losses, latency mean 1.9 ms, max 144 ms.
- Not noticed by the user: any delay from partly filled DMA buffers (the 10 ms filter hypothesis); not measured.
- Still open: the timing fields `+0x08`–`+0x14`, `+0x38`, `+0x18`; which lines the block drives; the block's current
  at its 20 µs period vs a slower one; the key latency in hardware mode. Next step for daily use: hardware mode as the
  default at start-up (a new build), GPIO as the fallback.

## 2026-11-16 06:18–06:35 – M3 0.15 on the keyboard: the LED chain lights with delay 3; M3 0.16 built

**Flashed 06:18, with approval** (`45e44da0…7d70`, read-back verified); start-up as 0.14, 41 940 passes/s.

- **Delay 2 (the default, our reading of fw 1.13's formula):** `led 5 0 0 0x10` (Esc dim blue): nothing lit, twice
  (the second frame with the supply already on); the block finished every frame (`+0x1010` = `0x11`, done bit seen).
  `led keys 0 0 0x08`: **only some keys lit** (F7, Insert and a few others). Reading: the first LED misdecodes some
  of the 500 ns highs as 0 and forwards what it decoded, so a random subset downstream gets the single 1 bit of
  `0x08` (inference).
- **`led delay 3`** (167 ns per sample: a bit 1.33 µs, high 667 ns for 1 and 333 ns for 0): `led keys 0 0 0x08` lit
  **all keys**. So the frame format and the bit order are right; delay 2 is marginal on this board.
- **Chain order confirmed (the user, by eye):** LED 5 = Esc (blue), 77 = Up (red), 81 = Space (green); display pixel
  (0,0) top left red, (0,15) top right green, (11,0) bottom left blue: rows from the top, columns from the left, as
  the tables said. LEDs 0–4 are under one diffuser next to Esc (red, green, blue, yellow, purple blend into one
  light; their order needs the case open). `led off` at the end.
- **M3 0.16 (built 06:40, not flashed):** `led.rs` `DEFAULT_DELAY` = 3, the console help and README, the build check
  expects `+0x18` = 3. `tools/build-firmware.sh m3` passes (radio link and comparison, kscan and its comparison, flash
  clock, LED); image `work/fwbuild/m3-0.16/ctrl87-m3-abin.bin`, `0x2E000` bytes, SHA-256
  `1accb87f05a6b04ac7bf37730479c2313a9e369c6fd982c892afef4e920db221`. Whether fw 1.13 itself writes 3 (the
  undecoded rounding instruction in its delay formula) stays open.

## 2026-11-16 16:08–16:14 – after the PC's power-on the keyboard was dead until a power loss (M3 0.15)

The PC was off from 06:40 to 16:08 with the keyboard on M3 0.15 (since 06:18, cable in at shutdown). At the login
screen the keyboard typed neither through the dongle nor over USB. The user replugged the cable and toggled the power
switch several times; one of the attempts brought it back.

- **Host side (kernel log, confirmed):** boot 16:08:35; the dongle (3-2) enumerated after 2 s. For 3-3 there is
  **nothing** until 16:09:19: no connect, no enumeration errors. So during the failed attempts the keyboard never
  pulled up D+. Then `1209:0001` enumerated normally (high speed). At 16:11:55 the user pulled the cable, and at 16:13:49
  plugged it in again.
- **Keyboard side (console 16:14:00, read-only `info`, `battery history`, `radio`, `power`, with approval):** up
  283 s, so the firmware started at about 16:09:17. The battery history has 5 entries (the night's history is gone).
  AON `+04`/`+78`/`+88` = `0x1`/`0x2`/`0x17F`: the values seen after a power loss on 2026-11-13, not those of a soft
  reset (`0x0`/`0x0`/`0x40`). **So the recovery was a cold start.** The replug at 16:13:49 did not restart the chip
  (the switch was on, so the battery kept it running). Radio: 1 connect, 0 link losses.
- **Reading (inference):** M3 0.15 had stopped sometime between 06:40 and 16:08: the radio and USB are served by the
  same polling loop, and both were silent. M3 has no watchdog. The panic handler sleeps in `wfi` forever, and any
  trap outside `probe_read` spins forever (`src/rt.rs`). So one fault would look like this, and only a power loss
  (cable out *and* switch off) clears it. Why D+ stayed low, rather than a connected but unresponsive device, is not
  known. The cause is open, and 0.14/0.15 never ran overnight. Candidates: the 160 MHz flash clock (0.14) on battery
  over hours, the LED/IODMA code (0.15), and the PC's power-off and power-on as seen on the bus. Next time, look for a
  fault record that survives the reset (e.g. `mcause`/`mepc` in RAM that is not cleared at start-up, plus a watchdog
  reset).

## 2026-11-16 afternoon (offline) – M3 0.17: crash record, watchdog, crash alert

The user's request after the morning's hang: a record of crashes that survives the restart, a watchdog, and a visible
sign that one happened (always built in, no switch: it costs little, and the sign needs the record). Details in
[firmware/README.md](../firmware/README.md#crash-record-watchdog-and-alert-m3-017).

- **Watchdog found (static, supported):** NationalChip's stage 2 resets the chip in its `reboot` command through a
  DW_apb_wdt at `0xB0000000` on clock ID `0x0B` (register `+0xA4`, descriptor `0x3F0_A40B`), interrupt 40
  ([hardware.md](hardware.md#watchdog-stage-2-static-2026-11-16)). The base sits in the driver's initialised data
  (`0x20011BC4`; the data view equals the load address, checked with `0x20011CBC` = `0xB0710000`).
- **SRAM for the record:** `0x20027F00`–`0x20028000`, above the initial `sp`. The mask ROM's stack starts at
  `0x20022D80` (ROM `0x160`), BINH's ends below `0x20002000`, and this range held random contents after a power-on
  (2026-11-14). Whether a soft reset or a watchdog reset keeps it is to be seen on silicon.
- **Size:** the panic's location and message would add about 11 KB to the SRAM part (M3: `.text` +3.7 KB, `.rodata`
  +7.2 KB, as soon as the handler reads `info`), and RMK then no longer links ("RAM full"). So a panic keeps `sp` and
  the code addresses on the stack, as a trap does. M3 0.17 against 0.16: `.text` +4.7 KB, `.rodata` +2 KB, `.bss` +128
  bytes; RMK links with 13.7 KB of stack to spare in its emulator run. The RAM probe does not link, with or without
  this change (`_image_end_load` past `0x20011DB0` already at `97c3f69`): open.
- **Emulator (`tools/build-firmware.sh m3`, all checks pass):** a trap on purpose (mepc in `crash::test_trap`, `mtval`
  `0xC0001073`), then a panic, each recorded and ending in a reset request; the third run reports the panic, an alert
  of 2, starts the watchdog (model: 23.98 MHz measured, top 11, 5596 ms) and sends the alert pixel. The panic's stack
  addresses: `crash::test_panic` (shown as the next symbol, a call that never returns), the polling loop's poll, then
  stale words.
- **First image:** `694faae5…0887`; flashed and replaced the same afternoon (below).

## 2026-11-16 16:53–17:15 – M3 0.17 on the keyboard: watchdog, crash record and alert on silicon

All with the user's approval, cable secured; five writes to bank A, each verified (`c87-console.py loader`,
`xloader.py write 0x2000 … --yes --reboot`).

- **16:53, first image (`694faae5…`):** start-up `watchdog: off (NotCounting)`, yet `CR` read `0x1`, `TORR` `0xF` and
  `CCVR` counted down: our "stop" did not clear the enable, and nothing fed the watchdog. It reset the chip after
  **89.435 s** (2^31 / 24 MHz = 89.48 s), at 16:55:16 and twice more. The record survived each watchdog reset (start 2
  reported "no recorded end … after 89.435 s"), and also stage 2's `reboot` and a ROM-loader session. One of four
  starts measured the rate (24 000 039 Hz) and ran normally. So: `CCVR` read right after the enable and the restart
  is not yet the loaded value (sometimes), and the enable cannot be cleared on this chip
  ([hardware.md](hardware.md#watchdog-stage-2-static-2026-11-16)). Fix: measure once `CCVR` reads a loaded value, and
  feed whenever we enabled it.
- **17:00, second image (`c35d06a4…`):** `watchdog: on, timeout 5592 ms (top 11, clock 23999969 Hz as measured)`. The
  alert pixel (first frame after the LED enables) showed **green**; the same pixel sent again with `led pixel 0 0 0x20
  0 0` (frame 2, seconds later) showed **red**. **17:04 (`de1feb2c…`)**, the first frame sent twice back to back: still
  green. **17:08 (`a81d42c1…`)**, 10 ms after the enables, then the frame, 1 ms, the frame again: **red**.
- **Tests on `a81d42c1…`:** `crash test trap` → restart; recorded `mcause 0x30000002` (the T-Head core's CLIC state in
  bits 27–29; the cause is 2, illegal instruction), `mepc 0x3001230E` = `crash::test_trap`, `mtval 0xC0001073`.
  `crash test panic` → restart; stack addresses: just past `crash::test_panic` (a call that never returns), the
  console's `run_command`, then stale words. `crash test hang` at 17:09:09.4 → USB disconnect at 17:09:15.0 (5.6 s);
  recorded as "no recorded end" with the last heartbeat 11.183 s into the run. AON `+04`/`+78`/`+88` after every
  watchdog reset: `0x0`/`0x2`/`0x41`. No start found the watchdog running after a soft or a watchdog reset.
- **17:12, final image** `work/fwbuild/m3-0.17/ctrl87-m3-abin.bin`, SHA-256
  `65cac7d08a5037ae32aa1af121e3ebd8473157b27d15b007d6337ad730153fd3` (the cause shown from `mcause` bits 11:0). The
  user: the pixel red with the cable in, dark within a moment of pulling the cable (switch on, no restart), red again
  when plugged in; Fn+Backspace held 2 s dismissed it (log: `crash alert dismissed with Fn+Backspace (3 automatic
  restart(s))`, alert 0). The keyboard runs this image since 17:12.

## 2026-11-16 17:20 (offline) – M3 0.18: the `kscan` block as the start-up default (built, not flashed)

Step 2 of the handover plan. Details in [firmware/README.md](../firmware/README.md#hardware-key-scan-kscan-m3-012).

- **Change:** M3's `main` asks for `scan hw` (the vendor's pad pulls) after the watchdog start; the polling loop's
  first scans switch to the block. The Esc check (`xip::early_start`) still scans by GPIO before that. `scan gpio`
  goes back until the next reset. RMK still scans by GPIO after a reset.
- **New guard in `matrix::scan`:** a switch from GPIO to the block also waits until a quick scan (`rows_closed`) finds
  no key closed. Before the first scan the debounced state is empty, so without it a key held at start-up would be
  closed when the block starts, and the block's toggle events would invert it until the next row words.
- **Emulator:** the `kscan` check now requires the switch at start-up without a poke, the three scripted keys,
  `scan gpio` (pads restored, GPIO scan running), then `scan hw` again (same pads as at start-up, no GPIO drive after
  it, a fourth key). All checks pass, including `compare-kscan.py` against fw 1.13. The other emulated M3 runs now
  model the block with no key changes: `emu-vendor.py --kscan ""`, and in `emu-firmware.py` its status registers
  read 0. Without that, the plain-memory status word `+0x1010` (`0x3F` from the set-up) would read as full buffers
  of zero bytes, i.e. Esc toggles (inferred from `kscan::poll`, not run).
- **Image (with the latency probe below, 18:30):** `work/fwbuild/m3-0.18/ctrl87-m3-abin.bin`, SHA-256
  `67cc2d10989e4b37da75c5ddf50daf7cf5d7ab77450509f8d96a08b6d20d70d9`, `0x2F000` bytes (bank A `0x2000`–`0x31000`;
  the first 0.18 image of 17:20, `515b438c…0386`, without the probe, was never flashed).
- **Risk:** if the block stops reporting on silicon while the firmware keeps running, the keyboard types nothing, and
  the watchdog does not see it. The way back is `tools/c87-console.py "scan gpio"` over USB, or Esc at start-up and
  0.17 written back. 0.14 ran the block for about 9 minutes in all (06:06–06:15); it has not run for hours yet.

## 2026-11-16 17:40–18:30 (offline) – what `+0x38` and `+0x08`–`+0x14` are: decompilation, and a latency probe in 0.18

- **Decompilation (static, `work/out/kscan-dec.txt`):** the timing fields `+0x08`–`+0x14` are constants that fw
  1.13's init stores and packs (8, 8, 8, 8, 8, `0x28`, and 20 from initialised data); only `+0x04` is computed (from
  the speed). So fw 1.13 does not tell what they mean
  ([hardware.md](hardware.md#the-kscan-controller-fw-113-static-2026-11-15)). One "filter time" (10.0 ms) gives both
  `+0x38` (× 8000.0 = 80 000 ticks) and the software lock-out per key (× 1000.0 = 10 000 µs, already known from
  `0x3000B4FA`). A web search for NationalChip's SDK found nothing.
- **Latency probe** (`scan latency TICKS`, [firmware/README.md](../firmware/README.md#hardware-key-scan-kscan-m3-012)),
  built into M3 0.18 before it is flashed: restarts the block with `+0x38` = TICKS and measures, per pass of the
  polling loop, byte landed (DMA buffers pre-filled with `0xFF`) → reported, and level change in the row words (asked
  for on every scan) → byte landed. Whichever delay follows TICKS (80 000, 8 000, 800 000) says what `+0x38` is.
- **Emulator check:** with the model's partial-buffer timeout at 1000 model µs (833 µs by M3's 24 MHz clock in that
  run), the probe measured landed → reported mean 817 µs (min 684, max 866: one pass is about 160 µs there) and level
  → landed 0 for all 4 bytes. Two first attempts read 0 and 16–33 ms: the model's 100 µs timeout was shorter than a
  pass, and the row words were read after the landings in a pass; the check now uses 1000 µs, and the probe reads
  the row words first.
- **Cost (M3):** `.data` +1264 bytes, `.bss` −160 (the driver state, now with the probe's landing times for 128
  slots and level times for 112 keys, moved to `.data`: its `filter` starts non-zero); `.text` +2.4 KB. Stack margin
  in the emulator: M3 21.7 KB (was 26.3 KB), RMK 9.4 KB (was 13.7 KB).

## 2026-11-16 17:57–18:15 – M3 0.18 on the keyboard: `kscan` at start-up; `+0x38` is the row-word report period

With approval, cable secured. 0.17 had run 2742 s without a new automatic restart (`crash`: start 11, alert 0).

- **17:58 flashed** (`c87-console.py loader`, `xloader.py write 0x2000 work/fwbuild/m3-0.18/ctrl87-m3-abin.bin --yes
  --reboot`): read-back verified, SHA-256 `67cc2d10…70d9`. Start-up: `scan: hw, the kscan block scans` with 0 GPIO
  scans before it, radio connected, watchdog 5592 ms. One partial DMA report with 0 events right after the start.
- **Key test (3 min, `log on`, `work/console/m3-0.18-keytest.txt`):** 521 presses and 521 releases, none left down;
  rows 0–5 and key-index columns 0–15 (58 keys); up to 10 keys down at once; 23 consumer keys (volume, play), Fn+5
  and Fn+4 twice each (radio closed and reconnected). `scan`: 1164 events for 1042 changes, 0 bad bytes, 0 keys
  corrected by the row words; the 122 extra events were filtered by our debounce (bounces, inference: the block passes
  them on). `scan gpio` then `scan hw`: both switched and were logged.
- **A key held across `reboot`:** the 18:06 try was inconclusive (Left Shift is `(4,0)`; the key seen was `(4,14)`, and
  it was let go during the restart). **Repeated 18:18:59, passed** (`work/console/m3-0.18-shift-reboot.txt`): Left
  Shift `(4,0)` held 2 s, `reboot`; 3 s later `mode gpio`, "a mode change is waiting until no key is down", down
  `(4,0)`, 1144 GPIO scans, 0 of them quick (the quick check saw the key closed); after the release (18:19:27) `mode
  hw`, nothing down, `scan: hw` logged once. The guard in `matrix::scan` works on silicon.
- **Latency probe** (`scan latency 80000`, `8000`, `800000`; the user typed text, `work/console/m3-0.18-latency-session.txt`):
  - **byte landed → reported: 0 µs every time** (68, 72 and 40 bytes; none reported before the probe saw it land;
    `+0x1014` moved between reports once in all). The partial-buffer report comes within one pass of the byte
    (≤ about 25 µs) whatever `+0x38` is: **`+0x38` does not delay key events.**
  - level change → byte landed: matched only for about 60 % of the bytes, at 30–680 ms, and not at all with
    800 000: the row words change *after* the byte, so the probe matched each level change with the key's next byte
    (the release): those are hold times, not latencies.
- **Row-word reports per second with `+0x38` = TICKS** (probe on, `+0x18` bit 16 left on, no key pressed, 10.84 s
  each):

  | `+0x38` | at 8 MHz | reports/s | period |
  |---|---|---|---|
  | 8 000 | 1 ms | 992.7 | 1.01 ms |
  | 16 000 | 2 ms | 494.2 | 2.02 ms |
  | 40 000 | 5 ms | 196.8 | 5.08 ms |
  | 80 000 | 10 ms | 99.9 | 10.01 ms |
  | 800 000 | 100 ms | 10.0 | 100.39 ms |

  **So `+0x38` is the period (in 8 MHz ticks, which confirms the block clock) at which the block raises `+0x1C` bit
  16 with the row words while `+0x18` bit 16 is on.** fw 1.13 (and M3 outside the probe) asks for the row words after
  each batch of events, so they come up to 10 ms later; only the resync waits for them, not the key events.
- Still open: whether the block delays an event byte after the contact closes (a debounce inside the scan). The row
  words cannot tell (they come later). The GPIO input registers are no reference either: read while the block scans
  with no key down (18:16), `0xB0200020` = `0x00000004` and `0xB0201020` = `0x00000000`, i.e. all 23 matrix pins
  read 0 (only pin 2, USB power, reads 1), where the GPIO scan reads them high: with the block's pin functions the
  GPIO input path does not see the pads, or the lines sit low (inference). That leaves a logic analyser on a row and a
  column line. The 122 extra events suggest that the block does not hold back bounces.

## 2026-11-16 18:25 (offline) – M3 0.19: the latency probe removed again (built, not flashed)

The probe (`scan latency`, M3 0.18) answered its question (`+0x38`, above), and its "level change → byte landed"
figure turned out to measure hold times. It cost `.data` +1264 bytes and stack margin (M3 −4.6 KB, RMK −4.3 KB), so
0.19 is 0.18 without it: `kscan.rs` as in 0.18's first build plus updated comments, no `scan latency`, no
`SCAN_SELFTEST` 7/9, the `kscan` build check as before the probe. All checks pass; stack margin in the emulator M3
26 352 bytes, RMK 13 716 bytes (as before the probe; the RMK image is byte for byte the one built at 17:30,
`3b967b62…452b`). Image `work/fwbuild/m3-0.19/ctrl87-m3-abin.bin`, SHA-256
`d1ca053f7fb51888bc2ea17a96732f93beb58b317060c476ef2cc05c1b21b247`, `0x2F000` bytes. The keyboard keeps 0.18 until
the next flash; it behaves the same as long as `scan latency` is not used.

## 2026-11-16 18:30–18:38 – the order of LEDs 0–4 next to Esc: 0 at the top, 4 at the bottom

No flash write: a throwaway host script followed the console's key log (`log on`) and sent `led N 0x10 0x10 0x10`
on `key (1,N+1) down` and `led N 0 0 0` on its release, so keys 1–5 lit LEDs 0–4 while held; `led off` and `log off`
at the end. **The user, by eye: keys 1–5 light the five lights next to Esc from top to bottom**, so LED 0 is the top
one and LED 4 the bottom one. The case did not have to be opened.

## 2026-11-16 18:42–2026-11-17 05:22 – battery run C (`power auto`) on M3 0.18 (`kscan` block)

Started 18:42:50 with `power auto`, `battery history clear`, `battery` (cable in, full: pins `10`, 4643 mV with USB
power); the keyboard has run since a `reboot` at about 18:19 (start 14 in the crash record, alert 0), scan mode hw
(`kscan`), radio connected (0 link losses). The user pulls the cable (power switch on) and types as usual. Not
flashed first: 0.19 differs from 0.18 only by the latency probe, which is not used. The history keeps 1024 entries
(17 h); a reset (a watchdog restart too) loses it. At the end: replug, then `tools/c87-console.py "battery history"
battery power radio crash` and a copy to `work/console/run-c-power-auto-kscan-20261116.txt`; compare with
`tools/battery-report.py` on the three runs' copies in `work/console/`, `--from-mv 4087 --to-mv 4122`.

**Result: the `kscan` block does not lower the drain.** The user replugged at 05:22 (`[39795958 ms] usb: bus reset`);
read at once with the command above (05:22:23–26), no reset (up 39 806 s, start 14 still, so no watchdog restart in
the run). Copy: `work/console/run-c-power-auto-kscan-20261116.txt`, 640 entries; entry 0 (t 1441 s, 4639 mV) is
still on USB power. Use, from `journalctl` and `last -x` on the PC: typing 18:43 to at most 19:32 (about 2100 key
presses: 107 reports at events, 4117 between), PC suspended (deep) 19:32–21:13, on 21:13–21:42, shut down 21:42–05:20;
the dongle stayed connected throughout (0 link losses, so its port kept power in S3 and S5).

```
    1   1501 s  4120 mV  wfi  49.8 %  auto  usb suspended  out radio  pins 01  ok 4
    …
  639  39781 s  4068 mV  wfi  98.0 %  auto  usb suspended  out radio  pins 01  ok 4
```

`tools/battery-report.py A B C --from-mv 4087 --to-mv 4122`:

| run | mode | mV/h (4087–4122 mV) | h per 100 mV | mean wfi |
|---|---|---|---|---|
| A (4:41, light use) | `off` | −7.1 ± 0.1 | 14.0 | 0.0 % |
| B (12:00) | `auto`, GPIO scan | −5.3 ± 0.0 | 18.9 | 65.0 % |
| C (10:38) | `auto`, `kscan` block | −5.9 ± 0.0 | 17.0 | 98.5 % |

Split like B (least-squares fits of the entries, a throwaway script; not a tool option):

| stretch | B (GPIO scan) | C (`kscan` block) |
|---|---|---|
| first ~3.5 h after the unplug | −6.3 mV/h, 4127 → 4098, typing throughout | −6.2 mV/h (t < 12 241 s), 4120 → 4100, typing under 1 h |
| idle, PC off or suspended | −3.8 mV/h, 4099 → 4066 | −4.1 mV/h (t ≥ 12 241 s), 4097 → 4068, wfi 99.1 % |

The idle stretches cover nearly the same voltages, so that row is the fairest comparison: C is not better than B
although the core sleeps 99 % of the time instead of 65 %. The first stretch of every run falls faster than the rest
whatever the use (the cell relaxing after the charge, inference), so the 4087–4122 mV window, which lies in that
stretch, says little about modes; the next run should start some hours after the unplug or compare idle stretches
only. **B and C differ in more than the scan** (M3 0.10 against 0.18), so the run does not show what the `kscan` block
itself costs (review of `git diff 7783882 ca79ebb -- firmware/` and the console logs, 2026-11-17):

- **LED chain (0.15, 0.16): off in both runs.** `led off` at 18:39:01 on the same start, before the run
  (`work/console/2026-11-16.txt`: pins 4 and 17 low, the IODMA clock gated off), crash alert 0, so no pixel; 0.10's
  `soc::safe_pins` drives 4 and 17 low as well.
- **Watchdog and crash record (0.17):** a counter on the 24 MHz crystal and one register write per feed (132 664 feeds,
  3.3/s); no wake-ups of its own. Negligible (inference).
- **Flash clock (0.14):** clock ID 6 moved from the 24 MHz crystal to the 160 MHz PLL (SCLK 12 → 80 MHz). The PLL ran
  for the CPU in B already, but the flash controller's input now toggles at 160 MHz, also during `wfi` unless the
  hardware gates it (not known). A candidate.
- **The `kscan` block (0.12, start-up default in 0.18):** its 8 MHz clock and a scan of 23 lines every 20 µs run
  while the core sleeps; its own current is unknown (open since 06:15 on 2026-11-16). Clock ID `0x17` also has a
  ~65 kHz low-power source (bit 0 = 0), but fw 1.13 does not use it: its only calls of `0x30003842` with ID 23
  (`0x13031F9C` in the PM re-init `0x13031F5C`, `0x1303240A` in the set-up) both pass source 0, the crystal, and its
  PM suspend/resume (`0x13031E7A`/`0x13031EAE`) only set and clear pad bit 15 on the matrix lines through
  `0x13010AB4` (`work/out/app113_flash.asm`, 2026-11-17). A candidate.
- **`MAX_SLEEP_US` 100 ms (with the `kscan` sleep):** at most 10 extra wake-ups/s; C slept 19 times/s in all.
  Negligible.
- **Radio, not a firmware change** (`radio.rs` lost only its cache helpers): tries per event A 3.8 (654 607 retries,
  daytime), B 0.9 (403 096), C 2.5 (986 917), almost all receive timeouts, so C ran about 25 tries/s against B's 6.
  Each try is a transmission and a receive window; the radio environment varies about fourfold between runs and is
  not recorded per history entry.
- Temperature and the cell's history are not controlled either; the idle difference (−3.8 against −4.1 mV/h, 8 %)
  may lie within run-to-run variation.

To isolate the block: a run D on 0.18 with `scan gpio` (RAM only; back to `kscan` at the next reset), compared over an
idle night with C, retries per event alongside.

- **After the replug:** `battery` 4256 mV, pins `11`; 0 failed readings, 33 920 deferrals for the radio (B: 2941).
- **`power`:** auto; 98.3 % in `wfi` since the last status, 757 452 sleeps, 2443 early wake-ups (all by `kscan`'s
  interrupt); passes awake: USB host active 32.1 M (with the cable in, before and after the run; inference), radio
  busy 5.8 M, `kscan` reported something 51.
- **Radio:** 1 connect, 0 link losses, 0 engine timeouts; events 386 777 ok, 4958 failed (1.3 %; B 0.4 %), by channel
  ch 16 2526, ch 44 2145, ch 68 287 failed; latency mean 2965 µs, max 1085 ms (B: 1.3 ms, 151 ms). Not told apart:
  the `kscan` block's sleep timing, or a dongle in a suspended or switched-off PC that answers less often. The wfi
  share dropped to 84–93 % only while the PC was on again (21:13–21:42; entries 153–179).
- **The PC's suspend at 19:32 succeeded** with the radio connected (run B's aborted one at 20:40 on 2026-11-15 did
  not recur); the resume at 21:13 logged `USBSTS 0x401` (no port change).

## 2026-11-16 19:00 (offline) – does the watchdog run during a ROM-loader session? No (static)

The open question from 0.17: `soc::system_reset(Some(3))` can only set the longest timeout (89 s) before the reset into
the ROM loader, since the enable does not clear. If the watchdog kept counting, a loader session longer than 89 s
(a full restore, or the loader left open) would be reset mid-write. Checked in the code that runs from the reset to
the end of an `xloader.py` session ([hardware.md](hardware.md#watchdog-stage-2-static-2026-11-16)):

- **Mask ROM** (`work/out/rom.asm`): no `lui` of `0xB0000` and no word `0xB0000000`; its clock gate routine `0x44A6`
  is reached only through `0x990`, with IDs 1, 6, 7, 10, 16 and 18.
- **BINH** (normal boot only): no access to the clock block `0xB0600000`.
- **Stage 1** (`work/out/s1.asm`): its clock table at `0x20001CC0` has 11 entries (IDs 0, 1, 2, 6, 7, 8, 9, 12, 13,
  16, 18), none `0x0B`.
- **Stage 2** (`work/out/s2.asm`): clock `0x0B` is gated on only in `0x10005D32` (the `wdt init <ms>` test command,
  table entry `0x1000FBC0` with `ping`/`stop`) and in `reboot` (`0x10005DFE`). `xloader.py` sends neither, except
  `reboot` at the end.
- **Silicon** (2026-11-16 afternoon): no start after a soft or a watchdog reset found the watchdog running, and the
  ROM and BINH run in between without touching it, so the reset itself stops it (clock gate or block reset; not told
  apart).

Result (inference, supported by both): nothing restarts the watchdog during a loader session, so there is no 89 s
limit. A loader write of bank A takes about 2 s anyway (`work/xloader/20261116-175804-write.txt`). Direct check when
convenient: leave a loader session idle for 2 minutes after `c87-console.py loader` with 0.17 or later running, and
watch `journalctl -k` for a disconnect and new enumeration of `a700:0002` (boot mode 3 survives a reset, so the loader
would come back by itself). No code change: `stop_for_loader` stays as a guard.

## 2026-11-16 19:10 (offline) – M3 0.20: text and fw 1.13's images on the display (built, not flashed)

Step 3 of the plan, offline while run C goes on. Details in [firmware/README.md](../firmware/README.md#console-commands)
and [hardware.md](hardware.md#led-chain-and-iodma-fw-113-static-2026-11-15).

- **fw 1.13's images, rendered:** the address `0x13050BA8` is in Ghidra's import of the update file at `0x13002000`,
  so the images start at file offset `0x4EBA8` (the payload file is `0x40` further on; read from there, every image
  came out shifted by 8 rows). 96 images: 0 = "ESC", 1–12 = "F1"–"F12", 17–26 = large digits 1–9, 0, other key labels,
  arrows and symbols; from 96 on no pictures. In both flash dumps they sit at `0xC6BA8` (fw 1.13 in bank B).
- **`firmware/src/display.rs`:** `Image` = 12 row words, bit c = column c (the vendor's layout); `text` in a 3 × 5 font
  of our own (A–Z, 0–9, 12 symbols; 2 lines of 4 characters, centred); `vendor_image(n)` reads from bank B through the
  XIP window after checking the first 16 bytes of its `ABIN` header against fw 1.13's, so no vendor data is in our
  image. `led::set_display` draws an `Image` in one colour. Console: `led text R G B LINE [LINE]`, `led image N R G
  B`. The code is in XIP (`.xip.text.display`); a first build that formatted the bad character with `{:?}` pulled
  about 4 KB of Unicode tables into SRAM, so the error shows the byte instead.
- **Checks (`tools/build-firmware.sh m3`, all pass):** `LED_SELFTEST` 3 draws `M3` / `0.20` and 5 draws image 17 (the
  emulated flash is flash-1.bin with our image in bank A, so bank B holds 1.13); every byte of both frames equals
  the expected picture (the text against a hand-drawn bitmap in the script, the image against the update file), the
  rest of the chain dark. RMK builds and passes its checks; its image is byte for byte 0.19's (`3b967b62…452b`).
- **Cost:** SRAM part +1312 bytes over 0.19 (strings, `led::set_display`, the self-test branch), stack margin in the
  emulator 25 040 bytes (0.19: 26 352).
- **Image** `work/fwbuild/m3-0.20/ctrl87-m3-abin.bin`, SHA-256
  `410a330024a644fe1b63ff07b39dfdc41a85bbaf1381f8d1caa43f2b286a1f10`, `0x2F000` bytes (bank A `0x2000`–`0x31000`).
  0.20 includes 0.19 (no latency probe). Not flashed: run C goes on with 0.18.
- **On the keyboard later** (with approval, after run C, cable in): flash as usual, then `led text 0x10 0 0 M3 0.20`,
  `led text 0 0x10 0 abcd 1234`, `led image 0 0x10 0x10 0x10` (ESC), `led image 17 0 0x10 0`, `led image 96 1 1 1`
  (expected: the range error), `led off`. Check: upright, centred, no pixel off by one; the keys stay dark.

## 2026-11-17 05:46–05:55 – M3 0.20 on the keyboard: text and fw 1.13's images on the display pass

With the user's approval, cable in. `c87-console.py loader`, `xloader.py write 0x2000
work/fwbuild/m3-0.20/ctrl87-m3-abin.bin --yes --reboot`: download and read-back verify OK (`410a3300…1f10`, log
`work/xloader/20261117-054632-write.txt`). Start-up: `M3 0.20`, crash record start 15 ("the previous run asked for the
ROM loader after 41247.353 s"), flash clock 160 MHz, watchdog on (5592 ms), `scan: hw`, radio connected after 4
requests; `info`: stack 25 060 of 37 984 bytes never used (emulator: 25 040).

The user, by eye, after each command:

- `led text 0x10 0 0 M3 0.20`: "M3" over "0.20" in dim red, upright, centred; keys and the five lights by Esc dark.
- `led text 0 0x10 0 abcd 1234`: "ABCD" over "1234" in green, every character whole.
- `led image 0 0x10 0x10 0x10`: fw 1.13's "ESC", upright, as under the vendor firmware.
- `led image 17 0 0x10 0`: a large "1", upright, not cut.
- `led image 96 1 1 1`: `led image: image 0 to 95`, no frame sent (frames stayed 5).
- `led off`: all dark (frames 6); crash record afterwards start 15, alert 0, no restart.

So the font, the line placement, the bank-B check and the image offset `0xC6BA8` are right on silicon. **The user keeps
0.20** instead of going back to 0.18 (0.20 = 0.18 without the unused latency probe, plus the display code in XIP, which
runs only on request).

## 2026-11-17 06:00–06:30 (offline) – M3 0.21: the battery gauge on the display (built, not flashed)

The user's choices (2026-11-17): the battery level on the display, as a battery with a filled bar, the percentage
under it, and room for the 2.4 GHz (later Bluetooth) symbol; shown for 3 s on Fn+B, at start-up on battery, and when
charging starts (and, for the symbol, when the cable comes out); a typical Li-ion curve rather than the vendor's table;
the hotkey configurable in Vial later. Details of the build in
[firmware/README.md](../firmware/README.md#battery-gauge-on-the-display-m3-021).

**Why not the vendor's table:** `battery::percent` (fw 1.13's `0x13024584`) gives 100 % for every reading above 3934
mV. All readings of runs A, B and C lay between 4066 and 4129 mV, so it would have shown 100 % throughout.
`battery::level` uses a generic Li-ion curve instead (4.20 V = 100 %, 3.30 V = 0 %); with our uncalibrated scale a
cell just off the charger (about 4125 mV) reads 91 %.

**The cell during a charge (from the console logs):** with the cable in, the ADC reads the charger's power-path node.
At three replugs, the cell's last reading without USB power and the node's first reading with it:

| Replug | Cell before | Node after | Lead | Then |
|---|---|---|---|---|
| 2026-11-15 16:31 (end of run A) | 4087 mV | 4358 mV (16:32) | +271 mV | node 4383, 4413, 4431, 4447, 4461, 4486 mV (16:34–17:09), then 4649 mV with pin 25 low (full) at 17:12 |
| 2026-11-16 05:13 (end of run B) | 4066 mV | 4240 mV | +174 mV | 4332 (05:36), 4402 (06:02), 4444 mV (06:18) |
| 2026-11-17 05:22 (end of run C) | 4068 mV | 4256 mV | +188 mV | 4367 mV at 05:46 |

So while the charger works the node stays some 170–270 mV above the cell and rises with it, and it jumps to about
4.64 V once the charger reports full. M3 0.21 keeps the lead at the first reading with USB power and shows the node
minus the lead (at most 99 %) until pin 25 says full; with USB power since start-up it shows `CHG`. Inference: the
lead depends on the charge current, so it falls near the end and the estimate runs low there. The cell itself cannot
be read with the cable in (fw 1.13 reads only ADC input 8; no other input to the cell is known).

**Vial:** M3 has no Vial. In RMK, a configurable hotkey would be a Vial custom keycode (the keyboard definition's
`customKeycodes`) mapped to one of RMK's user keycodes; it needs RMK to drive the display first (inference, not
checked against RMK 0.9). RMK's default keymap keeps the vendor's plain B on Fn+B (layer 1 transparent there).

**Build** (`tools/build-firmware.sh m3`, all checks pass, including the new `LED_SELFTEST` = 7: the gauge for 3990 mV
with the radio, 76 %, 5 of 7 columns, green, equal to the hand-drawn picture): image
`work/fwbuild/m3-0.21/ctrl87-m3-abin.bin`, SHA-256 `ade4268758e6d9b80aefc3bd09dd355a83e85485f8692d339a242373e1b418d5`,
`0x2F000` bytes; `.xip` 27 052 bytes; stack margin in the emulator 22 928 bytes (0.20: 25 040).

**On the keyboard later** (approval, cable in): flash as usual; Fn+B shows the bolt, an estimate or `CHG`/`FULL`;
pulling the cable shows the antenna and the cell's percentage; plugging it in shows the bolt and an estimate. The
estimate's drift can be followed in `battery history` against the cell readings after the next unplug.

## 2026-11-17 06:47–06:55 – M3 0.21 on the keyboard: the gauge works; the charge lead taken too early (fixed in 0.22)

With the user's approval, cable in: `loader`, `xloader.py write 0x2000 work/fwbuild/m3-0.21/ctrl87-m3-abin.bin --yes
--reboot`, verify OK (`ade42687…18d5`). Start-up: `M3 0.21`, crash record start 16, watchdog on, `scan: hw`, radio
connected after 3 requests, `battery: 4655 mV` (cable in, charger full); stack 22 948 bytes never used.

The user, by eye:

1. Fn+B, cable in: bolt, full battery, `FULL`, green, dark again after about 3 s; no B reached the PC.
2. Cable out (switch on): antenna, battery, **91 %**, green (the cell read 4118–4119 mV: entries at 120 and 180 s).
3. Fn+B on battery: the same, 91 %. The keys worked over the radio as usual.
4. Cable in: bolt and **91 %** (by construction: the lead was taken from this very reading).
5. Fn+B about 30 s later: bolt and **80 %**.

`battery` and `battery history` afterwards (read only, with approval, 06:54): the node read 4462, 4465, 4460 mV at
240, 300 and 360 s (pins `11`, charging), 4472 mV at 06:54. An estimate of 80 % (about 4020–4030 mV) from a node of
about 4462 mV means a lead of about 435 mV, so the gauge's reading at the replug saw about 4550 mV (inference from
the shown percentages; that reading is not recorded). That is near the 4.64 V the node reads while the charger does
not charge (full), so the reading most likely came before the charger started (inference). Readings 6 s after a
replug (run B, 4240 mV) and later ones were already on the charging level. The settled lead was 4462 − 4118 = 344 mV,
more than at the three earlier replugs (174–271 mV with cells of 4066–4087 mV), so the lead varies between charges.

**M3 0.22** (built the same morning): the lead is taken at the first reading at least 60 s after USB power came
(`LEAD_SETTLE_S`), and until then the estimate is the cell's last reading, so a replug shows the level from before
and the estimate rises from there. **The percentage is anchored to this keyboard's full cell** (the user's choice B,
against the vendor's table): `battery::level` stretches the Li-ion curve linearly so that 4115 mV reads 100 % (full
cells read 4118–4129 mV just off the charger: 91 % on the plain curve), 0 % stays at 3.30 V. Examples: 4087 mV 96 %,
4068 mV 94 %, 3990 mV 83 %, 3900 mV 72 % (vendor: 100, 100, 100, 98 %). A real calibration needs a voltmeter and one
logged full discharge (open question 9). All emulator checks pass (the gauge check now 83 %, 6 columns); image
`work/fwbuild/m3-0.22/ctrl87-m3-abin.bin`, SHA-256 `c338aed45673b894a02bb40505a9ceb39649b3eca023811bf5fe3a47a0261cda`.

## 2026-11-17 07:09–07:12 – M3 0.22 on the keyboard: 100 % off the charger, the estimate no longer drops

With the user's approval, cable in: flashed as usual, verify OK (`c338aed4…1cda`); start 17, alert 0, watchdog on,
`scan: hw`, radio connected, `battery: 4655 mV` (charger full); stack 22 756 bytes never used.

The user, by eye: cable out: antenna, full battery, **100 %**. Cable in, twice within the first minute: **97 %** and
**99 %**. Fn+B more than a minute later: **99 %**. `battery history` (read only, with approval, 07:12): 4655 mV at 0 s
(cable in, pins `10`), **4092 mV at 60 s on battery** (pins `01`; 97 % on the new scale), 4487 mV at 120 s (cable in,
charging, pins `11`); USB bus resets at 31.9, 44.4, 62.2 and 67.9 s (the replugs). So a cell that had sat on the full
charger read 100 % at the unplug and about 4092 mV a minute later: the first minutes after a charge fall a few
percent as the cell relaxes (inference; runs B and C read 4120–4127 mV a minute after their unplugs). A replug shows
the cell's last reading, and after 60 s the estimate holds at it (99 %), instead of dropping by 11 points as in 0.21.

## 2026-11-17 07:20–07:45 (offline) – M3 0.23: low-battery warning, key output and restart text on the display

The user asked for all three display steps of the handover at once. Choices made here (conservative defaults, the
user can change them): details in [firmware/README.md](../firmware/README.md#the-display-by-itself-m3-021-023).

- **`screen.rs`** replaces `gauge.rs`: one picture at a time, requests ranked (restart, key output, gauge); a higher
  rank replaces a lower one, a lower one waits, the chain goes off after the last one, then the alert pixel is drawn
  again.
- **Low battery:** on battery the gauge shows once as the charge falls below 20 % (red), again after USB power. At
  **10 % or less it stays on** (the user's adjustment during the build): red, with the bolt while charging, until a
  charge takes the estimate above 10 % or the charger reports full; on battery never off by itself (no blinking when
  the cell recovers at rest). Redrawn when the reading changes (once a minute); other pictures show over it. Its
  cost: the LED chain powered for as long as it shows (not measured).
- **Key output:** `2.4G` or `USB` in blue for 2 s after Fn+4/Fn+5, the output in effect afterwards (so a failed radio
  start shows `USB`).
- **Restart:** at start-up while the crash alert is set, `RST` over `TRAP`, `PANC` or `WDT` (`crash::Crash::label`)
  in red for 5 s. Afterwards the red pixel with USB power until dismissed, as before; on battery no pixel any more
  (0.17–0.22 showed it for the first 5 s, which the text now covers).

**Build** (`tools/build-firmware.sh m3`, all checks pass; the crash check's third run now sends the restart picture;
a new run on battery, `emu-firmware.py --gpio-low 2 --sar-battery 2050`, about 3600 mV, must switch the low gauge on
and start a frame: it did, at 6 %). Image `work/fwbuild/m3-0.23/ctrl87-m3-abin.bin`, SHA-256
`2d32eb17eb974f09bbf23790567acc1186e83ea82d20335376e4735837dc79ca`; stack margin in the emulator 21 472 bytes. Not
checked offline: the key-output picture, and that the low gauge stays on for longer than the emulated run; both on
the keyboard (the low gauge only as the cell drains).

## 2026-11-17 07:29–07:33 – M3 0.23 on the keyboard: key output and restart text pass

With the user's approval, cable in: flashed as usual, verify OK (`2d32eb17…79ca`); start 18, alert 0, watchdog on,
`scan: hw`, radio connected, `battery: 4661 mV` (charger full); stack 21 492 bytes never used.

- **Fn+5, then Fn+4** (the user, by eye): `USB`, then `2.4G` in blue, each dark again after about 2 s; typing worked
  after both (back on the radio).
- **`crash test panic`** (separate approval, 07:30:49): the keyboard restarted; the record: start 19, previous run
  a panic in run 18 after 77.400 s, alert 1 (7 restarts since the record began). The user: `RST` over `PANC` in red
  for about 5 s, then the red pixel at the top left (cable in); Fn+Backspace held 2 s took it away (log: `crash
  alert dismissed with Fn+Backspace (1 automatic restart(s))`, alert 0). Typing worked after the restart.
- Not tested: the low gauge (the cell is full); it shows when the charge reaches 10 %.

## 2026-11-17 (offline) – the vendor's battery query through the dongle (static)

Nothing was sent to the keyboard or the dongle. The question: can the battery level reach UPower without our own
program on the host? Details in [hardware.md](hardware.md#battery-status-to-the-host-vendor-command-aa-30-static-2026-11-17).

- **fw 1.13 answers `AA 30`** (confirmed: code): after `AA 10` (start comm), the reply carries byte 7 = `0x55`, byte 8
  = the battery percentage `0x2000E12C`, byte 9 = the charge state `0x200103E7` (0/1/2). In 2.4 GHz mode the reply goes
  over RF as type `AA`; dongle `0x0102` puts it unchanged on interface 1 (`0x1300BEDC` → `0x1300BDD8`), and forwards host
  `AA xx` reports other than `AA D0` to the keyboard. The web driver's `getBatteryStatus` uses exactly this.
- **No battery usage in any of the dongle's report descriptors**, so the kernel creates no `power_supply` by itself. A
  small HID driver for `36b0:2002` (and `36b0:2009` wired) that polls `AA 30` and registers a `power_supply` would make
  UPower show it with the stock firmware; `hid-kysona` (Kysona M600 dongle) is an upstream driver of that shape. HID-BPF
  (`udev-hid-bpf`) fits descriptor and event fixes, not a query that needs polling.
- No kernel driver binds vendor ID `0x36B0` (this host's 7.3.4 `modules.alias`).
- To check on the devices (needs approval): `AA 10`, `AA 30`, `AA 11` through the dongle with vendor 1.13 in 2.4 GHz
  mode; whether a session has side effects (flags `+130`/`+139` of `0x2001B320`).

## 2026-11-17 08:17 – the dongle passes a host request to the keyboard (on silicon, M3 0.23)

Approved by the user (the battery test sequence). Keyboard on M3 0.23, radio as the key output, connected; dongle
`0x0102`. `tools/vendor-battery.py` (through the new udev rule, no sudo) sent `AA 10 00 00 20` + zeros as a 32-byte
output report on the dongle's interface 1 (`/dev/hidraw1`); M3 0.23 does not answer vendor requests, so the tool timed
out after 1 s as expected. M3's `radio` then showed `host data 6; last host data: 02 aa 10 00 00 20 00 00 00 00 00 00
00 00 00 00` (before: `host data 5; last host data: 00 01`, the LED state). So **the dongle carries a host output report
on interface 1 in its answer as type `02` followed by the report** (confirmed; the 16 bytes are M3's record limit),
the framing M3 0.24 expects (`srf.rs`, `HOST_VENDOR`) and the emulator models (`--srf-host-data`).

## 2026-11-17 08:20–08:40 – two automatic restarts at the PC's restart: a panic in the full-speed fallback (fixed)

The user restarted the PC (MOK enrollment in MokManager, PC up again at 08:20:46) and saw the keyboard restart.
Read-only afterwards, `tools/c87-console.py crash` (M3 0.23, start 21, up 110 s at 08:22:33):
- `crash alert: 2 automatic restart(s)`: run 19 (after the test panic of 07:30) and run 20 both ended by themselves.
  The record keeps only the latest: **a panic in run 20 after 28.214 s** (so run 20 began about 08:20:15, during the
  PC's firmware/MokManager phase), code addresses on the stack `3000e4b0 30005e58 300026a8 3000c7ee`. Not the
  watchdog. What ended run 19 is not recorded (inference: the same, at the first of the two restarts).
- With `work/fwbuild/m3-0.23/ctrl87-m3.asm`: `0x3000c7ee` and `0x300026a8` are the returns from `endpoint_in` in
  `main` (`run_session`, inlined) and in `embassy_usb::class::hid::build`; `0x30005e58` follows the call to
  `unwrap_failed` at the end of `endpoint_in`, and `0x3000e4b0` the call to `panic_fmt` in `unwrap_failed`. So the
  driver refused an IN endpoint while a USB session was being built.
- **Cause (confirmed by code and in the emulator):** when a high-speed session is reset at full speed, `usb.rs` sets
  `FULL_SPEED_LINK`, the session ends with `Request::FullSpeed` and `main` builds session 1 with full-speed
  descriptors on the second driver state. Nothing cleared the flag, so `console::wait_request` ended session 1 at once
  with `FullSpeed` again, and the loop built session 1 a second time on the same state, whose endpoint slots
  (`ep_states[..].in_alloc` in `embassy-usb-synopsys-otg` 0.4.0) were taken: `EndpointAllocError`, `unwrap` in
  embassy-usb, panic. So **every full-speed bus reset panicked**; the fallback had never run on silicon before
  (handover: untested). Inference: the PC's firmware or MokManager reset the bus at full speed (not logged: the log
  ring did not survive); Linux then enumerated at high speed (`[2075 ms] usb: bus reset, high speed`).
- Reproduced on M3 0.23 in `emu-vendor.py` (160 MHz reached as in the flash-clock run, GINTSTS USBRST|ENUMDNE every
  3001st read, DSTS speed 3): `usb: bus reset, full speed`, `full-speed link: reconnecting …`, then the run ends in
  `soc::system_reset`. **Fix in M3 0.24** (`main.rs`): the flag is cleared at the switch; the full-speed session
  never sets it. The same run is now a build check (`tools/build-firmware.sh`, "full speed"); it fails on 0.23's run
  as it should. The build with the fix was stopped at the session's end, so the check has not yet run on 0.24.

## 2026-11-17 10:37–11:01 – the battery in UPower: M3 0.24 through the dongle, after a dongle replug

Approved by the user (the battery test sequence, cable secured). Kernel module rebuilt and signed for 7.3.4.

- **M3 0.24 built** (all checks pass, the new one too: `full speed: one switch to full-speed descriptors, then 1 more
  full-speed bus resets handled, no restart`), `work/fwbuild/m3-0.24/ctrl87-m3-abin.bin`, SHA-256
  `b5e3837f0111076a36f62a57c5a9396f8cdfb92b71365235ad11e23916111b2b`; the pre-fix copy `dd9dce92…` replaced.
- **Vendor 1.13 wired** (10:41, `ff-4k.bin` at `0x2000`): `vendor-battery.py --keyboard` → `AA 30` answer 100 %,
  charging, each answer within 1 ms.
- **Vendor 1.13 in 2.4 GHz mode (Fn+4): no answer through the dongle**, nor on interfaces 0 and 2, with timeouts of 1,
  5 and 20 s and with `AA 10` repeated every 0.5 s for 15 s while the user pressed Shift (typing worked). The only
  reports were the dongle's all-zero reports on interface 2 (report IDs 6, 3, 4, 2), once per run, when the keyboard
  woke and reconnected. `emu-vendor.py --srf-host` cannot tell why: its dongle model answers 1.13 with the previous
  PID, so 1.13 never sends a new packet and the host data is never delivered (`duplicate-PID drops 913`).
- **The driver over USB** (`36b0:2009`, user ran `sudo insmod`): `rdmctmzt-0003:36B0:2009.0011-battery` present 1,
  Charging, 100 %; the dongle's battery present 0, capacity `-ENODATA`. **UPower did not list either** until `sudo
  systemctl restart upower`, then the keyboard's: `keyboard`, 100 %, `fully-charged`. Cause (UPower 1.91 source,
  `up_device_supply_coldplug`): a device-scope supply without a readable `capacity` or `capacity_level` is taken for
  a device's AC and ignored, and a later `change` event does not bring it back; our driver registered the battery at
  probe and could only answer `capacity` after its first poll 2 s later. **Fix:** the driver registers the battery
  from its poll work after the first answer (as `hid-logitech-hidpp` does); `rmmod`/`insmod` then gave UPower `device
  removed` / `device added` (100 %, fully-charged) without a restart of upowerd. Commit `0d89f95`.
- **M3 0.24 flashed** (10:54, from 1.13 through `vendor-loader.py`; verify OK): start 22, radio connected, watchdog on,
  no new restarts. `vendor-battery.py` through the dongle: **no answer, yet M3's `radio` showed the request and its
  reply** (`host data 4; last host data: 02 aa 10 00 00 20 …; vendor requests 1, last reply: aa 10 00 00 20 00 00 55
  00 00`; the reply went out as a report between events and was answered, latency 162 µs). So the dongle took the
  reply over the air and did not put it on interface 1.
- Dongle `0x0102`, static: `0x1300BEDC` dispatches a received payload by its first byte (the type); `AA` goes to
  `0x1300BDD8`, which needs the USB state 7 (configured), puts the bytes into a ring buffer (`gp+1080`) and starts a
  32-byte IN transfer (`0x1300B6C2`, buffer `0x2000D680`) only if the busy flag `gp+168` is clear; the completion
  `0x1300B72A` sends the next one. No AA report had come out of interface 1 all morning (not even the dongle's `AA
  D0`), and the dongle had been powered since before the PC's restart at 08:20.
- **11:00 the user replugged the dongle; at once everything worked:** `vendor-battery.py` → `AA 10` in 10 ms, `AA 30`
  100 %, full (state 2) in 101 ms, `AA 11` in 101 ms; the driver (loaded) registered
  `rdmctmzt-0003:36B0:2002.0016-battery` by itself (present 1, Full, 100 %, model `RDMCTMZT wireless 2.4G Dongle`)
  and UPower listed it: `keyboard`, 100 %, `fully-charged`. **M3 0.24's vendor replies over the radio pass on
  silicon, and the whole path keyboard → dongle → `hid-rdmctmzt` → UPower works.**
- Hypothesis at that point: the dongle's interface-1 IN path stops for good after a bus reset during a pending
  transfer. Checked in the next entry.

## 2026-11-17 11:05–11:12 – the dongle hang reproduced: a USB reset with an unread `AA D0`

Approved by the user; keyboard on M3 0.24 (radio), dongle `0x0102`. The user ran the `sudo` steps.

- **The dongle's `AA D0` on a link change (read only, 11:05, driver loaded):** Fn+5 (our radio closes) →
  `aa d0 00 00 18 00 00 55 01 b0 36 20 02 02 00 00` on interface 1; Fn+4 (connected again) → the same with byte 13 = 00.
  The driver answered the second with a query 165 ms later (`AA 10/30/11`, 100 % full). Bytes past the payload are
  stale (`36 20 02 00 e4 ad` in every report): the dongle always sends its 32-byte buffer `0x2000D680`.
- **Reproduced (11:07):** `sudo rmmod hid_rdmctmzt` (no reader on interface 1), Fn+5, Fn+4 (the dongle now has `AA D0`
  waiting to be read), `sudo usbreset 36b0:2002`. Then `vendor-battery.py`: no answer within 3 s, while M3's `radio`
  showed the request and its reply (`vendor requests 35, last reply: aa 10 … 55`).
- **Why (dongle `0x0102`, static):** the busy flag `gp+168` is set when an interface-1 IN transfer starts
  (`0x1300BE5A`) and cleared only in that transfer's completion `0x1300B72A` (`0x1300B746`); nothing in the reset or
  configuration paths touches it. A bus reset drops the pending transfer without its completion, so the flag stays 1
  and every later `AA` payload (the dongle's own `AA D0` answers included) only fills the ring buffer.
- **No host-side rescue found:** `usbreset` does not clear it (it caused it), and switching the root port off (`echo
  1 > /sys/bus/usb/devices/3-0:1.0/usb3-port2/disable`, 3 s, `0`) re-enumerated the dongle without cutting its power
  (the keyboard's radio link was never lost) and the dongle stayed hung. A replug cleared it.
- **With the driver loaded it does not happen (11:12):** replug, `insmod`, Fn+5, Fn+4, `usbreset` → `vendor-battery.py`
  answered at once (100 % full) and the battery stayed in UPower. The driver keeps interface 1 open (`hid_hw_open`), so
  the host reads each transfer at once and a reset finds none pending.
- So the morning's hang came from the PC's restart at 08:20 (the bus reset at boot, with an `AA D0` from a link change
  unread since nobody had interface 1 open) [inference: the exact moment was not observed]. The risk remains with the
  driver: from its unload at shutdown to its probe at boot, nobody reads interface 1, and a link change in that window
  (the keyboard sleeping or switching mode) followed by the boot's bus reset hangs the dongle until it is replugged.
  Not tested: a reset with nothing pending (expected harmless).
- Probably also why vendor 1.13 did not answer over the radio at 10:43 (the same hung dongle); answered at 11:19, below.

## 2026-11-17 11:17–11:24 – vendor 1.13 answers over the radio; UPower hides the dongle's battery as a duplicate

Approved by the user, cable in; driver loaded, dongle not hung (`vendor-battery.py` on M3 0.24: 100 %, full).

- **Vendor 1.13 in 2.4 GHz mode** (11:18 `ff-4k.bin`, then Fn+4): `vendor-battery.py` through the dongle → `AA 10`
  in 98 ms, `AA 30` 100 %, full (state 2), `AA 11`. So **1.13 answers the battery query over the radio**; at 10:43 the
  dongle was hung. The driver's dongle battery: present 1, Full, 100 %.
- **UPower 1.91.5 no longer listed that battery.** Cause (UPower source, `src/linux/up-backend.c`): it takes a device
  battery's `serial` from the sibling input device's `uniq` (the USB serial), and the keyboard (`36b0:2009`) and the
  dongle (`36b0:2002`) both have `199712170414`. When 1.13 came up on USB, `update_added_duplicate_device` hid the
  dongle's battery (state unknown while present 0) in favour of the keyboard's. Hiding emits `device-removed`, and
  `up_daemon_device_removed_cb` drops it from the daemon's list, so `update_removed_duplicate_device` can never find it
  again when the wired battery goes away: it stays hidden until it is added anew (`rmmod`/`insmod`, replug). A UPower
  bug, the same as [upower#326](https://gitlab.freedesktop.org/upower/upower/-/issues/326) (Logitech G502, wired and
  wireless entries); the code is unchanged on `master`.
- **The kernel's mechanism for this:** the USB interface attribute `wireless_status` (`usb_set_wireless_status()`, used
  by `hid-logitech-hidpp`, `hid-corsair-void`, `hid-steelseries-arctis`). UPower reads it from the battery's sibling
  (`up_device_supply_sibling_discovered_handle_wireless_status`): `disconnected` unregisters the battery, `connected`
  registers it again (`up_device_disconnected_cb`), a path that works. A battery hidden as disconnected is also out of
  the daemon's list, so the wired one does not take it for a duplicate.
- **The dongle's link state in `AA D0`** (the dongle answers a host `AA D0` itself, 1 ms; approved): byte 13 = `00`
  with 1.13 or M3 0.24 on the radio, `02` with 1.13 on USB (twice, 5 s apart); the same values as its spontaneous
  reports at 11:05. Bytes 8–12: `01` (keyboards?), `b0 36`, `20 02`; byte 7 is `00` in the answer to a query, `55` in
  the spontaneous report. Other states (keyboard off, asleep) not seen.
- 11:23 back to M3 0.24 (`vendor-loader.py`, verify OK `b5e3837f…`): start 23, radio connected, 100 % full through the
  dongle; the battery in sysfs, still hidden in UPower.

## 2026-11-17 (offline) – M3 0.25: the backlight, per-key colours stored in flash

The user's choices (11:4x): off by default, a colour per key, the setting survives a power-off; hotkeys need not be
final (configurable later in RMK). Checked first: RMK 0.9 has no lighting (Vial's backlight/RGB keycodes
`0x7800`–`0x783F` become `KeyAction::No`, `Action::Light` only logs "not supported", Via `CustomSetValue`/`Get`/`Save`
are stubs), and upstream Rynk (protocol 0.2) has no lighting or display commands; only a fork (`colonelpanic8/rmk`
with the Rynkbench configurator, MoErgo boards) has per-key lighting.

- **Built** (`work/fwbuild/m3-0.25/`, `0de73c75…eb41`, `0x30000` bytes; not flashed): `src/bin/m3/backlight.rs`
  ([firmware/README.md](../firmware/README.md#the-lighting-m3-025-027)). Fn+Up/Fn+Down (the vendor's `v0E`/`v0F`) step
  off and levels 1–5 (caps `0x08`–`0x50`); colours for LEDs 0–88 from the console (`backlight`, `backlight paint`);
  the level and colours in a new settings sector at `0x6F000` (`flash::settings_sector`, the 4 KiB before RMK's
  storage; `XIP_END_LIMIT` lowered to match), an append log of 8 CRC-checked records, saved 5 s after the last change.
  The display's pictures and the alert pixel no longer turn the chain off under a lit backlight (`backlight::release`).
- **Key → LED map** (`led::key_led`): fw 1.13's chain order read against the keymap (Del/End in matrix row 1, PgDn at
  (2,15), Enter (3,13), Space (5,5)). Only Esc, Up and Space are confirmed on silicon; `backlight paint` shows any
  error at once (the wrong key lights).
- **Emulator** (`build-firmware.sh m3`, all checks pass): off at the first start (empty sector, no frame); the
  self-test's record at `0x6F000` byte for byte (zlib CRC-32); read back at the next start and lit. A one-off run
  with that record under `emu-vendor.py` dumped the frame: level 3 = cap `0x20`, white keys `32 32 32`, LED 5
  (`FF 80 00`) `32 16 0`, the display dark. RMK still builds and passes its storage checks with the shared changes.
- **Not known yet:** the chain's current at level 5 (white), so the cost on battery; how long the P25Q80L's sector
  erase blocks the loop (the save logs its time).

## 2026-11-17 12:09–12:25 – M3 0.25 on the keyboard: the backlight works, saves take 3 ms

**Flashed 12:09 with approval** (`c87-console.py loader`, `xloader.py write`, verify OK `0de73c75…eb41`): start 24,
radio connected, `backlight: settings sector 0x6f000 empty: off, white`; `flash` lists the settings sector `0x6f000`.

- **Brightness (the user, by eye):** Fn+Up five times gave five visibly brighter steps, white, every key and the
  Esc lights lit; Fn+Down back to dark. Fn+B over a lit backlight: the gauge showed, the keys stayed lit, the display
  cleared after 3 s.
- **Saves:** records 1–4 of 8 written, **3 ms each** (3516 µs for the last; a page program, no erase yet).
- **Painting** (`backlight paint 255 0 0`, ended with Esc): 39 keys painted, logged as matrix position → LED, all as
  the map predicts: F1–F5 = 6–10, `` ` ``…Backspace (1,0–13) = 21–34, Tab…`\` (2,0–13) = 38–51, (3,2–5) = 54–57,
  LGui (5,1) = 79. The user: each pressed key turned red under itself.
- **Second pass** (`backlight paint 0 0 255`): every other key, so all 84 key positions have now been painted, each
  logged as the map predicts and, per the user, lit blue under itself: **the key → LED map (`led::key_led`) is
  confirmed for all 84 keys.** Saves 5 and 6 at 3 ms each.
- **A stray blue pixel on the display** (the user): it showed up while several keys were pressed at once, and went
  away when several keys were pressed at once again. Each painted key redraws the backlight and sends a frame, so
  keys a few ms apart send frames back to back: `led::show` started the next frame as soon as the block's done bit
  was set. Reading (inference): without a pause after the done bit, the LEDs do not all latch, and the ones that have
  not yet latched forward the next frame's bits as a continuation of the last, so a display LED takes a key's colour.
  It fits 2026-11-16 (a frame sent again right after the first one did not fix a misread pixel; 1 ms later it did).
  **M3 0.26** keeps the line low for 1 ms (`LATCH_US`) after every frame before the next starts. The user placed the
  pixel at the display's **bottom right**, LED 280, the chain's last: that points to the frame's tail being cut off
  (inference): `start` disables the block right after the done bit, before its last bits are out, so LED 280 is
  short of its blue byte and completes it from the next frame's first bits.

## 2026-11-17 12:25–12:35 – M3 0.26 on the keyboard: no stray pixel; a save with an erase takes 20 ms

**Flashed 12:25 with approval** (verify OK `2fbeaa41…8708`), start 25: `backlight: level 5 of 5 from record 6 of 8`,
so the level and colours came back from flash after the reset (the backlight's state is not in `.noinit`).

- **Painting quickly** (`backlight paint 0 255 0`, several keys at once, 349 keys painted): **no stray pixel** (the user).
- **Saves:** records 7 and 8 at 3 ms, then **record 1 with the sector erased first: 20 ms**, record 2 at 3 ms.
- **Radio** over the session: 1008 events ok, 16 failed, no link loss (channel 16's known first-try failures; no
  sign of the saves).

## 2026-11-17 12:40–13:10 (offline, static) – fw 1.13's lighting; M3 0.27 started (does not build yet)

The user asked for idle dimming (1 min) and darkness (2 min), fw 1.13's modes on keys, an on/off key and a Caps Lock
indicator. **fw 1.13's lighting, analysed statically** (a subagent; [lighting-fw113.md](lighting-fw113.md), addresses
and confidence marks there):

- **Keys:** Fn+Backspace on/off, Fn+\ next mode (1–20, then 0), Fn+Enter next colour (8 fixed, then rainbow),
  Fn+Up/Down brightness ±20 (0–80), Fn+Right/Left speed 0–4; the five lights next to Esc are a "logo" zone with its own
  keys (Fn+RShift, Fn+;, Fn+', Fn+=/-, Fn+]/[) and 4 modes; the display has its own (Fn+PgDn, PgUp, Ins/Del,
  Home/End). Reaching a limit blinks LEDs 0–4 white three times.
- **Engine:** settings in the 64-byte general record (`0x2000C1C4`, sector `0xF0000`); effects step every speed + 2 ms,
  a frame every 20 ms; brightness `c · bri >> 8`; tables in fw 1.13 (hue wheel `0x13048420`, breath `0x13048964`,
  serpentine, rings, spokes, …). All 20 modes are cases of one switch in `0x1301E250`; key reactions in `0x3000800A`.
- **Caps Lock:** LEDs 0–4 white `0x50`, also with the lighting off; the Caps key is not lit. `0x2001AD02` is written
  by the USB output-report callback `0x130235FE`, BLE `0x13015D8A`, 2.4 GHz `0x30008E46`.
- **Idle:** no dimming in fw 1.13; in wireless modes it sleeps after 180 s (LED power off).

M3 0.27 is written apart from `firmware/src/effects.rs` (handover.md, "Work in progress"); nothing built or flashed.
The keyboard stays on 0.26.

## 2026-11-17 13:10–16:30 (offline) – M3 0.27 builds: fw 1.13's lighting modes in `effects.rs`

- **`firmware/src/effects.rs`** written to the contract in the handover: our own implementation of the 20 key modes
  and 4 logo modes from [lighting-fw113.md](lighting-fw113.md), stepped once per millisecond; the tables (wheel,
  breath, grid, both serpentines, the permutation, rings, spokes, the two fountains) read from fw 1.13 in bank B
  after the `ABIN` header check, every LED number checked (the grid and both serpentines must hold each key LED once).
- **Second look at the decompiled renderer and key handler** while writing it (corrections in lighting-fw113.md):
  mode 9's state 0 pins the bottom lines of the serpentine, one more per run (it indexes back from the end of
  `0x13048884`; the table after it is not read); mode 16's masks are the cells at grid distance 1 and 2; mode 14 also
  seeds a wave on release (no `break` before the mask code). The grow step `0x1301D3AE`: each quadrant mask keeps its
  cells shifted one row outward and takes the neighbour column's, so the union is a diamond ring.
- **Host check** (throwaway harness, `work/fxharness/`, not committed): `effects.rs` compiled for the host with stubs
  for `flash`, `led` and `display`, the tables from `work/fw/c87_keyboard_0113.bin`; all tables passed the checks;
  every mode and speed ran 10 minutes with random key events (also non-key LEDs) in a debug build: no overflow or
  bounds panic. The first 10 s of each mode, rendered on the key grid, look as described (waves, pinwheel, rings,
  ripples from the pressed keys, the two snakes, mode 9's five stages over 40 s).
- **SRAM was full:** with the effects inlined into the polling loop the link failed (`RAM full: less than 16 KiB left
  for the stack`, about 10 KB over). The effects and the lighting's cold paths (settings read, Fn keys, console
  helpers) now run from XIP (`link/m3/xip-sections.x`, entry points `#[inline(never)]`); `.bss` ends at `0x20023660`,
  2.2 KiB below the limit. check-xip passes (no flash command or start-up path reaches them).
- **The full-speed emulator check failed at first**: its 40 M instruction budget ended before the next full-speed bus
  reset. Measured in the same run: 0.26 handled a reset every about 8 M instructions, the first 0.27 build every 12 M
  (still correct at 80 M, 3 more resets). Cause: `backlight::poll` composed and compared an 89-LED frame on every
  pass (every 20 ms, and the emulator's clock runs fast, so every pass), looped through up to 100 empty catch-up steps
  with the lighting off, and `wake_at` scanned the frame for a lit LED. Now a frame is composed only when a setting
  changed, every 20 ms while something moves, or when Caps Lock or the idle stage changed; the steps run only for a
  zone that animates; whether the frame is lit is kept. Back to a reset every 8.3 M instructions; **all emulator
  checks pass**. Image `work/fwbuild/m3-0.27/` (`28a90f6b…2158`, `0x33000` bytes), not flashed.

## 2026-11-17 16:11–16:25 – M3 0.27 on the keyboard: the lighting modes work

**Flashed 16:11 with approval** (`c87-console.py loader`, `xloader.py write`, verify OK `28a90f6b…2158`), start 26:
`lighting: fw 1.13's effect tables read from bank B`; `backlight: record 4 of 8 (format 1) …: keys off, mode custom
level 1` (the user had last turned the 0.26 backlight off, so a format-1 level 0 came up as off at level 1, as
designed). Log of the test: `work/console/m3-027-lighting-test.txt`.

- **The user, by eye: everything in the test list worked**: Fn+Backspace on/off, Fn+\ through modes 1–20, custom and
  dark (every mode logged), the reactive modes with key presses, Fn+Enter colours, Fn+Up/Down and Fn+Right/Left with
  the limit blink, the logo keys, Caps Lock on LEDs 0–4, dim at 60 s, dark at 120 s, the next key lighting it again.
- **Saves:** format-2 records at 3 ms, the one after a full sector with the erase at 20 ms.
- **Nitpick (the user):** the lights next to Esc look stepped at slow speeds, "like 2 frames per second". Frames go
  out every 20 ms while something moves; reading (inference): at the logo's level a channel has few output steps
  (0–32 at level 3, 0–80 at level 5) and fw 1.13's logo modes step only every 15 logo ticks (60 ms at speed 4), so a
  dim channel changes by one visible step every few hundred ms.
- **Asked by the user:** whether fw 1.13 can make the lights next to Esc follow the keys: not found; the vendor
  driver's CTRL87 layout (`36b0_2009`) lists logo modes 1–4 only, and the code has no such mode. Wished: the mode's
  number and name on the display.
- `info` right after the start (lighting off, radio output, not sleeping): 19 260 passes/s, 8307 cycles per pass
  (0.24: about 21 600).

## 2026-11-17 16:30–17:00 (offline) – M3 0.28: logo follows Esc, the mode on the display, smoother logo modes

The user's choices after the 0.27 test: the five lights next to Esc following **Esc's colour**, the mode's number and
name on the display, and the logo modes moving every millisecond instead of in fw 1.13's steps (no dithering).

- **Logo mode 5** (`LOGO_FOLLOW` in `backlight.rs`, after fw 1.13's 1–4 on Fn+;): LEDs 0–4 take Esc's colour as the
  keys show it, at the logo's level; dark while the keys are off. Saved as logo mode 5 in the format-2 record (0.27
  rejects such a record, so after a downgrade the settings sector reads as defaults until the next save).
- **The mode on the display:** Fn+\ and Fn+; request a picture of the lowest rank in `screen.rs`: the number (`L` and
  the number for the logo) over a four-letter name, white `0x10`, 2 s (names in firmware/README.md).
- **Logo blending:** `effects::Logo` renders every millisecond and blends towards the next step by the fraction of
  the step's ticks gone by (modes 1–3). Host harness: no panic over every mode and speed; logo mode 3 in orange now
  rises by about 9 per 100 ms at speed 3 instead of jumping.
- **Build:** all emulator checks pass; `work/fwbuild/m3-0.28/` (`2a9e7d81…a98a`, `0x33000` bytes), `.bss` ends at
  `0x200238C0`, 1.6 KiB below the stack limit. Not flashed.

## 2026-11-17 16:36–16:55 – M3 0.28 on the keyboard: the mode names work; logo mode 5 not reached

**Flashed 16:36 with approval** (verify OK `2a9e7d81…a98a`), start 27: `backlight: record 3 of 8 (format 2) …: keys
on, mode 2 level 5 speed 1 colour 3, logo on, mode 3 level 2 speed 4 colour 1`, so 0.27's format-2 record carried
over. The console log of the test is in `work/console/2026-11-17.txt` (the `--log` capture file stayed empty).

- **The mode on the display works** (the user): number and name after Fn+\.
- **Logo mode 5 was not tried:** the log has no `logo mode (Fn+;)` line in this test, only logo speed (Fn+]/[),
  on/off and colour (Fn+'); the user did not find how to reach it. (In the 0.27 test Fn+; was used and logged.)
- **Logo smoothness:** "maybe" smoother at the slowest speed, no clear difference. The logo was at **level 2** (cap
  `0x10`, 17 output values per channel) in mode 3 (breathing) at speed 4: a step of the breathing curve is 4/255, so
  the output changes by one of 16 levels about every 240 ms whether or not the steps are blended (inference). Left:
  a higher logo level (Fn+=, 81 values at level 5) or temporal dithering.
- Also in the log: Fn+5 to USB during the test (the radio closed cleanly, 1770 events ok, 140 failed, no link loss).

## 2026-11-17 16:46–16:54 (offline) – M3 0.29: temporal dithering for the lights next to Esc

The user's choice after the 0.28 test: temporal dithering on the logo (earlier declined for the flicker risk).

- **`backlight::dither`:** each logo channel's `c · cap / 255` in 256ths of an output step plus the remainder carried
  from the last frame; the frame shows the whole steps, the new remainder is kept (first-order sigma-delta). Never above
  `cap`; over frames the mean equals the exact value (Python replica of the integer arithmetic: every colour value at
  caps 2–80 and the dimmed caps, 1024 frames, mean within 0.002 of a step). The five lights start with remainders 0,
  51, 102, 153, 204, so they do not step up in the same frame; a light's three channels share one start (no hue
  flicker).
- **When:** logo modes 1–3 and mode 5 while the keys move; not mode 4 (static), not under Caps Lock, not for the keys.
  Frames go out every 10 ms then (`DITHER_FRAME_MS`; a frame takes 9 ms plus the 1 ms `LATCH_US`), so half a step
  alternates at 50 Hz and 1/16 of a step adds one step in 16 frames (6 Hz): the flicker risk is at the dark end of
  breathing at low levels (inference; to be judged on silicon).
- **`backlight::poll`** now composes only when `led::ready` (before: composed, then dropped the frame if the chain was
  busy), so the remainders advance only for frames that are shown.
- **`backlight logo dither on|off`** on the console (RAM only, on after a start) for a comparison on silicon.
- **Build:** all emulator checks pass (the emulator does not run the logo); `work/fwbuild/m3-0.29/` (`476238fd…0e74`,
  `0x33000` bytes), `.bss` ends at `0x20023980`, 1.4 KiB below the stack limit.

## 2026-11-17 16:55–16:57 – M3 0.29 on the keyboard: the logo's breathing is smooth

**Flashed 16:55 with approval** (verify OK `476238fd…0e74`), start 28: `backlight: record 3 of 8 (format 2) …: keys
on, mode 14 level 5 speed 1 colour 3, logo on, mode 3 level 2 speed 4 colour 0`; `backlight` shows `dither on`.

- **The user, by eye:** logo mode 3 (breathing) at level 2 and speed 4, the setting that looked stepped on 0.27 and
  0.28: **smooth, no visible steps; no flicker**, also not at the dark end. No A/B with `dither off` (not needed, the
  user).
- **Frames:** `led` 958, then 1892 about 11 s later: about 85 frames/s (frames equal to the last one are not sent);
  done bit not seen 0. `info`: 17 870 passes/s, 8953 cycles per pass (0.27, lighting off: 19 260).
- **Logo mode 5 works** (the user, about 17:00): Fn+; to `L5 ESC`; the five lights follow Esc's colour as described.

## 2026-11-17 17:02–17:25 – M3 0.30: the idle dim and dark fade over 1 s

The user (on 0.29): at the 60 s dim the animation seems to restart, which is jarring; wanted: the animation carries
on, the lights fade over about a second.

- **Cause, as far as found:** nothing resets an effect at the dim (no `reset` on the idle path; the effects step on
  while dimmed). The brightness fell to 25 % in one frame; that jump is the likely "restart" (inference; with the
  fade the user no longer sees one).
- **`State::brightness`:** the idle level in 256ths: full, a linear fade over `FADE_MS` (1000) to 25 % from 60 s, a
  fade to 0 from 120 s; `Idle::Dark` (effects stop, chain off) only after that fade. Caps (`scale`, `dither`) now in
  256ths of an output step. During a fade (`fading`) frames every 10 ms and every LED dithered (remainders for all 89
  LEDs, start `51 i mod 256`), else a key at level 1 would fall through 6 steps. A key press still restores at once.
- **SRAM:** the fade first left `.bss` 416 bytes below the stack limit; `compose` (with `dither`, `scale`) moved to
  XIP (`link/m3/xip-sections.x`; it runs once per frame): `.bss` ends at `0x20023920`, 1.5 KiB below.
- **Build:** all emulator checks pass; `work/fwbuild/m3-0.30/` (`0e472869…a633`). **Flashed 17:17 with approval**
  (verify OK). `info`: 16 680 passes/s, 9592 cycles per pass (keys mode 7, logo mode 5).
- **The user, by eye:** the dim at 60 s is a smooth fade and the animation carries on; the fade to dark is good.

## 2026-11-17 17:25–17:37 – M3 0.31: cheaper per-pass lighting checks

- **Change:** `backlight::ticks` converts with a 32-bit division (`mtime_hz / 1000`, off by at most 6 ppm at 160
  MHz) instead of a 64-bit library call; the fade checks (`fading`, `brightness`) run only while something is lit and
  `brightness` only when a frame is composed; the effect step divides only when at least 1 ms has passed.
- **Build:** all emulator checks pass; `work/fwbuild/m3-0.31/` (`4dfb86ed…9bb0`), `.bss` ends at `0x20023A20`, 1.2
  KiB below the stack limit. **Flashed 17:33 with approval** (verify OK).
- **`info`, same settings** (keys mode 12 level 5, logo mode 5 level 5, USB, loop not sleeping), cycles per pass:

  | State | 0.30 | 0.31 |
  |---|---|---|
  | dimmed (about 90 s) | 10 043 | 9 163 |
  | dark (about 130 s) | 9 603 | 8 501 |

  0.31 active (3 s after the start): 8 888.
- **Flash wear (asked by the user):** reads (XIP code, the effect tables) do not wear NOR flash; only programs and
  erases do. Ours: the settings saves (a 0x200 slot each, one sector erase per 8 saves) and firmware updates.
- **SRAM candidates for XIP** when the room is needed (cold, not on the flash-command or start-up paths; to be
  checked with check-xip): `power::status` (1.9 KB, console), `<keymap::Action as Debug>::fmt` (1.2 KB),
  `screen::gauge_picture` (0.8 KB, Fn+B). The 23 KB `Join5` session future is most of `.text` (inlined async code).

## 2026-11-17 21:15–22:00 – The tilt: one motor, no end stop; M3 0.32 drives it with a run-time limit

- **From the user** (with the producer's answer and a photo, `work/pictures/20261113_163804.jpg`): only the left
  piston has a motor; the right one is passive, and the producer says that is normal for this model. On the
  daughterboard `M1` holds the motor's red/black cable and `M2` is fitted but empty. The buttons are two dedicated
  ones to the right of the display, above the arrow keys. With fw 1.13 the motor **stalls** at the end of travel while
  a button is held (no end stop); full travel takes about 5 s.
- **TC118S datasheet** (ChipSourceTek V1.1): one H-bridge, `INA`/`INB` with about 1 MΩ pull-downs, L L = standby
  (outputs Hi-Z), H L / L H = the two directions, H H = brake; no enable pin. So pins 40/43 switch something else
  (perhaps the motor supply). One driver for one motor fits the user's report.
- **Static, fw 1.13:** the tilt buttons' dispatcher cases (function − 9: `0x4F` → `0x46` → pin 41, `0x50` → `0x47` →
  pin 36), the init, button and sleep sequences, and the PWM channel registers: [hardware.md](hardware.md#tilt-motor-2026-11-17).
  The PWM is 1 µs (1 MHz) with the compare at 90 %; no timer limits a run.
- **M3 0.32** (`src/motor.rs`, `src/bin/m3/tilt.rs`; [firmware/README.md](../firmware/README.md#the-tilt-m3-032-033)):
  fw 1.13's drive, but a run stops at release, after 6 s, or when a tilt button goes down while it runs; every run is
  logged with its length. `tilt 36|41 MS` runs it from the console. `soc::safe_pins` now also drives 36 and 41 low.
  SRAM was full again: `power::status` and `screen::gauge_picture` moved to XIP.
- **Build:** all emulator checks pass, the new tilt check included (a 2 ms run on pin 41 stopped by its limit, writes in
  fw 1.13's order); `work/fwbuild/m3-0.32/` (`10d3c538…99ca`, `0x35000` bytes), `.bss` ends at `0x200234A0`, 2.6 KiB
  below the stack limit. **Flashed 21:42 with approval** (verify OK).

## 2026-11-17 21:42–22:10 – M3 0.32 on the keyboard: the tilt works; travel is about 15 s; M3 0.33 estimates the position

- **Start-up:** `tilt`: stopped, PWM not set up. **`tilt 41 300`:** the status printed during the run shows the clock
  register `0x60C0C000` (crystal, ÷1, gated on), enable `0x2`, channel 1 control `0x7`, counter 14, compare 21, period
  24; stopped by its limit after 300 ms. The user heard the motor but saw no movement (it was at the top, see below).
  **`tilt 36 300`:** channel 2 the same; the user felt it go down. So **pin 41 = up, pin 36 = down**.
- **Buttons, with `log on`:** (3,15) `Vendor(0x4F)` drives pin 41 and is the upper button (up); (3,14) `Vendor(0x50)`
  pin 36, the lower one (down). Releases ended runs (294–5819 ms), and holds were stopped at 6000 ms by the limit.
- **Travel:** from flat, up took three 6 s holds with the top reached in the third; then down 6000 + 6000 + 2672 ms,
  released at flat. The user's stopwatch (pauses included): up 23 s, down 19 s. The speed is the same as with fw 1.13
  (the user), so the first guess of 5 s was off: **about 15 s each way**, and 0.32's 6 s per press is too short.
- **M3 0.33** (the user's choice of the options offered): an interval that surely holds the piston, moved by each run's
  time at the travel times (up 16 s by default, down 14.7 s); each run may last the time to the end from the far side of
  the interval plus a 1 s margin (the user's choice); a run that lasts its whole limit has reached the end, which
  re-zeroes the interval. Kept across restarts in `.noinit` after the crash record (`link.x` now places `.noinit`
  before `.noinit.*`, so the crash record keeps its address). Console: `tilt up|down [MS]`, `tilt travel UP DOWN`
  (RAM), `tilt forget`. Directions renamed up/down in `motor.rs` and `keymap.rs`.
- **Build:** all emulator checks pass (the smoke test starts with the position unknown; the crash record runs carry
  `.noinit` and still find the record at `0x20027F00`; the estimate's record sits at `0x20027F68`);
  `work/fwbuild/m3-0.33/` (`d19b798e…086d`, `0x35000` bytes), `.bss` ends at `0x20023960`, 1.4 KiB below the stack
  limit. **Flashed 22:05 with approval** (verify OK).

## 2026-11-17 22:05–22:25 – M3 0.33 on the keyboard: the travel times measured; M3 0.34 builds them in

- **Start-up:** `tilt: position 0-100 % (not known: no record from before)`; limits 17000 ms up, 15700 ms down.
- **Holds, from flat** (`log on`): up 17000 ms, stopped by its limit (the estimate then said 100 %), short of the top
  (the user); an 851 ms press took it the rest of the way. Down 14879 ms, released at flat. So 16 s up was too short.
- **With `tilt travel 17600 14800` (RAM):** up 17789 ms, released, the user saw it stop just short of the top; 72 ms
  and 399 ms presses took it up, with about 0.3 s of strain. Down 15191 ms, released at flat. Release times include
  the user's reaction.
- **M3 0.34:** `UP_MS` 18000, `DOWN_MS` 15000; nothing else changed. All emulator checks pass; `work/fwbuild/m3-0.34/`
  (`9cbc189f…7716`, `0x35000` bytes), `.bss` as 0.33. **Flashed 22:18 with approval** (verify OK). At start-up:
  `tilt: position 0 %, kept across the restart`: the estimate survived the loader entry and the flash write (SRAM
  stays powered); limits 19000 ms up, 1000 ms down.

## 2026-11-18 09:30–10:25 (offline, static) – fw 1.13's display pictures and animations located and extracted

Details in [display-fw113.md](display-fw113.md); tool `tools/c87-display-images.py` (renders into `work/`, not
committed).

- **Read:** the display part of the renderer `0x1301E250`, the mode set-up `0x1301DDC2`, the one-colour draw
  `0x1301CE68`, the label draws `0x1301CBCE`/`0x3000800A`, the scheduler's display counters in `0x1302C642`, the vendor
  dispatcher's display cases (`0x13020B40`, switch on function − 9), and the default writes of `0xFC000`/`0xFD000`.
- **Found:** modes 1–3 are in the image (mode 1: 7 mono frames at `0x13048E3C` in the order `0x130452C4`; modes 2
  and 3: 24 and 30 BGR frames of 576 bytes behind the pointer tables `0x13048EE4`/`0x13048F44`); 11 status pictures
  (start-up heart, USB, 2.4 GHz, BT1–3, battery ×3, Windows, Apple); the 96 key labels at `0x13050BA8` (image n = key
  index n); mode 4's picture and mode 5's GIF are RGB565 (little-endian) in flash at `0xFC000`/`0xFD000`, with
  defaults in `.data` (`0x2000D05C`: a heart; `0x2000D1DC`: one pink frame). `flash-1.bin` holds the defaults.
- **Checked:** every group rendered as a recognisable picture (dinosaur with fire, green code rain, eyes, icons,
  heart), so the formats, byte order (B, G, R; RGB565 LE) and frame tables are right; the pixel map `0x130482A0` is
  `89 + 16 r + c` for all 192 entries; the bytes after key label 95 are not pictures; the APNG output decodes (ffprobe:
  24 frames for mode 2).
- **Corrections:** `C203` is "no key labels", not an orientation flag (lighting-fw113.md); flash `0xFD000`–`0x100000`
  is the GIF area, not "lighting / profile config" (flash-map.md); the `ABIN` header word at `0x08` is not the payload
  CRC (that is word `0x10`; comment in `firmware/src/display.rs`).
- **The display button (10:40, on the keyboard, with the user):** the inference above that `v2B` is on no key was
  wrong. Cable in, `tools/c87-console.py "log on" --log 45`; the user pressed a capless, unlit button left of the tilt
  buttons, below the display's lower left corner: `key (3,12) down Vendor(43, 0)` / `up` each time, then Esc as
  `key (0,0) down Key(41)`. So (3,12) is fw 1.13's display-mode button (`v2B`; with Fn `v51`, labels on/off).
  layout.md and display-fw113.md corrected.

## 2026-11-18 10:30–10:57 – M3 0.35: fw 1.13's display modes on the keyboard, all work

- **Built** (`dotmatrix.rs`, firmware/README.md "The display's modes"): all emulator checks pass, including the new
  `LED_SELFTEST` 9/11 (mode 2's dinosaur frame and mode 4's heart equal the vendor data at level 4). First link failed
  "RAM full": functions with `link_section` were inlined into SRAM callers; `#[inline(never)]` fixed it.
- **Flashed 10:51 with approval** (verify OK, `83f4cf19…7c76`). Start-up: `display: off, mode 1 …; custom picture at
  0xfc000, 1 GIF frame(s)`. **The user: every mode, the keys, labels and the stored settings work.**
- **Stack:** `info` 3780 of 16 768 bytes never used. The emulator's deepest SP is `0x20024C30` for both 0.34 and
  0.35, so the peak did not grow; the margin shrank (4816 → 3760 bytes above `.bss`) because `.bss` ends 1 KiB later.
- The console log of the morning (`work/console/2026-11-18.txt`, which held the user's typing from `log on`) was
  deleted at the user's request.

## 2026-11-18 20:00–20:17 – the driver reports the dongle's link as `wireless_status`

- **Change** (`kernel/hid-rdmctmzt.c`, copied into `work/linux-hid`): on the dongle (`36b0:2002`), each poll first
  sends `AA D0`; the dongle's answer and its own `AA D0` on a link change set the USB interface's `wireless_status`
  from byte 13 (`00` connected, anything else disconnected). checkpatch `--strict` clean; builds against 7.3.4.
- **On the hardware (the user, temporary `rmmod`/`insmod` of the new build, M3 0.35):** after loading, `connected`
  and the battery in UPower; Fn+5 → `disconnected`, the battery gone from `upower -e`; Fn+4 → `connected`, the battery
  back. UPower named it `battery_…` at first and `keyboard_…` after it came back (UPower's type detection; not
  investigated).
- The layered RPM still holds the old module: the next reboot loads it until the RPM is rebuilt (`kernel/build-rpm.sh`).

## 2026-11-18 (offline, static) – what the dongle's `AA D0` link byte shows when the keyboard goes away

For the driver's link handling (kernel/README.md): can `wireless_status` stay `connected` while the keyboard is off?
Sources: `work/out/dongle0102_flash.asm`, the 1.05 SRAM code decompiled into `work/out/d105-sram-all.c`
(`DecompByName.java FUN_ram_3000`), the earlier `work/out/dongle-0102-vs-0105.md` §3.

- **0102's SmartRF event handler** (flash `0x13007510`, the SRF event strings at `0x13012EF0`–`0x13012F70`) [C]:
  event 0 `PAIR_START` → link byte `gp+116` = 1; 2 `PAIR_FAILED` → 0; 3 `CONNECTE_START` → 2; 5 `CONNECTE_FAILED` → 0;
  7 `CONNECTED` → 0; 11 `DISCONNECTED` → 2 and a type-3 message to the main loop; event 1 sets the flag `gp+114`.
  This is the byte 13 that `AA D0` reports. So **after a failed (re)connect the dongle reports `00`, the same as
  connected**; the handler for event 5 starts nothing new.
- **The SmartRF state machine (1.05, `0x3000AF60`, next to `srf_link_layer_host.c` asserts)** [C for 1.05; H that
  0102 does the same, it has the same SmartRF files]: event 3 starts a connect attempt with a deadline (start time plus
  a 16-bit configured value); while the attempt runs and the deadline has not passed, it retries every 1000 ticks; at
  the deadline it returns event 5 (`CONNECTE_FAILED`). A link is dropped after a count of missed connection events
  (the limit from bits 20–27 of a connection parameter, `0x3000AF60`/`0x3000B188`). The deadline's value was not found.
- **0102's main loop, `0x1300F94C`–`0x1300F96A` and `0x1300FAA8`** [C for the code, H for the meaning]: when `gp+114`
  is set (event 1), it asks the link layer whether a link is up (`0x30009F98`, link-layer state 8 or 9): yes →
  byte `00`; no → byte `02` and a call to `0x13011CC6` (probably a new connect attempt). So `00` can also be corrected
  back to `02`, but only on event 1, whose source was not found.
- **The periodic `AA D0`** goes out every fifth 2-s tick only when the byte changed (`0x1300FBE2`); a host `AA D0`
  gets the byte at once (`0x1300FAF4`).
- **Conclusion:** keyboard off → `DISCONNECTED` (`02`) after the missed-event limit → reconnect attempts → possibly
  `CONNECTE_FAILED` (`00`) at an unknown deadline. Measured the same evening (next entry): not within 7.5 min, but a
  freshly powered dongle reports `00` without a keyboard.

## 2026-11-18 20:44–21:36 – the dongle's link byte with the keyboard off (observed, read-only)

Keyboard M3 0.35 on the radio, dongle `0x0102`, driver loaded (its usual poll: `AA D0`, `AA 10`, `AA 30`, `AA 11`
once a minute). Logged by `work/link-watch.py` (reads copies of the dongle's interface-1 `AA` reports from hidraw, plus
`wireless_status` and the battery's sysfs values; nothing sent) and `upower --monitor-detail`; logs
`work/link-watch-20261118-2044*.txt` and `-2053*.txt`. The user switched and plugged.

- **Power switch off with the link up** (20:45:22, cable out): the dongle sent its own `AA D0` with byte 13 = `02`
  at once; `disconnected`, UPower removed the battery 27 ms later. **Byte 13 stayed `02` for 7.5 min** (every poll). On
  at 20:52:47: an `AA D0` with `00`, the query right after, 98 % discharging in UPower 0.4 s later. So the
  `CONNECTE_FAILED` → `00` path (static entry above) did not show within 7.5 min.
- **Dongle replugged with the keyboard off** (off 20:55:02, `02` at once as above; replug 20:56:00–20:56:08): the
  fresh dongle answered **`00` for 38 min** (20:56:10–21:34:04, 38 polls) with no keyboard: `wireless_status` =
  `connected` the whole time. The battery stayed unregistered, since the keyboard never answered, so UPower showed
  nothing. This is the "never started" `00` (bss).
- **Keyboard on again** (21:33:49, it enumerated on USB: the cable was in): the dongle sent **no** `AA D0` (the byte
  did not change), so the driver found the keyboard only at its next poll (21:34:04). `AA 10` was answered (`55`),
  but **`AA 30` was refused (byte 7 = `0x0F`) at 21:34, 21:35 and 21:36**: M3 has no charge to report after a start
  with USB power (`battery::cell_now` is `None` "with USB power since start-up", `battery::status`), so the battery
  does not appear while the cable stays in. Firmware gap, not the driver's.
- **Consequences for the driver:** byte 13 = `00` does not mean the keyboard is there (after a dongle power-up it
  never does until a link has come and gone). A keyboard that appears in that state is only seen by polling. A
  refused command (`0x0F`) still proves the link; only a missing answer does not.

## 2026-11-18 21:40–21:59 – the driver: retries, and the link taken from the keyboard's answers

- **Change** (`kernel/hid-rdmctmzt.c`, copied into `work/linux-hid`; the user's choices: 3 failures, `disconnected`
  after 3 silent polls, 10 s polls while the keyboard is missing): kernel/README.md "Link status" and "Polling".
  checkpatch `--strict` clean, built against 7.3.4, signed with the MOK key; loaded by the user with `rmmod`/`insmod`.
- **Fake keyboard** (`work/uhid-rdm-test.py`, `/dev/uhid`, `36b0:2009`; the user ran it with `sudo`): polls at
  2.0 s (OK 85 %), 62.6 s (dropped, battery still 1/85), 68.7 s (OK, 1/80), 132.2 s (battery refused), 137.3 s
  (dropped), 143.5 s (dropped; not present at 144.7 s), 205.9 s (OK, 1/75). Retries came 5.1–6.1 s apart (the 1 s
  timeout included) and the minute polls 60.5–63.5 s apart (timer slack at 60 s). As designed.
- **On the hardware** (M3 0.35, cable out, `work/link-watch-20261118-2155.txt`): power off 21:55:34 → `02`,
  `disconnected` at once; on 21:55:47 → `connected`, 100 % 0.4 s later. Off 21:56:57 → `disconnected`, not present.
  Dongle replugged 21:57:34 with the keyboard off: byte `00` again, no `wireless_status` at first, polls at 21:57:40,
  :46, :53 without an answer → `disconnected` at 21:57:55; then a poll every 11.3 s (10 s + the 1 s timeout). Keyboard
  on → found at the 21:59:00 poll: `connected`, 100 %. Before that (21:43, cable in since its start) M3 refused
  `AA 30`; the driver retried twice after 5 s, kept `connected` (the keyboard answered `AA 10`) and went to the minute.

## 2026-11-18 22:20–22:43 – M3 0.36: the last cell reading kept in flash, on the keyboard

- **Why:** after a start with USB power M3 had no cell reading, refused the host's `AA 30` (`0x0F`) and showed `CHG`
  (entry 20:44–21:36 above). Fw 1.13 keeps its percentage in flash for this (hardware.md, "When the vendor samples").
- **Change** (firmware/README.md, "The stored cell reading"): battery sector `0x6E000` (erased in the vendor dump
  `flash-1.bin`, as bank B's `0xE4000`); `flash.rs` allows writes from there, the XIP limit moved to `0x1306E000`.
  Writes: once per plug-in, on battery at ≥ 10 mV change and at most every 30 min; 16-byte records, one erase per 256.
  SRAM was full: the new code and `write_adc` run from XIP; 128 bytes left above the 16 KiB stack reserve.
- **Emulator:** all checks pass; the new one stores 3919 mV on battery as record 1 and reads it back at a start with
  USB power without writing.
- **On the keyboard** (approved by the user, cable in; `c87-console.py loader`, `xloader.py write 0x2000 … --yes
  --reboot`, verify OK `63c779ab…3082`, 22:38): started with the cable in, nothing stored. Cable out 2 min → record 1
  4114 mV; back in → record 2 4112 mV (the reading before the replug); off/on with the cable in → Fn+B 99 % with the
  bolt (the user), and over the radio `AA 30` = `55 63 01` (99 %, charging) at 22:42; UPower 99 %, charging.

## 2026-11-19 10:45 – UPower and Fn+B disagree (94 % against 88 %): load on single readings; M3 0.37

- **Observed** (the user, M3 0.36, on battery over the radio): UPower showed 94 %, Fn+B 88 %. UPower's history
  (`GetHistory charge`, 09:59–10:45, one value per driver poll a minute) swung 94, 88, 93, 91, 88, 94, 89, 93, 94, 88;
  the last 88 was probably the Fn+B's reading, which UPower got at its next poll.
- **Cause (from the code):** both use `battery::level` through `Sample::percent`; neither smooths. `AA 30` answers
  `level(cell_now)`, the latest single mean of 4 readings (the history's once a minute, or the gauge's); Fn+B takes a
  fresh reading at the key press and also sets `cell_now`. On the curve near 90 % one point is about 6.5 mV (88 % =
  4023–4028 mV, 94 % = 4063–4069 mV), so the swing is about 40 mV. **Inference:** the load after key presses (the
  lighting woken from its idle dim or dark, the display, the radio). fw 1.13 hides this with its smoothing (on battery
  its percentage only falls, 1 % per about 30 s; hardware.md).
- **Fix (M3 0.37, the user's choice of three):** on battery the cell is the highest reading of the last 10 minutes
  (the history's on-battery entries and the reading now, `State::rest`, from XIP); the host's query, the gauge, the
  low-battery gauge, the charge lead and the stored cell use it. It can rise after an idle stretch; under a load for the
  whole window it is the loaded cell. Alternatives not taken: fw 1.13's falling-only rule, or both.
- **The user's check (11:17, M3 0.36, lighting off, 3 min idle):** Fn+B and UPower both 88 %. Not independent: the
  Fn+B reading becomes `cell_now`, and UPower's history shows 88 at 11:17:24 only, 93 again at 11:18:26. So Fn+B reads
  about 5 points low even with the lighting off; the load at the key press is not (only) the lighting (open: the
  radio's report, the LED chain's supply). The GNOME extension's popup was also stale (its own bug: upstream issue
  #166, PR #167), which explained the user's screenshot, but not the swing in UPower's D-Bus history.
- **Flashed** (approved, cable secured; `c87-console.py loader`, `xloader.py write 0x2000 … --yes --reboot`) at
  11:25: verify OK `d77bd30a…b8b0`; the console reports `M3 0.37`.

## 2026-11-19 12:05 – `hid-rdmctmzt`: upstream kernel review fixes (offline)

- **Fixes in `kernel/hid-rdmctmzt.c` and `kernel/0001-HID-rdmctmzt-add-driver-for-RDMCTMZT-keyboard-batter.patch`:**
  - **Unbind / hot-unplug / PM teardown:** wake `rdm->done` (`complete_all`) in `.remove` and `.suspend`, bail out of
    in-flight polls on `stopping` / `-ENODEV` / `-ESHUTDOWN` (preventing multi-second stalls while `hid_device_remove()`
    holds `driver_input_lock` and post-`stopping` `devm_power_supply_register()` / uevents), reset `wireless_status` to
    `USB_WIRELESS_STATUS_NA` on unbind, and add `.suspend` / `.resume` / `.reset_resume` callbacks.
  - **HID report framing & validation:** prepend report ID `0x00` (`raw_len = rdm->len + 1`) for `hid_hw_output_report`
    so unnumbered reports match the HID/UHID/HID-BPF transport contract, reject short writes, validate both unnumbered
    `HID_INPUT_REPORT` and `HID_OUTPUT_REPORT` (`RDM_ANSWER_LEN`..`U8_MAX`) before `hid_hw_start()`, and copy replies
    out under `rdm->lock`.
  - **Dongle `0x0105` & link/workqueue handling:** map `bcdDevice >= 0x0105` connected byte `0x04` alongside `0x0102`'s
    raw `0x00`, abort pending RF waits on unsolicited link-down `AA D0`, report `disconnected` immediately on the first
    unanswered poll while `wireless_status` is still `NA`, move delayed work from deprecated `system_wq` to
    `system_dfl_wq`, and wait with `wait_for_completion_interruptible_timeout()` so idle 10 s searches do not add
    `TASK_UNINTERRUPTIBLE` load.
  - **Power supply & metadata:** add `POWER_SUPPLY_PROP_MANUFACTURER` (`"RDMCTMZT"`), strip the `"RDMCTMZT "` prefix
    from `MODEL_NAME`, check `power_supply_powers()`, log with `%pe` / `hid_err_ratelimited()`, use `scoped_guard` /
    `guard(spinlock_irqsave)`, and set `erlendj@gmail.com` in `From:`, `Signed-off-by:` and `MAINTAINERS`.
- **Checked offline:** builds cleanly with `W=1` against `7.3.4-ogc6.1.fc45.x86_64`; `checkpatch.pl --strict --no-tree`
  reports 0 errors, 0 warnings, 0 checks on both `kernel/hid-rdmctmzt.c` and the generated patch. Not yet reloaded on
  the running host.

## 2026-11-22 16:25 – `hid-rdmctmzt`: match `hid-generic` quirks and `reset_resume` on input interfaces

- **Why:** `hid-generic` sets `HID_QUIRK_INPUT_PER_APP` before `hid_parse()` (splitting interface 2's Mouse, System
  Control, Consumer Control and NKRO Keyboard collections into separate `input_dev` nodes instead of merging them into
  one) and calls `hidinput_reset_resume()` in `.reset_resume` when `HID_CLAIMED_INPUT` is set.
- **Change:** added both to `kernel/hid-rdmctmzt.c`, synced `work/linux-hid` and `work/upstream-patch`, regenerated
  `kernel/0001-HID-rdmctmzt-add-driver-for-RDMCTMZT-keyboard-batter.patch`. Builds cleanly with `W=1`; `checkpatch.pl
  --strict --no-tree` reports 0 errors, 0 warnings, 0 checks.

## 2026-11-22 16:30–17:06 – `hid-rdmctmzt`: firmware-independent link byte, hardware test, boot loading without RPM

- **Link byte:** the `bcdDevice >= 0x0105` branch (link up only on `0x04`) is removed. It rested on static analysis of
  dongle 1.05 only (hardware.md: "what the states mean is a hypothesis"). Now only byte 13 = `0x02` rules out a link
  and the keyboard's answers decide the rest, on any dongle firmware.
- **Update blocked by the layered RPM:** `uupd` failed with `nothing provides kernel-uname-r = 7.3.4-ogc6.1.fc45.x86_64
  needed by kmod-hid-rdmctmzt-0.1-1.git9de8ab7`: the new base image has a new kernel. The RPM is replaced by
  `/var/lib/hid-rdmctmzt/<kernel>/hid-rdmctmzt.ko` (SELinux `modules_object_t`) and `hid-rdmctmzt-load.service`
  (`insmod` at boot, skipped without a module for the running kernel), installed by `kernel/install-module.sh`
  (16:34, by the user; the label checked with `ls -Z`).
- **Hardware test** (the user, approved; keyboard M3 0.37 over the radio, dongle `0x0102`; `work/kmod-watch.py` logged
  sysfs and the kernel log to `work/kmod-test-20261122.txt`; build `b51eed26…`):
  - **Dongle interface 1 hung since the boot at 15:51** (confirmed by behaviour): two fresh probes (16:35, 16:40) stayed
    `disconnected` while 34 key reports came through the dongle in 75 s (16:45, read-only `hidraw0` count, contents not
    kept) and no vendor report appeared on `hidraw1`. Replugged at 16:50:08 → `connected`, 95 % at 16:50:16. At that
    boot `hid-generic` held the dongle for 5 s before `hid_rdmctmzt` bound (15:51:01.9 → 15:51:06.8), so **loading
    the driver at boot does not always prevent the hang** (correcting 2026-11-18).
  - Keyboard on the cable: the power switch did not drop the radio link (the cable powers it), nothing changed.
  - Cable out: power off 16:58:18 → `disconnected`, battery `present=0` at once (its own `AA D0`); on → `connected`, 94 %
    at 16:58:40. `rmmod` 19 s after power-off: 0.82 s (the driver was idle, link `02`; the in-flight wait path is not
    covered by this test). `insmod` 17:00:56 → `connected` 17:01:06.
  - Suspend 17:01:24 → resume 17:01:52 (USB reset of the dongle): still `connected`; read-only `hidraw1` at 17:04:56
    shows the driver's poll answered (`AA D0` byte 13 `00`, `AA 10`/`30`/`11` with `55`, 0x5e = 94 %).
  - Odd single reading: 86 % at 16:51:19 between 95 % and 96 % (M3, charging).
- **Patch** regenerated with `git format-patch` in `work/linux-hid` (base `72080651`); the "Tested" paragraph now says
  what was tested; `checkpatch.pl --strict` clean.

## 2026-11-22 17:10–17:12 – M3 0.37: a held Shift is released after 7 ms and comes back only with the next key

- **Symptom (the user):** Ctrl+Shift+V in the terminal sometimes does nothing and the next one pastes with `^[[200~`
  … `~` around the text: bash got Ctrl+V (quoted insert), which eats the bracketed-paste `ESC`.
- **Captured** (read-only `hidraw0` of the dongle, `work/combo-sniff.py`: modifiers and V only, other keys counted, not
  identified; `work/combo-sniff-20261122.txt`; M3 0.37 over the radio): 2 of about 48 presses failed, both the same:
  `LCtrl` → `LCtrl+LShift` → `LCtrl` again **7.0 ms later** (17:10:46 +21.0/+28.0 ms; 17:11:44 +58742.8/+58749.8 ms)
  → `LCtrl+V` → `LCtrl+LShift+V` **10 ms after V** (+446.0/+456.0; +58816.2/+58826.2).
- **Reading** (inference from the code, [C] for the timings): 7 ms is `RELEASE_US`, so the firmware saw Shift open
  once (a bounce, `Report::Toggle`) and never the toggle back to closed. The row words that would correct it are only
  asked for after a batch of events (`kscan::poll`, `+0x18` bit 16) and come up to one `+0x38` period (10 ms) later;
  the V press asked for them, and they put Shift back 10 ms later (`Report::Rows`, `resync_fixes`). So a toggle lost
  or filtered after the last event of a batch leaves the key wrong until any other key changes. Whether the block or
  our row-word read loses it is open (the row words of the batch may have been read during the bounce).
- Not the driver: the reports are wrong on the wire from the dongle.
- **fw 1.13 for comparison** (static, `work/out/kscan-dec*.txt`; hardware.md "How fw 1.13 rides out a bounce"): it
  drops every event byte within 10 ms of a key's last accepted toggle, so a bounce's later toggles never touch the
  state; the row words set absolute levels; its 7 ms release debounce comes on top. M3 0.37 lacks the lock-out.

## 2026-11-22 17:20–17:45 – M3 0.38 (built, not flashed): `kscan` bounce handling; UPower `gaming-input`

- **Emulator model** (`tools/emu-vendor.py`): `--kscan` changes ending in `!` change a key without an event byte;
  `--kscan-rows-period US` raises the row words only at multiples of the period (silicon: 10 ms).
- **0.37 reproduces the field failure in the model** (`work/kscan-bounce.sh`, throwaway): a held key that bounces up
  1 ms after its press and back silently gives `K down, K up, V down, K down, …` with row words at once (the capture's
  pattern) and `K down, K up, K down, …` with a 10 ms period. Bounces with every edge delivered were fine in 0.37.
- **0.38** (`matrix.rs`, `kscan.rs`; firmware/README.md "Bounces"): fw 1.13's 10 ms lock-out, the row-word request
  kept when events came in the same pass, and releases confirmed by row words read after they fall due.
  `<keymap::Action as Debug>::fmt` moved to XIP for the SRAM. All five scenarios (lost re-close, press bounce, release
  bounce, 5 ms tap, retype after 12 ms) give the scripted key sequence with row words at once and every 10 ms;
  `tools/build-firmware.sh m3` passes, with the lost-edge scenario added as a check. Image `04192794…1c84`,
  `0x38000` bytes, `work/fwbuild/m3-0.38/`; deepest stack 4464 bytes above `.bss`.
- **UPower showed the dongle's battery as `gaming-input`** (`upower -i`): udev's `input_id` marks the split-off
  "System Control" input `ID_INPUT_JOYSTICK=1` (key bits `0x110`–`0x117`; corrected 2026-11-23: the cause is the
  two hat axes, see the entry of 19:30), and UPower takes the type from the sibling
  inputs. hid-generic splits the same way (`HID_QUIRK_INPUT_PER_APP`); the driver did not before `67a35db`. Fix:
  `tools/udev/70-ctrl87-input.hwdb` (`ID_INPUT_JOYSTICK=0`; the match checked with `systemd-hwdb --root … query`).

## 2026-11-22 19:19–19:27 – M3 0.38 on silicon: Ctrl+Shift+V test, the full-speed fallback seen

- **Flashed 19:19** (`xloader.py write 0x2000`, verify OK, console `M3 0.38`).
- **Ctrl+Shift+V test** (`work/combo-sniff.py`, read-only; capture
  `work/console/combo-sniff-038-20261122-1924.txt`): 103 V presses with Ctrl+Shift held, **0 with Ctrl and no
  Shift**; the user did not see the failure. `scan`: 1214 `kscan` events, 0 bad bytes, 101 dropped by the 10 ms
  lock-out, 5 keys corrected by row words. The failure was intermittent, so this is good evidence, not proof; the
  user keeps watching in daily use.
- **The full-speed fallback, first seen on silicon:** the PC restart for the system update (kernel
  `7.3.4-ogc8.1`) at about 19:22 gave `usb: bus reset, full speed` at 137 100 ms, `full-speed link: reconnecting
  with full-speed descriptors`, and the keyboard works at 12 Mbit/s (sysfs `speed` = 12). It stays at full speed
  until a replug or restart (the flag survives the soft reset by design). Why the host chose full speed at boot is
  not known (inference: the PC firmware's enumeration).

## 2026-11-22 19:30–19:55 – `hid-rdmctmzt`: upstream review round, stable battery name upstream

- **Review** (reviewer subagent, read-only): ready after fixes. Fixed in `kernel/hid-rdmctmzt.c`: the probe error
  path left the work queued (a dongle `AA D0` between `hid_hw_start()` and a failed `hid_hw_open()` could run it on
  freed memory) → `rdm_stop_polling()`, shared with remove and suspend; `#ifdef CONFIG_PM` → `pm_ptr()`; a transport
  `-ESHUTDOWN` (endpoint flushed by a USB reset) is now a lost poll instead of the end of polling. Commit message:
  the not-present rule corrected, why not hid-input's battery or a descriptor fixup, shorter subject, the dongle hang
  as a note below `---`.
- **The stable battery name is now upstream** (`rdmctmzt-<product>-<serial>-battery`, the device name without a
  serial; precedent: `hid-asus`, hid-input use `uniq`); `kernel/local-stable-name.patch` is gone.
- **Checks:** `make W=1` clean, `checkpatch.pl --strict` clean, the patch applies on hid.git `for-next`
  `4a30b295fc34`. On the hardware (M3 0.38 through the dongle, module `8771e86a…` installed with
  `install-module.sh --now`): name unchanged after the reload and a dongle replug (HID `.000B`–`.000D`), suspend
  19:53:12 → resume 19:53:31 polled at once (UPower updated 19:53:31), `wireless_status` `connected`, no kernel warnings.
- **Still open before sending:** the retest with vendor fw 1.13 over USB and through the dongle (the "Tested"
  paragraph lists only what this revision ran with), and whether the minute poll disturbs the vendor's web
  configurator session.

## 2026-11-22 19:55–20:30 – driver with vendor fw 1.13; dongle updated to 1.05; M3 0.38 through 1.05

- **Driver with 1.13** (bank A erased with `ff-4k.bin` 19:55, bank B booted): over USB `rdmctmzt-2009-199712170414-battery`
  (100 %, full), the dongle's battery hidden by `wireless_status` = `disconnected`; through the dongle (Fn+4) the
  dongle's battery present at once. The vendor web configurator connected to the keyboard over USB and used for about
  3 min with the driver polling: no error or disconnect (the user). Through the dongle the configurator only shows the
  dongle. "Tested" paragraph of the patch updated to this revision's actual runs.
- **Dongle updated `0x0102` → 1.05** with the vendor web configurator (the user, about 20:12) after a fresh dump
  (`work/xloader/dongle-flash-4-pre105.bin`, identical to `dongle-flash-1.bin`, `8d46244e…`: the way back). Now
  `bcdDevice` 1.05, product string `Ctrl 87 2.4G`. Release note: 优化接收器连接驱动卡顿问题 ("improve the receiver
  connection / driver lag"). **The update erased the pairing** (static: the DFU task erases the KV store
  `0x3E000`–`0x40000`); re-paired with 1.13: long Fn+4 (display blinks fast with a Wi-Fi icon), then the dongle replugged.
- **Static 1.05 against `0x0102`** (subagent, decompiles in `work/out/q105*.c`): the interface-1 hang is **not**
  fixed (busy flag `gp+168` set at `0x1300C25A`, cleared only in the completion `0x1300BB88`); the PID lag is fixed
  (answers carry the received PID; a packet needs stored PID + 1, the same PID is a duplicate, others get no answer;
  reset on connect); `AA D0` byte 13 is mapped (table `0x13013060`): connected `04`, disconnected/reconnecting `02`,
  failed/never connected `00`, pairing `03`, and an unsolicited `AA D0` goes out when the mapped byte changes (so also
  when the keyboard connects after a power-up); `txen_sync_offset_us` (about 50 µs [H]) re-anchors the dongle's next
  event on the latch time of our packet instead of on its own answer; the pairing exchange is unchanged.
- **Driver with dongle 1.05 and 1.13:** battery present after the pairing (20:19:58); Fn+5 → `disconnected` within
  0.5 s, Fn+4 → `connected` 0.5 s after the keyboard left USB. The power switch with the cable in does not drop the
  link (the keyboard stays powered).
- **M3 0.38 back in bank A** (20:24:26, verify OK). Through dongle 1.05 with 1.13's new pairing record (device
  `f810e6be`, host `ed31ac4a`): types and "feels responsive" (the user). But `radio` after 348 events: **every first
  try timed out** (`rx-timeout` 348/348 first tries, 0 first-try ok), 2090 retries (about 6 per event; with `0x0102`
  0.9–2.5), 12 failed events (3.4 %; 11 of them on channel 68), latency mean 1077 µs (`0x0102`: 274 µs) and max 66.5 ms,
  no `ok-previous-pid`. So the link works but on 1.05 our first try is never answered [cause open: the 1.05 PID rule
  (stored + 1) or the new anchor; check with the try diagnostics and an event-delay sweep].

## 2026-11-23 – `hid-rdmctmzt` v1: Sashiko AI review, two fixes for v2

- **Review** (Sashiko, on the v1 patch, two "Medium"):
  1. *Polling stops for good on `-ENODEV` during a USB reset.* The stated mechanism does not hold: `usb_submit_urb()`
     returns `-ENODEV` only for `dev->state < USB_STATE_UNAUTHENTICATED` (`drivers/usb/core/urb.c`), a reset passes
     through `DEFAULT` and `ADDRESS` (both above it), and `NOTATTACHED` is terminal (`usb_set_device_state()` in
     `hub.c` ignores later changes), so the device is gone and `rdm_remove()` follows. Fixed anyway for v2, because it
     makes the rule simple: the work ends only on `-ESHUTDOWN`, which `rdm_command()` returns only for `rdm->stopping`
     (`rdm_send()` already maps the transport's own `-ESHUTDOWN` to `-EIO`); every transport error is a lost poll.
  2. *A stale `fails` count delays the reconnect retry to 60 s.* Confirmed: a poll without a link set `fails` to
     `RDM_MAX_FAILS`, so after the dongle's `AA D0` (keyboard back) a refused `AA 30` (battery not measured yet) or a
     timeout fell through to `RDM_POLL_MS`. Fixed: while there is no link, `fails` and `silent` are reset to 0
     (presence is already false through `linked`), so a reconnected keyboard is retried after `RDM_RETRY_MS`.
- **Checks:** builds against the running kernel, `checkpatch.pl --strict` clean.
  `work/linux-hid` branch `b4/rdmctmzt`: commit amended, "Changes in v2" filled in the cover; not sent.
- **On the hardware** (M3 0.38 through dongle 1.05, build `4a8156ab…` signed and installed with `install-module.sh
  --now` at 16:31:48, `dyndbg` `+p`): first **no battery**: every poll logged `no link status: -110` (the dongle did
  not answer its own `AA D0`) and `linked 0`, `wireless_status` `disconnected` while the keyboard typed through the
  dongle. That is the known dongle interface-1 hang [H: set off by the `rmmod`/`insmod` with an unread report
  queued]; a dongle replug (16:39:44) cleared it: battery 97 %, `connected`. Power switch test: off → poll at
  16:40:32 `linked 0` (battery not present); on at about 16:40 → battery present, 97 %, `connected` by 16:41:10,
  before the next scheduled 60 s poll (16:41:32), and with no failed poll logged after the reconnect, so the `AA D0`
  poll got the battery at its first try. The exact reconnect time was not measured (a successful poll logs nothing).

## 2026-11-23 16:50–17:40 – M3 through dongle 1.05: first tries lost, and the dongle 3 hops ahead; M3 0.39

- **Console (approved; keyboard M3 0.38 on the radio since about 16:40, cable in for the console only):** `radio`
  after about 15 min: events 5010 answered, **3795 failed** (43 %), first tries answered 0 of 8805, retries 1.17 M,
  latency mean 30.6 ms, link losses 0. `radio log`: retries 311 µs apart; answered events mostly at try 2 or 3, answer
  +79 µs; failed events run 21 tries over 6.2 ms and come in runs of 2–4.
- **Event-delay sweep** (`radio delay` 0, 150, 400, 1500, 3000 µs, 30 s each, then back to 850): no difference: about
  150 answered and 140 failed events per step, first tries answered 0 in every step. So neither problem depends on
  when in the interval we send.
- **The failed events are a hop offset** (`radio log` every 4 s for 293 s: 2813 consecutive events, the longest gap
  110.7 ms, so none lost): our channels follow BLE CSA #1 from one index with no mismatch (map indices 6, 20, 32,
  increment 5). An event was answered exactly when the channel of the index **3 hops ahead** equals ours: 30 of 30 in
  every 30-event window over the whole capture, and 373 of 379 events in the sweep logs. No other offset, channel map
  (all maps of 1–4 indices tried) or remap rule fits. So the dongle's hop index is 3 ahead of ours and stayed there;
  events on a channel that happens to match carry the link (so it is never lost). On 2026-11-22 (fresh connection,
  first 58 events) no event failed, so the offset grew during a connection [I].
- **How it can grow [I, not seen]:** with a failed event we (as fw 1.13) anchored the next event on the last try,
  6.2 ms after the first, and the dongle (which heard nothing) kept its own timing: each failed event put us 7 ms
  behind its hops (seen in the logs: after 0, 1, 2 and 3 failed events our first tries came 0.85, 8, 15 and 22 ms after
  the dongle's expected hop). The unanswered event packet is then resent between events until the window closes 1 ms
  before *our* next event, i.e. up to that lag after the dongle's next hop; if the dongle's new channel equals ours,
  it answers there, both re-anchor on that packet, and from then on the dongle is one hop ahead.
- **The lost first tries:** static reading of 1.05's host (docs/hardware.md, "Dongle 1.05's host, connected"): the
  PID rule (only stored + 1 is new, the stored PID is a duplicate, other PIDs get no answer) does not explain a lost
  *first* try, since ours carries stored + 1. Candidate [H]: at its event the dongle stops its running reception and
  flags it as aborted (`0x3000ACD4`, `gp+0x18D`), and the RX interrupt treats the next reception after that flag as
  invalid (`0x3000ADB8`), which would be our first try every time. It costs one retry (311 µs) per event, not a
  failed event.
- **M3 0.39 (built, emulator checks pass, not flashed; `work/fwbuild/m3-0.39/`, SHA-256 `dd80519d…bb2`):** a failed
  event keeps the grid (next = its due time + 100 ms, not its last try + 100.85 ms), and the between-events window now
  closes 1 ms before the dongle's expected hop (next event less the event delay) instead of 1 ms before our event.
  Expected: no lag after failed events, so no answer on the dongle's next channel, so the offset stays at 0 after a
  (re)connect. Flashing restarts the keyboard, which reconnects with offset 0. Check: `radio` after an hour of use
  (failed events near 0, first tries still lost), and the offset from `radio log` as above.
- **M3 0.39 flashed 17:22** (approved; `c87-console.py loader`, `xloader.py write 0x2000`, verify OK, SHA-256
  `dd80519d…bb2`, console `M3 0.39`; connected at once). First 2 min (`tools/radio-hop-offset.py --capture 120`, 1202
  events): **0 hops ahead in every window**; `radio` after 1305 events: 30 failed (2.3 %; 23 of them on channel 44),
  first tries still answered 0 of 1305, answered events mostly at try 2 (anchor +310 µs) or 3.
- **After 23 min (17:44, normal use):** `radio-hop-offset.py --capture 120` (1205 events, 13 failed): **0 hops
  ahead in all 40 windows**. `radio` since the start: 14 303 events answered, **107 failed (0.74 %**; with 0.38 43 %),
  link losses 0, latency mean 981 µs; failed by channel 16: 12, 44: 41, 68: 54; first tries still 0 answered of
  14 410. So the drift did not come back in this run; the lost first try (b) remains.

## 2026-11-23 – the lost first try: dongle `0x0102` against 1.05 (static)

- **Compared** the radio stop, start and interrupt of both images (`work/ghidra-dongle`, `work/ghidra-dongle-0102`;
  decompiles in `work/out/d0102-*.c`, `d105-*.c`). Details in docs/hardware.md, "The aborted flag, new in 1.05".
- **Same in both [C]:** the PHY's engine stop (1.05 `0x130125D0`, `0x0102` `0x13011FDA`: abort `0xC` to `0xA0200008`,
  `0xA020001C` bits 5:1 = 1, then every status bit acknowledged in `0xA0200014`), the clock gate helper, the start of a
  reception, the shape of the interrupt's report.
- **New in 1.05 [C]:** its stop `0x3000ACD4` masks interrupts, sets an "aborted" flag (`gp+0x18D`) when the radio was
  busy, and writes 3 to `0xA0200128` (also at the interrupt's start); the interrupt `0x3000ADB8` clears the flag and,
  in a reception, zeroes the status so the packet is invalid and unanswered. `0x0102`'s stop `0x3000A8D8` and interrupt
  `0x3000A9A4` have nothing like it. The stop is called only at the dongle's event (`0x3000A5FE`; once more in the PHY
  start), where it always ends a running reception.
- **Conclusion:** the handover's hypothesis holds on the code side. One step needs the hardware [H]: that the aborted
  reception raises no interrupt of its own (the stop acknowledges all status bits at once, so very probably not); if it
  did, that interrupt would consume the flag and our first try would be answered. The data agrees: 0 of 24 000+ first
  tries with 1.05, about 60 % with `0x0102`. It is a dongle quirk; fw 1.13 should lose its first packet per event too
  [I]. The retry recovers it; a 1-byte throwaway at the event with no receive window would cost less (handover).

## 2026-11-23 – `hid-rdmctmzt` v2: Sashiko review, one fix for v3

- **Review** (Sashiko, "Low"): with a dongle whose link byte stays "may be up" while the keyboard is silent
  (`0x0102`'s `00`), three silent polls leave `silent` and `fails` at `RDM_MAX_FAILS`; when the keyboard comes back and
  refuses `AA 30` at first (battery not measured yet), `silent` resets but `fails` stays, so the retry waited 60 s.
  Confirmed by reading the delay logic. **Fixed:** an answer after `RDM_MAX_FAILS` silent polls resets `fails` too
  (the keyboard was taken as gone, like the no-link reset of v2); a keyboard whose answers alternate with timeouts
  still reaches `RDM_MAX_FAILS` and is marked not present.
- **Checks:** builds against the running kernel, `checkpatch.pl --strict` clean (file and patch), signed (`.ko`
  `cf785b75…`). Not loaded yet; the scenario needs dongle `0x0102` (1.05 reports `02`, no link, instead).
  `work/linux-hid` amended, "Changes in v3" in the cover; reply draft `work/review-reply-v2.txt`; not sent.

## 2026-11-23 17:50–18:35 – the lost first try: fw 1.13 too; M3 0.40's lead on silicon

- **fw 1.13, static** (`work/out/kbd113_sram.asm`; docs/hardware.md "fw 1.13 against 1.05"): at its event it hops
  and sends the event's packet at once, nothing before it (`0x3000A412`–`0x3000A448`); the reception starts in the
  transmit-done interrupt, and when the 200 µs window ends unanswered the receive interrupt sends again at once
  (`0x30009F3E`–`0x30009F7E`): about 258 µs per retry on air. 1.05's event comes about 60 µs before 1.13's packet
  (both timed from the same packet start; `txen_sync_offset_us` = 26 µs at 4 Mbit/s, `0x130128BE`–`0x130128DA`).
  fw 1.13's own stop sets a similar flag (`gp+0x44D`) that nothing reads.
- **fw 1.13, emulated:** new `tools/emu-vendor.py --srf-host-fw 105` (1.05's flag, PID rule and anchor; an empty
  reception now ends when the device's receive window runs out). 22 of 22 events: the first `52` dropped, resent
  234–235 µs later (emulated) and answered; no failed event. So **fw 1.13 loses its first try with 1.05 too**: a dongle
  quirk. Against the `0x0102` model 1.13 also sends two packets per event (its strict PID check rejects the
  previous-PID answer and resends at once). M3 0.39 against the 1.05 model: 14 of 14 first tries dropped, the retry
  403–406 µs later answered, as on silicon.
- **M3 0.40 (the lead; `work/fwbuild/m3-0.40/`, SHA-256 `24400105…46f1`, `0x38000` bytes):** an event's packet goes
  once with no receive window, then its first try after a gap (`radio lead [off|US]`, default 30 µs). The lead is the
  packet in flight itself (same content and PID): a header-only lead under the same PID would make a report at an
  event a duplicate, one under another PID could become 1.05's stored PID after a connect and block the real packet.
  Emulated against the 1.05 model: the answered packet 45–46 µs after the dropped one (0.39: 403–406). `build-firmware.sh
  m3` now runs its radio check against the 1.05 model and requires this. SRAM: `.bss` ends 512 bytes below the 16 KiB
  stack reserve; deepest emulated stack 3888 bytes above `.bss`.
- **Flashed 18:20** (approved, cable secured; `c87-console.py loader`, `xloader.py write 0x2000`, verify OK; console
  `M3 0.40`, connected at once). Before it, 0.39 after 58 min: 33 544 events answered, 408 failed (1.2 %), first tries
  answered 0 of 33 952.
- **Gap sweep** (`radio lead`, 61 s each, about 600 events per step): first tries answered off 0 %, 0 µs 57.6 %,
  10 µs 57.6 %, 30 µs 63.3 %, 60 µs 58.8 %, 100 µs 63.2 %, 200 µs 63.4 %; retries per event off 2.66, with a lead
  0.41–0.93; failed events 0–2 per step. **The gap does not matter** (0 µs is enough).
- **Cost** (`radio log`, about 446 events per setting, 18:30–18:34): from the event's due time to the start of its
  answered try, mean **532 µs without the lead** (tries 2: 63 %, 3: 33 %), **237 µs with 30 µs** (first try answered 62 %),
  **210 µs with 0 µs** (63 %). The lead removes a 200 µs receive window from every event, so the radio is also on for
  less time.
- **Not solved: in about 37 % of events a second packet after the dongle's event is lost** (0.39: the second try; 0.40:
  the first try after the lead), on every channel and transition (16 → 68 26 %, 68 → 44 55 %, 44 → 44 41 %), at any
  gap from 0 to 200 µs; the next packet is then answered (tries 3 or more: under 1 %). The dongle's flag invalidates
  exactly one reception (its only reader is `0x3000ADC8`). Hypothesis [H]: in those events the dongle does not hear
  the first packet after its event at all (no receive interrupt), so the flag survives to the next one. That would
  also explain why about 40 % of first tries went unanswered with `0x0102`, which has no flag (2026-11-15), at any
  event delay. Whether our first transmission after an idle interval or the dongle's first reception after its hop
  is at fault is open. A second lead would test the hypothesis (expected: first tries answered about 100 %), but in
  the other 63 % the dongle hears and answers that second lead, so the try must wait until that answer is over
  (about 60 µs after the second lead's end) or it collides with it.

## 2026-11-23 19:03–19:08 – M3 0.40 after 42 min: 0.29 % failed events, all on channel 44; no hop drift

- **`radio`** (19:03, 2543 s since the flash at 18:20, read-only console): 25 068 events answered, 73 failed
  (**0.29 %**; 0.39 had 1.2 % after 58 min), link losses 0, latency mean 310 µs (max 25 ms), leads 24 019. First
  tries (after the lead) unanswered in 10 525 of 25 068 events (42 %): the open 40 % of 17:50–18:35, unchanged.
- **Every failed event was on RF channel 44** (ch 16 8834/0, ch 44 8760/73, ch 68 7474/0), as at 17:22 on 0.39 (23 of
  30 failures on 44). `nmcli` at 19:08: two networks on Wi-Fi channel 9 (2452 MHz, 20 MHz wide: 2442–2462 MHz, signal
  45), nothing else on 2.4 GHz; the PC itself is on 5 GHz channel 48. RF channel 44 is 2444 MHz if channels are 2400 +
  n MHz (`radio.rs`, hypothesis), inside that Wi-Fi channel; 16 (2416) and 68 (2468) are outside. **[H] The failures
  are Wi-Fi interference, not the link.** In run B (2026-11-16) channel 16 failed most, which would fit a network on
  Wi-Fi channel 1 then (not checked at the time). A test, if wanted: a capture while the neighbouring network is busy, or
  the same counts at another place.
- **`tools/radio-hop-offset.py --capture 120`** (19:05–19:07, 1200 events): **0 hops ahead in every window**; two
  windows fitted 27/30 and 25/30 (the failed events on channel 44). The 0.39 fix holds.

## 2026-11-23 19:10–19:27 – M3 0.41: a second lead; first tries answered about 94 %

- **M3 0.41** (`work/fwbuild/m3-0.41/`, SHA-256 `4ff0f468…db7f`, `0x39000` bytes): 0.40 plus `radio leads [N [US]]`
  (1–3 leads per event, `US` after each but the first, default 80 µs; default 1 = 0.40; firmware/README.md). SRAM:
  `.bss` ends at `0x20023E80`, 128 bytes below the 16 KiB stack reserve (0.40: 512); deepest emulated stack 3504
  bytes above `.bss`. **Emulated with 2 leads** (a throwaway build with that default, against the 1.05 model): the
  second lead answered 43 µs after the dropped first in all 27 events, the tries answered as duplicates
  (duplicate-PID drops 27, payloads lost 0).
- **Flashed 19:18** (approved, cable secured; `c87-console.py loader`, `xloader.py write 0x2000`, verify OK; console
  `M3 0.41`, connected).
- **Sweep** (61 s per setting, about 610 events each, counters from `radio`; "retries" include those between events):

  | `radio leads` | events | failed | first tries answered | retries per event |
  |---|---|---|---|---|
  | 1 | 611 | 2 | 57.0 % | 0.94 |
  | 2 (80 µs) | 610 | 0 | **93.9 %** | 0.52 |
  | 2 60 | 610 | 0 | 92.1 % | 0.75 |
  | 2 120 | 608 | 10 | 85.0 % | 1.59 |
  | 3 (80 µs) | 609 | 7 | 90.1 % | 1.03 |
  | 1 (again) | 609 | 7 | 54.5 % | 1.49 |

- **The hypothesis of 17:50–18:35 holds for most events:** with a second lead the try is answered in about 94 % of
  events instead of about 56 %, so in most of the events that lost the try after one lead, dongle 1.05 had not heard
  the first lead (its flag was still set). The remaining ~6 % are open. A longer wait after the second lead (120 µs)
  did worse than 60–80 µs, and a third lead brought nothing. The failed events (per channel not split here) vary
  from minute to minute and do not separate the settings. Not yet measured: the time from an event's due time to its
  answered try with 2 leads (`radio log`); estimate about 210 + 45 + 80 µs when the try is answered, against
  about 237 µs + 40 % × 311 µs with one lead, so roughly equal: the second lead is mainly a finding, not a gain.
- **Cost** (19:58–20:06, `radio log` read every 5 s, 90 s and about 929 events per setting; cost = `late` + the
  answered try's `anchor`, i.e. the event's due time to the start of its answered try, lead included):

  | `radio leads` | first tries answered | mean µs | median µs | 90th percentile µs | failed |
  |---|---|---|---|---|---|
  | 1 | 58.5 % | 392 | 127 | 437 | 3 |
  | 2 (80 µs) | 89.0 % | 489 | 229 | 425 | 1 |
  | 2 60 | 92.7 % | 408 | 206 | 234 | 5 |
  | 1 (again) | 54.4 % | 530 | 133 | 447 | 2 |
  | 2 (80 µs, again) | 90.4 % | 446 | 231 | 396 | 0 |

  The means are dominated by a few events with many retries and swing 140 µs between runs of the same setting.
  **No gain:** the second lead adds about 100 µs to every event (median 127–133 → 206–231 µs) and saves a retry
  (about 310 µs) in about a third of them, so the means come out about equal; only the 90th percentile improves
  (with 60 µs). The default stays at 1 lead; `radio leads 1` was set again after the run.

## 2026-11-23 19:30–19:50 – systemd hwdb pull request: why input_id calls the System Control input a joystick

- **Cause (corrected):** the System Control collection (report ID 3) has a usage range `0x01`–`0xB7` (`05 01 09 80 A1
  01 85 03 19 01 2A B7 00 …`, the same bytes in keyboard fw 1.13 at file offsets `0x438A9` and `0x46817`, dongle 1.05
  at `0x11A09`, dongle `0x0102` at `0x11429`). The range includes the D-pad usages `0x90`–`0x93`, which hid-input maps
  to `ABS_HAT0X`/`ABS_HAT0Y` (`hid-input.c`, "SystemControl & D-pad"). The input's `abs` capabilities are
  `0x10000030000` (`ABS_HAT0X`, `ABS_HAT0Y`, `ABS_MISC`); `input_id` counts the hats as 2 joystick axes, and with fewer
  than 4 of its "well-known keyboard keys" it keeps the joystick label (`udevadm test-builtin input_id` on event4:
  `ID_INPUT_JOYSTICK=1`; the keyboard, mouse and consumer inputs: not). The key bits named on 2026-11-22 were not the
  cause.
- **The input's modalias is identical to the Hangsheng R75 QMK's** in systemd's merged #43513 (`…e0,1,3,4,k74,8A,8B,8E,
  8F,94,AE,E3,F8,161,164,198,1B6,24E,24F,ra10,11,28,m4,lsfw`), so it is probably the same vendor descriptor template.
- **Pull request:** https://github.com/systemd/systemd/pull/45006 (opened as `jacerle`, the user approved; fork
  `jacerle/systemd`, branch `hwdb-ctrl87`, local clone `work/systemd`): `hwdb.d/60-input-id.hwdb` gets
  `ID_INPUT_JOYSTICK=0` for `b0003v36B0p2002*` and `b0003v36B0p2009*`. `hwdb.d/parse_hwdb.py` passes; `systemd-hwdb
  --root … query` gives `ID_INPUT_JOYSTICK=0` for both. The 2009 match rests on fw 1.13's descriptor bytes, not on a
  live check.

## 2026-11-23 20:10–20:26 – M3 0.42: lead gap 0, console help in XIP; 5.1 KiB of SRAM back

- **SRAM use** (0.41's `.nm`): the largest SRAM data besides the buffers was the console help text, about 5 KiB of
  `.rodata` (M3's part 3.4 KiB in one constant, the console's 1.6 KiB in five). The buffers: battery history 12 KiB
  (1024 entries; kept, the user's choice), LED frame 6.6 KiB, console log ring 3.75 KiB. The test commands left from
  experiments (`radio tune`, `power test`/`cost`, `xip`) already run from XIP (`xip::Cold`) and cost no SRAM.
- **0.42** (`work/fwbuild/m3-0.42/`, SHA-256 `f36e7bbe…63a4`, `0x3A000` bytes): `xip_bytes!` (`src/xip.rs`) puts
  the help text in a `.xip.rodata.bytes` section (the RAM probe's `link-ram.x` keeps it in `.rodata`); 0.41's
  `radio leads` removed (no gain, entry above); `LEAD_GAP_US` 0. The SRAM part's copy shrank from `0x1CB80` to
  `0x1B7C0` bytes; `.bss` ends at `0x20022AC0`, **5.1 KiB below the 16 KiB stack reserve** (0.41: 128 bytes);
  deepest emulated stack 8560 bytes above `.bss`. Emulated against the 1.05 model: the answered packet 16–17 µs after
  the dropped lead (0.41 with a 30 µs gap: 45–46 µs). RMK builds and passes its storage check.
- **The RAM probe does not link** (`tools/build-firmware.sh probe`: "the image runs past 0x20011DB0"), at the commit
  before these changes too (checked in a separate worktree), so not caused by them. Open; the probe is only needed for
  dongle experiments.
- **Flashed 20:24** (approved; `c87-console.py loader`, `xloader.py write 0x2000`, verify OK; console `M3 0.42`):
  `help` prints the whole text from XIP, `radio lead` reports gap 0. After 60 s: 687 events, 0 failed, first tries
  answered 393 (57.2 %, as with 30 µs).

## 2026-11-23 20:30–21:05 – the RAM probe links again; M3 0.43 (built, not flashed)

- **Why it stopped linking:** stage 1 loads the probe at most up to `0x20011DB0` (62 512 bytes); probe 0.7
  (2026-11-14) used 62 160. It shares the console with M3, and the crash record and watchdog command (`crash`,
  2026-11-16, entry above) plus later console code put it about 7.8 KB over (measured with the limit raised in a
  throwaway build: image end `0x10013C30`). The probe already refused `flash`, `xip`, `scan` and `log` with an `if
  !A::KEYBOARD_IMAGE` check, but their code was still linked: `run_command`'s async state machine keeps a resume
  path for every await point, so a constant-false branch does not remove the awaited futures (an `if A::KEYBOARD_IMAGE`
  match guard did not either: tried, the probe still held `cmd_crash` and `cmd_scan`).
- **Fix:** the keyboard-only commands (`flash`, `xip`, `scan`, `log`, `crash`) moved into `App::keyboard_command`,
  whose default is `console::keyboard_command`; the probe overrides it with `false`, so its monomorphisation never
  contains them. The probe now ends at `0x10010450`, **6.5 KB below the limit**; its emulator checks and the radio
  comparison with the vendor's start pass. In M3 the call goes through `xip::cold`, and `console::out_line` went to
  XIP (`link/m3/xip-sections.x`): it had stopped being inlined and landed in SRAM (328 bytes).
- **M3 0.43** (`work/fwbuild/m3-0.43/`, SHA-256 `00c4071c…302c`, `0x3A000` bytes; not flashed): 0.42 with this
  console change only. `.bss` ends at `0x20022960`, 5.5 KiB below the 16 KiB stack reserve (0.42: 5.1 KiB). All M3
  emulator checks pass; RMK builds and passes its storage check.
- **Does the probe still serve a purpose?** It is the only way to run our code on the dongle: the dongle has no
  `BOOT` pad, so our own firmware in its flash could brick it, while the probe runs from SRAM through the ROM loader
  and a replug ends it (docs/safety.md). It gave the dongle's ROM, its radio start, the keyboard's packets on air and
  the host role that M3's device role was tested against (2026-11-14). It is unrelated to the kernel driver, which
  talks to the vendor's dongle firmware. Kept: it costs only its build, and handover item 7 and any later work on the
  dongle's radio need it.

## 2026-11-23 21:10 – `hid-rdmctmzt` v3: Sashiko review, one fix for v4 (not yet tested)

- **Review** (Sashiko, "Medium", on v3): `rdm_dongle_linked()` stored the reply's link byte in `rdm->link` only
  after `rdm_command()` returned, while `rdm_raw_event()` passed the reply on without storing it. An unsolicited
  `0xD0` arriving in between was compared against the old value (possibly ignored), and the worker then overwrote it
  with the older reply, leaving a reconnected keyboard unpolled for `RDM_POLL_MS` (60 s). Valid.
- **Fix** (in `work/linux-hid`, uncommitted; copied to `kernel/hid-rdmctmzt.c`): `rdm_raw_event()` stores every
  dongle link byte under the lock, asked for or not, and reschedules the work when it changed and was not the awaited
  answer; `rdm_dongle_linked()` only reads `rdm->link`. Builds with W=1 against 7.3.4, `checkpatch.pl --strict`
  clean; signed `.ko` `91f39924…` (not loaded). **Not tested on the hardware yet.**
- **Tested on the hardware 2026-11-24 07:07–07:09** (kernel now `7.3.4-ogc10.1`, so rebuilt and signed: `.ko`
  `5fdcae94…`, loaded with `insmod`): UPower showed the battery at once (95 %, discharging) and again within seconds
  after the keyboard was switched off ~10 s and on (94 %). v4 amended in `work/linux-hid`, "Changes in v4" in the
  cover, `b4 send -o` dry run and `checkpatch.pl --no-tree --strict` clean; `kernel/0001-…patch` regenerated.

## 2026-11-24 16:30–16:50 – `hid-rdmctmzt` v4: Sashiko review, one fix for v5

- **Review** (Sashiko, "Medium", on v4): while `rdm->link` is still `RDM_LINK_UNKNOWN` (probe, or after
  `rdm_reset_resume()`), a failed or timed-out `AA D0` query left it there, and `rdm_link_may_be_up()` returned false
  for it. So the lost query was taken as the dongle reporting no link: after a reset-resume a present battery was
  marked not present and `wireless_status` set to `disconnected` at once, and in both cases the next poll came after
  60 s instead of 5 s. **Valid.** The exclusion was left over from the per-firmware mapping dropped on 2026-11-22
  (`0ddd95f`), where `0xFF` simply never equalled the "connected" value; nothing relied on it. The v1 hardware test
  (2026-11-23, dongle interface-1 hang: `no link status: -110`, `linked 0`) showed the old behaviour.
- **Fix:** `rdm_link_may_be_up()` rules out a link only for `0x02`. `RDM_LINK_UNKNOWN` remains the value before the
  first link byte, so that byte always counts as a change in `rdm_raw_event()`. A lost link status is now a lost
  poll: the keyboard is asked anyway; without an answer `fails`/`silent` count up, the retry comes after 5 s, and a
  present battery stays until 3 polls fail. With a hung interface 1 the driver now also sends `AA 10` each poll, every
  5 s and then every 10 s (`RDM_SEARCH_MS`), and `wireless_status` goes `disconnected` at the first poll (from `NA`), as
  before.
- **Checks:** builds with W=1 against `7.3.5-ogc2.1` (the system updated again), `checkpatch.pl --no-tree --strict`
  clean on the file and the patch; signed `.ko` `70d5649f…`, installed with `sudo kernel/install-module.sh --now`
  (16:44:05). Watcher log `work/link-watch-20261124-v5.txt`: battery 92 % and `connected` 3 s after the reload; at
  16:45:00 the dongle reported no link by itself for 0.2 s (`disconnected`, then `connected` and 92 % again; cause
  unknown, the user did nothing then); keyboard cable unplugged 16:46:28 (link down for 1.3 s), switched off
  16:46:36 → `disconnected` at once, on → `connected`, 91 % at 16:46:49. The changed path (a lost `AA D0` while
  unknown) was not reproduced on the hardware. `work/linux-hid` amended, "Changes in v5" in the cover,
  `kernel/0001-…patch` regenerated; reply draft `work/review-reply-v4.txt`.

## 2026-11-25 16:50 – battery check after 24 h on the radio (M3 0.43)

- **Read-only before the plug:** UPower (`keyboard_rdmctmzt_2002_199712170414_battery`) and sysfs showed 86 %,
  `Discharging`; the user read 86 % on Fn+B. The cable had been out since 2026-11-24 16:46.
- **Then** (user's approval) cable in, `c87-console.py "battery history"` → `work/console/bh-20261125.txt`
  (not committed). Uptime 86 640 s (start 2026-11-24 ~16:47); the ring holds the last 1024 entries (25 260–86 580 s on
  battery, 17 h). Start-up reading 4042 mV, last on-battery entry 4010 mV; `tools/battery-report.py`: −1.0 mV/h over
  the last 17 h (4027 → 4010 mV), wfi 98.9 %, `power auto`, output radio.
- **The gauge agrees with the history:** `battery::level(4010)` = 85 %, `level(4012)` = 86 % (stretched curve,
  `FULL_MV` 4115). The vendor table (`percent`) still says 100 % (anything ≥ 3934 mV). The driver's percentage over the
  radio is the same number as the display.
- About 32 mV in 24 h, most of it in the first 7 h (cell relaxation after the charge, as in runs A–C); the drain at
  rest is low enough that the gauge moves about 1 % per 6–8 h at this level (inference from the curve's 85–90 % band).

## 2026-11-25 17:30 – battery life: fw 1.13's idle power-down (static)

- **Plan (the user):** a USB-C power meter (1 mA resolution or better) for the current measurement, and meanwhile the
  vendor's deeper idle path from open question 9, read-only.
- **Found** ([hardware.md](hardware.md#idle-power-down-with-sram-kept-fw-113-static-2026-11-25)): `0x1301A750` is
  inside fw 1.13's idle hook `0x1301A704`, a NationalChip-style PM layer with wake locks (`0x2000E3C4`), PM devices
  (`0x2000E3C8`) and a notifier. Without a held lock it suspends the drivers, sets the AON sleep timer `0xB0720000` to
  the next OS timer less 4 ticks, saves the context and writes 2 to AON `0xB0710000`; the wake runs the reset handler,
  which skips the RAM initialisation for wake reason 5 and returns to the saved context. `0x1301A9B8` is that
  power-down, not a separate "standby". The SmartRF link layer takes and releases a wake lock by link state; its
  resume runs the PHY init again. Constants from the image: 4.0 ticks, 48000.0 · 8.0 and 384000.0 for the timer.
- **Ours:** the radio clock is on from `Radio::start` to `Radio::stop` (`radio.rs`), so between events the PHY idles
  clocked, and the core sits in `wfi` at 160 MHz.
- Decompiled output in `work/out/deepsleep.txt`…`deepsleep6.txt` (not committed).

## 2026-11-25 18:00–18:30 – M3 0.44: slow sleeps on the crystal (step a)

- **Built and flashed** (user's approval; 17:17, verify OK, console `M3 0.44`; `work/fwbuild/m3-0.44/`, SHA-256
  `cfccccd9…d449`): 0.43 plus `power slow off|xtal|pll|volt` (firmware/README.md, idle sleep). Off after a reset.
- **Test** (each mode: cable out about 2 min, typing, then idle; then `power`, `radio`):

  | mode | slow sleeps | CLINT ticks / `mcycle` | radio on: `mtime` / radio timer | PLL relock max | voltage max | failed events | latest wake-up |
  |---|---|---|---|---|---|---|---|
  | `xtal` | 1203 | 831 306 156 / 831 289 188 | 34 646 / 34 655 ms | – | – | 32 / 1322 (2.4 %) | 10 µs |
  | `pll` | 1262 | 1 253 491 320 / 1 253 473 652 | 52 237 / 52 247 ms | 165 cycles (6.9 µs) | – | 21 / 1316 (1.6 %) | 17 µs |
  | `volt` | 1349 | 1 431 277 360 / 1 431 261 172 | 59 647 / 59 659 ms | 166 cycles | 8413 cycles (350 µs) | 42 / 1339 (3.1 %) | 159 µs |

- **Confirmed:** the CLINT's `mtime` counts the CPU clock (ticks = `mcycle` at 24 MHz); the radio timer keeps its rate
  with the CPU on the crystal and the PLL off (it agrees with the adjusted `mtime` within 0.03 %); the PLL relocks in
  under 7 µs. No link losses, typing normal in all three modes (the user). Most failed events were on channel 44, as
  before. Counts include the typing; the loop was mostly awake while the lighting ran after the key presses.
- **`volt` costs latency:** the voltage changes take up to 350 µs (`regulator_mode` waits for the PMU in `wfi`), so
  wake-ups come late and more events fail. Whether it saves enough to pay for that needs the meter.
- Left in `power slow pll` (RAM only; a restart turns it off).

## 2026-11-25 18:50–19:20 – M3 0.44 lag/duplicates investigation; M3 0.45 failed-event radio fix

- **Read-only host + keyboard diagnostics** (user's approval for `c87-console.py info power radio "radio log"`,
  `work/console/2026-11-25.txt`):
  - `journalctl -k` showed `hid-rdmctmzt` logging `no battery status (linked 0, answered 0)` at 17:32:14 (followed by
    `linked 1, answered 1` at 17:32:15, while the USB-C cable was plugged in), 17:50:14 (cable out), and 18:49:04
    (after PC resume from S3 at 18:45:26).
  - Keyboard console counters across the four stretches of M3 0.44's run (started 17:17:55):
    - 17:17:55–17:24:55 (testing `xtal`/`pll`/`volt`): 3,945 ok / 95 failed (2.3 %, 83 on ch 44), max latency 73 ms.
    - 17:24:55–17:32:14 (**cable in**, 0 slow sleeps): +3,829 ok / +485 failed (11.2 %), +120,540 retries (~249/fail),
      **link loss 1** (17:32:14).
    - 17:32:14–17:50:14 (**cable in until 17:41:26**, when the user saw lag and duplicate keys): +4,842 ok / +5,868
      failed (**54.8 %**), +1,816,196 retries (**~310/fail** = full 100 ms interval hammering retries), latency mean
      30.7 ms / **max 594.6 ms**, 2 reports replaced, **link loss 2** (17:50:14). Failures across the run were even
      across all three channels (ch 16: 2,011, ch 44: 2,301, ch 68: 2,179).
    - 17:50:14–18:49:04 (cable out, **40,489 `power slow pll` sleeps**, 3,855 s with PLL off, PC suspended 17:56–18:45):
      +34,888 ok / **+22 failed (0.06 %)**; `mtime` vs radio timer 3,854,788 / 3,855,115 ms (0.008 %), PLL relock max
      175 cycles (7.3 µs); **link loss 3** (18:49:04, after resume).
    - 18:49:04–18:54:29: +3,211 ok / +21 failed (0.65 %); end of `radio log` all `E` ok (hop offset 0), with a 2.2 s
      interference burst on ch 68 at 18:54:28 where `B` (between-events retries of an unanswered event packet) ran up to
      +91 ms (`tries 63`) before succeeding.
- **Conclusions:**
  - **`power slow pll` was not the cause [C]:** 59 min of `pll` slow sleeps had 0.06 % failed events, while the failures
    and lag/duplicates started with the cable plugged in (0 slow sleeps).
  - **The lag and duplicate keys were Stretch 3's 54.8 % radio failure episode [C]:** up to 595 ms delay on key-release
    reports triggers host key auto-repeat (duplicates) and typing lag; Link Loss 2's reconnect cleared it at once.
  - **Cause of hop desync in `srf.rs` [C in offline simulation; H for Stretch 3's multi-hop state]:** after a failed
    event `F`, `srf.rs` (like fw 1.13) kept resending the unanswered event packet between events (`B`) up to
    `window_closes()` (1 ms before the dongle's next hop, +98 ms). If dongle 1.05 hears a late `B` try (or try 21 of
    `F`) and its answer is lost on the downlink (454 CRC errors + 89 invalid receptions in this run), the dongle
    re-anchors its next hop up to 98 ms late while the keyboard hops on schedule (`event_due + 100 ms`), landing 1 hop
    ahead (`-1`) and locking in on `44 → 44` (`468/500` runs hit link loss under a heavy-loss + burst + dongle-1.05
    aborted-flag simulation).
- **Fix in `firmware/src/srf.rs` (folded into M3 0.45):**
  1. Do not send between events after a failed event (`self.failed != 0`), and let `next_deadline()` sleep through the
     interval instead of hammering ~295 retries over 92 ms (saves radio/CPU active time and eliminates late-`B`
     desync). Normal between-events key reports after an answered event (`self.failed == 0`) are unchanged (< 1 ms).
  2. When a failed event's next channel equals its current RF channel (`44 → 44`), anchor on `last_tx + 100 ms +
     event_delay` instead of `event_due + 100 ms`, so the dongle has hopped even if it heard the last try with downlink
     loss.
  3. Add `EVENT_TRIES_STEP = 3` extra tries per consecutive failed event (`21, 24, 27, ...`), so the next event reaches
     past a downlink-loss-shifted hop plus dongle 1.05's aborted flag.
  - In the same offline torture simulation (25 % bursts, 10 % up / 30 % down loss, ±100 ppm, dongle 1.05 aborted flag):
    **0 / 4,500 link losses and 0 stuck desyncs** (down from 1,408 / 1,500 link losses).
  - In `emu-vendor.py --srf-host-fw 105 --srf-loss-up 0.2 --srf-loss-down 0.4` on the compiled M3 0.45 image: 48 ok / 0
    missed, 22 up / 37 down injected losses, 0 wrong channel, 0 link losses.
- **M3 0.45 flashed at 19:23** (user's approval; right before `loader`, M3 0.44 logged three more link losses 4–6 in
  18:54–19:23 with the cable in; write log `work/xloader/20261125-192341-write.txt`, verify OK, SHA-256
  `3b3919ed…d3a7`). Booted cleanly: `M3 0.45`, 160 MHz, USB high speed, 6,532 bytes stack unused, connected at once
  (113 ok / 0 failed, 4 reports between events, mean latency 214 µs, vendor battery queries answered).
- **Silicon test of `radio gate on` (19:26–19:30, ~3.7 min, cable in, typing):** baseline before enabling: 1,454 ok /
  0 failed (first-try rate 58.5 %). With `radio gate on`: **+2,220 ok / 0 failed**, +358 typed reports (mean latency
  151 µs, max 2.1 ms), first-try rate 60.7 %, `latch +4..+6`, `answer +78..+80`, 0 link losses, 0 timeouts/invalid.
  PHY clock gating between transfers works with zero radio degradation [C].
- **Silicon test of `power slow idle` + `radio gate on` (19:32–19:36, ~3 min cable out: typing, >1 min idle, wake
  typing, cable back in):**
  - **1,750 slow sleeps, 410 with the voltage lowered**; `CLINT` 2,571,192,434 ticks / 2,571,180,184 cycles; radio on
    107,245 ms by `mtime` vs 107,259 ms by the radio timer (0.013 %).
  - Max 24 MHz transition cycles: PLL relock 167 (7.0 µs), voltage down 4,999 (208 µs), voltage up 3,376 (141 µs).
  - **`latest wake-up 18 µs`** (down from 159 µs in 0.44's `volt` thanks to `clock::VOLT_MARGIN_US = 400 µs`).
  - Radio: **+2,003 ok / +9 failed (0.45 %**, vs 3.1 % in 0.44 `volt`; 8 on ch 44, 1 on ch 16, 0 on ch 68), +657
    between-events reports, **0 link losses**.
  - **Live proof of `EVENT_TRIES_STEP = 3` in `radio log`:** `F 737880034 us ch 44 pid 2 tries 21 anchor +6287` was
    followed by `E 737980034 us ch 16 pid 2 tries 23 anchor +6917 answer +79` — try 21 on ch 44 had been heard by
    dongle 1.05 with downlink loss (+6.29 ms hop shift), try 22 consumed 1.05's aborted flag, and **try 23 re-anchored
    the link cleanly** on the very next event [C].
- Left in `radio gate on`, `power slow idle` (both RAM only; off after a reset).

## 2026-11-25 19:50 – deeper sleep step (b) static analysis (`AON +0x00 = 2` in fw 1.13)

Purely static check of fw 1.13's power-down path (`work/out/deepsleep*.txt`, `kbd113_sram.asm`, `app113_flash.asm`, `rom.asm`)
to understand step (b) before considering any silicon experiment. Updated
[hardware.md](hardware.md#idle-power-down-with-sram-kept-fw-113-static-2026-11-25):

- **Earlier hypothesis refuted [C]: fw 1.13 does NOT power down between 100 ms connected SmartRF events.**
  - Decoding the SmartRF app callback `0x30008E46` (strings `0x130516B0`–`0x1305174C`) maps `SRF_EVENT_*`: `0` =
    `PAIR_START`, `1` = paired, `2` = `PAIR_FAILED`, `3` = `CONNECTE_START`, `4` = `CONNECTE_CANCEL`, `5` =
    `CONNECTE_FAILED`, **`7` = `CONNECTED`**, **`11` = `DISCONNECTED`**, `15` = RX data.
  - `0x30009BEA` locks `srf` on bits `0x89` (**0, 3, 7**) and unlocks only on `0x836` (**1, 2, 4, 5, 11**); no other
    caller unlocks `srf`. So the `srf` wake lock stays held the whole time SmartRF is connected.
  - In `0x13020668` → `0x1301DA4E` (`"enter sleep!\n"` / `"enter deepsleep!\n"`): on idle timeout in 2.4 GHz mode
    (`844(gp) == 1`), `app_kb` clears its wake lock (`gp+344`), shuts down LEDs and `kscan`, and calls
    **`User_24G_Mode_Disable` (`0x1301B4DE` → `0x13031532`)** to disconnect the 2.4 GHz link, which triggers event 11
    (`DISCONNECTED`) and releases the `srf` lock so `0x1301A704` can enter `AON +0x00 = 2`. On keypress pin-wake
    (`"exit sleep!\n"`), it calls **`User_24G_Mode_Enable` (`0x1301B3CC`)** to reconnect.
  - Consistently, SmartRF resume (`0x13031B6C` → `0x13031A2E` → `0x130326A8` → `0x30004AA4(0, rate, 1)`) runs the full
    synth + I/Q calibration on every wake and resets the SmartRF engine timer (`0xA02000A8 = 0xFFFFFFFF`).
- **Warm-wake hardware path and state retention [C]:**
  - `0xB071002C` bit 31 + bits 17:0 (`0x80002180`) causes hardware to jump directly to SRAM `0x10002180`, bypassing mask
    ROM and bootloader completely (`rom.asm` never reads `0xB071002C`). `0x3000730C` clears bit 31 as its first write.
  - Kept: SRAM (including `.data`, `.bss`, stack, eFuse trims), AON (`0xB0710000`), AON sleep timer (`0xB0720000`).
  - Lost / re-initialized in `0x3000269A` on wake reason 5: CPU core/FPU/caches (D-cache flushed before sleep), CLIC,
    clocks/PLL (starts on 24 MHz crystal), XIP/flash mapping (re-init must run from SRAM), pinmux/GPIO (`0x13010A2C`),
    `kscan` (`0x13031F5C`), LEDs/IODMA, USB, RF/SmartRF (`0x13031B6C`), and the main-domain watchdog (`0xB0000000`).
- **AON sleep timer (`0xB0720000`) calibration [C]:** `*0x2000E3D0` is the AON ~32 kHz RC oscillator period measured by
  the hardware frequency meter at `0xB0600300` (`0x1301A97C` writes `0xB0600304 = 0xB4000007`; IRQ 55 `0x13015D22` stores
  `(0xB060030C & 0xFFFF) + 1`), not the OS tick rate.
- **Pin-wake mapping [C]:** `0x1301AA26` → `0x13026CD0` rejects pins 22, 23, 35; maps pins 0–21 to `AON +0x6C`/`+0x24`
  and pins 24–38, 40–44 to `AON +0x70`/`+0x28` (polarity bit 1 = active-low), plus `0xB0730000 + 4·pin = 1`; `kscan`
  suspend (`0x13031E7A`) sets pad bit 15 (`0xB0730100 + 4·pin |= 0x8000`) on row pins.
- **Design takeaway:** M3 0.45 (`radio gate on` + `power slow idle`) already does *more* power saving between connected
  100 ms SmartRF events than fw 1.13. Step (b) (`AON +0x00 = 2`) makes sense as **long-idle sleep** (after minutes of
  inactivity, disconnecting 2.4 GHz and waking on keypress to reconnect), not per-100 ms interval. Still wait for the
  USB-C power meter to measure M3 0.45 first.

## 2026-11-25 20:45–21:11 – couch-distance typing lag on M3 0.45; M3 0.46 event retry budget

- **Symptom (the user, ~2.5 m from dongle on couch):** occasional short bursts where 2–3 typed keys pause and then all
  arrive at once.
- **M3 0.45 counters (20:47, ~71 min / 58 min unplugged at 2.5 m, `radio gate on`, `power slow idle`):**
  - Delta since 19:36 desk snapshot: `+40,473` ok / `+1,648` failed (**3.91 %**, vs 0.45 % at the desk), evenly across
    all three RF channels (ch 16: `3.91 %`, ch 44: `3.03 %`, ch 68: `4.96 %`), `+5,036` reports (`212` at events,
    `4,824` between, `0` replaced), delta mean latency **`15.2 ms`**, **max `334.5 ms`** (`334,481 µs` = 3 consecutive
    failed 100 ms intervals), **`0` link losses**, **`0` skipped events**, **`0` PID mismatches**.
  - `power slow idle`: `36,009` slow sleeps (`26,289` with voltage lowered), `latest wake-up 18 µs`, `mtime` vs radio
    timer `3,148,938` / `3,149,242 ms` (`0.01 %`).
- **A/B check at the couch with `radio gate off` + `power slow off` (20:56–20:59, 130 s unplugged, 1,763 events):**
  - Delta: `+1,682` ok / `+81` failed (**4.59 %**: ch 16 `1.45 %`, ch 44 `6.77 %`, ch 68 `5.73 %`), `+1,223` reports,
    delta mean latency `4.24 ms`, `0` link losses.
  - **Confirmed [C]:** `radio gate on` and `power slow idle` do **not** degrade 2.4 GHz range.
  - **Smoking gun in `radio log`:** ch 44 events were hitting `tries 19, 21, 15, 14, 21, 13, 10, 14` — bumping directly
    into the 21-try (`6.6 ms`) cap. Because M3 0.45 pauses between-events sends while `failed != 0`, any fade slightly
    longer than 6.6 ms triggered a 100 ms (or 200–334 ms) typing stall.
- **Fix in M3 0.46 (`firmware/src/srf.rs`, commit `fdbfba3`):**
  - Raise the per-event try cap from `21` (~6.6 ms) to **`EVENT_TRIES = 48`** (~15 ms) for keep-alives and
    **`EVENT_TRIES_REPORT = 60`** (~18.8 ms) when a report is queued or in flight.
  - Replace fixed `EVENT_TRIES_STEP = 3` per consecutive fail with time-based **`fail_shift_us`** tracking (`last_tx -
    event_due` recorded on a failed event when the next channel differs; cleared on `ok`, `same_next`, `connect`, `stop`),
    requiring the next event to keep trying at least `SHIFT_MARGIN_US = 1,500 µs` past `fail_shift_us` so a
    downlink-loss-shifted dongle 1.05 hop is always caught even across lighting-frame/polling jitter.
  - **Offline simulation:** 4–15 ms couch bursts: fail `0.12 %` → `0.00 %`, max latency `94.4 ms` → `11.9 ms`; extreme
    stress (up to 80 % down loss, 30 % bursts, ±100 ppm, 1 ms jitter): **`0 / 400` link losses**, `max_shift <= 27.4 ms`.
  - **`tools/build-firmware.sh m3` + loss-injected `emu-vendor.py` (`--srf-host-fw 105 --srf-loss-up 0.2 --srf-loss-down
    0.4`):** all checks passed (`29` ok / `0` missed, `0` wrong channel, `0` link losses, `18` key reports accepted).
- **Flashed M3 0.46 at 21:10** (user's approval; `work/fwbuild/m3-0.46/ctrl87-m3-abin.bin`, `0x3A000` bytes, SHA-256
  `cc13b0d5…ff52`, write log `work/xloader/20261125-211015-write.txt`, verify OK). Booted cleanly (`M3 0.46`, 160 MHz,
  USB high speed, `stack: 6436 of 19424 bytes never used`, connected at once: `133 ok / 0 failed`, mean latency `197 µs`,
  vendor battery queries answered). Enabled `radio gate on` and `power slow idle` (RAM only).

## 2026-11-25 21:14–21:45 – 18-channel RF spectrum scan; M3 0.47 & 0.48 `radio map` (AFH proof-of-concept)

- **M3 0.46 couch test (21:14–21:18):** lag still appeared at 2.5 m (`228 / 3,502 = 6.51 %` failed, max latency
  `457.5 ms`, 2 replaced). An in-place A/B check on the cable (`radio gate on`: `60 / 778 = 7.7 %` failed, ch 16
  `16.1 %`; `radio gate off` in place for 22 s: `22 / 227 = 9.7 %` failed, ch 16 `25.0 %`, ch 44 `0.0 %` taking 9–21
  tries) ruled out `radio gate` as well [C] and showed strong external 2.4 GHz interference bursts (>15 ms on ch 16,
  3–6 ms on ch 44) switching channels live in `radio log`.
- **Dongle 1.05 channel-map check (static, `work/out/d105-sram-all.c`):** `0x30009F5C` (`srf_afh_set_channel_map`)
  accepts **any** 5-byte BLE channel map with ≥ 2 bits set in `OP_CONNECT_REQUEST` (no mid-connection map-update opcode;
  changes apply on reconnect), and `0x30009E78`/`0x30009DD6` match `radio::Hop` bit-for-bit [C].
- **M3 0.47 (`a70ab77`, flashed 21:28, `work/fwbuild/m3-0.47/`, SHA-256 `ba36b593…50d6`):** added `srf::Device::
  set_channel_map` / `channel_map` and `radio map [vendor|gaps|high|wide]` (RAM-only; polite disconnect + reconnect).
  - **Desk check on `radio map wide`** (all 18 non-connect 4 MHz channels `8..76`, 40 s, `radio gate on` + `power slow
    idle`): **`396 ok / 0 failed` (`0.00 %`)**, 124 reports, mean latency `1.01 ms`, max `21.5 ms`, proving dongle 1.05
    hops cleanly across all 18 channels [C]. (First-try rate was ~9 %, with nearly every event answering on try 2 at
    `+311 µs`.)
  - **Couch scan on `radio map wide` (~55 s unplugged at 2.5 m, 1,050 events):** exposed a wideband interferer across
    **`2440–2468 MHz`** (Wi-Fi channels 7–11): `ch 40: 14.3 %`, `ch 44: 17.6 %`, `ch 48: 24.1 %`, `ch 52: 18.6 %`,
    `ch 56: 10.7 %`, `ch 60: 11.9 %`, `ch 64: 21.4 %`, `ch 68: 11.8 %`. Meanwhile lower/edge channels were far cleaner:
    **`ch 8: 0.0 %` (58/0)**, **`ch 32: 0.0 %` (28/0)**, `ch 24: 3.4 %` (28/1), `ch 12: 3.5 %` (82/3), `ch 16: 3.6 %`
    (27/1), `ch 72: 3.4 %` (28/1). Overall `wide` fail rate at the couch was `9.6 %` (`101 / 1,050`, max latency
    `311 ms`).
- **M3 0.48 (`a65ac57`, flashed 21:43, `work/fwbuild/m3-0.48/`, SHA-256 `c7568999…f5a8`, write log
  `work/xloader/20261125-214302-write.txt`, verify OK):** added custom RF channel list support to `radio map`
  (`radio map CH CH...`, 4 MHz channels `8..=76`) plus temporary `low` preset (`8, 24, 32, 72`) as an AFH
  proof-of-concept. Booted cleanly (`stack: 6084 of 19072 bytes never used`), switched to `radio map low` with `radio
  gate on` and `power slow idle`.
- **Couch proof-of-concept on `radio map low` (21:43–21:48, ~206 s unplugged at 2.5 m, `radio gate on` + `power slow
  idle`):**
  - Typing lag felt much lower than before (only one brief hiccup noticed).
  - Counters (`2,432` ok / `359` failed, `0` skipped, `0` link losses, `1,144` reports, `0` replaced, mean latency
    `12.6 ms`, max `277.8 ms`; `power slow idle`: `2,103` sleeps, `991` voltage-lowered, `latest wake-up 18 µs`):
    - `ch 24` (2424 MHz): `740 / 16` (**2.1 %**)
    - `ch 32` (2432 MHz): `433 / 19` (**4.2 %**)
    - `ch 8` (2408 MHz): `784 / 45` (**5.4 %**)
    - **`ch 72` (2472 MHz): `475 / 279` (`37.0 %` — 78 % of all failures!)**
  - `radio log` also caught `E ch 24 tries 43 (+13.1 ms)` succeeding thanks to M3 0.46's 48-try cap.
  - **Key takeaway:** `ch 72` jumped from `3.4 %` during the 21:31 scan to `37.0 %` just 15 minutes later — proving that
    no static channel map stays optimal even in the same room. **Next (tomorrow):** implement **general automatic AFH**
    (continuously monitor per-channel failure/retry rates, probe `wide` while idle when any active channel degrades or
    overall loss rises, automatically select the quietest 4–5 well-spaced channels for *any* environment, and drop the
    temporary `gaps`/`high`/`low` presets).

## 2026-11-26 16:15 – M3 0.49 automatic AFH and `Radio::start` clock-gating fix

- **Root cause of ~9 % first-try rate after `radio map` in M3 0.47/0.48 (`firmware/src/radio.rs`) [C]:**
  - When `self.gate` was `true` (`radio gate on`), `radio_on()` called `start(2, 24, ...)` (which ended by setting
    `self.gated = true`), then `start(4, 24, ...)`. `start(4, ...)` called `clock_on()` without clearing `self.gated`,
    so `self.set_channel(24)` saw `gated == true` and re-gated the PHY clock *before* `self.synth_hold(true)` wrote
    `0x7AA` to `B404+0x80/0x94/0x84`.
  - Fixed by moving `self.gated.set(false)` immediately after `clock_on()` in `Radio::start`. Zero MMIO write changes
    (`compare-radio.py` 92,040 writes identical).
- **Soft channel-map switching (`firmware/src/srf.rs`) [C]:**
  - Added `EventOutcome`, `Device::take_outcome`, `Device::switching`, and `Device::switch_channel_map` to politely
    disconnect (`OP_DISCONNECT_REQUEST`) and reconnect (`OP_CONNECT_REQUEST`) onto a new map without stopping the PHY or
    clearing stats or queued reports (`Device::close` clears any pending map switch). Removed the temporary `gaps`,
    `high`, and `low` presets (`CHANNEL_MAP_GAPS`, `CHANNEL_MAP_HIGH`, `CHANNEL_MAP_LOW`).
- **General automatic AFH (`firmware/src/afh.rs`, placed in XIP via `firmware/link/m3/xip-sections.x`) [C]:**
  - Continuously monitors the 18 candidate 4 MHz slots (`RF ch 8..=76`, 200-event window). Triggers a 148-event `wide`
    probe (~14.8 s) on per-channel degradation (e.g. `>= 10 %` fail or score `>= 120`, or early high fail), overall
    window degradation, or `LinkLost`.
  - Waits for typing idle (no keys held, queue empty, 2 s idle or a 300 ms pause after 15 s), scores each channel by
    failures, extra retries, and adjacent-channel bleed (`+neighbor / 16`), greedily selects the quietest 4 channels
    (`>= 8 MHz` min spacing, preferring `>= 12 MHz`), and applies the new map if it beats `prev_map` by at least
    `IMPROVE_MARGIN = 25` (else keeps `prev_map` with 180 s backoff cooldown vs 60 s normal cooldown).
  - Console commands in `firmware/src/bin/m3/main.rs`: `radio afh [on|off|probe]`, AFH summary in `radio`, and
    `radio map [vendor|wide|CH...]` using soft switching (and disabling auto AFH).
- **Build & emulator verification (`tools/build-firmware.sh`, `tools/emu-vendor.py`) [C]:**
  - `tools/build-firmware.sh m3`, `rmk`, and `probe` all passed: `m3` is `0x3d000` bytes (`work/fwbuild/m3-0.49/`,
    SHA-256 `9deba49c…102e`, `.xip 81988 .text 88172 .rodata 21696 .data 6784 .bss 21248`, `__bss_end = 0x20023b00`,
    `1,024` bytes below `_stack_top - 0x4000`, `check-xip` 52 functions in SRAM, `compare-radio` 92,040 writes
    identical).
  - Added `--srf-bad-ch CH:P,...` to `tools/emu-vendor.py`. Running M3 0.49 against `--srf-host-fw 105 --srf-bad-ch
    16:0.9,40:0.9,44:0.9,48:0.9,52:0.9,56:0.9,60:0.9,64:0.9,68:0.9`: automatically detected `ch 16 degraded (0/15
    failed)`, softly switched to `wide`, completed the probe, selected `8 24 36 76` (`prev 263 -> new 0`), and ran 408
    subsequent events with `0` link losses and `0` further retries.
- **Silicon flash & desk check (16:11–16:14) [C]:**
  - Flashed M3 0.49 to bank A (user approved, log `work/xloader/20261126-161138-write.txt`, verify OK). Booted cleanly:
    `M3 0.49`, `160 MHz`, USB high speed, `stack: 3892 of 17408 bytes never used`, `16170 passes/s`, connected `63 ok / 0
    failed`, latency mean `196 µs`, vendor battery requests answered.
  - Enabled `radio gate on` and ran `radio afh probe`: softly switched to `wide` and back (`connects 3`, `0` link
    losses), restoring first-try rate to **`55.9 %` (`663 / 1185`)** [C]. Desk probe scores: `ch 52: 85 (12/0)`, `ch 60:
    33 (12/0)`, `ch 44: 21 (12/0)`, `ch 56: 20 (4/0)`, all other 14 channels `0`; kept `16 44 68` (`prev 7 -> new 0 <
    IMPROVE_MARGIN`, 153 s cooldown). Enabled `power slow idle` for the user's couch test.
- **Driver v5 lore check (16:13):** `<20261124-b4-rdmctmzt-v5-1-16dde7075ce5@pm.me>` still has 1 message in thread (no
  review replies yet).

## 2026-11-26 17:30 – M3 0.49 couch AFH results and M3 0.50 generic AFH refinements

- **M3 0.49 couch test (16:14–16:28, ~14 min unplugged at 2.5 m, `radio gate on`, `power slow idle`) [C]:**
  - Counters (`connects 17` after `probes 8, switches 6`): `8,811 ok / 1,021 failed`, **`0` link losses**, `0` skipped,
    `0` replaced, `3,029` reports (`123` at events, `2,906` between), mean latency `15.7 ms` (max `439.6 ms`), `44.0 %`
    first-try rate (`4,328 / 9,831`), `power slow idle`: `7,000` slow sleeps (`1,271` with core voltage lowered, `latest
    wake-up 18 µs`, `445,119 ms` by `mtime` vs `445,174 ms` by radio timer). User: "really quite an improvement".
  - **Two generic limitations exposed by the probe logs [C]:**
    1. **Uneven `wide` sampling:** in BLE CSA #1 (`hop = 5`), M3 0.49's even-only `CHANNEL_MAP_WIDE` remapped odd indices
       `1, 3, ..., 35` onto the 9 odd slots (`12` samples vs `4` on the 9 even slots). In probe 8, `ch 72` (`4/0`,
       score `0`) beat `ch 68` (`12/0`, score `1`) and `ch 76` (`12/0`, score `0`), and greedy first-pick blocked `68`
       and `76`, forcing `ch 44` (score `221`) into the 4th slot (`16 44 64 72`).
    2. **Overall-window trigger sensitivity:** `14/193` (`7.3 %`) overall loss triggered probes frequently at 2.5 m,
       causing most latency spikes during the `wide` probes when hopping through `40..60`.
- **M3 0.50 generic AFH refinements (`firmware/src/srf.rs`, `firmware/src/afh.rs`, `firmware/src/bin/m3/main.rs`) [C]:**
  - **Uniform 35-index `CHANNEL_MAP_WIDE` (`[0xFC, 0xFF, 0xFF, 0xFF, 0x1F]`):** sets all 35 non-connect indices `2..=36`
    (since `rf_channel(2k, 4) == rf_channel(2k+1, 4)`), sampling 17 of 18 RF channels `8–16` times per 148-event probe;
    updated `afh::map_to_slots` to accept either index and `write_map_channels` to deduplicate consecutive identical RF
    channels.
  - **Exact global 3-or-4-channel picker (`afh::select_channels`):** exhaustive search over all valid 3- and 4-channel
    sets with `>= 8 MHz` spacing (`FOUR_CH_BONUS = 15`), preferring 4 channels when clean and cleanly falling back to 3
    channels rather than adding a noisy 4th channel.
  - **Calmer overall-window trigger:** raised `win_bad` from `5 %` / score `70` / `12` early fails to `8 %` / score
    `100` / `16` early fails (keeping the `10 %` per-channel trigger). Also fixed an `Applying`-timeout edge case so a
    timed-out apply resets `window` and sets `BACKOFF_COOLDOWN_MS`.
- **Build & emulator verification (`tools/build-firmware.sh`, `tools/emu-vendor.py`) [C]:**
  - `tools/build-firmware.sh m3`, `rmk`, and `probe` all passed: `m3` is `0x3d000` bytes (`work/fwbuild/m3-0.50/`,
    SHA-256 `2c7be7b4…9b95`, `.xip 82352 .text 88172 .rodata 21696 .data 6784 .bss 21248`, `__bss_end = 0x20023b00`,
    `1,024` bytes below `_stack_top - 0x4000`, `check-xip` 52 functions in SRAM, `compare-radio` 92,040 writes
    identical).
  - Full 148-event `emu-vendor.py --srf-host-fw 105 --srf-bad-ch` tests (`--time-scale 1 --srf-time-scale 0.05`):
    - **4-channel scenario** (`16, 40..68` at 0.9 loss): full 148-event probe (`events 40 -> 188`), selected **`8 24 36
      76`** (`prev 153 -> new 0`), `0` link losses and `0` retries over the remaining `302` events.
    - **3-channel scenario** (`8, 12, 20..64, 72` at 0.9 loss, leaving only `16, 68, 76` clean): full 148-event probe
      (`events 41 -> 188`), selected exact 3-channel map **`16 68 76`** (`prev 65 -> new 0`), `0` link losses and `0`
      retries over the remaining `300` events.
- **Silicon flash & desk probe (17:26–17:29) [C]:**
  - Flashed M3 0.50 to bank A (user approved, log `work/xloader/20261126-172615-write.txt`, verify OK). Booted cleanly:
    `M3 0.50`, `160 MHz`, USB high speed, `stack: 3892 of 17408 bytes never used`, `16170 passes/s`, connected `38 ok / 0
    failed`.
  - Desk `radio afh probe` confirmed uniform 35-index sampling on dongle 1.05 silicon (`ch 8: 16/0`, every `ch 12..72:
    8/0`, `ch 76: 4/0`), `1,378 ok / 0 failed`, `0` link losses, `59.7 %` first-try rate (`822/1378`), `205 µs` mean
    latency (`253` reports), kept `16 44 68` (`prev 0 -> new 0`). Re-enabled `radio gate on` and `power slow idle`.

## 2026-11-26 19:25 – M3 0.51: settled battery percentage profile (4090 mV = 100 %, flashed)

- **Why:** After a full charge, Runs A–C (`work/console/run-{a,b,c}-*.txt`) start at `4120–4129 mV`, drop rapidly
  through `4095 mV` by ~4 h as the cell relaxes, and enter their steady-state drain slope around `4085–4090 mV` by 5–6 h.
  With `FULL_MV = 4115` reading 100 %, the percentage dropped rapidly to ~96–97 % during initial settling.
- **Change (`firmware/src/battery.rs`, `firmware/src/bin/m3/main.rs`):**
  - Kept `FULL_MV = 4115` for the voltage stretch, added `const SETTLED_MV: u32 = 4090;`, and split out `level_tenths`
    (0–1000) so `battery::level(mv)` returns `100` for `mv >= 4090` and `(level_tenths(mv) * 100 /
    level_tenths(4090)).min(100)` below it (`level_tenths(4090) = 972`).
  - Verified monotonic with step `<= 1 %` across `3300..=4200 mV` (`4090 mV -> 100 %`, `4089 mV -> 99 %`, `4068 mV ->
    97 %`, `3990 mV -> 85 %`, `3900 mV -> 74 %`, `50 % >= 3785 mV`, `20 % >= 3688 mV`, `10 % >= 3651 mV`, `3600 mV ->
    6 %`). Low-battery thresholds shift by only 2–3 mV from before (`3690` / `3654 mV`).
  - Updated `tools/build-firmware.sh` (`LED_SELFTEST = 7` gauge check at `3990 mV`: `85 %`, 6 columns, green) and
    `firmware/README.md`; bumped `VERSION` to `M3 0.51`.
- **Build & emulator verification (`tools/build-firmware.sh m3`, archived in `work/fwbuild/m3-0.51/`) [C]:**
  - Image: `0x3d000` bytes, SHA-256 `f7d02399ad5d1883d6ae7fd806f17d44984e91ad098c11aefbec947c7d07de04` (`f7d02399…de04`).
  - Sizes: `.xip 82352  .text 88248  .rodata 21696  .data 6784  .bss 21248`, `__bss_end = 0x20023b40` (`960` bytes below
    `_stack_top - 0x4000`, emulated deepest SP `0x20024a20`: `3,808` bytes above `.bss`).
  - All emulator checks passed (`check-xip` 52 functions in SRAM, `abin.py` select boots bank A, `battery` 3919 mV,
    `low battery` 6 %, `stored cell`, `display: battery gauge 85 %`, `radio link`, `radio comparison` 92,040 writes
    identical, `kscan`, `flash clock`, `full speed`, `LED`).
- **Silicon flash & check (19:28–19:29) [C]:**
  - Flashed M3 0.51 to bank A (user approved, log `work/xloader/20261126-192854-write.txt`, verify OK). Booted cleanly:
    `M3 0.51`, `160 MHz`, USB high speed, `stack: 3828 of 17344 bytes never used`, `15920 passes/s`, connected `90 ok / 0
    failed`, `stored: cell 4095 mV (47 of 256 slots used)`, `pins: 2 = 1, 25 = 1`.
  - Restored `radio gate on` and `power slow idle`; sysfs `rdmctmzt-2002-199712170414-battery` reports `99` (`Charging`,
    capped at 99 % while USB power is present and pin 25 is high).

## 2026-11-27 – Stage 3: XIP-by-default (M3 0.52, M4 0.6)

- **Why ([firmware-plan.md](firmware-plan.md#code-in-xip-stage-3-xip-by-default-before-merging-m3-into-rmk-done-2026-11-27)):**
  Under SRAM-by-default, M3 0.51 left only `3,808 B` of emulated stack headroom above `.bss` (`0x1c840` / `114.1 KiB`
  SRAM copy), blocking merging M3's features into RMK.
- **Changes (`firmware/link.x`, `firmware/link/sram-common.x`, `firmware/link/<app>/sram-sections.x`, `tools/check-xip.py`,
  `tools/emu-firmware.py`, `firmware/src/`):**
  - Flipped `firmware/link.x` so `.text` and `.rodata` default to `.xip` and `.xip.rodata`, placed dynamically right
    after `_image_end_load` (no `0x28000` padding gap). Replaced `link/*/xip-sections.x` and `--all-sram` with
    `link/sram-common.x` and `link/<app>/sram-sections.x` (matching v0 mangled trait backrefs with `*`), updated
    `link-ram.x` for `.sram.rodata`, and switched RMK from `release-rmk` (`opt-level = "z"`) to `release`
    (`opt-level = "s"`) to eliminate MachineOutliner stubs (`OUTLINED_FUNCTION_*`).
  - Split `clock::switch_to_160mhz_raw` (`.sram.text.clock`, zero `core::fmt` calls, 4-byte `clock::Id`,
    `PLL_CHECK_OFFSETS` in `.sram.rodata.clock`) from its XIP formatter `clock::switch_to_160mhz`. Moved
    `flash::SAVED_REGS` / `OP_WREN`, `matrix::ROW_PINS_SRAM` / `COL_PINS_SRAM`, `soc::SAFE_PINS`, and `crash::NEW` into
    `.sram.rodata.*`, annotated `xip::probe_sram` as `.sram.text.probe`, split M3's `main` / `main_xip`, wrapped M3's
    session loop in `xip::hot`, and removed `xip_bytes!`.
  - Extended `tools/check-xip.py` (with `tools/test_check_xip.py`, 6 tests) to reject XIP `.rodata` loads/pointers from
    all 13 SRAM roots (0 `core::fmt` indirect calls allowed; `xip::Hot::poll` required for both M3 and RMK). Added
    `SpiFlash.xip_disabled()` in `tools/emu-firmware.py` and initialized the bootloader's SSI state (`SSIENR = 1`,
    `BAUDR = 2`, `RX_SAMPLE_DLY = 1`, `CS_CTRL = 1`) for flash-booted emulation; the new guard caught the missing
    `SSIENR`/`CS_CTRL` initialization immediately during testing.
- **Verification (offline only; keyboard remains on M3 0.51) [C]:**
  - `work/venv/bin/python -m unittest discover -s tools -p 'test_*.py'`: `32` tests passed (`OK`).
  - **M3 0.52 (`tools/build-firmware.sh m3`, archived in `work/fwbuild/m3-0.52/`):** `.text 46,110  .rodata 176  .data
    6,784  .bss 21,248  .xip 119,808  .xip.rodata 26,704`; SRAM copy `0xcfa0` (`51.9 KiB`), image `0x31000` bytes
    (SHA-256 `95547ef7…39ba`), `check-xip` `48` functions from `13` roots, emulated deepest SP `0x200249f0` (`67,408 B`
    above `.bss`). All M3 emulator checks passed (battery, crash, low battery, stored cell, backlight v1/v2, tilt,
    SmartRF radio link + `compare-radio.py`, `kscan` + `compare-kscan.py` + bounce, flash clock, full-speed fallback,
    LED, all 5 display checks).
  - **M4 0.6 (`tools/build-firmware.sh rmk`, archived in `work/fwbuild/rmk-0.6/`):** `.text 25,958  .rodata 176  .data
    1,216  .bss 4,428  .xip 147,200  .xip.rodata 15,672`; SRAM copy `0x6b20` (`26.8 KiB`), image `0x2f000` bytes (SHA-256
    `9be88712…38e1`), `check-xip` `44` functions from `13` roots, emulated deepest SP `0x20021340` (`95,956 B` above
    `.bss`). All RMK emulator checks passed (smoke test, storage setup/reload, legacy keymap migration/reload).
  - **RAM probe (`tools/build-firmware.sh probe`):** `.text 50,002  .rodata 5,284  .data 912  .bss 25,664`, SHA-256
    `74e8ad97…6229`, `65,424 B` stack headroom; all emulator and host-role checks passed.

## 2026-11-27 – M3 0.51 12.8 h unplugged live check (`radio gate on` + `power slow idle`)

Live console check recorded in `work/console/20261127-m3-051-check.txt` after `46,250,107 ms` (~`12.8 h`) on battery with `radio gate on` and `power slow idle` enabled:
- Uptime `46,250,107 ms`, `0` restarts, `153,144` watchdog feeds.
- **2.4 GHz link:** `453,572 ok` / `3,515 failed` (`0.77 %`), `0` link losses; `51` AFH probes / `31` switches, active map `24 36 76`.
- **Idle sleep:** `921,986` sleeps (`96.9 %` in `wfi`), `457,922` slow sleeps / `431,409` volt-lowered, latest wake-up `18 us`.
- **Battery (`battery history`):** `4114 -> 4069 mV` (`-45 mV` over `12.58 h` / `44,640 s`), `0` failed ADC readings.

## 2026-11-27 – Default `radio gate on` / `power slow idle` and full M3 feature port into RMK (M3 0.53, M4 0.7)

- **Shared application layer (`firmware/src/app/`):** moved `alert`, `backlight`, `battery`, `dotmatrix`, `power`, `screen`, and `tilt` from `src/bin/m3/` into `ctrl87_fw::app`, and added `app::link` (SmartRF link + AFH + host battery protocol) and `app::mod` (`HELP`, `handle_command`, `poll_idle`, selftests).
- **New defaults (`M3 0.53` and `M4 0.7`):** `radio gate on` (`Radio::with_gate(true)` in `app::link`; `ctrl87-probe` keeps `Radio::new()` default `false`) and `power slow idle` (`Slow::Voltage` with 30 s voltage step in `app::power`).
- **RMK 0.9 integration (`firmware/patches/rmk-0.9.0.patch`, `firmware/src/bin/rmk/`):**
  - Added `ctrl87_rmk_user_key` hook in `Keyboard::process_user`, `EXT_REPORT_CHANNEL` / `set_ext_output(bool)` (draining `USB_REPORT_CHANNEL` and queuing all-up USB keyboard/media release reports only when `current_usb_state() == UsbState::Configured`), public `current_usb_state()`, and unconditional `USB_LED_STATES` tracking in `run_led_reader`.
  - Added `rt::take_embassy_wake()` in `BusyTimeDriver::schedule_wake` and `usb::{USB_RESET, SUSPENDED}` tracking so `app::poll_idle` coordinates `embassy-time` timers, `kscan` wakeups, and slow sleeps.
  - Exposed 27 Vial `customKeycodes` (`USER00..=USER26`: 2.4G/USB switch, `Batt`, key/logo lighting controls, display controls, tilt up/down) and added row-3 hardware buttons `(3,12)`, `(3,14)`, `(3,15)` to `vial.json`. `RMK_BUILD_HASH` remains `0x308d1ad9` (pre-existing M4 0.4–0.6 storage can run `keymap reset` or reassign `USER00..=USER26` in Vial).
  - Updated `tools/build-firmware.sh` so `rmk` runs the full shared hardware/wireless/kscan/LED/display/`compare-radio.py`/`compare-kscan.py` emulator suite (with `--idle-blocks 20000000` for RMK's cached XIP storage scan) in addition to RMK's storage/migration tests.
- **Verified offline builds (0 compiler warnings; not flashed):**
  - **`M3 0.53`** (`work/fwbuild/m3-0.53/ctrl87-m3-abin.bin`, `975282e8…ca1a`): `.text 46290 .rodata 176 .data 6784 .bss 21312 .xip 122288 .xip.rodata 26740`, copy `0xd060` B, image `0x32000` B, `check-xip` 48 functions / 13 roots, `66,688 B` stack headroom; all M3 emulator checks passed (`full speed`, `compare-radio.py` 92040/92040 writes, `compare-kscan.py`, `srf`, `led`, `display`).
  - **`M4 0.7 (RMK 0.9)`** (`work/fwbuild/rmk-0.7/ctrl87-rmk-abin.bin`, `26620f46…75b7`): `.text 45970 .rodata 176 .data 6240 .bss 25548 .xip 229440 .xip.rodata 34116`, copy `0xcd00` B, image `0x4e000` B, `check-xip` 48 functions / 13 roots, `45,492 B` stack headroom; RMK storage/migration (`crc a48d9d1a`, migrated `4be3c7a8`) and all shared M3 hardware/wireless/`compare-radio.py`/`compare-kscan.py` checks passed.
  - **`ctrl87-probe`** (`9445f3a1…34b4`): `.text 50144 .rodata 5288 .data 912 .bss 25664`, `65,296 B` stack headroom; `compare-radio.py` (`92040` writes) and `srf device` (`mean 240 us`, `max 246 us`) passed.
  - Python `unittest` (`tools/test_*.py`): 32 tests passed.

## 2026-11-27 10:46 – M4 0.7 (RMK 0.9) flashed to bank A and verified on silicon

Flashed `work/fwbuild/rmk-0.7/ctrl87-rmk-abin.bin` (`26620f46…75b7`, CRC-32 `0x6E3A34F2`) to `0x2000..0x50000` (`work/xloader/20261127-104612-write.txt`, verified OK) and verified via `tools/c87-console.py` and `tools/vial-probe.py`:
- **Boot & XIP:** `160 MHz` + high-speed USB (`Configured`), `xip` window check `true` (`263,556 B`; `1 KiB` code cold/warm `6157/267` cycles vs SRAM `273/487`; `4 KiB` data `25680/5348`), `3,080` passes/s, `46,728` of `77,364 B` stack unused.
- **RMK storage & Vial:** existing M4 0.4–0.6 storage loaded with `0` erases / `0` writes / `22,024` reads in `119 ms` (`keymap crc 0f2fba5a`); `vial-probe.py` confirmed VIA `0x0009` / Vial `6` / `956`-byte compressed definition matching `firmware/src/bin/rmk/vial.json` (older stored layer 1 keeps `0x0000` in the hotkey/row-3 slots until `keymap reset` or Vial reassignment).
- **Wireless, power & peripherals:** `radio` connected at start-up (`gate on`, AFH `auto`), `power: auto` with `slow: idle` (`volt` after `30 s`), `scan: hw (kscan)`, `watchdog: on (5592 ms)`, `0` automatic restarts, `battery` `4254 mV` (stored cell `4080 mV`), `backlight` record `2 of 8` at `0x6f000`, `display`, and `tilt` position preserved. User confirmed normal operation.

## 2026-11-27 – M4 0.8: fixes for an external firmware review (offline)

A review of M4 0.7 reported one High and two Medium findings (no Critical). All three confirmed in the code and fixed:

- **High, VIA `DynamicKeymapSetBuffer` (RMK 0.9.0 `src/host/via/mod.rs`):** `size` (bytes) was used as a keycode
  count and `offset` (bytes) as a flat key index, and keycodes were read little-endian while the getter writes
  big-endian (QMK's EEPROM layout and VIA's wire format are big-endian). A valid `size` 28 read `output_data[4..60]`
  of a 32-byte report: a panic, so a restart through the crash record. The getter also panicked for `size` > 28.
  Fixed in `firmware/patches/rmk-0.9.0.patch` (`keymap_buffer_keys`): even offset and size, size ≤ 28, else `0xFF`;
  start key = offset / 2, count = size / 2 clipped to the keymap; big-endian both ways. `tools/vial-probe.py` already
  reads with these semantics. Not yet exercised from a host.
- **Medium, full-speed fallback (`src/bin/rmk/main.rs`):** on a full-speed link 0.7 only logged that it kept the
  high-speed descriptors (512-byte CDC bulk packets, invalid at full speed). 0.8 ends the session with
  `Request::FullSpeed` (`console::wait_request`, as M3), disconnects, writes a request into `.noinit`
  (`usb::NEXT_START`, `0x20027f68` in this build: `FSLK` and its complement) and restarts; the next start takes and
  clears it (cleaning the cache line) and offers full speed only. One extra restart per boot on such a link; no loop,
  because a forced full-speed session never raises `FULL_SPEED_LINK`. New emulator check in `build-firmware.sh rmk`:
  run 1 restarts after the first full-speed bus reset; run 2 with the request preset logs it and handles 5 full-speed
  bus resets without a restart.
- **Medium, Fn+F6 (`0x183`) did nothing:** rmk-types 0.4.0 had no `ConsumerKey` for it, and `HidKeyCode::MediaSelect`
  (VIA `0xAF`) mapped to `Record` (`0xB2`) where QMK sends `AL_CC_CONFIG` (`0x183`). New
  `firmware/patches/rmk-types-0.4.0.patch` (unpacked to `work/rmk-types-0.4.0` by `build-firmware.sh`, which now
  handles both patched crates) adds `ConsumerKey::AlConsumerControlConfig` as the last variant (postcard indices of
  stored keys unchanged) and maps `MediaSelect` to it both ways. The default keymap now has it on Fn+F6; a stored
  keymap keeps its `KC_NO` there.
- **Builds (0 compiler warnings, not flashed):** **M4 0.8** (`work/fwbuild/rmk-0.8/ctrl87-rmk-abin.bin`,
  `bc9570c6…8879`): `.text 45914 .rodata 176 .data 6240 .bss 25548 .xip 229584 .xip.rodata 34172`, copy `0xccc0` B,
  `45,556 B` stack headroom; all RMK emulator checks passed, plus the new full-speed check. **M3** rebuilt
  bit-identical to 0.53 (`975282e8…ca1a`), all its checks passed with the refactored full-speed check.

## 2026-11-27 – M4 0.9 / M3 0.54: fixes for the full firmware code review (offline)

Addressed all 12 findings (0 Critical, 6 High H1–H6, 6 Medium M1–M6) from the full firmware audit (`code-review.md`):

- **H1 (`firmware/patches/rmk-0.9.0.patch`):** `DynamicKeymapSetBuffer` now awaits `KeyboardContext::set_action_flat`
  (`FLASH_CHANNEL.send().await`) instead of dropping keys 5–14 when `FLASH_CHANNEL` (capacity 4) fills on a 28-byte
  Vial bulk keymap write.
- **H2 (`firmware/src/rt.rs`, `console.rs`):** split read-only `rt::measure_mtime()` from boot-only
  `rt::calibrate_mtime()` so console `info` never mutates `MTIME_HZ` at runtime; added rounded `rt::ticks_per_us()`
  (`(mtime_hz + 500_000) / 1_000_000`) used across `BusyTimeDriver`, `take_embassy_wake`, `matrix`, `power`, and `led`,
  keeping `embassy_time::Instant::now()` strictly monotonic.
- **H3 (`firmware/src/led.rs`, `app/screen.rs`, `app/alert.rs`):** `led::wait_idle()` runs outside `critical_section`
  before every `LED_FRAME` write (`set`, `set_display`, `set_display_rgb`, `off`), and `led::show()`/`off()` no longer
  hold `critical_section` across 10–50 ms busy-waits; `led::ready()`/`ready_at()` recover after `DONE_TIMEOUT_US`;
  `screen::poll()` and `alert::poll()` defer on `!led::ready()`.
- **H4 (`firmware/src/app/dotmatrix.rs`, `app/backlight.rs`, `app/screen.rs`, `app/mod.rs`):** `dotmatrix::wake_at()`
  returns `u64::MAX` while `screen::active()` or off, sleeps between frames/labels in static modes (Mode 0, Mode 4,
  Mode 5 with `gif_frames <= 1`, with `step_ms()` also guarded on `gif_frames > 1`) via `backlight::idle_wake_at()`,
  and both `dotmatrix::wake_at()` and `backlight::wake_at()` use `led::ready_at()` instead of `0` while DMA is busy;
  added `screen::wake_at()` to `app::poll_idle`.
- **H5 (`firmware/src/app/tilt.rs`):** `tilt::save()` now calls `soc::dcache_clean()` on `.noinit.tilt` so a watchdog
  reset cannot discard the conservative position bound.
- **H6 (`firmware/src/matrix.rs`, `console.rs`, `bin/rmk/main.rs`, `bin/m3/main.rs`):** widened `matrix::now_us()`,
  `closed_at`, `rows_at`, `hw_until`, and `next_release()` to 64-bit `u64` microseconds, removing the 35.8-minute
  half-range wrap in `rows_since()` and `scan hw ... >2147`.
- **M1 (`firmware/src/bin/rmk/store.rs`):** added `wdt::feed()` inside the 8-sector erase loop in `store::erase_all()`.
- **M2 (`firmware/src/kscan.rs`, `bin/rmk/main.rs`):** `kscan::State::cur` drains full DMA buffers in FIFO ring order;
  RMK's `Scanner::run()` raises `events` capacity to `128` and reconciles `sent_state` against `matrix::state()` on any
  overflow so key-ups can never be dropped.
- **M3 (`firmware/patches/rmk-0.9.0.patch`):** `KeyboardContext::set_action()` rejects out-of-range `(layer, row, col)`
  before enqueuing flash writes; `DynamicKeymapMacroSetBuffer` updates RAM and debounces `FLASH_CHANNEL` flushes to
  once on the final chunk (`size < 28` or end of buffer), next non-macro command, disconnect, or 200 ms idle.
- **M4 (`firmware/patches/rmk-0.9.0.patch`):** `UsbRequestHandler` tracks `is_keyboard` and updates `USB_LED_STATES`
  (plus `LOCK_LED_STATES` / `LedIndicatorEvent` when USB is active) on EP0 `SET_REPORT` `ReportId::Out(_)`.
- **M5 (`firmware/src/clock.rs`):** `clock::regulator_mode()` sets/clears `mie.MTIE`, clears `IRQ_MTIMER` pending
  afterward, and computes the 50 ms fallback timeout from the active clock rate using `mtime_hw`/`set_mtimecmp_hw`.
- **M6 (`firmware/src/app/backlight.rs`):** `backlight::paint_key()` tracks a `paint_suppressed` bitmask so matching
  releases of consumed presses (such as `(3, 12)` Display Mode, Fn-layer toggles, and Esc) are suppressed too.
- **Builds (0 compiler warnings across all 3 binaries):**
  - **M4 0.9 (RMK 0.9)** (`work/fwbuild/rmk-0.9/ctrl87-rmk-abin.bin`, `2d9417f4…bdcb`): `.text 38592 .rodata 176 .data 6752 .bss 25548 .xip 242032 .xip.rodata 34236`, copy `0xb220` B, ABIN `0x4f000` B, `52,212 B` stack headroom; `check-xip` passed (49 SRAM functions from 13 roots); all RMK emulator checks passed.
  - **M3 0.54** (`work/fwbuild/m3-0.54/ctrl87-m3-abin.bin`, `4ababe6f…907e`): `.text 47084 .rodata 176 .data 7296 .bss 21312 .xip 124176 .xip.rodata 26756`, copy `0xd560` B, ABIN `0x33000` B, `65,376 B` stack headroom; `check-xip` passed; all M3 emulator checks passed.
  - **probe** (`f4839042…9c3b`): all emulator checks (USB, radio selftest, dongle comparison, host role) passed.
- **Flashed M4 0.9 to keyboard & verified on silicon (2026-11-27 20:49):**
  - Wrote `work/fwbuild/rmk-0.9/ctrl87-rmk-abin.bin` (`2d9417f4…bdcb`, CRC-32 `0xD711D4CA`) to `0x2000..0x51000` (`work/xloader/20261127-204913-write.txt`, read-back verified OK, rebooted cleanly).
  - **Boot, clock & H2 live confirmation:** `160 MHz` (`b8 0x2052` 2283 cycles, `b8 0x3043` 671 cycles — M5 verified on silicon), high-speed USB (`Configured`), `xip` window check `true` (`276,268 B`; `1 KiB` code cold/warm `6161/267` cycles), `2,720` passes/s, `53,496` of `84,244 B` stack never used. Console `info` measured `159999900 Hz` vs `boot 160001599 Hz` — directly crossing the 160 MHz boundary that H2 fixed without mutating `MTIME_HZ` or jumping `Instant::now()`.
  - **RMK storage, Vial & peripherals:** storage loaded with `0` erases / `0` writes / `21,935` reads in `119 ms` (`keymap crc a48d9d1a`); `vial-probe.py` confirmed VIA `0x0009` / Vial `6` / `952`-byte definition matching `firmware/src/bin/rmk/vial.json`; `radio` connected (`216` ok / `0` failed, AFH `auto`), `power: auto` / `slow: idle`, `scan: hw (kscan)`, `watchdog: on (5592 ms)`, `0` automatic restarts, `battery` `4338 mV` (stored cell `4082 mV`, 61/256), `backlight` record `4 of 8`, `display` mode 0, `tilt` stopped.

## 2026-11-27 – M4 0.10 / M3 0.55: fixes for the second firmware review (offline)

A second audit of M4 0.9 (`code-review.md`: 0 Critical, 3 High, 6 Medium). Everything below is offline (builds,
emulator, RMK's unit tests); nothing was sent to the keyboard.

- **H1 (`firmware/src/flash.rs`):** `command_write` took `&[&[u8]]`; the console's `flash` command (in XIP) passed
  constant slices whose descriptors sat in `.xip.rodata`, read after the controller had left XIP mode (confirmed in
  the 0.9 disassembly by the reviewer). It now takes the opcode and the optional 24-bit address by value plus a data
  slice that must be in SRAM; `program` copies each page to a 256-byte stack buffer first (while the window is
  readable). `check-xip.py` cannot see data pointers passed in from XIP callers, so this rests on the signature.
- **H2 (RMK patch, `src/usb/mod.rs`, `src/channel.rs`):** a report arriving while the bus was suspended signalled
  remote wake-up and was dropped. `send_after_resume` keeps the first report and the newest of each kind and sends
  them once the host resumes (dropped if the bus is reset or disconnected instead), polling the USB state every 10 ms
  and draining the channel meanwhile, so producers never block on a host without remote wake-up. It requests wake-up
  only while USB is the key output, and clears a pending request after the resume (it would wake the host right after
  its next suspend). `set_ext_output` now also queues the all-up reports for a suspended host.
- **H3 (RMK patch, `src/storage/mod.rs`, `src/keymap.rs`; `src/bin/rmk/store.rs`, `main.rs`):** an error reading the
  marker, or any later read error, erased the whole storage (and `new_from_storage` rebooted). Now `check_enable`
  tells "no valid marker" (set up again) from "cannot read" (`Err`); with a valid marker every item is read and
  decoded once (`read_all_items`) before any is applied; an unreadable storage is kept (`Storage::unreadable`), the
  defaults run and the storage task writes nothing but an explicit reset. `initialize_storage_with_config` writes the
  valid marker last. Emulator checks replace the migration check in `build-firmware.sh`: an item with an undecodable
  value (CRC fixed up) is kept byte for byte with `UNREADABLE` logged; a removed marker (CRC zeroed) is set up again.
  On the way: a partition holding the old `C87K` records reads as having no marker (sequential-storage skips what it
  cannot parse), so it is set up anew, as before. **The M4 0.2/0.3 migration is removed** (the user's choice: the
  keyboard migrated at 0.4, no other device has such a record).
- **M1 compaction (`store.rs`, RMK `src/storage/mod.rs`):** `Partition` yields after each erase and program and every
  64 reads, once the session runs (`startup_done`; during start-up nothing else runs and several hundred yields only
  cost time), and waits while the tilt motor runs. `keymap reset` locks the adapter before it erases (the storage
  task may be mid-operation). RMK's map now caches page states and page pointers (8 pages). **A key-pointer cache for
  every item (512 × 8 bytes) was tried and dropped:** the emulated stack headroom fell by 23.6 KB (31.8 KB with it at
  1 entry vs. 8.2 KB at 512), because the async start-up holds several copies of `Storage`.
- **M2 `kscan` (`kscan.rs`, `matrix.rs`):** row words that arrive in the same pass as event bytes are dropped (the
  request stays on); applied rows are stamped with the previous pass's time, so a release is only confirmed by rows
  raised after its deadline. Assumes the words are no older than their status bit ([hardware.md](hardware.md)).
- **M3 Vial remap (RMK `src/keymap.rs`):** an edit of a held key's binding pins the old action (up to 8) until the
  key's release, which then uses it; new unit test `release_uses_press_action_after_live_remap`.
- **M4 radio queue (`srf.rs`):** a full queue no longer evicts a keyboard or consumer state for other traffic: the
  newest of the same kind is replaced, a vendor reply is dropped, else the oldest vendor reply (or the entry behind
  the head) goes.
- **M5 macros (RMK `src/keyboard.rs`):** macros play as a state machine advanced by deadline in the keyboard loop,
  so key events are processed during a macro's delays. Event times are still taken at processing. Two scenario tests
  were written but are not kept: the published crate's `tests/integration` needs an unpublished `rmk_macro::run_tests`.
- **M6 idle sleep (`app/power.rs`):** `auto` sleeps whenever no USB host is active, whichever output is selected (the
  `USB is the key output` reason is gone). A plug-in is seen at the next pass (≤ `MAX_SLEEP_US`).
- **SRAM:** the 0.10 changes made the compiler inline RMK's task join into the session's poll, which matches the
  SRAM section patterns: `.text` grew from 38,592 to 58,630 B and the emulated stack headroom fell from 52,212 to
  31,828 B. `main.rs` now wraps `run_all!` in `xip::cold`, as the 0.9 build had it by the compiler's choice: `.text`
  47,368 B, headroom 42,788 B. The USB transport's join stays out of line in SRAM (`*3rmk3usb*`, +8.4 KB; hot path).
- **Checks:** RMK's 233 lib unit tests pass (`cargo test --lib` in the build container, one test per process with
  `NEXTEST=1`, features `std,vial,storage,host_lock`). The RMK `kscan` emulator check first failed on timing only:
  the block's first enable moved from before 13 M to 14.3 M instructions (inference: the extra read of every item at
  start-up), so the scripted key 0x23 fell into the `scan gpio` window; the pokes were moved (`kscan_p1/p3/p5`).
- **Builds (0 compiler warnings; not flashed):**
  - **M4 0.10 (RMK 0.9)** (`work/fwbuild/rmk-0.10/ctrl87-rmk-abin.bin`, `ed0856ef…29dc`, `0x50000` B): `.text 47368
    .rodata 176 .data 6720 .bss 25548 .xip 235968 .xip.rodata 34300`, copy `0xd440` B, `42,788 B` emulated stack
    headroom; `check-xip` passed; all RMK emulator checks passed.
  - **M3 0.55** (`work/fwbuild/m3-0.55/ctrl87-m3-abin.bin`, `91eeffe5…b36c`, `0x33000` B): `.text 47440 .rodata 176
    .data 7296 .bss 21312 .xip 124176 .xip.rodata 26672`, copy `0xd6c0` B, `65,024 B` headroom; all M3 emulator checks
    passed.

## 2026-11-27 22:47 – M4 0.10 flashed; the console's `flash` command faults on return into XIP

**Flashed 22:47 with approval, cable secured:** `c87-console.py loader`, `xloader.py write 0x2000
work/fwbuild/rmk-0.10/ctrl87-rmk-abin.bin --yes --reboot`: read-back verify OK (`ed0856ef…29dc`, CRC-32 `0xD4F7BAA8`,
`work/xloader/20261127-224737-write.txt`). Before it, M4 0.9 had run 7097 s: `keymap crc a48d9d1a`, 2700 passes/s.

- **Start-up (confirmed):** `M4 0.10 (RMK 0.9)`, 160 MHz, `storage: 0 sectors erased, 0 writes, 22495 reads, 0 errors
  in 152 ms; keymap crc a48d9d1a` (0.9: 21935 reads in 119 ms; the extra ~560 reads and ~33 ms are the new read of
  every item, inference), no `UNREADABLE`; backlight, display, tilt and stored cell read back; radio connected; USB
  high speed, `Configured`. After the restart below: 2840 passes/s, stack 43,824 of 75,508 B never used.
- **`flash` (console) crashed the keyboard (confirmed, 8.6 s after start):** trap `mcause 0x30000001` (instruction
  access fault), `mepc = mtval = 0x130163e0`, `ra 0x130163d8`, in `xip::Cold<M4::keyboard_command>::poll` (XIP), the
  instruction right after the return from `flash::command_read` (the status-register loop of `flash::report`). The
  crash record restarted the firmware (alert 1, red pixel); storage, keymap and settings were untouched (read-only
  command). `0x130163e0` starts a 32-byte line: the first XIP fetch after the controller left manual mode missed the
  cache and faulted. Not seen before because `flash` was last run on M3 0.43, and the code it returns into depends on
  the layout. **Hypotheses, not tested:** (a) the controller does not yet serve XIP fetches right after `SSIENR` is
  set again; (b) an instruction prefetch of that line was in flight when `with_controller` disabled the controller,
  and the failed fill is reported when the line is executed. Callers in XIP that return from `erase_sector`/`program`
  (RMK's storage, backlight, battery) have worked on silicon; there the SRAM read-back reads the XIP window before
  returning. The H1 change (bytes by value) is unrelated: `command_read` did not change.

## 2026-11-27 23:13 – M4 0.11 test build: `flash` with an XIP resync after every command (inconclusive)

**M4 0.11 / M3 0.56** (`work/fwbuild/rmk-0.11/`, `d23a2918…0a9b`; `work/fwbuild/m3-0.56/`, `9a6b9c91…757b`; all
emulator checks pass; `check-xip.py` now lets `command_read`/`command_write` read the window below `__xip_start`, and
`emu-firmware.py` turns `th.icache.iall` into a nop): every flash command ends with `flash::resync_xip`, selectable
with `flash resync N` (RAM only, default 3): bit 0 waits until the controller is idle and reads the window's first
word from SRAM (data cache invalidated first: a fresh XIP transfer at an address no code uses), bit 1 runs
`th.icache.iall`. `flash` now invalidates the I-cache before each of its commands, meant to force the return into
cold XIP lines. **Flashed 23:13 with approval** (verify OK, `work/xloader/` log); start-up as 0.10 (`keymap crc
a48d9d1a`, 139 ms; 3280 passes/s, 43,696 of 75,380 B stack never used).

- **Results (confirmed):** `flash` 5 times each with resync 3, 1, 2 and **0**: every run complete (JEDEC `85 60 14`,
  SR1/2/3 `00 02 00`, write-enable test ok), no restart (the crash record still shows only run 14's fault). Set back
  to 3 afterwards.
- **So the test does not discriminate:** with resync 0 the fault did not come back either, so a return into a cold
  line right after a command is not enough to cause it (hypothesis (a) of 22:47, in the simple form, is refuted for
  this layout). Still open: a timing-dependent cause, e.g. an XIP line fill (the CPU's next-line prefetch or the
  controller's) in flight when `with_controller` clears `SSIENR`, if `SR.BUSY` does not cover XIP transfers
  (inference). Resync 3 stays the default as a mitigation, unproven. The bootloader's `XIP_CTRL` `0x28C09466`,
  decoded with the DWC_ssi field layout (not confirmed for this part): quad, 24-bit address, 8-bit instruction, mode
  bits, 4 wait cycles, `INST_EN`, `CONT_XFER_EN` (bit 23) and bit 29 (prefetch enable in newer DWC_ssi versions).

## 2026-11-27 23:18–23:27 – M4 0.11 on silicon: remote wake-up keeps the wake key (H2), except across a host reset

Output USB (Fn+5), root hub wake-up enabled by the user (`usb3/power/wakeup`, was `disabled`; the keyboard's own was
`enabled`). Host key events captured from `event30` with wall-clock times (throwaway reader in `/tmp`), next to the
keyboard's USB log and the kernel log.

- **System suspend (S3 `deep`), confirmed:** `PM: suspend entry` 23:19:33, keyboard `usb: suspend`; W tapped about
  17 s later: `usb: remote wake-up`, the PC woke. 2.6 s later the keyboard saw a suspend and a bus reset (`usb: reset:
  stopped the transfer queued on IN 1`), the kernel logged `usb 3-3: reset high-speed USB device` (every device on
  the controller was reset) and `PM: suspend exit` 23:19:53. **No W reached the host**: the kept report was written
  at the first resume, before the host polled the endpoint, and the reset dropped it (inference from the log order).
  No key stuck afterwards. This
  host resets USB devices when it leaves S3, so a wake key cannot arrive there; the firmware keeps it as designed
  (dropped on a reset: the host starts from all keys up). The user saw the W only on the keyboard's display (labels).
- **USB autosuspend (no reset), confirmed:** with `3-3/power/control` = `auto` the keyboard stayed `active`
  (runtime suspended time 0): usbhid does not autosuspend a keyboard with an LED lit, and GNOME had NumLock on. With
  the NumLock LED turned off through `event30` (an `EV_LED` write: an ordinary LED output report) it was suspended
  2 s later (`usb: suspend` at 762 s). W tapped at 23:26:54: `usb: remote wake-up` (805 s), and the host got **W
  down at 23:26:54.981 and W up 0.7 ms later**, no reset in the kernel log, and a `w` in the focused terminal. So
  `send_after_resume` delivers the wake key and then the current state (all up). NumLock LED restored afterwards.

## 2026-11-27 23:31–23:38 – M4 0.11 on silicon: a Vial macro no longer holds up typing (M5)

The user set Vial macro M0 = text `abc`, delay 2000 ms, text `def`, on Fn+1 (layer 1), output USB, and typed `xyz`
during the pause. Host key events were captured only for a–f, x, y, z, in a time-limited window, with the kernel's
event times (an earlier capture printed the read time and showed releases late by up to 5 s, with no repeats on the
host: Python buffered the reads behind `select`, inference; not the keyboard). USB autosuspend was off.

- **Confirmed, 3 runs:** `a b c` (each about 20 ms down, 20 ms apart), then the user's `x y z` (or `z y x`) with
  normal press lengths (85–115 ms) during the pause, then `d e f` 2.02–2.05 s after `c`'s release. No repeats on
  the host (the user). RMK 0.9 would have reported the physical keys only after `def`.
- **Storage:** the Vial edits wrote 6 items (`keymap`: 0 erases, 6 writes, no flash error).
- **The first full key capture also recorded unrelated typing** (the lock-screen password at 23:19:56–23:20:03 and
  chat messages); it is not kept in the repo, and later captures were limited to the test's keys and time window.

## 2026-11-27 23:44 – M4 0.11: a Vial edit of a held key (M3); the USB suspend flag stays set after a remote wake-up

- **Held-key edit, confirmed:** the user held Left Shift (host: down 23:44:02.028), set that key to `KC_NO` in Vial,
  released it (host: up 23:44:12.275), typed `a` (lowercase on the host), and set the key back. A second hold and
  release followed (23:44:34–38) with a lowercase `a` after it. Capture limited to Left Shift and `a`. RMK 0.9 would
  have looked up `KC_NO` at the release and left Shift down on the host. Storage: 18 writes since start-up, no error.
- **Found on the way (`power`, 23:45):** `usb: configured, suspended` and `the last pass slept`, while RMK reported
  `usb state: Configured` and keys reached the host: the idle sleep ran under the active high-speed link (since
  start-up 49,448 slow sleeps, 16,663 with the voltage lowered; how many of them with the host active is not known).
  `ctrl87_fw::usb::SUSPENDED` is only cleared by a `Resume` or reset event, and
  the core raises none for its own resume signalling: after `usb: remote wake-up` (805 s) no `usb: resume` was logged
  (confirmed in the 23:26 log). M4 0.10's M6 change (sleep whenever no USB host is active, whichever the output)
  exposed it: before, USB as the key output kept the loop awake anyway. Keys still worked; the risk is the
  high-speed link under a 24 MHz AHB (inference; not seen to fail). **Fix in M4 0.12 / M3 0.57:** `Bus::remote_wakeup`
  clears `SUSPENDED` once the resume signalling succeeded. Built (0 warnings, all emulator checks pass, not flashed
  yet): **M4 0.12** `work/fwbuild/rmk-0.12/ctrl87-rmk-abin.bin` (`b323fc46…eecf`), **M3 0.57**
  `work/fwbuild/m3-0.57/ctrl87-m3-abin.bin` (`1e412790…a8f0`).

## 2026-11-28 00:06 – M4 0.12 flashed

**Flashed with approval, cable secured:** `c87-console.py loader`, `xloader.py write 0x2000
work/fwbuild/rmk-0.12/ctrl87-rmk-abin.bin --yes --reboot`: verify OK (`b323fc46…eecf`, CRC-32 `0x9F5467AF`,
`work/xloader/20261128-000608-write.txt`); M4 0.11 had run 3157 s without a restart. Start-up: `storage: 0 sectors
erased, 0 writes, 22577 reads, 0 errors in 151 ms; keymap crc a48d9d1a`; radio connected; USB high speed
`Configured`; `power`: `usb: configured, not suspended`, no sleep with the host active; `flash` write-enable test
ok; 2720 passes/s, 43,944 of 75,380 B stack never used.

## 2026-11-28 00:07–00:12 – M4 0.12 on silicon: the suspend flag after a remote wake-up, idle sleep with USB output (M6)

- **Suspend flag (0.12 fix), confirmed:** output USB (Fn+5), USB autosuspend on, NumLock LED off: keyboard
  `suspended` at 00:07:49 (`usb: suspend` 98.5 s). W tapped: `usb: remote wake-up` (106.6 s), the host got the W; a
  second autosuspend and remote wake-up followed (109.2 s, 116.8 s). With autosuspend off again: `power` shows `usb:
  configured, not suspended` and `the last pass did not sleep: USB host active` (0.11: `suspended`, sleeping). No
  reset of 3-3 in the kernel log. NumLock LED restored.
- **Idle sleep with USB as the output and the cable out (M6), confirmed:** the user pulled the cable for about a
  minute (power switch on, no keys). `battery history` entry 4 (180–240 s): `wfi 93.1 %`, entry 3 (cable pulled near
  its end): `usb suspended  out usb`; sleeps 1,464 → 6,962, slow sleeps 3,502 (2,765 with the voltage lowered). After
  the replug: `usb state: Configured`, `usb: configured, not suspended`, no sleep with the host active, no new
  restart (crash record still shows only run 14's fault). Before 0.10 the loop stayed awake (`USB is the key output`).

## 2026-11-28 12:55 – Static check of fw 1.13's `gx_nor` SSI disable/enable around the M4 0.10 `flash` fault

Checked M4 0.10's disassembly (`work/fwbuild/rmk-0.10/ctrl87-rmk.asm`) and fw 1.13's `gx_nor` driver (`work/ghidra`,
`work/out/spi-ssienr-dec.txt`, `spi-ssienr-asm.txt`, `spi-28f8-dec.txt`, `spi-28f8-asm.txt`):

- **M4 0.10's fault site (confirmed):** `0x130163d4: jalr <flash::command_read>` returned to `0x130163d8` (`lbu`) and
  `0x130163dc` (`zext.b`), both in the same hot 32-byte line, then crossed into the cold line at `0x130163e0`
  (`mcause = 0x30000001`, instruction access fault = AHB bus error). In M4 0.10, `command_read` ended with
  `sw a6, 0x8(t1)` (`SSIENR = 1`), `csrsi mstatus, 8`, `addi sp`, `ret` — no `fence` and no register read-back.
- **fw 1.13's `ssi_disable` (`0x3000291C` → `0x300028F8`, confirmed):** spins on `SR.BUSY == 0`, writes `SSIENR = 0`,
  then checks `*(0xA1001000) > 0x30000`; if true, **spins until `(*(0xA1001084) & 8) != 0`** (otherwise runs a
  10-iteration delay loop). Its `ssi_enable` (`0x3000292E`) writes `SSIENR = 1` and returns with no fence, dummy XIP
  read, or `th.icache.iall`, though all of its callers execute more SRAM code before returning to XIP.
- **Our `flash::with_controller` omits the `0xA1001084 & 8` wait** after both `write(SSIENR, 0)` calls.
- **Hypotheses for the M4 0.10 fault:** (1) posted-write/sync race on `SSIENR = 1` reaching DWC_ssi before the cold
  XIP fetch at `0x130163e0` (~6–8 cycles at 160 MHz); (2) missing `0xA1001084 & 8` disable-complete handshake after
  `SSIENR = 0` causing register restores to race with the disable FSM; (3) in-flight next-line prefetch of `0x130163e0`
  racing with `SSIENR = 0`. Next: read `0xA1001000` and `0xA1001084` on silicon (`peek`), then decide whether to test
  reproduction or replace `resync_xip` with the `0xA1001084 & 8` wait + `SSIENR` read-back/`fence`.

## 2026-11-28 13:30–14:15 – M4 0.13 on silicon: `0xA1001000`/`0xA1001084` confirmed, 900 cold-XIP runs pass, `resync_xip` replaced by vendor disable handshake

- **Diagnostic build 1 (`544e2070…7039`, flashed 13:30 with approval, verify OK, `work/xloader/20261128-133003-write.txt`):**
  - `flash` confirmed **`ver 0x30300`** (`0xA1001000 > 0x30000`) and **`wrap 0x0`** (`0xA1001084`) while enabled;
    `disable_ssi()` waited on `0xA1001084 & 8` after `SSIENR = 0` with zero timeouts (confirming bit 3 sets on
    disable on Sagitta).
  - `flash test 3`, `2`, `1`, `0` (100 runs each of `OP_READ_STATUS_1` returning from SRAM straight into a cold XIP
    line): **400/400 passed** (`sum 0x19c8`), ruling out a bare cold-XIP return race after `SSIENR = 1`.
- **Diagnostic build 2 (`work/fwbuild/rmk-0.13-test/`, `fd292317…ff6e`, flashed 13:51 with approval, verify OK,
  `work/xloader/20261128-135122-write.txt`):**
  - Exact 32-byte-aligned XIP caller (`xip_entry_caller` at `0x1300f8a0`, `jalr` to SRAM `sram_test_entry` at `+20`,
    2 nops at `+24`/`+28`, cold line at `+32`, matching M4 0.10's `0x130163d4` → `0x130163e0`) with `icache_invalidate`
    before calling XIP (no fence on SRAM entry).
  - `flash test 7`, `3`, `1`, `2`, `0` (100 runs each across disable-wait, enable-fence, and entry-fence combinations):
    **500/500 passed** (`sum 0x19c8`), ruling out a simple next-line prefetch race as well.
- **Final clean M4 0.13 (`work/fwbuild/rmk-0.13/ctrl87-rmk-abin.bin`, `93f49689…676e`, `0x50000` B, `.text 47856`,
  `42,308 B` emulated stack headroom, `check-xip` tightened back to remove `command_read`/`command_write` from
  `XIP_WINDOW_READERS`, all emulator checks pass):**
  - Keeps `disable_ssi()` (`SR.BUSY == 0`, `SSIENR = 0`, wait `0xA1001084 & 8` when `0xA1001000 > 0x30000`) in
    `with_controller` and `set_input_clock`, `enable_ssi()` (`read(SSIENR)` + `fence`), and `ver`/`wrap` in `flash`.
  - Drops `resync_xip` (the heavy full I-cache flush after every flash command) and the temporary `flash test`.
  - **Flashed 14:13 with approval, cable secured:** verify OK (`93f49689…676e`, CRC-32 `0x6AFE5521`,
    `work/xloader/20261128-141342-write.txt`). Start-up clean (`keymap crc a48d9d1a`, 155 ms, radio connected, USB
    high speed); `flash` reports JEDEC `85 60 14`, SR1/2/3 `00 02 00`, `ver 0x30300`, `wrap 0x0`, write-enable test ok.

## 2026-11-29 14:20–14:26 – M4 0.14 flashed & verified: Caps-Lock-only keyboard HID report descriptor (no Num Lock)

- **Why:** Linux's `usbhid` driver (`drivers/hid/usbhid/hid-core.c:hid_suspend`) refuses USB runtime autosuspend
  whenever `hidinput_count_leds()` is non-zero (unless `usbhid.ignoreled=1`). Both M4 (`rmk::hid::KeyboardReport`)
  and M3 (`usbd_hid::descriptor::KeyboardReport`) previously advertised the 5-LED output block (`Usage Min 0x01` Num
  Lock through `Usage Max 0x05` Kana). Because the CTRL87 is an 87-key TKL with no Num Lock key and only a Caps Lock
  indicator (`host_leds() & 2` in `firmware/src/app/backlight.rs`), GNOME's `numlock-state = true` turned on
  `LED_NUML` and kept the keyboard from autosuspending over USB.
- **Changes:**
  - Replaced the keyboard USB HID report descriptor's 5-LED output block with: bit 0 = 1-bit `Output (Const, Var,
    Abs)` padding (no Num Lock), bit 1 = `Usage Page (LEDs), Usage (0x02 Caps Lock)` `Output (Data, Var, Abs)`, bits
    2–7 = 6-bit `Output (Const, Var, Abs)` padding. The output report remains 1 byte with Caps Lock at bit 1 (matching
    Boot Protocol, RMK's `LedIndicator`, and `backlight.rs`).
  - Applied to M4 0.14 (`firmware/patches/rmk-0.9.0.patch`: `KEYBOARD_REPORT_DESCRIPTOR` in `src/hid.rs`, selected by
    `usb_hid_state_and_config!` in `src/usb/mod.rs` for `HidBootProtocol::Keyboard`) and M3 0.58
    (`firmware/src/bin/m3/keyboard.rs`, `main.rs`).
  - Updated `AGENTS.md` and `tools/build-firmware.sh` (default target `rmk`) so future builds target M4 (RMK) only
    unless M3 is explicitly requested.
- **Verification:**
  - Offline (`tools/build-firmware.sh rmk`): `work/fwbuild/rmk-0.14/ctrl87-rmk-abin.bin`, SHA-256 `7b88df05…08e6`,
    `0x50000` B, `.text 47856`, `check-xip` 49 functions / 13 roots all in SRAM, `42,308 B` emulated stack headroom,
    all emulator checks passed (USB polling, storage, SAR ADC, crash, low battery, stored cell, backlight, tilt, radio
    link + comparison, kscan + comparison, flash clock, full speed, LED, all 5 display modes).
  - `cargo check --release --bin ctrl87-m3`: clean.
  - **Flashed 14:25 with approval:** `verify OK` (`7b88df05…08e6`, CRC-32 `0x972A402E`,
    `work/xloader/20261129-142524-write.txt`). Start-up clean (`M4 0.14 (RMK 0.9)`, `keymap crc a48d9d1a`, 155 ms,
    USB high speed, radio connected).
  - **Linux sysfs & silicon check (`3-3`, `1209:0001`):** `/sys/class/leds/` exposes **only `input36::capslock`**
    (brightness 0); no `numlock`, `scrolllock`, `compose`, or `kana` LED. User confirmed Caps Lock LED works in both
    2.4 GHz and USB modes. (Note: the 2.4 GHz dongle runs vendor fw 1.05 and still advertises Num Lock on its own USB
    interface.)

## 2026-12-01 16:36–16:43 – BLE Phase 1: RivieraWaves bring-up decoded (static + emulated) & RMK `_ble` size probe

Goal: clean-room open-source Rust BLE peripheral link layer (`bt-hci` / `ExternalController`) for the SoC's CEVA
RivieraWaves BLE 5.x core (`0xB4000000`) feeding RMK 0.9 / `trouble-host`. Completely offline; no device writes.

- **Ghidra (`work/ghidra`, `C87PeriphRefs` on `0xB4000000`–`0xB4070000`) + full emulated BLE boot** (`tools/emu-vendor.py`
  on `work/emu-vendor/kbd-113-bankA.bin`, `0x2000E52C` poked to `2` at 231 120 insns):
  - **Clock & EM base (`0x13044598`):** poll `0xB0600008 & 4`, `0xB0600104 = 1`, `0xB06000C0 = 0xF96000A1` (SmartRF uses
    `0xFB6000A3`), `0xB4030008 |= 1`, `0xB4030010 = 0`, and **`0xB40002B4 = 0x30000000`** (`em_base` in SRAM!).
  - **Major correction:** `0xB4020000` is modem/PHY registers (shared with SmartRF), **not** exchange memory. Exchange
    memory is in SRAM, pointed to by `0xB40002B4`.
  - **IRQ:** CLIC interrupt **53** (`0x35`), handler `0x130451FA` → `0x130444A8` (`INTSTAT1` `0xB400001C`, `ACTFIFOSTAT`
    `0xB4000024`, AES bit 2) + `0x13032B7C` (`INTSTAT0` `0xB4000810`).
  - **RF init (`0x13044F86`):** writes 40-byte frequency table `[2, 4, ..., 80]` to `EM + 0x100`, BLE modem constants to
    `0xB4020xxx`, RivieraWaves timing registers to `0xB4000870`–`0xB400089C`, then calls the same `0x30004AA4`
    synthesizer + I/Q calibration already ported to `firmware/src/radio.rs`.
  - **Exchange Memory map** (`0x1303AD60`, `0x1303BEC6`, `0x1303E536`, `0x13044402`): ET at `0x000`, FT at `0x100`,
    AES-128 in/out at `0x138`/`0x148`, CS (`0x74` B each) at `0x158`, WL at `0x240`, RAL at `0x270`, 6 RX descs at
    `0x350`, TX descs at `0x410`, buffers at `0x500+`. Recorded in [hardware.md](hardware.md#rivierawaves-ble-bring-up-irq-and-exchange-memory-fw-113-static--emulated-2026-12-01).
- **RMK `_ble` size probe (standalone scratch build on `riscv32imafc-unknown-none-elf`, `opt-level = "s"`, LTO):**
  - `rmk` 0.9.0 (`_ble` + `trouble-host 0.8` + `p256 0.13` + `bt-hci 0.10` `ExternalController`) compiles cleanly for
    our RISC-V target.
  - Standalone probe: `.text 130,178 B`, `.rodata 4,023 B`, `.data 8,320 B` (`DEFAULT_POOL` = `0x1F84` for 32×251 B),
    `.bss 2,952 B`.
  - Current M4 0.14 has **114.3 KiB** flash XIP headroom before `0x6E000` (`325,344 / 442,368 B`) and ~45 KiB stack
    headroom. Dropping BLE Vial host service (~15–20 KiB, USB-only per design) and shrinking `trouble-host`'s packet
    pool from 32 to 8 (−6 KiB `.data`), plus overlap with already-linked RMK/embassy code, leaves ~20–30 KiB XIP and
    ~40 KiB stack headroom for our RivieraWaves `ble_ll` driver.

## 2026-12-01 17:17–17:21 – BLE Phase 2 on silicon (M4 0.15 & M4 0.16): `ble probe` & first on-air `ADV_IND` + `SCAN_REQ`!

Approved by the user, cable secured. M4 0.15 (`80799499…d4afc`) and M4 0.16 (`31dbf3b5…37ab`) flashed to bank A; RMK
storage untouched (`0 sectors erased, 0 writes, keymap crc a48d9d1a`).

- **`ble probe` on silicon (M4 0.15, read-only RF):**
  - `IP_VERSION = 0x0a000700`, `BLE_VERSION = 0x0a000900` (CEVA RivieraWaves BLE 5.0 v10.0, build 9.0; no longer
    `0x3130382A` once `0xB06000C0 = 0xF96000A1` and `0xB0600104 = 1`).
  - `EM_BASE` (`0xB40002B4`) accepts any aligned SRAM address (`0x30011300` / `0x30011400` in `.bss`, read back equal).
  - **`SLOTCLK` ticks in 312.5 µs half-slots (confirmed on silicon):** `271+408` → `279+416` over `2500 µs` = 8
    half-slots (`8 × 312.5 µs = 2500 µs`, fine `0..0x270` = 625 half-µs per half-slot).
- **`ble adv` on silicon (M4 0.15 → M4 0.16):**
  - Both RF calibrations passed (`synth_to 0`, `iq_to 0`).
  - M4 0.15 completed its first event with `ACTFIFOSTAT = 0x8002`: cross-check with `0x13040838` / `0x13040754` confirmed
    `ACTFIFOSTAT` bit 1 (`0x02`) = `ENDACTINT`, bit 2 (`0x04`) = `SKIPACTINT`, bit 3 (`0x08`) = `TXINT`, bit 4
    (`0x10`) = `RXINT`.
  - M4 0.16 fixed the `ENDACTINT` mask (`0x02 | 0x04`) and 100 ms interval (`320` half-slots): ran 15 consecutive
    `ADV_IND` events on air and **received a real `SCAN_REQ` from the Linux PC** (`rx 1`, `last_rx = 0x0CC3`: PDU type
    `3` = `SCAN_REQ`, `TxAdd=1`, `RxAdd=1`, length `12` bytes matching `ScanA + AdvA`).
  - `int0 = 0x10000` (`ERRORINT`) fired on the `SCAN_REQ` because no `SCAN_RSP` TX descriptor was chained (`NEXTPTR = 0`
    on `EM + 0x410`). Chaining a `SCAN_RSP` descriptor at `EM + 0x420` (as `0x1303BEC6` does) will let the hardware
    reply automatically at T_IFS = 150 µs.
  - `ble off` → `radio on` switched cleanly back to 2.4 GHz SmartRF (`connects 1, requests 4`) without a reboot.

## 2026-12-01 17:33–17:35 – BLE Phase 3 on silicon (M4 0.17): `CTRL87-BLE` discovered, 43 `SCAN_REQ`/`SCAN_RSP`, `CONNECT_IND` received

Approved by the user, cable secured. M4 0.17 (`111d56bc…1d2a`, `0x54000` bytes) flashed to bank A; RMK storage
untouched (`keymap crc a48d9d1a`).

- **`ble adv` + `bluetoothctl scan on`:** `[NEW] Device CF:57:CB:51:04:DA CTRL87-BLE` discovered immediately!
  `216` consecutive advertising events, `43` `SCAN_REQ` packets answered by hardware `SCAN_RSP` at T_IFS = 150 µs,
  **zero errors** (`int0 = 0x0`, `err = 0x0`).
- **`bluetoothctl connect CF:57:CB:51:04:DA`:** keyboard received `CONNECT_IND` and entered `Connected` state (`conn_ev 5`,
  `rx 50`), then timed out after 6 events (`0x3E`) because `RXWINSZDEF` was written to `CS1 + 0x1C` instead of `+0x1E`
  (leaving RX window at 14 µs), `EVT_CNT` was at `+0x64` instead of `+0x5C`, CSA #1 unmapped channel was not updated in
  `HOPCNTL`, and the initial anchor was at window start rather than window center (confirmed against `0x1303D504`). All
  four fixed in `firmware/src/ble_ll/ll.rs`.
- `ble off` → `radio on` restored 2.4 GHz SmartRF cleanly.

## 2026-12-01 18:49–19:38 – BLE Phase 4 & 5 on silicon (M4 0.18–0.20): full RMK 0.9 BLE HOGP pairing, bonding & AES-CCM encryption!

Full end-to-end BLE 5.0 peripheral integration: RMK 0.9 `_ble` (`trouble-host 0.8`) running over
`ExternalController<RivieraTransport, 4>` and our clean-room Rust RivieraWaves link layer (`firmware/src/ble_ll/`).

- **Flash & RAM fit (`673dc1d`, M4 0.18):**
  - Stripped BLE `HostGattHandler` + `VialGattService` on `riscv32` (Vial stays USB-only), trimmed bring-up console
    commands from `ctrl87-rmk`, shrunk `battery::ENTRIES` from 1024 to 16 on RMK (~12 KiB `.bss` freed), enabled
    `opt-level = "z"`, placed `OUTLINED_FUNCTION_*` and `__ashldi3`/`__lshrdi3` in SRAM (`sram-common.x`), moved
    `ble_transport.run()` out of `Join5` (freeing ~20 KiB of SRAM `.text` and ~10 KiB of stack frame), and started
    `ble_transport` lazily on first BLE activation so non-BLE boots avoid synchronous P-256 keygen.
  - Result: `0x6b000`–`0x6c000` bytes (8–12 KiB under bank A's `0x6e000` limit), `check-xip` passed (97 SRAM
    functions), 22.6 KiB free stack before BLE / 10.6 KiB free stack after full SMP P-256 bonding + GATT discovery.
- **Silicon bring-up & link-layer fixes (approved by user, cable secured):**
  - **M4 0.18 (`e5746a11…7972`, 18:49):** booted cleanly (`storage: 0 erases, 0 writes, keymap crc a48d9d1a`), USB
    auto-switch worked (`output: USB` on `Configured`), `ble pair 1` advertised `CTRL87` (`CF:57:CB:51:04:DA`,
    Appearance `0x03c1`, HID + Battery Service) via `trouble-host`. Pairing timed out because `CONNECT_IND` arrived on
    the same poll as the advertising event's `ENDACTINT`, causing `act_ended` to immediately double-schedule `CS1` and
    advance `event_cnt` from 0 to 1 before event 0 ran.
  - **M4 0.19 (`7d877b9`, `eaccd07b…2a79`, 19:30):** gated `act_ended` on `mode == mode_before` and dropped unused
    `CS1 +0x2A/+0x2C` writes. Note: a first hand-wrapped build accidentally used `_start` (`0x10002052`) instead of
    `_entry` (`0x10002040`), requiring a `JP1` (`BOOT`+`RST` to `GND`) ROM-loader recovery; re-wrapped with `_entry`
    `0x10002040` and verified in `emu-firmware.py` before flashing. On silicon: connected immediately and exchanged
    220 data-channel RX + 6 TX packets (`err=0x0`), reaching `LL_ENC_REQ`.
  - **M4 0.20 (`6d88a3c`, `2d8cffbd…f604`, 19:34):** moved `TXCRYPT_EN` (`CS1 +0x02` bit 2, confirmed in fw 1.13
    `0x1303f030`/`0x1303f09c`) from `LL_START_ENC_REQ` enqueue to `LL_START_ENC_RSP` RX so `LL_START_ENC_REQ` is sent
    unencrypted per BLE 5.0 Vol 6 Part B §5.1.3.1.
- **Verified on silicon (19:37):**
  - Interactive `bluetoothctl` (`agent NoInputNoOutput`, `pair CF:57:CB:51:04:DA`, `trust`):
    **`Pairing successful`**, `Paired: yes`, `Bonded: yes`, `Connected: yes`, `Modalias: usb:v1209p0001d0001`,
    services `0x1800` GAP, `0x1801` GATT, `0x180a` Device Info, `0x180f` Battery, `0x1812` HID.
  - Linux kernel created `uhid` BLE HID input devices (`Bus=0005 Vendor=1209 Product=0001`, `CTRL87 Keyboard` +
    `CTRL87 Mouse`, `Uniq=cf:57:cb:51:04:da`).
  - Sustained encrypted link: `ble: conn cf:57:cb:51:04:da adv=776 conn=3576 crx=3605 rx=3817 tx=65 err=0x0`.
  - Bond persisted in RMK's `sequential-storage` partition (`0x70000..0x78000`: `0 sectors erased, 14 writes, 0 errors`,
    `keymap crc a48d9d1a` untouched); `stack 10652/65788 free`.

## 2026-12-01 20:05–20:20 – display dark after reassembly; M4 0.14 flashed back: hardware, not the BLE build

- **Symptom:** after the keyboard was reassembled the 16 × 12 display stays dark on M4 0.20; the key lights work.
  The screen button, Fn+screen button (labels), Fn+PgDn, Fn+Ins and Fn+B (gauge, independent of the display mode)
  showed nothing.
- **Static check:** `origin/main..M4-bluetooth` leaves `led.rs`, `display.rs`, `app/dotmatrix.rs` and
  `app/backlight.rs` unchanged. `app/screen.rs` only gains the `BT1`–`BT3`/`PAIR` text, and the key routing to
  `dotmatrix` is the same.
- **M4 0.20 start-up log (console, approved):** `display: on, mode 4 level 1 speed 3 colour 0, labels on; custom
  picture at 0xfc000`, backlight record 4 of 8 at `0x6f000`; the firmware was drawing.
- **M4 0.14 flashed with approval** (`xloader.py write 0x2000 …rmk-0.14…`, verify OK `7b88df05…08e6`, 20:14): same
  display settings loaded and the display still dark, key lights on. RMK storage `UNREADABLE, kept` under 0.14 (the BLE
  build's records): 0.14 runs the default keymap and saves nothing; the partition is untouched.
- **Conclusion (inference):** the key LEDs (chain 0–88) get the data, the display (chain 89–280, the tail of the same
  chain) does not. Most likely the display's connection (data/power between the last key LED and the display module)
  after the reassembly, or the display's first pixel. A firmware cause is unlikely: two builds behave the same, and
  0.14 was verified with a working display on 2026-11-29. A definite check: boot vendor 1.13 (`write 0x2000 ff-4k.bin`).
- **Photos after reseating (20:34, still dark):** the module (`C87-LED-V02`) sits on a pogo board (`C87-LEDPOGO-V02`)
  through a 2 × 5 pogo connector with magnets (hardware.md "Display module"). No visible damage, and all 10 pogo pins are
  present. Next: check whether the module's buttons and the power switch still work (same connector), the pogo pins'
  spring travel and cleanliness, then the LED supply/data pins with a multimeter.
- **Module buttons and switch (user, ~20:40):** the tilt buttons and the power switch `S1` on the module work; the pogo
  pins look and feel fine. So the connector carries signals, and only the display's LEDs are out.
- **Vendor 1.13 booted with approval (20:47):** `c87-console.py loader`, then `xloader.py write 0x2000
  work/xloader/ff-4k.bin --yes --reboot` (verify OK), `36b0:2009 Ctrl 87` enumerated. **The display is still dark under
  stock firmware; key lights on.** Firmware is ruled out (confirmed): a hardware fault on the display's LED supply or
  data path, or its first LED. Candidates on the module: `DA5` (SOD-123, by its shape a diode, maybe in the LED
  supply, hypothesis) and `DA2` (SOT-23, marking partly read as `KA3…`). Next: a multimeter on the matrix LEDs' supply
  pads and across `DA5`.

## 2026-12-01 21:30–22:05 – BLE re-pairing on `1d27220` fails: CONNECT_IND mostly missed, one SMP failure

- **Context:** the user removed the PC's bond. Around 21:30 the keyboard had been connected (`crx=3824`) and bluetoothd
  logged HOGP `Request attribute has encountered an unlikely error` (stale keys, inference).
- **`ble pair 1` (approved), then `bluetoothctl` with `agent NoInputNoOutput`:** 6+ attempts. Discovery is slow and
  intermittent: plain `scan le` for 20–60 s often did not see `CTRL87`, while `menu scan` → `transport le` +
  `duplicate-data on` found it within seconds. Pair attempts end in `AuthenticationTimeout` with the keyboard still
  advertising, `conn=0 crx=0`. So the PC's CONNECT_IND was never accepted: either not received, or rejected in
  `drain_rx` (`rxstat & 0x3D`, header type/length) or `enter_connection` (inference). After one attempt the keyboard
  was `idle` (advertising ended). Same after `ble off`/`ble pair 1` and after a full `reboot`.
- **Last attempt (~22:03):** connected (`conn=85 crx=94 tx=5`) but `AuthenticationFailed`, so SMP failed this time
  (cause unknown). The script then removed the device on the PC.
- **Next:** add LL diagnostics in advertising (per-RX `rxstat`/`rxhdr`/channel ring, CONNECT_IND seen/rejected
  counters with reason, `enter_connection` reject reason, adv end reason) and an SMP/HCI event log. Then reproduce with
  `transport le` + `duplicate-data on` scans. The milestone at 19:37 paired at once, so compare its conditions:
  M4 0.20 `2d8cffbd`, keyboard open on the desk.

## 2026-12-02 – Post-`JP1` display & bottom-row LED failure diagnosis (hardware break at Spacebar `LED82`)

After reassembling the keyboard following the 2026-12-01 `JP1` recovery (needed for the mis-wrapped M4 0.19 image), the
16 × 12 dot-matrix display stayed dark even after flashing back to vendor fw 1.13.

- **Ruled out firmware / wrong-flash damage (confirmed):**
  - The mis-wrapped M4 0.19 image jumped to `_start` (`0x10002052`) instead of `_entry` (`0x10002040`), trapping within
    the first ~15 instructions of `firmware/src/rt.rs` before `main`, GPIO, pinmux or IODMA ran.
  - The 16 × 12 display is LEDs 89–280 at the end of the single-wire WS2812-style chain (`firmware/src/led.rs`,
    [hardware.md](hardware.md#led-chain-and-iodma-fw-113-static-2026-11-15)); it has no separate controller or firmware
    to brick, and it remained dark under vendor fw 1.13.
- **Fault localized on the daisy chain (confirmed by user):**
  - All keys type normally and the tilt motor buttons work.
  - Per-key backlights work up through **LAlt** (firmware index 80, silkscreen `LED81`), while **Spacebar** (firmware
    index 81, silkscreen `LED82`) and everything downstream — RAlt–Right Arrow (indices 82–88) and the entire 16 × 12
    display (indices 89–280) — are dark.
- **PCB inspection (2026-12-02, user photos, not committed):**
  - `JP1` sits directly beside the Spacebar hot-swap socket and `LED82`; during the 2026-12-01 recovery the pogo clip
    was clamped several times upside-down before removing the Spacebar switch.
  - `LED81` and `LED82` housings and solder joints look physically intact.
  - **Deep gouge into copper at `JP1` `3V3`/`GND` silkscreen**, directly beside `LED82`'s right-hand pads (with
    silkscreen upright below `LED82`, where `LED82` `DIN` appears to sit based on `LED70`→`LED71` traces).
  - **Scratch over `C11` silkscreen** sits in the solid ground pour outside the RF matching network
    (`C10`/`L2`/`C11`/`L3`/`C12`, all five components intact); faint scuffs on the solder mask over `RF1` do not cut the
    wide PCB trace antenna.
- **Hypotheses & planned repair (awaiting multimeter & soldering supplies):**
  1. **Severed trace or smeared copper burr inside the `3V3`/`GND` gouge** breaking `LED81 DOUT → LED82 DIN` (or
     `LED82`'s power/ground) — fixable by cleaning loose copper shavings (power off, `CON1` unplugged) and running one
     thin jumper wire between the open pads.
  2. **Electrically damaged `LED82` (or `LED81` `DOUT`)** from a brief live short to `3V3`/`GND` — fixable by replacing
     that single 4-pad reverse-mount RGB LED (do not permanently bridge `DIN`→`DOUT` across a missing LED, as skipping
     one LED shifts LEDs 82–280 including every pixel of the 16 × 12 display by 1 position).
- **Bluetooth reconnect issue after reassembly:** visual inspection shows the RF matching network and `RF1` antenna are
  intact (and 2.4 GHz SmartRF shares `RF1`, providing a direct hardware sanity check); BLE reconnect on M4 0.20 had not
  been tested prior to reassembly and should be debugged separately as a software issue once the LED chain is repaired.

## 2026-12-02 18:10–19:45 – BLE re-pairing, reconnect & long-idle slot-wrap fixed on silicon (M4 0.21–0.24)

- **M4 0.21 diagnostics (`work/fwbuild/rmk-0.21/ctrl87-rmk-abin.bin`, `b7ec5b17…825c5d`):** added compact `ble` /
  `ble rx` telemetry (`ci=seen/acc`, `rej`, `disc`, `ll`, `rx=stat:hdr`, `err=RWBLE_INTSTAT0`, `drop`, `smp` SMP
  `PairingFailed` reason, plus 8-entry RX ring), plus seven static fixes across `ble_ll` and `rmk`:
  1. **HCI `LE Read Local Supported Commands` (`0x1002`):** returned real 64-byte supported-commands mask (`0x1B`/`0x1C`
     LE Encrypt, LE Rand, LE Start Encryption, LE LTK Request Reply / Negative Reply) instead of 64 zero bytes so
     `trouble-host` enables LE Secure Connections (`SC=1`) and controller-assisted crypto.
  2. **Stale RX descriptor flush (`flush_rx_ring`):** drained leftover `RXDONE` entries in `enter_connection` and
     `set_adv_enable(true)` so stale PDUs never corrupt the next state.
  3. **Hardware `SCAN_RSP` populated (`rmk/src/ble/adv.rs`):** put `CompleteLocalName` (`CTRL87`) in `SCAN_RSP` too so
     active scanners get a non-empty `SCAN_RSP` at `T_IFS = 150 µs`.
  4. **`CONNECT_IND` clock capture (`ll.rs`):** masked 28-bit `rx_clk` (`SLOT_MASK`) and read `rx_fcnt` (`rxfcnt &
     0x3FF`) at descriptor `+0x0C` (`u16` index 6), matching `0x1303E536`.
  5. **`TX_QUEUE_CAP` / `EV_QUEUE_CAP` / `C2H_CAP` raised from `4` to `8`** (`drop` counter added; raised further to
     `16` / `8` / `12` with backpressure in M4 0.25) so SMP Public Key +
     GATT service discovery bursts never silently drop HCI/ACL packets; freed 5.5 KiB SRAM for the queues by moving
     `link.rs` (`ble_command`) and `ble_ll/hci.rs` out of `.sram.text` into XIP (`stack 18,268/61,692 free` idle,
     `3,740` min free after P-256 keygen + full BLE HOGP session).
  6. **Unencrypted `LL_ENC_REQ` missing-LTK path (`hci.rs`):** `LE LTK Request Negative Reply` (`0x201B`) now calls
     `ll.ltk_negative_reply()` (`LL_REJECT_IND 0x06`, `PIN or Key Missing`) instead of hanging encryption setup when
     only one side's bond was deleted.
  7. **BlueZ scan filter note:** default `bluetoothctl scan le` enables Controller duplicate filtering (`Filter_Duplicates
     = 1`), so if BlueZ saw one advertisement before `scan on`, subsequent advertisements are filtered unless
     `menu scan` → `transport le` + `duplicate-data on` is used.
- **Silicon catch on M4 0.21 (`19:00`):** immediately after flashing M4 0.21 and running `ble pair 1`, `ble` reported:
  `ble: adv cf:57:cb:51:04:da rmk=p0/Advertising adv=6 conn=0 crx=0 rx=1 tx=0` /
  `ble: ci=0/0 rej=0x0 disc=0x0/0x0 ll=0x0 rx=0x40:0x0c83 err=0x4 drop=0 smp=0x0`.
  After 6 advertising events, a nearby active scanner sent `SCAN_REQ` (`rx=0x40:0x0c83`), and RivieraWaves raised
  `RWBLE_INTSTAT0 = 0x4` (`ERRORINT`: `UNDERRUN`) and halted the advertising machine permanently (`adv` froze at 6 while
  `mode` stayed `Advertising`). Two causes, both confirmed against vendor 1.13 (`0x1303BEC6`):
  1. **Unchained `SCAN_RSP` on `ADV_IND`:** `ADV_IND` (`0x00`) is scannable (`CS0` format `0x12`), so RivieraWaves
     unconditionally transmits `SCAN_RSP` 150 µs after any `SCAN_REQ`. When `scan_rsp_len == 0` (e.g. RMK's internal
     initial setup before `set_scan_data`, or `Adv::Dangling`), our `program_adv_descriptors()` wrote `next_ptr = 0` on
     `EM_ADV_TXDESC_OFF`, causing `ERRORINT = 0x4` (`UNDERRUN`) on the first `SCAN_REQ` in range! Confirmed in fw 1.13
     `0x1303BEC6`: `EM_ADV_TXDESC_OFF` ALWAYS chains `(EM_SCANRSP_TXDESC_OFF >> 2)` even when `scan_rsp_len == 0`
     (empty 2-byte `SCAN_RSP` header `(6 << 8) | (1 << 6) | 0x04`).
  2. **Overwriting active `ET[self.et_idx]` while `Mode::Advertising`:** `trouble-host`'s `advertise()` calls
     `LE_Set_Advertising_Enable(true)` even if already advertising; `set_adv_enable(true)` re-ran `schedule_adv()` on
     the live Exchange Table slot (`ET[et_idx]`) mid-activity, corrupting the active event (`ERRORINT = 0x4`). Added an
     early return in `set_adv_enable(true)` when already `Mode::Advertising`, plus an advertising watchdog in `poll()`
     that acks `RWBLE_INTACK0` and reschedules `CS0` if `SLOTCLK` passes `next_slot + 320` (100 ms) without `ENDACTINT`/`SKIPACTINT`.
- **M4 0.22 (`7bd32c5b…47da`) & M4 0.23 (`772c374c…5fb6`) verified on silicon (`19:01–19:12`):**
  - M4 0.22 flashed at `19:00:33`: `err=0x0` across hundreds of active `SCAN_REQ`s; discovered in **3 s**, paired &
    bonded in **5 s** (`ci=1/1 rej=0x0 err=0x0 drop=0 smp=0x0`), Linux `uhid` BLE HID keyboard & mouse registered.
  - Two polish fixes added in **M4 0.23** (`work/fwbuild/rmk-0.23/ctrl87-rmk-abin.bin`, SHA-256 `772c374c…5fb6`,
    `0x6b000` B, `entry 0x10002040`):
    1. **BLE Battery Service percentage (`0x64 = 100%`):** RMK's `BleBatteryConfig::default()` sets `enabled: false`
       when `_nrf_ble` is off, so `BleBatteryServer` was never spawned (`Battery Percentage: 0x00 (0)`). Enabled
       `BleBatteryConfig { enabled: true, .. }` and added `rmk::input_device::battery::set_battery_status(...)` so
       `BATTERY_STATUS` and `BatteryStatusEvent` both carry our ADC percentage (`4064 mV, 100%`).
    2. **Clear `want_adv` in `enter_connection`:** matches BLE HCI spec (controller auto-disables advertising on
       peripheral connection establishment) so `want_adv` tracks host state cleanly across disconnect/reconnect.
  - Verified on M4 0.23 (`19:08–19:12`):
    - **Reboot bonded auto-reconnect:** after flashing M4 0.23 and switching output with `ble on`, BlueZ reconnected
      and encrypted automatically within **6 advertising events** (`adv=6 ci=1/1 err=0x0 drop=0 smp=0x0`) and reported
      `Battery Percentage: 0x64 (100)`.
    - **Clean bond delete + fresh re-pair:** `bluetoothctl remove CF:57:CB:51:04:DA` + `ble pair 1` → discovered in
      **2 s**, `Bonded: yes` + `Paired: yes` + `Pairing successful` in **3 s**, `Trusted: yes`, `Connected: yes`,
      `Battery Percentage: 0x64 (100)`, `err=0x0 drop=0 smp=0x0`, `keymap crc 6aee5372` untouched (`0` flash errors).
- **M4 0.24 long-idle `schedule_conn_event()` slot-wrap fix (`19:40–19:45`, `work/fwbuild/rmk-0.24/ctrl87-rmk-abin.bin`,
  SHA-256 `7881c05b…b881`, `0x6b000` B, `entry 0x10002040`):**
  - After ~17 min sitting idle while the emulator suite ran, BlueZ disconnected on idle timeout while the keyboard's
    `conn` counter froze at `41986` in `Mode::Connected`.
  - **Root cause:** `schedule_conn_event()` checked `anchor_slot >= now_slot + 2` and *then* subtracted RX window
    widening (`widen_hus / 2`) to compute `sched_slot`. When widening pushed `sched_slot` 1–2 half-slots behind
    `SLOTCLK`, RivieraWaves' unsigned 28-bit `ACTSCHCNTL` comparator treated `sched_slot` as 23 hours in the future, so
    `ENDACTINT` never fired and the supervision timeout was never evaluated.
  - **Fix:** `schedule_conn_event()` now verifies `sched_slot >= now_after + 2` *after* subtracting `widen_hus / 2`
    (advancing to the next anchor and CSA #1 hop if needed), and the 100 ms `poll()` watchdog now covers
    `Mode::Connected` as well as `Mode::Advertising`. Flashed M4 0.24 at `19:43:05` (`verify OK`): reconnected in **4
    advertising events** (`adv=4 ci=1/1 err=0x0 drop=0 smp=0x0`), `Battery Percentage: 0x64 (100)`, disconnect/reconnect
    and BLE typing confirmed working by the user.

## 2026-12-02 20:00–21:55 – Dual-model embedded & security review of `origin/main..M4-bluetooth` and M4 0.25–0.28 fixes

- **Dual-model cross-review (`anthropic/claude-opus-5-5` + `gemini-4-carbon` security specialist) on `origin/main..252b777`:**
  found 20 items (**2 P0, 7 P1, 6 P2, 5 P3**). All 20 implemented across `firmware/` and `tools/`:
  1. **P0 SweynTooth OTA DoS & BLE parameter bounds (`ll.rs`):** validated `LL_CONNECTION_UPDATE_IND` (`interval 6..=3200`,
     `latency <= 499`, `timeout 10..=3200`, `win_size 1..=8.min(interval)`, `win_offset <= interval`, supervision inequality,
     and past-instant `0x28`), `LL_CHANNEL_MAP_IND` (`chm[4] & 0x1F`, popcount `>= 1`, past-instant `0x28`, preserving
     `CS1 + 0x32` upper bits), and `CONNECT_IND` (`valid_access_address`, `hop 5..=16`, `chm` popcount `>= 2`, full bounds).
  2. **P0 Hardware-seeded AES-128 CSPRNG (`hw.rs`, `hci.rs`, `ll.rs`, `app/battery.rs`, `rmk/main.rs`):** seeded persistent
     `RNG_KEY` pool from 32-byte chip eFuse (`soc::efuse_read`), SAR ADC raw conversion samples, radio synth calibration,
     `RWBLE_PRNG0`, `FINETIMECNT` / `mcycle` oscillator jitter, and key timestamps, whitening outputs via hardware
     `aes128_encrypt` with forward-secure key ratcheting for `HCI_LE_Rand` (`0x2018`), `SKDs`/`IVs`, and `RWBLE_PRNG`.
  3. **P1 USB suspend vs cable unplug (`rmk/main.rs`):** physical VBUS on charger pin 2 (`battery::pins()`) now triggers
     unplug auto-switch to wireless instead of `UsbState != Configured`, preserving USB remote wake-up during PC sleep.
  4. **P1 Exchange Table slot matching & abort (`hw.rs`, `ll.rs`):** matched `ACTFIFOSTAT` slot index (`bits 27:24` on
     `ENDACTINT`, `bits 31:28` on `SKIPACTINT`) against `active_et` and aborted active `CS0`/`CS1` via `RWBLE_CNTL` bit
     25 (`ADVERT_ABORT`, `0x1303BD70`) / bit 26 (`0x1303C7DC`) + `flush_rx_ring()`.
  5. **P1 Connection update supervision & window centering (`ll.rs`):** split `established` (`6 × interval` `0x3E` vs
     `timeout_hs` `0x08`) from `win_widen_hs` and centered `apply_instants` anchor at `win_offset_hs + win_size_hs / 2`.
  6. **P1 Encryption-handshake ACL pause, short-PDU check & `LL_PAUSE_ENC_REQ` (`ll.rs`):** paused ACL TX/RX while
     `enc_state` is mid-handshake, rejected encrypted `raw_len` in `1..=4` with `0x3D`, rejected `LL_ENC_REQ` when already
     encrypted (`0x24`), and implemented `LL_PAUSE_ENC_REQ`/`RSP` (`0x0A`/`0x0B`).
  7. **P1 Zero-loss ACL credit accounting & backpressure (`ll.rs`, `hci.rs`):** tracked `pending_completed_acl` across
     disconnects/drops, paused `drain_rx` when `ev_q` / `HciBridge` (`C2H_CAP = 12`, `TX_QUEUE_CAP = 16` in `.bss`) are
     nearly full so hardware NACKs instead of dropping L2CAP fragments, and placed `EM_STORAGE` in `.lowram.em`
     (`stack 17,020/60,476 free` idle, `4,780` free with BLE active).
  8. **P1 Distinct per-slot BLE identities (`BT1`/`BT2`/`BT3`) & first-switch race (`hw.rs`, `hci.rs`, `rmk` patch):**
     `ProfileManager::sync_slot_address` sets per-slot Static Random Addresses (`BT1 cf:57:cb:51:04:da`,
     `BT2 cf:57:cb:51:41:db`, `BT3 cf:57:cb:51:7e:dc`) and `LE_Enhanced_Connection_Complete` (`0x0A`) supplies
     `local_addr` to `trouble-host` for LESC `f6` confirmation; `BleTransport::run` no longer overwrites an active `Ble`
     preference with `Usb`.
  9. **P2/P3 DLE fragmentation, BLE `wfi`/`slow_sleep`, `radio_clear_for`, fence hygiene & `xloader.py restore` guard:**
     fragmented ACL TX to peer `MaxRxOctets` (`27` default -> `251` on `LL_LENGTH_REQ`/`RSP`), enabled 160 MHz `wfi`
     between BLE events + full `slow_sleep` in `Mode::Idle`, guarded battery ADC/flash writes around BLE deadlines,
     replaced 128-line per-poll D-cache loops on uncached `0x300x_xxxx` with `fence rw,rw`, trimmed `0x1002` supported
     commands (`0x2013` returns `CommandStatus(0x1A)` for L2CAP param-update fallback), single-send `LL_VERSION_IND`,
     graceful `ble_close()` / SmartRF drain, cleared `BLE_LED_STATES` on disconnect, and added `check_entry` to
     `xloader.py restore`.
- **Silicon verification & M4 0.28 bug catch (`21:21–21:52`):**
  - Full `tools/build-firmware.sh rmk` + `test-abin-entry.py` suite passed on M4 0.25 (`d6077a9b…1571`).
  - M4 0.25 caught a pre-runner `stack.command(LeSetRandomAddr)` await in `load_bonded_devices()` -> fixed synchronously
    in **M4 0.26** (`1df5e183…9b42`), which reconnected & encrypted on `BT1` in 18 adv events (`Battery Percentage: 100%`)
    and confirmed distinct `BT1`/`BT2`/`BT3` addresses on silicon.
  - **M4 0.27** (`a3c2a853…8787`, currently flashed in bank A) fixed `disconnect_after_tx` ordering in `BleLl::disconnect()`.
    During the `BT2` (`CF:57:CB:51:41:DB`) scan test on M4 0.27, `BT1` reconnected cleanly (`Connected: yes`), while
    unbonded `BT2` was invisible to scanners because of an off-by-one byte index in `0x2006` (`LE_Set_Advertising_Parameters`
    read `p[5]` = `Peer_Address_Type = 0` instead of `p[4]` = `Own_Address_Type = 1`, clearing `TxAdd` so scanners saw
    `CF:57:…` advertised as a Public IEEE address instead of Static Random) plus `ClearAndSwitch` calling
    `sync_slot_address` before `disconnect(&conn)` finished on the old slot!
  - **M4 0.28 built & offline-verified (`work/fwbuild/rmk-0.28/ctrl87-rmk-abin.bin`, SHA-256 `176962f2…4c7b`, `0x6b000` B,
    `entry 0x10002040`, `check-xip` / `test-abin-entry` / `emu-firmware` passed):** fixes `p[4]` (`Own_Address_Type`) in
    `hci.rs` and switches profile before clearing bond in `ClearAndSwitch`. Ready to flash first thing tomorrow.

## 2026-12-03 16:00–16:25 – M4 0.29 silicon verification (`0x2006` `p[5]` fix, `BT2` LESC pairing + `BT1` reconnect)

- **Flashed M4 0.28 (`176962f2…4c7b`) and caught `0x2006` byte-offset regression (`16:02–16:05`):**
  - `BT2` (`CF:57:CB:51:41:DB`) was discoverable and connected on M4 0.28, confirming M4 0.27's visibility issue was
    actually `ClearAndSwitch` switching addresses before disconnecting.
  - However, BlueZ saw `Device CF:57:CB:51:41:DB (public)` and LESC pairing failed at DHKey Check (`smp=0xc`) because in
    `LE_Set_Advertising_Parameters` (`0x2006`), bytes `[0..2]` are `interval_min`, `[2..4]` `interval_max`, `[4]`
    `Advertising_Type` (`0x00` = `ADV_IND`), and **`[5]` is `Own_Address_Type`** (`0x01` = Static Random). Reading
    `p[4]` in M4 0.28 cleared `TxAdd` (Public), mismatching `trouble-host`'s Static Random address in LESC `f6`.
- **M4 0.29 (`work/fwbuild/rmk-0.29/ctrl87-rmk-abin.bin`, SHA-256 `d1d46ab37f3a6cbd118ea621369cc52d2a8c6a52d00c7330875bacc19ad4c8cb`, `0x6b000` B, `entry 0x10002040`, `bin_boot_ver 2`):**
  - Fixed `firmware/src/ble_ll/hci.rs` `0x2006` to check `p.len() >= 15` and read `own_random = (p[5] & 0x01) != 0`.
  - Flashed to bank A (`16:08`, verify OK) and verified end-to-end on silicon (`16:08–16:21`):
    - `BT2` (`CF:57:CB:51:41:DB`) advertised as `(random)` Static Random, paired and bonded via LESC (`Paired: yes`,
      `Bonded: yes`, `ServicesResolved: yes`, `smp=0x0`), exposed full HOGP + Device Info (`usb:v1209p0001d0001`) +
      Battery Service (`Battery Percentage: 0x64 (100)`).
    - Removed the temporary `BT2` bond from BlueZ and switched back to `BT1` (`ble slot 1`): `BT1`
      (`CF:57:CB:51:04:DA`) reconnected and encrypted cleanly (`rmk=p0/Connected`, `Paired: yes`, `Bonded: yes`,
      `Connected: yes`, `keymap crc 6aee5372`, `0` erases, `0` flash errors, `stack 17020/60476` idle / `2492/60476`
      with BLE active).
    - Note: pairing via non-interactive `bluetoothctl` requires an active `NoInputNoOutput` agent (`device_confirm_passkey`
      rejects without an agent, and occasional initial RF timeouts clear cleanly on retry).

## 2026-12-03 16:30–18:05 – BLE typing lag / repeating-key investigation (M4 0.30–0.39)

- **Symptom:** user reported heavy lag and duplicate/repeating keys over BLE (`BT1`). Live `ble rx` on M4 0.29 showed
  almost every connection event hitting `SYNC_ERR` (`rxstat = 0xc1` / `0x01`), delaying key-release HID notifications.
- **Confirmed fixes implemented & tested on silicon (M4 0.30–0.38, merged into `main`):**
  1. **`ACTFIFOSTAT` FIFO drain (`ll.rs`, M4 0.31):** `BleLl::poll()` now drains up to 16 entries per poll instead of 1
     so `ENDACTINT` (`0x02`) is never left queued behind `RXINT`/`TXINT`, raising initial sync from ~50 % to ~77 %.
  2. **RF modem refresh in `schedule_et()` (`hw.rs`, M4 0.32):** writes `0xB402_0268 = 0x000B_0176` before arming each
     ET entry (matching fw 1.13 `0x1304088C`).
  3. **TX descriptor resync & `MD` bit (`ll.rs`, M4 0.33):** resyncs `c.tx_head` to `EM_CS1_OFF + 0x24` (`ACLTXDESCPTR`)
     on `LL_START_ENC_RSP`, sets `MD=1` on the previous in-flight TX descriptor for back-to-back press+release packets
     (matching fw 1.13 `0x1303D070`), and clears `MD` on reclaimed descriptors (`0x1303E2F2`).
  4. **Active BLE `wfi` guard (`power.rs`, M4 0.34):** keeps the polling loop awake while `!ble_is_idle()` so unplugged
     USB (`usb: suspend`) does not stall `trouble-host` HCI/GATT/SMP futures in `wfi` between 7.5–15 ms events.
  5. **CSA #1 hop, `RXWINSZDEF`, `apply_instants`, & CRC-gated anchor resync (`ll.rs`, M4 0.30/0.37/0.38):** fixed
     `HOPCNTL` (`(event_cnt * hop) % 37`), widened `RXWINSZDEF`, switched `apply_instants` to modular `>=`, gated
     `anchor_slot`/`anchor_fine` resync on `rxstat & 0x08 == 0` (matching fw 1.13 `0x1303DF84`), and skipped RMK's
     redundant `set_conn_params()` on `riscv32` (`rmk-0.9.0.patch`, M4 0.36).
- **Remaining open root cause (M4 0.39 built offline, ready to flash next session):**
  - On M4 0.38, sync starts healthy (`62–94 %` with `sk=0x0`, `chm=1fffffffff`, `iv=15.00ms`), then after ~5–10 s
    `conn_skips` jumps by `5–6` and sync permanently collapses to ~5 % (`33 ok / 701 err`) with zero channel-map or
    interval changes.
  - **M4 0.39** (`work/fwbuild/rmk-0.39/ctrl87-rmk-abin.bin`, SHA-256
    `917eb985865f1832d6b2cb835a1a51381ec36b6bca8513fc9379f985f0a5677c`, `0x6a000` B, `check-xip` + `test-abin-entry` +
    emulator boot passed) checks `ENDACTINT` and `SKIPACTINT` independently on the same `ACTFIFOSTAT` word and logs
    live `d=last/max` (packet arrival offset in half-µs relative to predicted `anchor_slot`) in `ble`.

## 2026-12-03 18:02–18:35 – BLE anchor-rewind fix, `MAXEVTIME`, and per-channel RX diagnostic (M4 0.39–0.42)

- **M4 0.39 on silicon (`18:02–18:05`):**
  - Flashed `work/fwbuild/rmk-0.39/ctrl87-rmk-abin.bin` (`917eb985…77c`) to bank A, switched to `BT1`.
  - Caught the exact ~6 s sync-collapse signature: `+6s` had `d=2/222, sk=0x0`; `+10s` had `d=2/1099, sk=0x0`; `+15s`
    jumped to `sk=0x5` with `d=154/-150006` (`-75.0 ms = -5 × 15 ms`).
  - **Root cause:** a stale/deferred RX descriptor timestamp (e.g. left un-drained across `c2h_busy` backpressure)
    rewound `c.anchor_slot` 5 intervals into the past; `schedule_conn_event()` then caught up `anchor_slot` by +5
    intervals while incrementing `c.event_cnt` by +5, permanently desynchronizing CSA #2's channel counter from the
    central.
- **M4 0.40 (`work/fwbuild/rmk-0.40/ctrl87-rmk-abin.bin`, SHA-256 `12ab2f3b9d744d08f8c25a4ae14c6ed8fb7d2628e57015b9d33af57917d620ee`, `0x6a000` B, flashed `18:12`):**
  - Gated `anchor_slot`/`anchor_fine` resync in `drain_rx()` on `|d_hus| < interval_hs * HALF_SLOT_HUS`, forced
    `drain_rx(c2h_busy && !act_ended)` before advancing `anchor_slot`/`event_cnt`, and tightened `RXWINSZDEF` margin to
    `(widen_hus + 0x1D) / 2 + 40` µs (matching fw 1.13 `0x1303D7A4`).
  - **Verified on silicon (`18:12–18:17`):** `sk=0x0` held across 3,500+ consecutive 15 ms events (`d=2..3` half-µs
    nominal), permanently eliminating the ~6 s sync collapse. However, user typing over `BT1` still showed heavy lag and
    key repeats (`~45–60 %` sync).
- **M4 0.41 (`work/fwbuild/rmk-0.41/ctrl87-rmk-abin.bin`, SHA-256 `ba60f8cf0d5e89293b6bcefec224e47c178c166a37f19482315cc4cbebbc6837`, `0x6a000` B, flashed `18:24`):**
  - Found `CS1 + 0x2A` / `+0x2C` (`MAXEVTIME` in slots, fw 1.13 `0x1303CF52` lines 56570–56572) was left at `0`; now
    programmed to `(interval_hs / 2).saturating_sub(4).max(4)` on connection entry and `LL_CONNECTION_UPDATE_IND`.
  - **Verified on silicon (`18:24–18:28`):** started slightly better with no initial repeats, then still degraded into
    heavy lag / repeating keys (`2740 ok / 3136 err`, `sk=0x0`, `~47 %` sync, eventual `disc=0x8` supervision timeout).
- **M4 0.42 (`work/fwbuild/rmk-0.42/ctrl87-rmk-abin.bin`, SHA-256 `07d96f117d6309d0cc1cf9ed74da96e6ac4e62d9d4ed8ad12224f512aaeccfdc`, `0x6b000` B, built & verified offline):**
  - Adds per-channel RX counters (`ch_ok[37]`, `ch_err[37]` from RX descriptor `+0x06` bits 13:8) and console command
    `ble ch` to distinguish an RF/synth band bug (dead channel subset) from uniform ~50 % sync loss across all 37
    channels. Ready to flash next session.

## 2026-12-03 18:39–19:05 – BLE per-channel / RSSI / `rxerr` diagnosis & phone verification (M4 0.42–0.43)

- **M4 0.42 on silicon (`18:39–18:45`):**
  - Flashed `work/fwbuild/rmk-0.42/ctrl87-rmk-abin.bin` (`07d96f11…cfdc`) to bank A, switched to `BT1`.
  - `ci=2` ran 10,017 connection events (`7,845 ok / 3,476 err`, 69.3 % overall, `sk=0x0`). Per-channel `ble ch`
    ruled out a dead synth band and instead exposed **24 MHz crystal harmonic dips** (`ch 10` = 2424 MHz = `101×24`:
    10.6 %; `ch 21` = 2448 MHz = `102×24`: 64.3 %; `ch 33` = 2472 MHz = `103×24`: 72.4 %) and a low-band dip
    (`ch 04–09` = 2412–2422 MHz: 34–55 %), while the cleanest channels (`ch 24–34`) reached 84–88 %. Host Wi-Fi was
    only on ch 9 (2452 MHz, where BLE was ~80 %).
- **M4 0.43 (`work/fwbuild/rmk-0.43/ctrl87-rmk-abin.bin`, SHA-256 `b6239039e097315308bb42ce45eb7d289d0915e0594f5e4b9490d89c3df15931`, `0x6b000` B, flashed `18:55`):**
  - Added `rssi=last(min..max)` (raw RX descriptor `+0x06` bits 7:0), `rxerr=sync/crc/time/len/mic`, post-disconnect
    `d=last/max` persistence, and `ble ch clear`.
  - **PC (`BT1`, motherboard BT inside metal PC case 1.5 m away, no external antenna):** `ci=3` showed `rssi=0xe4
    (0xe0..0xf1)`, `rxerr=sync:1560 crc:87 time:0 len:8 mic:0`, `d=2/1408` half-µs (1 µs nominal), `sk=0x0`, `disc=0x8`
    (supervision timeout). Zero timing or MIC errors; weak RF signal right at the noise floor.
  - **Phone (`BT3`, paired on desk, `19:00`):** user confirmed crisp, responsive typing with **zero lag and zero
    duplicate keys**. `ble` / `ble ch` recorded **94.2 % overall sync** (`3,935 ok / 242 err`), **99.1–100 %** on
    `ch 30–32` (`111/0`, `112/1`, `120/1`), **94.3 %** on `ch 10` (`166/10` vs 10.6 % on PC), **95–96 %** on
    `ch 04–08`, `rssi=0x11 (0x02..0xfd)`, `rxerr=sync:242 crc:3 time:0 len:0 mic:0`, `tx=405`, `d=0/1408`,
    `disc=0x13` (clean remote disconnect), and phone AFH cleanly masked `ch 18–27` (`0/0`, over Wi-Fi ch 9).
  - **Conclusion:** our RivieraWaves BLE 5.0 Link Layer is working cleanly; the remaining ~50 % sync loss on the PC
    was caused by the PC motherboard's missing external Bluetooth antenna inside the metal PC case.
- **Patch cleanup:** resolved the 3 `rmk` compiler warnings in `firmware/patches/rmk-0.9.0.patch` (`set_conn_params`
  unused params / unreachable code).

## 2026-12-05 — BLE power management: IRQ 53 wake, inter-event `wfi` & `slow_sleep` (M4 0.44)

Implemented and verified BLE idle power management on silicon (**M4 0.44**, `work/fwbuild/rmk-0.44/ctrl87-rmk-abin.bin`,
SHA-256 `4069f59cd56c57e636a62e8f8eefd92ccaff36429e22ac037b9b812bacf933d4`, `0x6c000` B, flashed `11:14` to bank A):

- **Dual wake-IRQ support (`firmware/src/rt.rs`, `firmware/src/clock.rs`):** generalized `sleep_until`, `sleep_until_hw`,
  and `slow_sleep` to accept `[Option<usize>; 2]` (plain `if let` branches so `check-xip.py` confirms all 99 SRAM-reachable
  functions stay in SRAM with zero iterator calls in XIP), enabling both `kscan::IRQ` (45) and RivieraWaves BLE
  `ble_ll::hw::IRQ` (53) simultaneously during `wfi` and `slow_sleep`.
- **BLE sleep state & multi-poll grace window (`firmware/src/ble_ll/hw.rs`, `ll.rs`, `app/link.rs`, `app/power.rs`):**
  - Added `ble_ll::hw::IRQ = 53`, `irq_pending()` (`RWIP_INTSTAT1 | RWBLE_INTSTAT0`), `BleLl::is_et_armed()`, and
    `link::ble_sleep_state()`.
  - Added `BLE_ACTIVE_PASSES = 32` (`power::ble_activity()`) triggered on `RivieraTransport::read`/`write`, `ble_on`,
    `ble_close`, and `power::key_event()` (when `BLE_ON`) so `trouble-host`'s multi-poll async futures (key → GATT notify
    → HCI → TX descriptor, SMP/GATT handshakes) finish at 160 MHz without stalling in `wfi`.
  - **Two-phase BLE sleep (`power.rs`):**
    1. When unplugged and `deadline_us >= 3.5 ms`, enters `clock::slow_sleep` (24 MHz crystal, PLL off, and core voltage
       level 6 after 30 s idle), waking `BLE_SLOW_GUARD_US = 1.5 ms` ahead of the BLE RF event so voltage-up + PLL relock
       (~350 µs) completes well before RX/TX.
    2. Within 1.5 ms of (and during) the RF event, sleeps in 160 MHz `wfi` with IRQ 53 + IRQ 45 enabled and race-free
       `clic_clear_pending` + `irq_pending()` check, waking immediately on `ENDACTINT`/`RXINT`/`TXINT` (capped at `+15 ms`
       watchdog margin).
  - Added a compact `power [auto|off|test S|slow off|pll|idle]` command to `ctrl87-rmk` (`app/power.rs`, `app/mod.rs`).
- **Silicon verification on phone `BT3` (`11:16`–`11:30`, animated backlight + display mode 5 active):**
  - **Test 1 (`power test 15`, cable in, 160 MHz `wfi` + IRQ 53):** `conn 839 → 1461` (+622 events),
    **`845 → 1470 ok / 5 err / sk=0x0` (100.0 % sync, 0 new errors)**, `tx 43 → 95`, `wfi=60.6 %`, `sleeps=1248`,
    `wakes=k:43/b:365`, `late=3 us`. User reported crisp, responsive typing with no duplicate keys.
  - **Test 2 (`slow=idle`, unplugged ~90 s):** `wfi=24.4 %`, `slow=9038`, `volt=2983`, `wakes=k:167/b:3095`, `late=19 us`,
    `2021 ok / 198 err` (**91.1 % sync**, `sk=0x0`, `time:0`, `mic:0`).
  - **Test 2b (`slow=pll`, unplugged ~70 s):** `wfi=55.2 %`, `slow=6320`, `volt=0`, `wakes=k:217/b:5002`, `late=19 us`,
    `2306 ok / 202 err` (**91.9 % sync**, `sk=0x0`, `time:0`, `mic:0`, 0 disconnects).
  - **Test 2c (`slow=off`, unplugged ~72 s, 160 MHz `wfi` only):** `wfi=46.5 %`, `slow=0`, `volt=0`,
    `wakes=k:292/b:7015`, `late=19 us`, `2357 ok / 222 err` (**91.4 % sync**, `sk=0x0`, `time:0`, `mic:0`, 0 disconnects).
  - **Conclusion:** `slow=idle` (PLL off + core voltage level 6 between BLE events) has identical sync (~91–92 % unplugged)
    and typing feel to 160 MHz `wfi` (`slow=off`), with zero timing/MIC errors and zero skips. Restored `power slow idle`.

## 2026-12-05 — 2.4 GHz dongle pairing (M4 0.45, offline + emulator verified)

- **Static verification (Ghidra, fw 1.13 + dongle 1.05):**
  - Keyboard fw 1.13 (`0x3000A224` / `0x3000A2A4` → `0x130316BC`, state 3 `0x3000A134` → `0x1303174C`): sends 25-byte
    pair requests on RF channel 4, pipe 6 (`PAIR_BASE = 0xF5D7F4F2`, prefix `0xF4`), PID 0, flag 1, every 20 ms for 60 s
    (`0x11`, opcode `0` LE32, keyboard eFuse FNV-1a address LE32, 16 zero bytes), and accepts a 25-byte response on pipe
    6 with `0x11`, opcode `1`, magic `0xF180D485`, and matching device address.
  - Dongle 1.05 (`0x130120C6`, state 4 `0x3000A2D6` → `0x130124A8`, state 3 `0x3000A184`): enables pipe 6 (`0xF4`) on
    boot; if already paired, starts a pairing-window timer that disables pipe 6 when it expires (and disables pipe 6
    after pairing). Unplugging and replugging the dongle opens the pairing window; no RSSI threshold is checked.
- **Implementation (M4 0.45, `868c53e8…86bc`, `0x6c000` B, `check-xip` clean: 99 SRAM-reachable functions):**
  - `firmware/src/srf.rs`: added `PairInfo::device_addr()` (sign-extended FNV-1a over eFuse bytes 5–12), `State::Pairing`,
    `Event::Paired(PairInfo)` / `Event::PairFailed`, `Device::start_pairing()`, and pipe-parameterized TX/RX exchange.
  - Persistence (`PairInfo::load()` / `save_append()`): stores 32-byte `C87P` records (`C87P` + 20-byte `pair_info` +
    4 zero bytes + CRC-32) in the unused tail of `flash::settings_sector()` (`0x6FF20..0x70000`, 7 append slots, disjoint
    from backlight's 8 slots `0x6F000..0x6FF17`), with fallback to vendor EasyFlash KV (`0xEE000`). `backlight::save()`
    preserves the `C87P` record across sector erases, and `backlight::rewrite_sector_with_pair()` wraps cleanly when all
    7 slots are full. Never touches `0xEE000`.
  - Triggers: **3-second hold on `Fn+4`** (`USER00` in `firmware/src/bin/rmk/main.rs`, `vial.json` tooltip updated) and
    the **`radio pair`** console command (`firmware/src/app/link.rs`).
- **Emulator verification (`tools/build-firmware.sh rmk` + two-stage pairing test in `tools/emu-vendor.py`):**
  - All `build-firmware.sh rmk` checks passed (`deepest SP 0x2001d5c0`, `14332 B` free above `.bss`).
  - Stage 1 (erased `0x6F000` and erased vendor KV `0xEE000..0xF0000`, `SRF_SELFTEST = 5` against `--srf-host-fw 105`):
    paired on the first request (`addr f810e6be` → `host ed31ac4a, prefix 5d`), wrote valid 32-byte `C87P` record at
    `0x6FF20`, connected on the next request, and delivered 14 events / 8 key reports with 0 failures.
  - Stage 2 (reboot with erased vendor KV `0xEE000..0xF0000` + saved `0x6FF20` record, `SRF_SELFTEST = 1`): loaded
    `prefix 5d` from `0x6FF20`, connected on the first request, and delivered 14 events / 8 key reports with 0 failures.
- **Silicon verification & `process_user` deadlock fix (M4 0.46, `0d89787d…6438`, 12:26–12:55):**
  - On M4 0.45 (`12:28`), holding `Fn+4` (`User(0)`) for 3 s paired and saved `C87P` (`host ed31ac4a, prefix 5d`) on
    silicon, then connected — but RMK's `Keyboard` task froze (0 reports, unresponsive even after `radio off`).
  - **Root cause:** `firmware/patches/rmk-0.9.0.patch`'s `Keyboard::process_user` called `ctrl87_rmk_user_key(id, pressed)`
    without returning, falling through into RMK's built-in `#[cfg(feature = "_ble")]` handler for `User(0..6)`. Holding
    `User(0)` triggered `self.held_for_5s().await` and `BLE_PROFILE_CHANNEL.send(...).await`, which deadlocked `Keyboard`
    because `ble_task` is lazily started only when BLE is enabled.
  - **Fix (M4 0.46):** added `return;` after `ctrl87_rmk_user_key` in `firmware/patches/rmk-0.9.0.patch` (also saved ~1 KiB
    XIP flash). Flashed `0d89787d…6438` at 12:53 (`keymap crc 6aee5372` untouched, `0` erases, `stack 14332/57660 free`).
  - **Verified on silicon (12:55):** held `Fn+4` ~4 s → `radio: pairing (Fn+4, addr f810e6be)` → replugged dongle 1.05 →
    `radio: pair saved (host ed31ac4a, prefix 5d)` → `radio: paired, connecting` → `radio: connected` (`requests 451 → 452`,
    `output: 2.4G; radio: Connected ch 16`), typing over 2.4 GHz worked smoothly with no freeze.

## 2026-12-07 16:50–18:35 — FNB48P USB power measurements: `kscan`, sleep stages, and the 2.4 GHz `synth_hold` leak (M4 0.47)

- **Meter setup (`tools/fnb48p.py`):** FNIRSI FNB48P USB power meter (`2e3c:0049`) read directly over its dedicated PC
  Micro-USB HID port at 100 Hz (0.01 mA resolution). All absolute readings below taken at **100 % full (`4208 mV`, 0 mA
  charging, `4.97–4.98 V` bus)** on Option A (PC → FNB48P → keyboard, USB high-speed active, all LEDs off), using a
  temporary `power testf` flag to allow `slow_sleep` during short windows with USB active.
- **Confirmed: `kscan` draws only `0.28 mA` total (USB awake 160 MHz, after 2.4 GHz):**
  - Default `kscan` (`8 MHz`, `20 µs` / 50 kHz): `36.93 mA`.
  - `kscan` slowed to `1000 µs` (1 kHz): `36.89 mA` (`−0.04 mA`).
  - `kscan` on ~65 kHz low-power clock (`ID_KSCAN` bit 0 = 0): `36.83 mA` (`−0.10 mA`).
  - `kscan` stopped & `CLK_KSCAN` gated off: `36.65 mA` (`−0.28 mA`).
  - Conclusion: slowing or re-clocking `kscan` has negligible effect on battery life.
- **Confirmed: sleep stage savings (clean USB after BLE, 0 mA charging, Option A):**
  - Awake `160 MHz`: `30.27 mA`.
  - `WFI 160 MHz` (`slow=off`): `24.89 mA` (`−5.38 mA`).
  - `Slow 24 MHz` (`slow=xtal`): `19.83 mA` (`−10.44 mA`).
  - `Slow 24 MHz PLL-off` (`slow=pll`): `18.60 mA` (`−11.67 mA`).
  - `Slow 24 MHz PLL-off + lowV` (`slow=volt`): `18.11 mA` (`−12.16 mA`).
- **Confirmed current drop & fix — 2.4 GHz `synth_hold` ~6.0–6.9 mA leak (`firmware/src/radio.rs`):**
  - Before the fix (flash `#1` session): `USB awake (after 2.4G)` drew `36.93 mA` vs `30.27 mA` after BLE (`+6.66 mA`),
    and `2.4G + slow=volt` drew `25.08 mA` vs `BLE + slow=volt` `18.79 mA` (`+6.29 mA`; `radio gate off` added another
    `+0.98 mA` → `26.06 mA`).
  - **Mechanism (hypothesis; current drop confirmed):** `Radio::start()` calls `synth_hold(true)` (writing `0x7AA` to
    `0xB4040080`, `0xB4040094`, `0xB4040084`, hypothesized to hold the analog RF synthesizer on), and neither
    `Radio::stop()` nor `Radio::clock_gate()` ever called `synth_hold(false)`. BLE's `ble_rf_init()` clears `0xB4040080`
    bit 0 (and loads `0x0084_07AA` into `BLE + 0x2F0` so the RivieraWaves sequencer controls it per burst).
  - **Fix (M4 0.47):** `Radio::stop()` now calls `synth_hold(false)` before `clock_off()`, and `Radio::clock_gate()` /
    `clock_ungate()` release/re-assert `synth_hold` between 2.4 GHz transfers (`with_synth_gate(true)` in `app/link.rs`;
    `Radio::start()` uses `clock_gate_inner(false)` so `start()`'s 92,040 writes stay identical to fw 1.13).
  - **Verified on silicon (flash `#2` session, 100 % full):**
    - `2.4G awake (synth_gate off)` `37.79 mA` → `USB awake after 2.4G (fixed stop)` **`30.88 mA`** (`−6.91 mA` within
      the flash `#2` session; compare flash `#1`'s `36.93` → `30.27 mA` after BLE).
    - `2.4G awake`: `37.79 mA` → **`31.04 mA`** (`−6.75 mA`; M4 0.47 clean build measured `30.96 mA`).
    - `2.4G + slow=volt` (15 s): `25.08 mA` (flash `#1`) → **`19.13 mA`** (`−5.95 mA`, within `0.34 mA` of BLE's
      `18.79 mA`; `wfi=87.6 %`, `178/178` voltage-lowered sleeps, `late=2 µs`, `5/5` live 2.4 GHz dongle battery queries
      succeeded; couch-length typing verified subjectively good by the user).
    - **Couch-session radio counters (`19:30`, M4 0.47):** sleep worked (`sleeps=17048`, `slow=9525`, `volt=4417`,
      `wakes=k:2009`, `late=20 us`) and key latency stayed low (`mean 546 us`, `max 581 us`), **but** background 2.4 GHz
      stability degraded: `3298 ok / 113 failed` (`3.3 %`), `10648 retries`, **`5 link losses`** (every ~550 events /
      ~55 s, vs `1790 ok / 0 failed / 0 link losses` earlier with `synth_gate` off). Confirms the review concern that
      re-enabling `synth_hold(true)` in `clock_ungate()` needs a short settling delay (e.g. `50–100 µs`, or a `B404`
      lock-bit wait) before `tx_start`/`rx_start`. Next session: test settling delay + `radio synth on|off` A/B.
- **Option B dumb-charger check (`19:07–19:09`, 100 % full, `5.089 V`, `D+/D− = 3.29/3.29 V`):**
  - Measured `26.17 mA` (and `25.51 mA` after `Fn+PgDn`), which is `5.45 mA` below Option A awake (`30.96 mA`).
  - **Hypothesis (supported by the numbers; code path not yet traced):** moving from the PC to a dumb wall charger without
    rebooting kept `USB_RESET = true`, while the charger's `3.3 V / 3.3 V` on `D+/D−` cleared `SUSPENDED`, so
    `usb_active()` stayed true and blocked `power auto` (leaving the CPU awake at 160 MHz without active HS USB).
    Subtracting the measured `−12.16 mA` `power slow idle` delta gives an inferred unplugged connected-idle floor of
    **`~13.3 mA`** (~25 days on 8000 mAh).
- **Next:** fix the `USB_RESET`/dumb-charger `usb_active()` bug, confirm the direct Option B `slow=idle` floor, and
  explore `AON +0x00 = 2` long-idle deep power-down (starting with an AON timer wake-up safety net).

## 2026-12-07 19:35–20:00 — M4 0.48: `synth_gate` TX→RX keep-on + 80 µs settling fix & dumb-charger `usb_active()` fix

- **2.4 GHz `synth_gate` link-loss root cause & fix (`firmware/src/radio.rs`, `firmware/src/srf.rs`):**
  - Static inspection found three bugs in M4 0.47's `synth_gate`: (1) `done_poll()` released `synth_hold(false)` between
    TX and RX inside `exchange_pipe()` (`~1–2 µs` before `rx_start()`), power-cycling the RF synthesizer right in the
    dongle's turnaround window; (2) `clock_ungate()` re-asserted `synth_hold(true)` with `0 µs` settling delay before
    `tx_start()`/`rx_start()`; (3) `set_channel()` pulsed `synth_hold` on/off when tuning ahead of an event.
  - **Fix (M4 0.48, `11d26f30…afd5`):** track `synth_on` and wait `synth_settle_us` (default `80 µs`, `rt::delay_us`) on
    `false → true` transitions in `clock_ungate_inner(true)`; add `Radio::done_poll_keep()` for `send_lead()` and
    `exchange_pipe()` TX so `synth_hold` stays asserted across lead → TX → RX and releases once `rx_poll()`/`abort()`
    finishes; keep `set_channel()` and `stop()` from pulsing `synth_hold(true)`. Added `radio synth [on|off|US]` and
    `radio reset` + compact stats (`ok/fail/ret/loss`) to `ctrl87-rmk`.
  - **Verified on silicon (`19:48–19:50`, 20 s per condition, RF map `16 28 60 72`):**
    - `synth=on/80us` (awake, incl. AFH probe): `199 ok / 7 fail` (`3.4 %`), `450 retries`, **`0` link losses**.
    - `synth=on/80us` (`power test 20`, `81.4 %` WFI): `232 ok / 3 fail` (`1.3 %`), `470 retries`, **`0` link losses**.
    - `synth=off` (baseline, awake): `198 ok / 7 fail` (`3.4 %`), `517 retries`, **`0` link losses**.
    - Restored to `synth=on/80us`. Matches baseline stability with `0` link losses while keeping the `~6.5 mA` savings.
- **Dumb-charger `usb_active()` fix (`firmware/src/app/power.rs`):**
  - Confirmed code path: DWC2 lacks hardware VBUS sensing on Sagitta, so physical unplug only fires `Event::Suspend`
    (leaving `USB_RESET = true`); plugging into a dumb charger (`D+/D− = 3.30/3.30 V`) fires `Event::Resume`
    (`SUSPENDED = false`), making `usb_active()` true without a host.
  - **Fix:** track `VBUS_SEEN_HIGH` from `battery::pins()` (pin 2); once VBUS drops `high → low` on physical unplug,
    `usb_active()` clears `USB_RESET = false` and returns `false` (PC S3 suspend keeps VBUS high so remote wake-up stays
    intact; `emu-vendor.py` never sees pin 2 high so emulator tests are unaffected).
  - **Verified on silicon (`19:57`, Option B dumb wall charger without rebooting, 100 % full, `5.0985 V`, `D+/D− = 3.29/3.29 V`):**
    after the brief replug top-off terminated, `power auto slow=idle` dropped directly from M4 0.47's stuck-awake
    `25.51 mA` to **`14.36 mA`** (`73.2 mW`, `med 14.23`, `p10 13.64`, `p90 15.09`, `min 12.95`, `max 20.46 mA`,
    `15.0 s`, `n=1500`; **`−11.15 mA`**), confirming both the `usb_active()` fix and the direct no-USB-host 2.4 GHz
    connected-idle floor (`~23 days` continuous standby on 8000 mAh, `4.77 mA` below Option A's `19.13 mA`).

## 2026-12-07 20:00–20:12 — M4 0.49: Phase 1 `AON +0x00 = 2` deep power-down with AON timer wake-up

- **Implementation (`firmware/src/soc.rs`, `firmware/src/console.rs`, `firmware/src/bin/rmk/main.rs`):**
  - Added `soc::CLK_AON_TIMER` (clock ID `0x0E`, `0xB060_00B0`, descriptor `0x0350_B00E`) and `soc::deep_sleep_timer(s)`
    in SRAM (`.sram.text.soc`): stops watchdog, configures AON sleep timer `0xB072_0000` for `s * 32_000` ticks (~32 kHz
    RC), clears `SYS +0x10` bit 8 and `SYS +0x28` bit 20 (RF PA rail), sets `AON +0x14 = 4` (timer wake), writes `0` to
    `AON +0x60`/`+0x64`/`+0x70`/`+0x74`/`+0x7C` and the pin wake masks to `AON +0x68`/`+0x6C` (`+0x78` is left alone; the
    crash record reads it at start-up), clears `AON +0x2C` bit 31 (cold-boot wake), flushes dcache, writes
    `AON +0x00 = 2`, and enters `wfi`. (Corrected 2026-12-07: this entry first said `+0x60..+0x7C` were all cleared.)
  - Added manual `deepsleep [S]` (`1..=60` s, default 10 s) command in `console.rs` sharing `finish_and_request` with
    `reboot`/`loader`; removed unused BLE bring-up `rx`/`ch` subcommands from `ble_command_rmk` to free ~1 KiB XIP flash.
  - Also observed M4 0.48's 20-minute 2.4 GHz run right before flashing M4 0.49: **`7268 ok / 225 fail`, `0 link losses`**
    with `synth=on/80us`.
- **Verified on silicon (`20:09`, Option A via FNB48P, `deepsleep 10`):**
  - Keyboard disconnected USB cleanly, entered `AON +0x00 = 2`, and dropped to **`4.27–4.58 mA` (~4.4 mA, `21.8 mW`,
    `min 3.65 mA`)** for ~10.0 s (down 3.3× from `14.36 mA` `slow=idle`, ~75 days on 8000 mAh; remaining ~4.3 mA is
    external board/LED rail quiescent draw).
  - Woke automatically via the AON sleep timer at `t+11.84 s`, cold-booted cleanly (`stack 14076/57404 free`, `keymap crc
    6aee5372`, `0` storage errors), and re-enumerated USB. Confirmed that `AON +0x00 = 2` with `AON +0x2C` bit 31 = 0
    powers down SRAM (`crash record: start 1, none in SRAM before (power-on)`).
  - **Next (Phase 2):** add matrix row active-low pin wake + VBUS pin 2 active-high wake (keeping the AON timer safety
    net during testing) and check whether any GPIO cuts external LED/board rail quiescent current below `4.3 mA`.

## 2026-12-07 20:15–20:35 — M4 0.50: Phase 2 `AON +0x00 = 2` matrix keypress & VBUS pin wake verified on silicon

- **Implementation & embedded code review (`firmware/src/soc.rs`, `firmware/src/matrix.rs`, `firmware/src/kscan.rs`, `firmware/src/bin/rmk/main.rs`):**
  - Upgraded `soc::deep_sleep(timer_seconds, wake_lo, pol_lo, wake_hi, pol_hi)` and added `matrix::prepare_deep_sleep()`.
  - Pre-flash embedded code review caught and fixed 4 issues: (P1) write `AON +0x18/+0x24/+0x28` polarities *before*
    enabling `AON_WAKE_MUX` (`0xB073_0000 + 4·pin = 1`), (P1) add `50 µs` row pull-up settle delay, (P2) guard against
    zero wake sources (`system_reset(None)` fallback), (P3) call `kscan::disable()` before gating `CLK_KSCAN`. Gated
    `crash test` out of `rmk` in `console.rs` to free ~600 B XIP headroom.
  - **Two register discoveries during silicon bring-up (confirmed against Ghidra `0x3000730C` + `0x13026B08` + `0x1303212A`):**
    1. `AON +0x14` bit 1 (`0x02`) is the GPIO pin-wake master enable (and `AON +0x10 = 0x7F`, `+0x1C = 0x3FFFFF`,
       `+0x20 = 0x1FFFFF` clear stale wake status flags).
    2. Pin-wake mask registers are **`AON +0x68`** (pins 0–21, `0x2000BDAC = param_1[3]`) and **`AON +0x6C`** (pins
       24–44, `0x2000BDB0 = param_1[4]`) — off by 4 bytes from the earlier `docs/hardware.md` note (`+0x6C/+0x70`, fixed).
    3. Matching fw 1.13 `0x1303212A`, arming **both** all 7 rows active-low (`pol = 1`, `Pull::Mode3`, `pad_bit15 = 1`)
       and all 16 columns active-high (`pol = 0`, `Pull::Mode4`, driven low) wakes reliably across the pull-up/pull-down
       divider; VBUS pin 2 (`1 << 2`, active-high) is additionally armed when unplugged (`!vbus`).
- **Verified on silicon (`20:33`, M4 0.50 `f2235eca…7df7`, Option A via FNB48P, `deepsleep 20`):**
  - Slept cleanly at **`3.42–4.04 mA`** (`17.1–20.2 mW`) with zero spurious wakes.
  - Keypress at `t+6 s` woke the keyboard **instantly** (13 s ahead of the 20 s AON timer; re-enumerated at `t+8.59 s`),
    with `crash` confirming **`AON +04 = 0x2`** (GPIO pin wake, not `0x4` timer), `stack 13804/57148 free`,
    `keymap crc 6aee5372`, `0` storage errors.
  - **Next (Phase 3):** wire up automatic long-idle deep power-down (e.g. 10 min with no keypresses and no active USB
    host, `timer_seconds = 0`, waking on keypress or USB VBUS plug-in).

## 2026-12-07 20:36–20:50 — M4 0.51: Phase 3 automatic long-idle deep power-down (10 min default) verified on silicon

- **Implementation (`firmware/src/app/power.rs`, `firmware/src/console.rs`, `firmware/src/app/mod.rs`, `firmware/src/bin/rmk/main.rs`):**
  - Added `deep_idle_s: u16` (default `600` s = 10 min, configurable via `power deep [off|10..3600]`) and `deep_since: u64`
    to `Power`. While `USB_RESET` is true (plugged into a PC, awake or S3-suspended for USB remote wake-up), `deep_since`
    tracks `now` so auto deep sleep never triggers on a PC and unplugging always grants a full countdown. Key events
    (`power::key_event`) also reset `deep_since`.
  - When `deep_idle_s > 0`, `auto`, not in `power test`, `!USB_RESET`, and `now - deep_since >= deep_idle_s`, `Power::idle()`
    calls `console::request_deep_sleep()` (`DEEP_SLEEP_S = 0`, `REQUEST = DeepSleep`), which stops BLE/SmartRF, calls
    `soc::safe_pins()` (driving LED/motor pins low), arms matrix row+col keypress wake and unplugged VBUS pin-2 wake, and
    enters `AON +0x00 = 2`.
  - Shortened `cmd_crash` watchdog output in `console.rs` and reused `u32::parse` in `power.rs` to stay cleanly inside
    the `0x6C000` XIP partition (`check-xip`: all 100 SRAM-reachable functions in SRAM; `13836 B` stack headroom).
- **Verified end-to-end on silicon (`20:46`, M4 0.51 `33605e71…6f84`):**
  - Set `power deep 15`, unplugged USB from PC, waited ~20 s without pressing any keys (entered `AON +0x00 = 2`
    automatically at 15 s), then plugged USB back in without pressing any key: woke immediately (`crash`: `start 1
    (power-on)`, `up 7217 ms`, `AON +04 = 0x1 +88 = 0x17f`), re-enumerated USB cleanly with default `deep=600s` active,
    `keymap crc 6aee5372`, `0` storage errors.

## 2026-12-07 20:55–21:05 — M4 0.52: SAR ADC analog power-down check & wireless mode persistence across deep sleep

- **SAR ADC analog power-down (`firmware/src/battery.rs`):**
  - Added `battery::power_down()` matching fw 1.13 `0x13028E48` (clears `0xB500_0038/3C/40/44` analog rails and gates
    off `CLK_SAR`), called before `soc::deep_sleep()`.
  - **Verified on silicon (`21:00`, Option A via FNB48P, `deepsleep 8`):** `4.31–4.51 mA` (identical to M4 0.49's
    `4.27–4.58 mA`), confirming `AON +0x00 = 2` already powers down the SAR ADC analog domain and the ~4.3 mA on Option A
    is external board / 5 V USB power-path quiescent draw. Kept `battery::power_down()` for cleanliness.
- **Wireless mode persistence across `AON +0x00 = 2` (`firmware/src/soc.rs`, `firmware/src/bin/rmk/main.rs`):**
  - Confirmed on silicon that `AON +0x2C` does not survive cold-boot wake (`bit 31 = 0`).
  - Implemented an append-only 1-byte wireless-mode log (`0xF0 | mode`, `0`=2.4G, `1..=3`=`BT1..BT3`) in the unused tail
    of `settings_sector()` slot 0 (`0x6F180..0x6F200`, 128 bytes; untouched by `backlight`'s `0x000..0x110` and `C87P`'s
    `0xF20..0x1000`, zero sector erases, only writes on mode change).
  - **Verified on silicon (`21:04`, M4 0.52 `24b3535e…29fd`):** switched to `BT3` → `deepsleep 5` → woke directly into
    `output: BT3` (skipping 2.4 GHz startup), with `backlight` record 5 of 8 and `keymap crc 6aee5372` untouched;
    restored `2.4G` afterwards.

## 2026-12-07 — M4 0.53: deep-sleep review fixes (built, not yet run on silicon)

A review of M4 0.49–0.52 found nine issues. All are fixed in M4 0.53 (`ctrl87-rmk-abin.bin` SHA-256 `112dcb80…f296`),
which passes every `tools/build-firmware.sh rmk` check but has not been flashed yet:

- **Esc wake could enter the ROM loader:** a deep-sleep wake is a cold boot, and `xip::early_start` →
  `matrix::loader_if_esc_held` ran its single Esc check. Now, if `AON +0x04` bit 1 (pin wake) is set, Esc must stay
  held for 1.5 s. A power-on (`AON +0x04 = 0x1`, M4 0.51 log) still checks once. ([safety.md](safety.md))
- **The wireless-mode log goes stale when full or erased:** after 128 entries nothing more was written, and every
  erase of the settings sector by `backlight` (slot wrap, `srf` pair rewrite) dropped the log. The log moved to
  `app::backlight` (the sector's owner). When it is full, the sector is erased and its contents written back
  (`rewrite_sector`); every erase now writes back the lighting record, the `C87P` pair and the last mode
  (`erase_and_write`).
- **Deep sleep is `rmk`-only:** `Request::DeepSleep`, `deepsleep`, `console::request_deep_sleep` and the auto
  deep-sleep state in `app::power` are behind `feature = "rmk"`, so shared code no longer adds a request M3 does not
  handle. M3 itself still does not build: `link::ble_command_rmk` has used `rmk::` without the feature gate since M4
  0.23. M3 is out of scope, so that is left as is.
- **Auto deep sleep broke the emulator's full-speed check (since M4 0.51):** the emulator skips idle time, so 600 s
  pass before its host's first bus reset, and the run ended in deep sleep. The idle timeout is now the static
  `app::power::DEEP_IDLE_S`, and `tools/build-firmware.sh` pokes it to 0 for the M4 full-speed runs.
- **Auto deep sleep with a key held:** `Power::deep_due` restarts the countdown while `matrix::state()` shows any key
  down. Such a key's row would already hold its wake pin active, and the 2.4G link stops without sending releases.
  `request_deep_sleep` also no longer overrides a pending reboot or loader request.
- **Charger present at sleep:** VBUS (pin 2) is now armed active-low (wake on unplug) when VBUS is high, so the next
  sleep on battery arms plug-in wake again. Before, pin 2 was simply not armed.
- **Watchdog and failed power-down:** `soc::deep_sleep` now feeds the watchdog instead of stopping it, since the
  power-down resets it. If execution continues past `wfi`, it waits about 1 s and calls `system_reset(None)` instead of
  spinning with interrupts masked.
- **Shutdown with interrupts on:** the `Request::DeepSleep` arm now masks interrupts before `ble_off`, `stop_radio`,
  `kscan::disable` and the clock gating, so no handler can touch a gated block.
- **Docs:** corrected the AON register list in the M4 0.49 entry above. Restored the `BLE_ACTIVE_PASSES` doc comment
  that M4 0.51 cut in half.
- **XIP space:** 320 bytes left below `XIP_END_LIMIT` (`__xip_end 0x1306DEC0`); M4 0.52 had 168. The erase-and-restore
  code is shared between `backlight::save` and `rewrite_sector`.
- **To verify on silicon:**
  - waking with Esc types Esc and does not enter the loader, while Esc held 1.5 s while plugging in still does
    (2026-12-13, M4 0.56 on 2.4G: a deep-sleep wake key was typed; Esc not tested);
  - after a charger unplug, the keyboard wakes and a later sleep arms plug-in wake;
  - wake works as before with the watchdog fed;
  - more than 128 mode changes, then sleep and wake, restore the last mode;
  - a backlight slot wrap keeps the mode.
- **Still open:** whether the AON pin wake triggers on level or on edge.

## 2026-12-08 16:16–16:54 — M4 0.52 overnight deep-sleep & 2.4 GHz lag check, M4 0.54 built

- **Overnight deep sleep & battery (M4 0.52 on silicon):**
  - Auto deep sleep triggered on schedule (`crash record: start 104, the previous run asked for a reset after 600.129 s`).
  - Woke by keypresses (unplugged) at **`4095 mV`** (`4 of 4 readings`, matching stored cell `4095 mV`, slot 146/256 — **99–100 %**, negligible overnight drain); `4098 mV, 99%, charging` after plugging in USB.
  - **Important wake-flag observation:** unplugged keypress wake reported `this start: AON +04 0x1 +78 0x2 +88 0x21` (bit 0 set, bit 1 clear — unlike M4 0.50's plugged-in keypress wake `AON +04 = 0x2`).
- **2.4 GHz rubber-banding / lag diagnosis (M4 0.52 console log + `nmcli dev wifi list`):**
  - Two local 2.4 GHz APs sit on **Wi-Fi ch 9 (`2452 MHz`, 20 MHz span `2441–2463 MHz`)**, overlapping SmartRF channels **`44` (`2446 MHz`)** and **`56` (`2458 MHz`)**.
  - After waking on default map `16 44 68`, AFH switched `16 44 68` → `16 28 56 68` → `24 56 64 76` (probed during a quiet moment on ch 9: `new 1`).
  - While locked in the 60 s cooldown on `24 56 64 76`, heavy typing hit bursty ch 9 traffic: **`151/730` failed events (~21 %), `11,929` retries, mean latency `26.5 ms`, max `432.4 ms`**, 36 reports spilling onto event boundaries. Once the cooldown expired, `ch 56` (`14/49`) triggered a probe and AFH switched to `8 20 32 64` (`prev 189 -> new 0`).
- **M4 0.54 flashed and verified on silicon (`17:08`, `work/fwbuild/rmk-0.54/ctrl87-rmk-abin.bin`, SHA-256 `2915273d…498d`):**
  - `xloader.py write 0x2000` verified OK (`CRC-32 0x21F73A45`); booted cleanly (`start 105`, `stack 14860/57916 free`, `keymap crc 6aee5372`, `0` storage erases/errors, `backlight` record 5 of 8 untouched, `battery: 4098 mV, 100%, full`, `power: auto slow=idle deep=600s`).
  - **General-purpose AFH improvements (`firmware/src/afh.rs`, `firmware/src/app/backlight.rs`, `firmware/src/app/link.rs`, `firmware/src/bin/rmk/main.rs`):**
    1. **Severe-loss cooldown bypass:** bypasses the 60 s cooldown (respecting a ~10 s `EMERGENCY_FLOOR_MS = 25_000` floor from `probe_started_ms`) when a channel hits `>= 6` failures & `>= 25 %` fail rate, overall window hits `>= 12` failures & `>= 20 %` fail rate, or link is lost (`on_link_lost`).
    2. **Degraded-channel probe penalty (`BAD_SLOT_PENALTY = 120`):** carries a soft penalty into the triggered probe for slots that degraded in the monitoring window, so bursty interference that pauses during the 15 s probe is not immediately re-picked (and `prev_mean` reflects the degradation so AFH switches away).
    3. **Persist settled AFH map across deep sleep:** append-only 4-byte log (`AFH_LOG` at `0x6F380..0x6F400`, 32 entries of `0xA5 << 24 | mask`, preserved across `erase_and_write`) written in `Request::DeepSleep` after `link::stop_radio()` and restored at startup before `link::switch_output()`.
  - **Unconditional 1.5 s Esc-hold guard (`firmware/src/matrix.rs`):** removed the `AON +0x04 & 2` condition in `loader_if_esc_held()` so unplugged keypress wakes (`AON +0x04 = 0x1`) with Esc cannot accidentally drop into the ROM loader.
  - **XIP space:** compacted `keymap_status` and `ble` slot parsing in `rmk/main.rs` to fit cleanly (`__xip_end 0x1306DF98`, `104 B` headroom; `check-xip` 101/101 SRAM functions clean; `14860 B` emulated stack headroom; all `build-firmware.sh rmk` emulator checks passed).

## 2026-12-09 — Bank B Asset Partition contract & M4 cutover (Issues #10, #11, #12)

- **Loader-exit scratch sector moved to `0xED000`–`0xEE000` (Issue #10):**
  - Updated `docs/flash-map.md`, `docs/safety.md`, and `ctrl87-flasher` (`flashmap::LOADER_EXIT_SECTOR = 0xED000..0xEE000`, `ASSET_PARTITION = 0x78000..0xED000`, CLI/error messages, `MockLoader` read-only dump + loader-exit safety tests; committed in `ctrl87-flasher` `37e4a82`, 50 tests passing, clippy clean).
- **Shared versioned binary Asset Partition v1 specification (`docs/asset-partition.md`, Issue #10):**
  - Magic `C87A` (non-`ABIN` so `BINH` always boots Bank A), format version `1`, 64-byte header with header CRC-32 (`0x3C`) and payload CRC-32 (`0x0C`), max 468 KiB (`0x75000`), section directory for **Lighting Tables** (1,756 B), **Key Labels** (96 × 24 B = 2,304 B), and **Display Slots** (0..=255 slots, `Mono` / `Rgb565` / `Rgb888`, `MONO_GRADIENT` & `REACTIVE_SPEED` flags, per-frame ms delays, optional `u16` frame-order table).
  - Implemented packer, parser, and validation tests in `ctrl87-core::asset_partition` (`ctrl87-flasher` `37e4a82`).
- **M4 firmware cutover & dynamic Display Slots (Issues #11 & #12, offline emulator verified):**
  - Added `firmware/src/assets.rs` (`no_std` boot-time validator for Bank B `C87A` v1).
  - Cut over `firmware/src/effects.rs` (`#[repr(C)] Tables`, single 1,756 B read with LED-index validation) and `firmware/src/display.rs` (`key_label(n)`) exclusively to the Bank B Asset Partition; removed all raw fw 1.13 `ABIN` Bank B readers and hardcoded fw 1.13 addresses.
  - Rewrote `firmware/src/app/dotmatrix.rs` for dynamic `0..=slot_count` Display Slots (`Mono` with `MONO_GRADIENT`, `Rgb565`, `Rgb888`, per-frame ms delays, `order_off`, `REACTIVE_SPEED`) and removed all reads from `0xFC000`–`0x100000` / `0xF0000`.
  - Widened active Display Slot persistence in `0x6F000` (`firmware/src/app/backlight.rs`, format 3) to 8 bits (`0..=255`) with backward-compatible decoding of legacy format 2 (3-bit mode) and format 1 records, plus fallback to slot 1 (or 0 when empty) when saved slot > `slot_count`.
  - Reclaimed 1 KiB of XIP by removing duplicate `CRC_TABLE` in `firmware/src/bin/rmk/store.rs` (sharing `backlight::crc32_update`): image fits in `0x6c000` B (`<= 0x6E000`, `__xip_end 0x1306dff0`, 16 B headroom), `check-xip` 101/101 SRAM functions clean, `14860 B` stack headroom.
  - **Verification-gap fixes & full emulator pass:** initial commit `065890f` had left `tools/build-firmware.sh rmk` `kscan` instruction thresholds unbumped after adding boot-time Bank B CRC-32 validation (~1.84 M instructions), causing `kscan` to fail in full runs. Fixed by: (a) falling back from `0 ms` per-frame/default animation delays to `default_delay_ms` / `16 ms` (`MIN_STEP_DELAY_MS`) for multi-frame slots in `firmware/src/app/dotmatrix.rs` while preserving static single-frame semantics; (b) bumping `rmk` `kscan` thresholds by `+1.8 M` (`19.8 M / 27.8 M / 28.8 M / 34.8 M / 32.8 M`) and extending `LED_SELFTEST` (13 & 15) in `tools/build-firmware.sh` to also verify Slot 1 (`Mono` + `MONO_GRADIENT` scrolled phase + 13-step `order_off` + `delays_off` with a `0 ms` step-0 entry) and Slot 3 (`Rgb888` + `REACTIVE_SPEED`); and (c) updating stale `0xD0000` examples (`tools/xloader.py`, `tools/README.md`) to `0xED000` and stale `0xFC000`/fw-1.13 descriptions (`firmware/README.md`) to the Bank B `C87A` Asset Partition. Full `tools/build-firmware.sh rmk` now passes 100% end-to-end (`2a0d7efd…9160`).
- **Versioned stock extractor registry & local Asset Library (Issue #13, `ctrl87-flasher` `8c0a535`):**
  - Added `ctrl87-core::assets::extractor` (`StockExtractorProfile` trait, `ExtractorRegistry`, and built-in `Fw113Profile` extracting **Lighting Tables**, **Key Labels**, stock **Display Slots** `stock-eyes`/`stock-dino`/`stock-rain`, and optional legacy `0xFC000`/`0xFD000` custom picture/GIF).
  - Added `ctrl87-core::asset_library` (portable directory + versioned `manifest.json` + relative binary payloads, untouched 1 MiB **Stock Backup** saving, `backup_and_extract_from_device`, and clean non-1.13 warning + fallback to custom-only library or supplying a 1.13 firmware file).
  - Added 6 end-to-end `MockLoader` + temp-filesystem integration tests in `crates/ctrl87-core/tests/asset_library.rs` (`cargo test -p ctrl87-core -p ctrl87-cli`: 56 passed; `cargo clippy -p ctrl87-core -p ctrl87-cli --all-targets -- -D warnings`: clean).

## 2026-12-10 — VialRGB key-backlight support (M4)

- Implemented the core `vial-gui` `VialRGB` protocol (`VIALRGB_GET_INFO`, `VIALRGB_GET_MODE`, `VIALRGB_GET_SUPPORTED`,
  `VIALRGB_SET_MODE`, `CMD_VIA_LIGHTING_SAVE`) in a standalone `firmware/src/vialrgb.rs` module (7 host unit tests via
  `rustc --test`), wired into RMK 0.9's `CustomSetValue`/`CustomGetValue`/`CustomSave` stubs (`0x07`/`0x08`/`0x09`) via
  `ctrl87_rmk_lighting` in `firmware/patches/rmk-0.9.0.patch`, and switched `firmware/src/bin/rmk/vial.json` to
  `"lighting": "vialrgb"`.
- Mapped all 22 key backlight modes (`OFF`, 20 stock effects, and `CUST` on VialRGB ID `3` `Alphas Mods`, keeping ID `1`
  `Direct Control` reserved for future OpenRGB/SignalRGB streaming, tracked as `L6` in `docs/wishlist.md`).
- Extended `app::backlight::Zone` with continuous brightness (`0..=80`, matching `max_brightness = 0x50` 1:1) and
  arbitrary `(H, S)` HSV colour (preserving `rainbow` when `(H, S)` is unchanged), bumped the `C87L` settings record to
  format 4 (`278` B, backward compatible with formats 1–3), and enabled `STAT` (`Solid Color`) without Bank B **Lighting
  Tables**; the 5 Esc-side logo LEDs remain independent.
- Reclaimed ~2 KiB of Bank A XIP headroom (`__xip_end = 0x1306DBB8`, `1,096` B free) by trimming verbose bring-up
  diagnostics in `ble_command_rmk`, `radio_command_rmk`, `power::command_rmk`, and `cmd_crash` (wishlist `F2`).
- Verified with `tools/build-firmware.sh rmk` (full Unicorn emulator suite green, including format-4 byte-for-byte flash
  verification and format-1/2/3 legacy record decode; `check-xip` clean). Hardware test with desktop `vial-gui` pending
  user flash approval.

## 2026-12-11 (reconstructed 2026-12-13) — M4 0.56 and the Asset Partition flashed with `ctrl87-flasher`

- **The user flashed the keyboard with `ctrl87-flasher`.** This entry was written on 2026-12-13 from the flasher's
  backups in `~/Downloads/` (names are Unix times) and the console:
  - `ctrl87-stock-backup-1797016092.bin` (20:08, the Asset Library's Stock Backup) and `ctrl87-backup-1797016592.bin`
    (20:16) are identical (`1d724d98…`): bank A M4 0.54 (`2915273d…`), bank B vendor 1.13.
  - `ctrl87-backup-1797017325.bin` (20:28, `7a27f60b…`): bank A is byte for byte the release image
    `ctrl87-rmk-v0.56.0-rc.1-abin.bin` (`a3a0a958…77bd`), and bank B is still 1.13. Bank B (`0x78000`–`0xED000`) and
    the boot area are the same in these backups and in `flash-1.bin`.
  - So the Asset Partition was written after 20:28, and no backup held it until the 2026-12-13 dump below. Console on
    2026-12-13: `assets: bank B valid (36314 B, 5 display slot(s))`, `lighting: effect tables loaded from bank B asset
    partition`, `keymap crc 6aee5372`, `0` storage errors.
- **Consequence:** vendor firmware is no longer in flash, so bank A has no fallback, and `tools/vendor-loader.py` cannot
  reach the loader. [safety.md](safety.md#flash-contents-since-2026-12-11-no-vendor-firmware-on-the-keyboard) lists the
  ways back. The two flasher backups were copied to `~/Documents/ctrl87-backup/` (`SHA256SUMS` checked).

## 2026-12-13 — full flash backup of M4 0.56 + Asset Partition (`ctrl87 dump`)

- **With approval** (cable plugged straight into the PC), ctrl87-flasher 1.3.0's CLI ran `ctrl87 dump`. It entered the
  loader through our console, read the flash twice and compared the reads, then left the loader by rewriting the
  erased sector `0xED000` with `0xFF`. Saved as `~/Documents/ctrl87-backup/ctrl87-flash-20261213-rmk056-assets.bin`
  (SHA-256 `70b9b6dd0176d4ff48f56f5aa52a67fd595c597cc615e189b0e15030e2af75ec`). `ctrl87 status` read
  `M4 0.56.0 (RMK 0.9 + BLE)` afterwards.
- **Contents, compared with the 2026-12-11 20:28 backup:** the boot area and bank A are unchanged (bank A is still the
  release image byte for byte), and so is RMK's storage at `0x70000`–`0x78000`. Eleven 4 KiB sectors differ: the
  battery sector `0x6E000`, the settings sector `0x6F000`, and `0x78000`–`0x81000`, which holds the Asset Partition:
  `C87A`, format 1, 36 314 B (`0x8DDA`), SHA-256 `a5adbf4d…`, padded with `0xFF` to the end of its sector.
  `0xED000` is erased.
- **Finding:** `0x81000`–`0xCA000` still holds the vendor 1.13 bytes that were there before. The flasher writes only
  the sectors that differ, and the partition is shorter than the old image. This is harmless: `BINH` checks the
  `ABIN` magic at `0x78000`, which is now `C87A`, and our firmware reads only the length in the partition's header.
  Dumps of this flash therefore still contained vendor code. **Fixed in `ctrl87-flasher` v1.3.1** (`a6d714f`): Asset
  Partition writes now erase the rest of `0x78000`–`0xED000` after the pack.
- **Leftover erased on the keyboard (with approval, cable secured):** the same Asset Partition (36 314 B,
  `a5adbf4d…`, cut from the dump) was written back with the fixed CLI:
  `ctrl87 flash-assets <pack> --yes --backup-to …`. Its pre-write backup was identical to the dump above, so it was
  deleted. The plan was a single run, `0x081000..0x0ca000` (`0x49000` B). The partition's own sectors were already
  equal, so they were skipped. The flasher read back every written range (`verifying 100%`), and the keyboard came
  back as `M4 0.56.0` (`crash: start 108 crashes=0`). So no vendor application code is left in bank B. The vendor
  bootloader (`0x0`–`0x2000`) and the vendor KV store (`0xEE000`+) are still there, so dumps stay private.
  Inference: the current flash equals `ctrl87-flash-20261213-rmk056-assets.bin` with `0x81000`–`0xCA000` set to
  `0xFF`. No new dump was taken.

## 2026-12-13 — M4 0.56: a 2.4G wake from auto deep sleep feels instant

- **Observation (user):** on 2.4G with no cable, after a long pause, the first keypress registered immediately.
- **Console `crash` read afterwards (cable plugged in to the PC):** `crash record: start 106, the previous run asked
  for a reset after 600.148 s`. The run that took the keypress began with the auto deep-sleep reset (`deep=600s`). The
  cable went in at `580 s` uptime, before a second deep sleep could start. Radio counters for that run: `connects 1,
  requests 388` before the first connection, then `events 5650 ok 6 failed`, `latency mean 3732 us`, `link losses 0`.
- **Conclusion:** it was a real `AON +0x00 = 2` deep sleep. The cold boot plus the 2.4G reconnect are fast enough that
  RMK still sends the waking key, which it sees as pressed at start-up, to the dongle (inference: the boot-to-connect
  time was not measured). So whether a wake feels instant does not tell deep sleep from idle sleep. Use `crash`.

## 2026-12-13 18:05 — `LED81`→`LED82` chain break diagnosed and repaired

- **Multimeter diagnosis (confirmed, Uni-T UT131B; USB unplugged, switch off, `CON1` FPC disconnected, `JP1` `3V3`–`GND` verified `0.00 V`):**
  - **Pad pinout confirmed on working pair `LED80`–`LED81`** (silkscreen upright below each LED): top-right (`\` tick
    mark) = `GND` (beeps to `JP1` `GND`), bottom-left = `VDD` (`LED80` BL ↔ `LED81` BL beeps), top-left = `DOUT`,
    bottom-right = `DIN` (`LED80` TL ↔ `LED81` BR beeps).
  - **Fault confirmed at `LED82` (Spacebar):** `LED81` `DOUT` (TL) → `LED82` `DIN` (BR) was **open** (silent), while
    `LED82` `GND` (TR ↔ `JP1` `GND`) and `LED82` `VDD` (BL ↔ `LED81` BL) both had solid continuity. Short checks around
    the `JP1` `3V3`/`GND` gouge (`3V3`↔`GND`, `LED82` `DIN`↔`GND`, `LED82` `DIN`↔`3V3`) were all open.
- **Repair (confirmed):**
  - Soldered a single AWG30 silicone jumper wire from `LED81` `DOUT` (TL) to `LED82` `DIN` (BR) and verified continuity
    with no shorts to adjacent pads before reconnecting `CON1`.
  - After reconnecting `CON1` and powering on, the **16 × 12 dot-matrix display works again** (proving Spacebar `LED82`
    and the downstream bottom-row LEDs pass data cleanly through to the display; per-key backlight toggle `Fn+Backspace`
    not yet visually checked separately). Case reassembled.

## 2026-12-14 — Spontaneous deep-sleep wakes diagnosed to Row 5 (pin 30) via AON wake logging

- **Observation (user):** with lights left on after yesterday's display repair, the keyboard periodically turned on by
  itself every ~30 min while idle on battery, displayed `85%` / `84%` / `85%` battery, played animations, and slept
  again. Console boot log on plug-in showed `crash record: start 9, the previous run asked for a reset after 600.166 s`
  (`0` crashes/alerts), confirming clean `AON +0x00 = 2` deep-sleep wakes (`3979` vs `3982 mV` straddling the 84%/85%
  boundary in `battery::level()`).
- **Diagnostic logging (`firmware/src/crash.rs`, `firmware/src/console.rs`):**
  - Added a 4-boot `.noinit.wake` ring buffer (`[boot, AON +04, AON +08, AON +0C]`) written in `crash::start()` and
    appended as `; wakes: <boot>/<+04>/<+08>/<+0c>` to both the boot `crash record:` line and the `crash` console
    command (`__xip_end = 0x1306dfe0`, `32 B` free, `check-xip` 98/98 SRAM functions clean, all 22 emulator groups
    `rc=0`, flashed to bank A `0x2000`, `CRC-32 0x24619302`, SHA-256 `348d2131…58a58`).
- **Root cause confirmed on silicon:**
  - After unplugging and letting it wake spontaneously, `crash` reported:
    `crash record: start 17, the previous run asked for a reset after 600.194 s; wakes: e/2/0/40 f/2/0/40 10/2/0/40 11/2/0/40`.
  - All 4 wakes had `AON +04 = 0x2` (GPIO pin wake), `AON +08 = 0x0`, `AON +0C = 0x40` (`1 << 6` = **pin 30 = Matrix
    Row 5**, bottom row including Spacebar).
  - Likely physical cause (hypothesis, pending cleanup): uncleaned solder flux residue around yesterday's
    `LED81`→`LED82` (Spacebar) jumper bleeding the weak internal pull-up (`Pull::Mode3`) on pin 30 during deep sleep.

## 2026-12-16 — Post-cleaning ~0.5 s `AON +04 = 0x1` deep-sleep resets isolated; `deep=off` set as default

- **Observation:** after IPA cleaning around `LED81`/`LED82` on 2026-12-15 (~18:00–19:00, battery unplugged), `crash`
  reported `start 129`, `crashes=0`, `the previous run asked for a reset after 600.188 s`, and
  `wakes: 7e/1/0/0 7f/1/0/0 80/1/0/0 81/1/0/0` (`129 × 10 min ≈ 21.5 h`). Pin 30 (`+0C = 0x40`) no longer fired, but
  every deep-sleep entry woke immediately.
- **Isolation on silicon:**
  - Battery test (`power deep 15`, unplugged): LEDs turned off at 15 s and back on **~0.5 s** later (`82/1/0/0`).
  - USB test (`deepsleep 5`): `ttyACM0` down `1.55 s` (~0.53 s asleep + ~1.0 s USB boot), `83/1/0/0`.
  - Multimeter checks on `JP1` (unpowered): `3V3`–`GND` = `~0.7 MΩ` / `5.00 kΩ`; `RST`–`GND` = `1.47 MΩ` / `0.34 MΩ`
    (no shorts or leakage on either rail).
  - RAM-only probe test (`tools/xloader.py run`, `soc::deep_sleep(5, 0, 0, 0, 0)` with **all 24 GPIO wake pins
    disabled**, case open, battery unplugged): `ttyACM0` down `1.60 s`, `2/1/0/0` — **100 % ruling out** matrix pins,
    switches, LED cutouts, and VBUS pin 2.
  - Thorough toothbrush + IPA cleaning and warm-drying of `LED81`/`LED82` and `U2`/`C10`–`C19`: `deepsleep 5` still
    down `1.55 s`, `2/1/0/0` — ruling out flux/moisture leakage and pointing to a hardware/AON-regulator brownout
    ~0.5 s after entering `AON +0x00 = 2`.
- **Firmware workaround (`firmware/src/app/power.rs`, `firmware/src/app/mod.rs`):**
  - Changed `DEEP_IDLE_S` default from `600` to `0` (`deep=off`), reused `u32::parse`, dropped two unreachable
    `slow_tag` arms in RMK, and compacted `HELP_RMK` (`__xip_end = 0x1306dfb8`, `72 B` free, `check-xip` 98/98 clean,
    `14,764 B` stack headroom, all 7 unit tests and all 22 emulator groups passed).
  - Flashed to Bank A (`0x2000`, `0x6c000` B, `CRC-32 0xCDC20B86`, SHA-256 `083b6c35…42be2a`), verified on silicon:
    `power: auto slow=idle deep=0s`, `crash: start 3 crashes=0 alert=0`, `assets: bank B valid`, `keymap crc 6aee5372`,
    `0` storage errors, `battery: 3947 mV, 81%, charging`.

## 2026-12-18 — Couch 2.4 GHz lag & AFH thrashing diagnosed; M4 0.56.2 (`synth_settle_us = 300 µs`, calmer AFH)

- **Diagnosis on silicon (M4 0.56.1, dongle on front/top PC USB ~10 cm from MX Master dongle):**
  - On top of the PC case (4.4 h idle): `155,226 ok / 5 failed` (`0.003 %`), `0.38` retries/event, `0` link losses.
  - At the couch with default `synth_gate` (`80 µs`, ~7 min, `0` key reports): `4,159 ok / 134 failed` (**`3.12 %`**),
    **`2.42` retries/event** across every channel, and **11 AFH connects** (~1 disconnect/reconnect every 38 s; even
    `1/15` failed on `ch 64` and `2/15` on `ch 20`/`ch 44` triggered `wide` probes, each switch taking ~40 connect
    requests ≈ 120+ ms dead air).
  - RAM-only A/B test at the couch with `radio synth off` (2.2 min, 1,300 typed reports): pre-probe dropped to
    **`1.19 %` fail** (`10/837`), `1.98 ms` mean / `111 ms` max latency; then `ch 8 (2/15)` triggered a `wide` probe
    that jumped fail to `3.10 %`, retries 4.3× (`+2,034` in 32 s), and max latency to `216 ms`. User: typing felt very
    good, no lag or double presses.
  - RAM-only A/B test at the couch with `radio synth 300` (2.1 min, 2,514 typed reports): during the `wide` probe
    (426 reports), fail spiked to `10.61 %` (`+6,770` retries, `258 ms` max latency); once settled on `12 20 28 36`,
    **1,670 typed reports** ran at **`0.34 %` fail (`2/590`)**, **`0.35` retries/packet**, and **`1.77 ms` mean
    latency** while keeping the ~6.5 mA `synth_gate` idle savings.
- **Fix in M4 0.56.2 (`firmware/src/radio.rs`, `firmware/src/afh.rs`, `firmware/src/bin/rmk/main.rs`):**
  - Raised default `synth_settle_us` from `80` → **`300 µs`**.
  - Tightened `afh.rs` triggers (`ch_bad`: `events >= 30`, `15 %` fail or score `>= 200`, fast-fail `6/12`; `win_bad`:
    `events >= 120`, `10 %` fail or score `>= 150`), raised cooldowns (`180 s` / `300 s`, `EMERGENCY_FLOOR_MS = 30 s`),
    and split idle gating so `WantProbe` requires **`8 s`** of typing idle (`IDLE_PROBE_MS = 8_000`, never forcing a
    15 s `wide` probe mid-typing) while `WantApply` leaves `wide` promptly (`1.5 s` / `300 ms` after `10 s`).
  - Verified offline (`tools/build-firmware.sh rmk`: 7/7 `vialrgb` tests, `check-xip` 98/98 clean, `__xip_end =
    0x1306df8c` with `116 B` free, `14,764 B` stack headroom, all 24/24 emulator groups exit `0` including
    `emu-rmk-group-radio` and 92,040-write `compare-radio`).
  - Flashed to Bank A (`0x2000`, `0x6c000` B, `CRC-32 0x0B16D869`, SHA-256 `8b61562a…fd5b9d73`, log
    `work/xloader/20261218-175544-write.txt`, verify OK). Booted cleanly on silicon: `M4 0.56.2 (RMK 0.9 + BLE)`,
    `stack 14764/57404 free`, `assets: bank B valid`, `keymap crc 6aee5372`, `0` storage errors, `radio: connected`
    (`5 ok / 0 failed`).

## 2026-12-20 — 2.4 GHz `synth_gate` burst/typing holds, `last_tx` anchor fix, `EVENT_TRIES = 96/115`, and AFH severe escape (`1.0.0`)

- **Baseline on silicon (M4 0.58.0, ~60.3 min couch session, `7,374` key reports, `battery 3995 mV`):**
  - `35,611 ok / 590 failed` (**`1.63 %`** fail), `1.37` retries/pkt, `306` at events / `7,068` between (`4.15 %` at
    events), `5` AFH probes, `0` link losses, `4.63 ms` mean / **`458.4 ms` max** latency. Best settled stretch (`12 20
    32`, 36 min): `21,521 ok / 254 failed` (`1.17 %`), `~4.2 ms` mean / `458.4 ms` max.
  - Root causes found in `firmware/src/radio.rs` and `firmware/src/srf.rs`:
    1. `Radio::rx_poll()` called `clock_gate()` after every failed RX, releasing `synth_hold` and forcing a `300 µs`
       cold synth settle on every retry (`~610 µs`/try instead of `~300 µs`/try).
    2. `Device::exchange_pipe()` stamped `self.last_tx = radio::timer()` *before* `tx_start()`'s `synth_settle_us` wait,
       anchoring `next_event` `300 µs` early on try 2+ (`550 µs` after the dongle's hop — right at the edge of the
       `227–556 µs` dead zone).
- **Iterative silicon tuning at the couch (all with `power: auto slow=idle deep=0s`):**
  - **M4 0.58.1** (`synth_keep_burst` across retries, `synth_keep_typing` `2 s` hold after keypress, post-settle
    `last_tx` from `Radio::tx_start()`, `synth_settle_us = 450 µs`, `radio synth 0..=1000`): `~12.6 min`, `1,922`
    reports — max latency halved (`458 ms` → `214.5 ms`) and typing felt noticeably better, but halving per-retry time
    (`610 → 300 µs`) shrank `EVENT_TRIES = 48/60` from `~29/37 ms` to `~14/18 ms`, raising event fail rate to `4.73 %`
    (`7,176 ok / 356 failed`, `4` AFH probes).
  - **M4 0.58.2** (`EVENT_TRIES = 96`, `EVENT_TRIES_REPORT = 115` → restores `~29/35 ms` fade window with 2× retry
    density): `~9 min`, `1,571` reports — initial stretch dropped to **`0.06 %` fail (`1/1,560`)**, both 18-ch `wide`
    probes ran at **`0.00 %` fail (`0/148`)**, and typing felt as good as wired. Exposed two AFH mismatches:
    `ch 12 (1/30)` triggered a probe on retry score alone, and landing on Wi-Fi-heavy `16 40 52 64` sat at `9.93 %` fail
    until a link loss (`1.9 s` max latency).
  - **M4 0.58.3** (`afh.rs`: require `failed >= 3 && base_score() >= 300` for `ch_bad` and `tot_fail >= 6 &&
    overall_score >= 250` for `win_bad`; lower `severe` bypass to `>= 20 %` per-channel / `>= 12.5 %` overall): inherited
    the saved `16 40 52 64` map from flash and hit `window degraded (20/23 failed)` immediately, exposing that `WantProbe`
    still waited `IDLE_PROBE_MS = 8_000` even on severe degradation (every test keypress reset `idle_ms`).
  - **M4 0.58.4** (`afh.rs`: `severe_probe` fast escape — `IDLE_SEVERE_PROBE_MS = 1_500`, `MAX_WAIT_SEVERE_PROBE_MS =
    5_000` with `300 ms` urgent pause for severe degradation and `LinkLost`; mild degradation keeps `8 s` idle gate):
    **`~14.6 min`, `4,636` typed reports** (`211` at events, `4,425` between, `0` replaced): **`8,307 ok / 16 failed`
    (`0.19 %` fail — 8.6× reduction vs 0.58.0)**, **`0` AFH probes**, **`0` link losses**, **`5.38 ms` mean / `214.7 ms`
    max** latency, `battery 4019 mV` (`120,862` sleeps). User: felt great, no lag at all.
- **Release `1.0.0` (`v1.0.0`):**
  - Simplified `VERSION` in `firmware/src/bin/rmk/main.rs` to bare semver `"1.0.0"` (dropping `M4` and `(RMK 0.9 + BLE)`),
    and updated `tools/release-manifest.py` + `tools/test-release-manifest.py` to accept both bare `<major.minor.patch>`
    and legacy `M4 <major.minor.patch>`.
- **`1.0.1` — AFH burst-stall escalation & safe map-switch abort (diagnosed on silicon, 2026-12-20 13:52):**
  - **Observed on `1.0.0` (~9 min 16 s wireless session, `4,980 ok / 217 failed`, `0` link losses, `0` crashes):**
    1. After the first `wide` probe selected Wi-Fi-overlapping `12 24 36 64` (`prev 247 -> new 0`), a `~7.6 min` stretch
       (`4,355 ok / 199 failed`, `4.37 %` fail, ~`6.2` retries/ok-event) hit a typing stall with **`229.8 ms` mean /
       `811.1 ms` max latency** and **`35` replaced reports** (`4` at events, `145` between). Because `ch 64` reached
       only `5/30` failed (`< 6`), `severe` in `afh.rs` stayed `false` and AFH waited the full `IDLE_PROBE_MS = 8 s`.
    2. When `afh: ch 64 degraded (5/30 failed), probing wide` finally fired, `connects 4` took **`707` connect requests**
       (`83 -> 790`, ~`956 ms` blackout vs `38–40` requests / ~`54 ms` normally). Root cause in `firmware/src/srf.rs`:
       `switch_channel_map()` set `closing = now + CLOSE_LIMIT_US` (`300 ms`), and on timeout without
       `OP_DISCONNECT_RESPONSE` `poll()` unconditionally jumped to `State::Connecting` on ch 4 while the dongle was still
       connected, forcing the keyboard to wait out the dongle's `LINK_LOST_EVENTS = 16` (`1.0–1.6 s`) timeout.
  - **Fix (`1.0.1`, flashed to Bank A `CRC-32 0xD516895F`, SHA-256 `4f5f6353…ea80fc56`):**
    - `firmware/src/srf.rs`: abort a `pending_map` switch instead of unilaterally disconnecting if `CLOSE_LIMIT_US`
      elapses without `OP_DISCONNECT_RESPONSE` (once `!self.in_event`, clearing any in-flight `Packet::Disconnect`), or
      immediately in `Device::queue()` if a keyboard/consumer report arrives before `OP_DISCONNECT_REQUEST` is in flight.
    - `firmware/src/afh.rs` + `firmware/src/app/link.rs`: track `consec_failed` in `Monitoring` and `WantProbe`;
      `>= 4` consecutive failed events (`SEVERE_CONSEC_FAILED`, ~`400 ms` stall) trigger or upgrade to `severe_probe`
      (`Reason::BurstStall`). Revert `EnteringProbe -> WantProbe` and `Applying -> WantApply` immediately when
      `ctx.connected && !ctx.switching` (aborted switch). Added 3 host unit tests (`8/8` passing).
- **`1.0.2` — remove AFH retry-score churn and mid-typing probe disconnects (diagnosed on `1.0.1`, 2026-12-20 14:15):**
  - **Observed on `1.0.1` (~7.7 min wireless, `4,069 ok / 88 failed`, `0` link losses, `0` crashes):**
    - `1.0.1`'s safe map-switch abort eliminated the `707`-request blackout: every reconnect (`connects 1 -> 7`) took
      `38–41` requests (~`54 ms`), including a clean abort-and-retry on `connects 6`.
    - However, high cold-wake idle retries (~`9.4`/ok-event while idle vs `1.6` retries/pkt while typing warm on `8 16
      24 72` at `2.18 ms` mean latency) inflated `base_score >= 300` on `ch 24` (`6/43` failed = `14.0 %`) and pushed
      AFH off the clean `12 24 36 72` map (`0.60 %` fail, `5.1 ms` mean, `0` replaced) onto Wi-Fi-heavy `16 40 48 64`
      (`4.64 %` fail, `801.9 ms` max latency, `35` replaced reports).
  - **Fix (`1.0.2`, flashed to Bank A `CRC-32 0xEE57DBF0`, SHA-256 `8cab1233…963602e2`):**
    - `firmware/src/afh.rs`: drop retry-score triggers (`base_score >= 300`, `overall_score >= 250`) from `ch_bad` and
      `win_bad` so AFH probes only on actual event failure rates; restore `IDLE_PROBE_MS = 8 s` for all probes (no
      `1.5 s` / `300 ms` mid-typing probe disconnects), keeping cooldown bypass for severe degradation / `BurstStall`
      and `1.0.1`'s safe map-switch abort. Updated AFH host unit tests (`4/4` passing).
- **`1.0.3` — revert `synth_keep_burst`/`synth_keep_typing` and `EVENT_TRIES = 96/115` back to `0.58.0` radio baseline (2026-12-20 15:05):**
  - **Observed on `1.0.2` (~20.6 min wireless, `11,396 ok / 256 failed`, `1,525` reports, `0` crashes):**
    - Stretch 1 (`8 16 24 72`, 9.6 min, `1.54 %` fail) still hit ~`6.0` retries/ok-event and an `813.8 ms` stall;
      Stretch 3 (`8 16 28 56`, 9.2 min, `2.94 %` fail, `1,101` reports) hit **`1` link loss** (`1,704.6 ms` max
      latency, `7` replaced, visible key-repeat while typing).
    - Across `1.0.0`, `1.0.1`, and `1.0.2`, four different channel maps all exhibited `802–814 ms` stalls (and now a
      `1.7 s` link loss) with `6–14` retries/ok-event, whereas `0.58.0` ran 60.3 min / `7,374` reports with `0` link
      losses, `1.37` retries/pkt, and `458 ms` max. Hypothesis: holding `synth_hold(true)` continuously across retries
      and `2 s` typing bursts skips the per-retry `synth_hold(false) -> true` VCO re-lock that `0.58.0` performed.
  - **Fix (`1.0.3`, flashed to Bank A `CRC-32 0x9FB9AE63`, SHA-256 `6c4ab53f…e3cd5261`):**
    - Reverted `firmware/src/radio.rs`, `firmware/src/srf.rs`, `firmware/src/app/link.rs`, and
      `firmware/link/sram-common.x` to `0.58.0` radio gating (`synth_settle_us = 300`, `EVENT_TRIES = 48/60`, no
      `synth_keep_burst`/`synth_keep_typing`), keeping post-settle `last_tx`, safe `switch_channel_map` abort, and
      failure-rate-only `8 s` idle-gated AFH.
  - **Confirmed on silicon (`1.0.3`, ~15 min wireless, `2,586` reports, `8,526 ok / 521 failed`, `0` crashes):**
    - **`0` replaced reports**, **`0` link losses**, **`0` engine timeouts**, max latency **`377.8 ms`** overall
      (`5.9 ms` mean / `82.8 ms` max on `8 16 28 76`, `1.87 %` fail, ~`1.02` retries/ok-pkt vs `6–14` on `1.0.0`–`1.0.2`).
    - All 10 AFH reconnects (`connects 1 -> 11`) completed in **`33–35` requests** (~`46 ms`). Tagged and pushed as
      `v1.0.3`.

## 2026-12-21

- **`1.0.4` — sub-100 ms SmartRF interval silicon tests, AFH tuning, and drop-oldest console logging:**
  - **Sub-100 ms `INTERVAL_US` (`25 ms` and `50 ms`) tested and reverted (`11:41–13:12`):**
    - Confirmed statically (`work/out/d105-pair-st.txt`, `d105-llhost.txt`) that dongle 1.05 accepts arbitrary `u32`
      `INTERVAL_US` values, and both `25 ms` and `50 ms` passed `tools/emu-vendor.py --srf-host-fw 105`.
    - On real dongle 1.05 silicon (`work/console/2026-12-21.txt` `12:19`, `12:32`, `12:40`), both `25 ms` and `50 ms`
      suffered 6–7 link losses in ~30 s (in the emulator, retries complete in ~20 µs vs ~1.05 ms on silicon with
      `synth_gate` + executor yields, masking retry-window overrun and 1-hop phase lock). Reverted to `100 ms`.
    - Committed surviving fixes as `0d96b32`: 4–6 clean channel AFH bitmask picker (`>= 8 MHz` spacing), `fail_shift_us`
      cap (`MAX_EVENT_SPAN_US = INTERVAL_US / 2`) + unit test, and `15 s -> 1 s` urgent `WantProbe` fallback.
  - **Console log preservation (`f1c2e3a`, flashed `15:16`):**
    - Made `console::log` drop-oldest instead of drop-newest so long wireless sessions keep the latest tail, and added
      final `radio: stats` to `info` when the radio is off.
  - **AFH `wide`-probe typing lag diagnosed (`18:48`, ~3.5 h session, `68,250 ok / 1,794 failed`, `0` link losses):**
    - First `~1h 52m` of radio time (`connects 1 -> 41`) held `2.15 %` fail, `0` replaced, `15.2 ms` mean / `440.4 ms`
      max. In the final ~4 min (`connects 41 -> 49`), 4 back-to-back probes fired via `severe` cooldown bypass
      (`s.failed >= 6 && >= 20 %` triggered probes even at `3.9–4.8 %` overall fail).
    - During active typing on `47 -> 48` (`16 28 40 52`, `24.3 %` fail, `37.7 ms` stretch mean), `0d96b32`'s urgent
      probe switched onto `wide` (`48 -> 49`), which failed **`41.3 %`** (`94.5 ms` stretch mean, **`574.3 ms`** max,
      **`2` replaced reports**) and stayed on `wide` for `18.9 s` (`4.1 s` past `PROBE_EVENTS = 148`) waiting for
      `IDLE_APPLY_MS = 1,500 ms`. Across every stretch that day, `wide` had 2×–4× higher loss than the map it left.
  - **Fix (flashed to Bank A `CRC-32 0x6530E8AA`, SHA-256 `6ec527a8…`, pending live verification):**
    - `firmware/src/afh.rs`: restrict urgent mid-typing `severe_probe` to `BurstStall` / `LinkLost` only; remove
      single-channel `s.failed >= 6 && >= 20 %` from `severe` cooldown bypass; cut `WantApply` waits to `300 ms` /
      `2,000 ms` / `100 ms`; shorten urgent mid-typing probes to `URGENT_PROBE_EVENTS = 74` (~7.4 s, ≥4 samples/ch)
      while keeping `148` for idle probes. Bank A XIP: `92 B` free before `0x1306e000`.

## 2026-12-22 – 2.4 GHz `AA C0` console tunnel, Bank A `.bss` headroom, and solid-colour mono display (M4 `1.1.0`)

- **2.4 GHz `AA C0` console tunnel (confirmed on stock dongle `0x0102` + `ctrl87-flasher` `1.7.0`):**
  - Widened `srf::VENDOR_LEN` from `10` to `32` bytes (`Device::tx` `[u8; 33]`), leaving `AA 10`/`11`/`30` battery
    queries intact.
  - Added stop-and-wait chunked console framing on `AA C0` (`[0xAA, 0xC0, seq, flags_len, payload[0..28]]`, flags
    `0x20` END, `0x40` RESET, `0x80` ACK) in `firmware/src/console.rs` and `firmware/src/app/link.rs`, capturing
    console output in a 1024 B buffer without blocking on USB CDC-ACM.
  - Verified live over 2.4 GHz with `ctrl87-flasher` (live configuration, display/lighting control, and firmware info
    work wirelessly through the unmodified stock dongle `36b0:2002`; flashing remains USB-only).
  - Re-confirmed the stock `0x0102` dongle `gp+168` IN-busy hang (2026-11-17): unplugging/replugging the dongle
    clears it immediately.
- **Bank A XIP headroom (+3.1 KiB reclaimed):**
  - Moved `app::link::LINK` (`~3.1 KiB`) from `.data` to `.bss` via `zeroed()`/`init_defaults()` in `radio.rs`,
    `afh.rs`, `srf.rs`, and `app/link.rs` (removing niche `Option` discriminants in `srf::Device`). Default `diag-all`
    links with **392 B free** before `0x1306E000`.
- **Non-rainbow monochrome display fix (`firmware/src/app/dotmatrix.rs`):**
  - Removed the static `effects::breath((4 * r) % 127)` mask in `draw_mono` (which left rows 0–9 dark and froze only
    the bottom two rows when rainbow was disabled on `FLAG_MONO_GRADIENT` slots like Slot 1 Blinking Eyes). Non-rainbow
    monochrome slots now render in solid fixed colour across all rows.

## 2026-12-22 (cont.) – Live 16-band audio spectrum overlay (`display spec` / `AA C1`) and procedural APNG generator (M4 `1.2.0`)

- **Live audio spectrum overlay (`firmware/src/app/dotmatrix.rs`, `firmware/src/app/link.rs`):** Added a 16-column
  live spectrum renderer (`0..=96` per column = 12 rows × 8 brightness sub-levels, on-device peak-hold with 120 ms
  decay, 3 styles: `0` VU green/yellow/red, `1` active display colour/rainbow, `2` synthwave cyan/magenta/pink, and
  automatic 2 s idle timeout back to the active Bank B slot). Driven over USB CDC-ACM (`display spec <0-2> <32hex>` /
  `display spec off`) or fire-and-forget 2.4 GHz dongle vendor HID reports (`[0xAA, 0xC1, style, flags, bars[0..16]]`).
- **Default diagnostic feature (`firmware/Cargo.toml`):** Changed default from `diag-all` to `diag-logs` (keeps boot/status
  logs required by the emulator suite and hardware `.noinit` trap capture while leaving 296 B free before `0x1306E000`).
- **Host tools:** Added `tools/gen-animations.py` (stdlib-only 16 × 12 APNG loops: campfire, plasma, lava-lamp, snow,
  aquarium) and `tools/c87-spectrum.py` (stdlib-only PipeWire/PulseAudio 1024-pt FFT daemon with USB, 2.4 GHz, and
  terminal ANSI preview modes). Confirmed on real hardware (Bank A flash + live 30 fps USB streaming across all 3 styles).

## Open questions

Highest priority first:

0. **The `flash` command's one-off fault on return into XIP (2026-11-27 22:47):** did not reproduce on M4 0.11 (resync
   on or off) or across 900 targeted cold-XIP / 32-byte-boundary runs on M4 0.13 (2026-11-28). M4 0.13 now uses fw
   1.13's confirmed `0xA1001084 & 8` disable handshake (`ver 0x30300` confirmed on silicon) plus `read(SSIENR)` +
   `fence` on re-enable, and drops `resync_xip`. Watch in daily use; reopen if any XIP access fault recurs.
1. **M3 works as a daily keyboard over USB** (2026-11-13), including F5–F9, the Fn layer and remote wake-up (0.4). **M4
   (RMK 0.9 with Vial) runs on the keyboard** (2026-11-14), with remote wake-up, the Esc loader entry and Vial editing
   tested, and it works in the PC's BIOS/UEFI set-up. Still to test: the full-speed fallback (needs a USB 1.1 hub), and whether the battery charges under our
   firmware. **M4 0.2 stores the keymap in flash** (2026-11-14 01:18; a Vial change survived a replug), and **M4 0.3 runs
   its event and start-up code from XIP** (01:56); the stack margin went from about 5 KB to 34 KB. **M4 0.4 runs on the
   keyboard** (08:23): RMK's own storage keeps keymap and tap dance across a restart; XIP costs about 3 % of the loop.
   RMK's `BUILD_HASH` is fixed at `0x308d1ad9` by our patch since 2026-11-15. Open: whether boot mode survives `RST`; what powers the SoC in
   each position of the power switch (a replug restarted it on 2026-11-13 and 2026-11-14 night; with the switch on, it
   did not, 2026-11-14 08:33; with USB out, switching off restarted it, 2026-11-14 13:14, while on 2026-11-12 keys
   still reached the dongle with the switch off).
2. **Key matrix, the rest:** the `kscan` register layout is decoded statically (2026-11-15, init values, DMA events,
   interrupt 45) and the block is M3's scan since 0.18 (2026-11-16): events are toggles, the row words come, a byte
   is reported within one polling pass, `+0x38` is the row-word period. Open: the timing fields `+0x08`–`+0x14` and
   the other `+0x18` bits, which lines it drives, whether it holds an event back after the contact closes (needs a
   logic analyser). Also open: whether row 6 and key indices 112–114 are used; the unit of the
   vendor's time function `0x30006EF4` (the debounce tick). The vendor functions in layer 1 (`0x50` entries) are not
   decoded, apart from `0x34`–`0x38` (Fn+1–5: work mode, 2026-11-15) and `0x4F`/`0x50` (tilt motor).
3. **Flash:** ~~the JEDEC ID~~ `85 60 14`, Puya P25Q80L, 1 MiB (2026-11-14). The original write-protect state is unknown
   (`download` clears the protect bits, non-volatile; SR1 reads `00` now).
4. **USB:** the meaning of `0xB220000C` = `0x47` and of GCCFG bit 23 on this core; the FIFO RAM size (`GHWCFG3`).
5. **Peripherals:** the per-key LED data format on the IODMA stream, the display interface (maybe the same LED stream), the
   UARTs (clock IDs 8/9?) and their pads, the block at `0xB0C00000`, and what the SAR ADC's analog bits at
   `0xB5000038`–`0x44` and `+0x238`–`+0x270` mean (2026-11-15: `0xB5000000` belongs to the battery ADC).
6. **Chip identity:** the exact NationalChip part. The family is Sagitta = GX831x (confirmed 2026-11-14, strings in the dongle's
   flash); GX8312B for the keyboard is a hypothesis. Read the package marking.
7. **Wishlist-driven hardware questions** (see [wishlist.md](wishlist.md)):
   - Charger IC (is `U5` `LP5314` the charger?). Can the SoC enable or disable charging? (Status: pin 2 = USB power,
     pin 25 low = full, supported by observation 2026-11-15.)
   - Battery voltage sensing: SAR ADC input 8 works on silicon; with the cable out it reads the cell (4124 mV, full),
     with USB in a power-path node (about 4.45–4.65 V), 2026-11-15
     ([hardware.md](hardware.md#on-silicon-m3-010-2026-11-15-1132-cable-in)). Open: the 1/4 scale against a voltmeter,
     and the M3 0.10 loop-rate drop (27 660 against 31 530 passes/s). fw 1.13 reads no NTC; is the `N` pin wired only
     to the charger?
   - CC pull-down resistors on the USB-C port.
   - Tilt mechanism: answered 2026-11-17 by the user: one motor (left piston), no end stop, no sensor; the motor stalls
     at the end of travel. Open: which pin raises it, the travel times up and down, the current (stall included).
   - The display driver and bus, the per-key LED type, and how the Esc LED is driven.
   - Radio: can BLE and 2.4 GHz be driven without the vendor's proprietary stacks? (2026-11-14: SmartRF 2.4 GHz is
     working on silicon since M3 0.8/M4 0.7. 2026-12-01: RivieraWaves BLE clock `0xB06000C0 = 0xF96000A1`, IRQ 53,
     SRAM exchange-memory base `0xB40002B4`, RF init, and EM layout decoded from fw 1.13. Next: Phase 2 silicon probe
     of `IP_VERSION`/`BLE_VERSION` and minimal `ADV_IND` advertising beacon.)
8. **Dongle:** answered on 2026-11-14: the installed firmware (`0x0102`, bank A) has the `0xF0` command; its ROM is
   `a700:0002` "Sagitta"; the flash is 256 KiB; a replug clears boot mode 3; `/srf/pair_info` is in the KV store at
   `0x3E000`; the part is P25Q21U or GT25Q20D; the read past the end is stage 2's doing; a sector write and restore work
   and the dongle boots afterwards (09:51–10:11). Open: which of the two parts; whether a bank-A write (our own firmware)
   can keep a way back into the loader, since the dongle has no `BOOT` pad. Answered at 10:43: the RAM probe runs on the
   dongle through the loader without a flash write; its mask ROM equals the keyboard's. Open: why the ROM's USB works
   with pinmux 0 on pins 22/23 and PHY `0x88`; the dongle's radio bring-up from RAM. Since the late morning: the RF init, the radio
   clock and the SmartRF addressing are decoded, and the pairing base address is `0xF5D7F4F2`, the same on every device.
   Open: the packet format, hopping, the pairing exchange. Answered at 12:37 (probe 0.3 on the dongle): `pair_info`
   holds the keyboard's address, then the dongle's own (`0xED31AC4A`, from its eFuse); the radio start runs on the
   dongle's silicon without timeouts. Since the afternoon: the link layer is decoded (packet types, connect and pair
   exchanges, connection address `0xAFA0CFA9`, BLE CSA #1 hopping), and the keyboard's fw 1.13 keeps a connection with
   a modelled dongle in the emulator. Since 13:17 the keyboard's connect request has been received on air (timer = 1 µs,
   status bits, CRC register confirmed), and since 13:47 the keyboard connects to probe 0.6 acting as the dongle (PID
   rule answered, key reports seen). Since 14:25: the latency through the real dongle is explained (it listens between
   events, where the keyboard sends its reports; probe 0.7 does too, offline), and the dongle's answer payloads are
   decoded (host to keyboard data from its USB task). Open: whitening, how the dongle adapts the channel map, channel
   68's errors, what restarts the keyboard's connect requests after its 20 s window. **Since the afternoon our keyboard
   firmware has the device role** (M3 0.7, offline): in the emulator it connects to the modelled dongle, sends reports
   between events and reconnects after a link loss. Its two radio starts equal the vendor's write for write. **Since
   15:30 it runs on the keyboard and connects to the real dongle** (answer turnaround and cache instructions work), but
   it drifts out of sync about every 8 s. Found statically since: no re-anchoring of events and PID reuse. **M3 0.8
   fixes both, and since 2026-11-15 05:57 holds the link on the keyboard** (205 events answered, 0 failed, no link
   loss in about 20 s); `0xA0200094` latches the transmit start (confirmed); the engine timer is −17 ppm against USB
   frames. **Since 05:58 the user types through the dongle** (1318 reports, 0 failed events, latency mean 274 µs,
   subjectively as good as the factory firmware). **Answered 06:39–06:50 (M3 0.9 on the keyboard):** the radio starts
   by itself, Fn+4/Fn+5 and media keys work; the never-answered first try was the dongle's PID lag (it answers a new
   packet with the previous PID; accepted since `2d74ba4`). Open: distance; why one more packet after the dongle's
   event is lost in about 37–40 % of events (`0x0102` and 1.05 alike, at any timing; hypothesis: the first one is not
   heard at all, and 1.05 then drops the next with its aborted flag; 2026-11-23); what the dongle does with held keys
   on a link loss, what its transport event 9 after a disconnect does, the vendor's long press on Fn+1–4 (pairing?),
   and whether pin 2 is USB power (a pulled cable already shows as a USB suspend, 2026-11-15; pin 2 would tell it from
   a suspended host).
9. **Battery life** (picked up again 2026-11-25): run C (2026-11-16 18:42–2026-11-17 05:22) showed that 99 % `wfi`
   instead of 65 % did not lower the idle drain (about 20–80 mA, a rough inference from −4 mV/h on 8000 mAh); on
   2026-11-25, −1.0 mV/h at 4.01 V over 17 h (very roughly 8–15 mA, inference from a generic Li-ion curve). The
   `kscan` block and the flash controller on the PLL are probably a few % each at most (inference). The candidates:
   - **fw 1.13's `AON +0x00 = 2` power-down is for long-idle sleep (not 100 ms SmartRF intervals)** (confirmed statically
     2026-11-25 19:50, [hardware.md](hardware.md#idle-power-down-with-sram-kept-fw-113-static-2026-11-25)): `srf` holds
     its wake lock for the whole time SmartRF is connected (event 7) and only releases it on `DISCONNECTED` (event 11)
     after the keyboard's idle timeout calls `User_24G_Mode_Disable` (`0x1301B4DE`). Step (a) in M3 0.45 (`radio gate
     on` + `power slow idle`) already drops to 24 MHz, PLL off, and voltage level 6 between connected 100 ms intervals;
     step (b) (`AON +0x00 = 2` + SRAM warm-wake via `0xB071002C` + pin wake) fits long-idle disconnect/sleep (minutes of
     inactivity, waking on keypress to reconnect).
   - **The radio block between events (measured 2026-12-07):** `radio gate` saves `~1.0 mA`, and releasing `synth_hold`
     (`0xB4040080/0x94/0x84 = 0`) in `Radio::clock_gate()` and `Radio::stop()` (M4 0.47) saves **`~6.0–6.9 mA`**, bringing
     2.4 GHz `slow=volt` (`19.1 mA` on Option A) within `0.34 mA` of BLE (`18.8 mA`).
   - **The matrix in sleep (measured 2026-12-07):** `kscan` + its 8 MHz clock draw only **`0.28 mA`** total; slowing it
     or switching to the ~65 kHz clock saves `≤ 0.10 mA`.
   - **Sleep stages (measured 2026-12-07, Option A, 100 % full):** `30.3 mA` awake → `24.9 mA` (`WFI`) → `19.8 mA`
     (`24 MHz`) → `18.6 mA` (`PLL off`) → `18.1 mA` (`lowV`, `−12.2 mA` total).
   - **Open:** measure the true **Option B** (dumb charger, no active USB host) floor on M4 0.47 (to separate the active
     USB HS PHY draw from the remaining `18.1 mA`), and compare against vendor fw 1.13 to decide whether `AON +0x00 = 2`
     long-idle deep sleep is worthwhile.
