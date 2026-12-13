# Safety and recovery

## Current status: verified way back through the ROM loader (sector-level write and restore tested 2026-11-13)

### Flash contents since 2026-12-11: no vendor firmware on the keyboard

On 2026-12-11 the user flashed with `ctrl87-flasher`: bank A got M4 0.56.0 (`v0.56.0-rc.1`, `a3a0a958…77bd`), and
bank B got the **Asset Partition** (`C87A`, 36 314 B, 5 display slots), replacing vendor 1.13
([ADR 0001](adr/0001-bank-b-asset-partition.md)). Confirmed on 2026-12-13: our firmware's start-up log reports
`M4 0.56.0` and `assets: bank B valid (36314 B, 5 display slot(s))`, and the flasher's last backup before the bank B
write holds the release image byte for byte in bank A. Consequences:

- **No fallback bank.** `BINH` boots only an `ABIN` bank, and the Asset Partition is not one. If bank A fails its CRCs
  (an erased first sector, a half-written image), the bootloader hangs. Before, it booted vendor 1.13 from bank B,
  whose HID command `0xF0` (`tools/vendor-loader.py`) reached the ROM loader without opening the case.
- **An interrupted bank A write**, by `ctrl87-flasher` or `xloader.py`, therefore needs care. Do not switch the
  keyboard off and do not tap `RST`: stage 2 has not cleared boot mode 3 yet, and the battery keeps the SoC in the ROM
  loader. Reconnect the cable and run the same command again (`ctrl87-flasher` prints this advice too). Whether the ROM
  loader takes a new session after a lost one, without a reset, is untested (hypothesis). If it does not, a reset
  restarts the loader while boot mode 3 is set. Without our firmware, the only reset is `JP1` `RST`, so the case must
  be opened. A power cut clears boot mode 3, and the bootloader then hangs on the bad bank A. After that only
  `JP1` `BOOT` + `RST` helps.
- **The clip-free ways in still work while our firmware runs:** the console `loader` command, and Esc held at
  start-up (1.5 s). `tools/vendor-loader.py` needs vendor firmware, so it works only after a restore.
- **Ways back** (each write needs approval, a secured cable, and a read-back verify):
  - To the current state (M4 0.56 + Asset Partition): `ctrl87-flash-20261213-rmk056-assets.bin` (`70b9b6dd…75ec`,
    `ctrl87 dump` 2026-12-13). Since then only the leftover vendor bytes at `0x81000`–`0xCA000` were erased
    (analysis-log.md 2026-12-13); a restore of this file would put them back, which is harmless.
  - To the state right before the bank B write (M4 0.56 + vendor 1.13 in bank B): `ctrl87 restore` with
    `ctrl87-flash-20261211-2028-rmk056.bin` (`7a27f60b…9334`).
  - To M4 0.54 + vendor 1.13 in bank B: `ctrl87-flash-20261211-2016-rmk054.bin` (`1d724d98…5f02`). This file is
    identical to the Asset Library's Stock Backup `ctrl87-stock-backup-1797016092.bin`.
  - To the original vendor state: `work/xloader/flash-1.bin` (`a569e3d7…`).
  - Vendor 1.13 back into bank B only, keeping bank A: `ctrl87 install-vendor work/fw/c87_keyboard_0113.bin`, or
    `tools/xloader.py restore work/xloader/flash-1.bin --range 0x78000:0xED000`. Bank B is the same in all three
    backups. M4 0.55 and later then find no Asset Partition and run without its Lighting Tables, Key Labels and
    Display Slots.
  - All five keyboard backups are in `~/Documents/ctrl87-backup/` (`SHA256SUMS` checked 2026-12-13). The flasher's
    originals of the 2026-12-11 backups are in `~/Downloads/`. They hold vendor code and BLE pairing keys: never
    commit or share them.
  - Restoring a full backup also rolls back RMK's storage (keymap, BLE bonds) and the settings sectors to the backup's
    state. Check the list of differing ranges before confirming.

**Clip-free loop (tested 2026-11-13 22:17–22:20):** while **our** firmware runs, its console command `loader` starts the ROM USB
loader without `BOOT` (boot mode 3). Then `tools/xloader.py write … --reboot` or `restore … --reboot` writes, verifies, and
resets the chip through stage 2. The `download` clears the boot mode, so the chip boots normally. A full cycle (our image in,
vendor 1.13 back) ran without touching `JP1`. `ctrl87-flasher` uses the same ROM loader path (2026-12-11).

**From the vendor firmware too (tested 2026-11-13 22:55; vendor firmware not in flash since 2026-12-11, see above):**
`sudo tools/vendor-loader.py` sends the vendor's own HID command
`0xF0` (interface 1, EP 8 OUT), which writes boot mode 3 and resets the chip. `a700:0002` appeared within a second. So `JP1` is
now only needed if neither firmware runs (for example a hung image).

**Esc at start-up (our firmware from M3 0.5 and M4 0.1 on; tested with M4 0.1 on 2026-11-14):** if Esc is
held when our firmware starts, it writes boot mode 3 and resets into the ROM loader, before USB starts. This does not need
the console. A replug restarted the chip once (2026-11-13), so with the power switch in that position, "hold Esc, replug"
reaches the loader even from an image whose USB or console hangs, as long as its start-up code runs. Boot mode 3 stays set
until a `download` clears it, so write something afterwards (the same image will do), or cut the power: USB out, power
switch off for a few seconds (tested 2026-11-14 13:14). The ROM answers one session per loader entry on the keyboard too:
after a `dump`, a `write` needs a new entry (power-cycle as above, then enter the loader again). **From M4 0.53 on**, a
start that is a pin wake from `AON +0x00 = 2` deep sleep (`AON +0x04` bit 1: a key or USB plug-in) needs Esc held for
1.5 s, so a wake press on Esc does not enter the loader; a power-on (`AON +0x04 = 0x1`) still checks Esc once.

**2026-11-13:** the whole 1 MiB flash, including the bootloader, was read twice through the mask-ROM USB loader
(`JP1` `BOOT` + `RST`, [xloader-protocol.md](xloader-protocol.md)). The two dumps are identical (SHA-256
`a569e3d7…4f9969`). The loader is in mask ROM, so flash content cannot break it. The same NationalChip RAM loader also
writes flash (`download`). On the keyboard, with approval:

1. `tools/xloader.py write` put a test pattern into the erased sector `0xD0000` and verified it by reading it back.
2. The keyboard then booted normally.
3. `tools/xloader.py restore` found that one sector different from the backup, rewrote it and verified it.
4. A full dump afterwards matched the backup, except for one 64-byte settings record that the app had appended at `0xF0040`.

**A restore of any region from the backup is therefore a tested procedure** (enter the loader, then
`tools/xloader.py restore work/xloader/flash-1.bin`). On 2026-11-13 a whole bank was also written (experiment I) and
restored from the backup, both verified. Every write still needs the user's approval, a secured cable, and a read-back verify.
Keep copies of `work/xloader/flash-1.bin` outside the repo (it contains vendor code, so it must not be committed). A copy is in
`~/Documents/ctrl87-backup/` on the Linux host.

### Flash writes by our own firmware (M4 0.2 on)

The RMK build saves Vial keymap changes in flash itself ([firmware/README.md](../firmware/README.md#settings-storage-m4-04);
on the keyboard since 2026-11-14 01:18, first write by our firmware at 01:19, a Vial change survived a replug). From
M4 0.3 on, most of this code runs from flash, but the commands themselves run from SRAM and block until the flash is
idle (`tools/check-xip.py`); if 0.3 fails to start, Esc at start-up still reaches the ROM loader, because that check runs
from SRAM before any code in flash. From M4 0.4 on, RMK's own storage (sequential-storage) writes the same partition
through the same driver ([firmware/README.md](../firmware/README.md#settings-storage-m4-04)): at its first start it erases
all 8 sectors and writes about 1160 small items (tested in the emulator only, not yet on the keyboard).
The driver (`firmware/src/flash.rs`) limits the risk:

- It erases and programs strictly inside Bank A's last 40 KiB (`0x6E000`–`0x78000`): the 32 KiB storage partition
  (`0x70000`–`0x78000`), the 4 KiB settings sector (`0x6F000`, M3/M4 lighting and display settings), and the 4 KiB battery
  sector (`0x6E000`; all erased in the backup, never written across into the storage partition). There is no Bank B write
  path in firmware (`0x78000`–`0xED000` holds the read-only Asset Partition). The bank offset comes from the header word
  the bootloader sets (`0x38`); any value other than `0x2000` disables writing. The bootloader, `BENV`, Bank B, and the
  vendor settings (`0xEE000`+) are outside every range it accepts. Images must end below `0x6E000` (`link.x`: `XIP_END_LIMIT`).
- It sends only these opcodes: `9F`, `05`, `35`, `15` (reads), `06`/`04` (write enable/disable), `20` (4 KiB sector erase),
  `02` (page program). No status-register write (`01`), block or chip erase.
- Every erase and program is read back through the XIP window and compared.
- `tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000` also erases the bank A partition and the
  settings sector (both erased in the backup), so the way back to vendor 1.13 is unchanged. `keymap reset` on the
  console erases the partition from our firmware (not the settings sector).
- An image of M4 0.3 or older after 0.4 finds no keymap record in RMK's storage and starts with the default keymap; its
  first save erases one sector of RMK's storage. Going forward to 0.4 again is not handled cleanly (RMK may still find
  parts of its old storage), so run `keymap reset` on 0.4 after such a round trip. Nothing outside the partition is
  affected either way.

### The radio in our keyboard firmware (M3 0.7 on)

M3 0.7's `radio on` ([firmware/README.md](../firmware/README.md#24-ghz-through-the-vendor-dongle-m3-08-09)) transmits with
the vendor keyboard's own settings: +9 dBm per its table, with `0xB0700028` written as the vendor writes it (checked
write for write in the emulator, `tools/compare-radio.py keyboard`). It sends only connect requests and data packets to
the paired dongle. It only reads the vendor's KV store (the pairing record at `0xEE000`+); there is no flash write in
the radio code. USB stays the way back: the console and `loader` keep working while the radio is on, and `radio off`
stops the engine and the radio clock. It has run on the keyboard since 2026-11-14 15:29 (M3 0.7) and is in daily use
since M3 0.8 (2026-11-15; [analysis-log.md](analysis-log.md), [handover.md](handover.md#where-things-are-now)).

### What we know

- Official firmware 1.13 is downloadable from the vendor and hash-checked (see [firmware-image.md](firmware-image.md)).
- The CTRL87 updates **in-application** ([update-protocol.md](update-protocol.md)). The
  vendor application itself receives the new image and writes it to the inactive bank.
- The bootloader (`0x0`–`0x1000`) and `bootenv` (`0x1000`–`0x2000`) are not touched by vendor updates. Both are in the dump.
- The bootloader checks only `ABIN` magic and two CRC-32s, with no signature. It has **no recovery mode**: with a bad `BENV`,
  or no valid bank, it hangs ([flash-map.md](flash-map.md#boot-flow-bootloader-binh-confirmed-by-disassembly-2026-11-13)).
  Then only the `JP1` ROM loader helps.
- Stage-2 `download` erases **whole 4 KiB sectors** before it programs, and it clears the flash's write-protect bits
  (non-volatile). `tools/xloader.py` therefore accepts only 4 KiB-aligned ranges, refuses `0x0`–`0x2000` unless
  `--allow-boot-area` is given, validates any `ABIN` image's header CRCs and entry point (`abin.check_entry()` —
  refusing open-firmware images that skip the `_entry` `th.icache.iall` trampoline at `load + 0x40`, e.g. wrapping
  with `_start` `0x10002052` instead of `_entry` `0x10002040`; covered by `tools/test-abin-entry.py`), and verifies by
  reading back.
- A cable drop during a download leaves the erased range empty or half-written. The ROM loader is unaffected, so the restore
  can simply be repeated. Writing `BINH`/`BENV` is never needed for a normal restore; leave them alone unless they differ.

### Why replacing the application is risky

If a custom application replaces the vendor one, the vendor OTA receiver is gone. Unless
one of the following holds, we cannot return to the original firmware without opening the
keyboard:

1. Our firmware implements the same OTA receive protocol (`FF 64` / `FF 68` / `FF 70`). Then
   the official web driver can restore the vendor image — **but only if the device still boots
   far enough to run our receiver.**
2. The boot stage has its own recovery mode. **Answered 2026-11-13: it has none** (no key check, no download mode;
   see [flash-map.md](flash-map.md#boot-flow-bootloader-binh-confirmed-by-disassembly-2026-11-13)).
3. A hardware path. **Read path verified (2026-11-13):** the unpopulated header `JP1`
   (`3V3 GND RST BOOT RX TX`) next to the SoC `RDM8312B4` (see [hardware.md](hardware.md)) works as follows.
   Holding `BOOT` at `GND` while tapping `RST` to `GND` starts the NationalChip mask-ROM **USB loader** ("X-Loader",
   `a700:0002`). Releasing `BOOT` and tapping `RST` again returns to the vendor app unchanged. The ROM accepts NationalChip's
   RAM loader, which dumped the whole flash and has written and restored a sector (2026-11-13). It survives any flash
   content, so it is the recovery path we need.

The worst case is an image that passes the CRC check but crashes before USB comes up.
Option 1 does not help then. Only option 3 does.

### Boot mode `0xB0700008` (confirmed 2026-11-13)

Our firmware's `loader` command writes 3 to `0xB0700008` and resets the chip, as the vendor's HID command `0xF0` does
([hardware.md](hardware.md#reset-and-boot-mode-fw-113-2026-11-13-night); both confirmed). The mask ROM then starts its USB loader. The register
survives a soft reset, and per the `bootx` changelog probably also the `RST` button, until something clears it. A power loss
clears it (confirmed on the bus-powered dongle, 2026-11-14; untested on the keyboard, whose battery can keep the SoC running). **Stage 2
clears it after every successful `download`.** If the loader was entered this way and nothing is written:

- run a `tools/xloader.py write` or `restore` that actually writes. `restore` skips identical sectors, so when nothing
  differs, rewrite the reserved erased sector `0xED000` (final 4 KiB sector of bank B, outside the Asset Partition) with `0xFF` instead:
  `python3 -c "import sys; sys.stdout.buffer.write(b'\xff' * 4096)" > work/xloader/ff-4k.bin`, then
  `tools/xloader.py write 0xED000 work/xloader/ff-4k.bin --yes`;
- then tap `RST`, and check that the app (or our firmware) starts.

> **Note on `write 0x2000 ff-4k.bin`:** Erasing Bank A's first sector with `tools/xloader.py write 0x2000 work/xloader/ff-4k.bin --yes --reboot` only falls back to Bank B while vendor firmware is still in Bank B. Once Bank B has been migrated to an **Asset Partition** (`C87A`, non-`ABIN`), erasing Bank A leaves no bootable bank and `BINH` will hang; restore vendor firmware with `tools/xloader.py restore work/xloader/flash-1.bin` (or flash a valid image to Bank A) instead.

Use only the values the vendor uses: 3 (app) and 0 (stage 2). The ROM also knows 1, 2 and 10
([hardware.md](hardware.md#reset-and-boot-mode-fw-113-2026-11-13-night)); 2 (UART only) would need the `JP1` UART pins to get out.

## 2.4 GHz dongle: read path, and sector write and restore, verified (2026-11-14)

- **Entry:** `sudo tools/vendor-loader.py --dongle` sends the vendor's `0xF0` on interface 1 of `36b0:2002`; the installed
  firmware (`bcdDevice 0x0102`) answers and the ROM loader `a700:0002` (`ID` `Sagitta`) enumerates within a second. Tested
  three times on 2026-11-14 ([analysis-log.md](analysis-log.md)). This needs the vendor app to run: no `JP1`-style header
  or `BOOT` pad is known on the dongle.
- **Read:** `tools/xloader.py probe` and `dump` work as on the keyboard. The ROM answers only one `HELLO` session per entry:
  after a `probe`, the next run gets no `HI` until the dongle is replugged and `0xF0` is sent again.
- **Exit: unplug and replug.** The dongle is bus-powered, and the power loss clears boot mode 3: three times it came back as
  `36b0:2002` `0x0102` with its three HID interfaces. No write is needed to leave, unlike on the keyboard. Do not use
  `--reboot` for this (a soft reset keeps boot mode 3 on the keyboard; untested on the dongle).
- **Backup:** the whole 256 KiB flash, `work/xloader/dongle-flash-1.bin` (SHA-256
  `8d46244ebed4b58ae8141a61711eca58363d5cd4cb0dbcbb998eef20dbebb6cf`), and a 512 KiB read
  `work/xloader/dongle-flash-2-512k.bin` whose first 256 KiB are identical. Copies with `SHA256SUMS` are in
  `~/Documents/ctrl87-backup/`. Vendor code: never commit them. The backup includes the pairing (`/srf/pair_info` in the KV
  store at `0x3E000`).
- **Write and restore of one sector: tested 2026-11-14, with approval** ([analysis-log.md](analysis-log.md)):
  - 09:51: `tools/xloader.py write 0x30000 work/xloader/dongle-test-4k.bin --flash-size 0x40000` erased and programmed the
    erased sector `0x30000` in 42 ms and verified it by reading it back.
  - After a replug the dongle **booted normally** (`36b0:2002` `0x0102`, three interfaces on `usbhid`). So the stage-2
    `download`, including its status-register write ([xloader-protocol.md](xloader-protocol.md#flash-write-stage-2-download)),
    leaves the dongle bootable.
  - 10:09: `tools/xloader.py restore work/xloader/dongle-flash-1.bin --flash-size 0x40000` found only `0x30000`–`0x31000`
    different, rewrote it, and read the **whole flash back equal to the backup** (SHA-256 `8d46244e…b6cf`). The dongle booted
    normally again afterwards.

  Before a restore, check the list of differing ranges before confirming. If the KV store (`0x3E000`+) differs, the app
  wrote it since the backup; restoring it would roll back the pairing. Use `--range` to leave it alone.
- **Still unrecoverable without opening it:** only firmware in flash leads into the loader (`0xF0`). So any write that
  leaves the dongle booting an image without a working loader entry bricks it. That includes `BINH`, `BENV`, bank A, and
  also **an image of ours in bank B**. `BINH` boots the valid bank with the higher `bin_boot_ver` and has no runtime
  fallback ([flash-map.md](flash-map.md#boot-flow-bootloader-binh-confirmed-by-disassembly-2026-11-13)), so an image that
  passes the CRCs but hangs before its loader entry bricks the dongle just the same.

  Keeping the vendor app in bank A only means it is still in flash for a restore, *once we are in the loader*. The real
  precondition for our own firmware is that it reaches its loader entry under all conditions: for example, write boot mode
  3 and reset at the very start of the reset handler, before anything else, as the keyboard's Esc check does. Test that in
  `tools/emu-firmware.py` first.

  Open: whether the dongle PCB has a `BOOT` test pad (needs opening), and whether its flash could be reprogrammed
  externally.
- **Own code without writing flash (verified on the dongle 2026-11-14 10:43–10:45):** the loader's stage 1 jumps to
  `0x10002980` after `DOWNLOAD_STAGE2`, whatever it was sent ([xloader-protocol.md](xloader-protocol.md#stage-1)).
  `tools/xloader.py run` uses that to run our RAM probe (`tools/build-firmware.sh probe`) from SRAM. Nothing is written
  to flash, so unplugging the dongle ends it and the vendor firmware boots again: the probe enumerated, answered its
  console, and after a replug the dongle came back as `36b0:2002` `0x0102`. This is the recommended way to bring up code
  of ours on the dongle (USB, then the radio) until a flashed image has a proven loader entry.
  - The probe changes only the USB start-up registers; its emulator run in the build fails on any other peripheral
    write ([firmware/README.md](../firmware/README.md#ram-probe)). Since 0.2/0.3 its `radio` commands also write the radio
    blocks (`0xB4020000`–`0xB4070000`), the SmartRF engine (`0xA0200000`, `0xA0208000`), the radio clock
    (`0xB06000C0`, `0xB0600104`) and `0xB070002C`, in the same sequence the vendor firmware runs at every start
    (checked in the emulator), with the vendor's output power (+8 dBm). `radio rx` only receives (since 0.4 it also
    starts the engine's timer, as the vendor's link-layer init does); the vendor's link layers answer in software, so
    the engine probably sends no acknowledgements by itself (hypothesis). `efuse` only reads. Since 0.6, `radio host`
    **transmits**: a connect response and 1-byte data packets on the pairing and connection addresses, at the vendor's +8 dBm, only in answer to the keyboard
    and only for the given seconds; that is what the dongle sends anyway. The session does not serve USB until it ends. Afterwards (2026-11-14 13:52) the keyboard did not
    reconnect to the real dongle until its power switch was turned off and on: after a `radio host` session, power-cycle
    the keyboard (switch) and replug the dongle. Replug the dongle promptly: fw 1.13 sends connect requests for only
    20 000 OS ticks after a link loss (20 s if the tick is 1 ms, hypothesis) and then stops
    ([hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)). Since 0.7 the
    session also listens and answers between events (the same 1-byte packets).
  - Any code run this way must not write the SPI flash, the eFuse or the PMU. A RAM program that erased flash would
    leave the dongle without a loader entry.
  - Sequence (each step needs approval): `sudo tools/vendor-loader.py --dongle`, then
    `tools/xloader.py run work/fwbuild/ctrl87-probe.bin`, then `tools/c87-console.py --serial probe info`, then unplug
    and replug. While the keyboard runs our firmware it is `1209:0001` too; `--serial probe` keeps console commands
    away from it.

## Rules

- Never send vendor commands or firmware to the keyboard without the user's explicit approval for that action.
- Before any write:
  - the USB-C cable must be secured (the connection has dropped out once);
  - use a short, good cable directly to the PC;
  - keep the battery charged;
  - do not touch the keyboard during the transfer.
- Keep `bcdDevice`/version reporting honest in our own images, so the web driver behaves predictably.
- **The power switch may not cut the battery** (observed 2026-11-12: key presses still arrived through the
  2.4 GHz dongle with the switch off and the case open). With the case open, treat the board as live. On 2026-11-14
  13:14, assembled, USB out and the switch off for about 5 s did restart the chip (it left the ROM loader and booted
  bank A), so in that state the switch does cut the SoC's supply; this also clears boot mode 3 without a write. The
  two observations are not reconciled yet. The
  battery plugs `PH1`/`PH2` are very tight, so do not force them. To reboot the chip, short `JP1` `RST` (pin 3) to
  `GND` (pin 2) briefly instead (confirmed 2026-11-13). Make the contact between loose lead ends away from the board,
  so nothing can slip onto `3V3` (pin 1). A ~1 kΩ series resistor is preferable.

## Proposed path to a verified way back

1. **Done 2026-11-13:** full flash dump through the `JP1` ROM loader, and offline analysis of the bootloader and the write
   path (`download`).
2. **Done 2026-11-13 (with approval):** a write test on the erased sector `0xD0000`, then a restore of it from the backup,
   each with read-back verification, and a full dump that matched the backup.
3. **Done 2026-11-13 (with approval):** vendor 1.13 with the USB product string changed to `C87-dev`, recomputed CRCs and
   `bin_boot_ver` 2, written to bank A. It booted, while 1.13 in bank B stayed untouched. Images we build are accepted.
   Then bank A was restored from the backup with `tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000`,
   and the keyboard booted 1.13 from bank B again.
4. Before the first image with our own code: the ROM restore path is verified (step 2). A vendor-compatible OTA
   receiver in our firmware is a convenience, not a requirement.
