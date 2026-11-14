# Vendor update protocol

Source: the vendor web driver's JS bundle, read statically, and for the dongle also the dongle image 1.05 (Ghidra).
**Nothing here has been sent to the keyboard or the dongle by us.** The driver uses WebHID.

The driver has four update modules: `keyboard-iap`, `keyboard-8k`, `screen-ota` and
`dongle-iap`. It chooses one by device class. A dongle PID (`0x3002`, `0x2002`, `0x32C0`) is checked first and means
**dongle-iap**. Otherwise, a device-table suffix of 48–63 (the CTRL87 is `0x36B0_0x2009_48`) or protocol "键盘8K" means
**keyboard-8k**.

## keyboard-8k: in-application OTA (used by the CTRL87)

There is **no re-enumeration into a separate bootloader device**. The running vendor
application receives the new image over its vendor HID channel and writes it to flash.

Packets go through the driver's generic command channel (`sendDeviceDataNoWait`). It sends HID report ID `0`. On the
wired keyboard every packet is zero padded to a 64-byte report (`getReportByteLength`: 65 bytes including the report ID;
confirmed). The checksum `sum16` is the 16-bit sum of the listed bytes, stored little endian.

1. **START**, padded to 64 bytes (the driver builds 63):
   - `FF 64 01 <chunk_lo> <chunk_hi> 00 ...`
   - `sum16(bytes[0..17])` in bytes 18–19.
   - `chunk` = 48 (data bytes per packet).
   - Retried up to 10 times. The reply is a status frame `70 <s>` or `FF 70 <s>`.
2. **Header**: the first 64 bytes of the file (the ABIN header) are sent as two DATA packets (48 bytes, then 16 bytes zero
   padded). The driver waits for `FF 70 01` ("header check passed") after the second packet.
3. **Body**: the rest of the file is sent in 4096-byte slices, each split into DATA packets:
   - `FF 68 <48 data bytes, zero padded> <sum16 of the preceding 50 bytes>`.
   - After every 4096 bytes and at the end, the driver waits for `FF 70 02` ("block written").
4. **Finish**: the driver waits up to 5 s for `FF 70 03` ("firmware write complete").

Status codes in the driver:
- command `0x64`: `0` = start accepted;
- status `0x70`: `0` = start ready, `1` = header OK, `2` = block written, `3` = write complete.

The 28-byte variant with 20-byte START packets mentioned here earlier is a separate component for the dongle; see
[dongle-iap](#dongle-iap-the-24-ghz-dongle-0x36b00x2002) below. The dongle's receiver writes the image to the other flash
bank and switches banks through `bin_boot_ver`; the keyboard's receiver probably does the same (hypothesis; bank B on the
keyboard holds `bin_boot_ver` 1, see [firmware-image.md](firmware-image.md)).

Related commands for the dot-matrix image transfer: `0x61` IMAGE_ERASE, `0x65` IMAGE_START, `0x66` IMAGE_DATA.

**Open:**
- where the application writes the incoming image (in place, or to a staging area that the boot stage copies);
- what makes it boot the new image;
- what happens if the transfer is interrupted.

See [safety.md](safety.md).

## dongle-iap: the 2.4 GHz dongle (`0x36B0:0x2002`)

Sources: the driver component `DongleFirmwareUpgradeModal` (in `index.js`) and the dongle image 1.05 (Ghidra project
`work/ghidra-dongle`, addresses below are for 1.05). The plugged-in dongle runs an older firmware, `bcdDevice 0x0102`
(`Dongle Ver: 1.0.0`, built 2026-06-16; confirmed by a flash dump, see
[hardware.md](hardware.md#dongle-flash-and-installed-firmware-dump-2026-11-14)).

**Selection and channel (confirmed, driver):**
- The table entry `0x36B0_0x2002_0` (protocol "键盘8K", `upgradeVersion` `"0105"`) has no `iapBoot`. The driver picks the
  dongle modal by PID before it looks at the protocol.
- The driver offers the update only when no keyboard is linked through the dongle (RF status from `AA D0` ≠ 4) and the
  version from `AA D1`, read as hex, is lower than `0x0105`.
- Channel: **interface 1** (usage page `0xFF60`, usage `0x61`), report ID `0`, 32-byte reports (OUT EP `0x08`, IN EP
  `0x82`).
- There is no switch-to-boot command and no re-enumeration, and the driver sends no `AA 10` first. The running
  application receives the image (dongle task `app_ota`).

**Framing (confirmed, driver and dongle):** every packet is one 32-byte report, zero padded. `sum16` as above.

1. **START**: `FF 64 01 1C 00`, 13 zero bytes, then `80 01`.
   - Bytes 3–4 are the chunk size (28, little endian).
   - Bytes 18–19 are `sum16(bytes 0–17)` = `0x0180`.
   - The dongle checks the sum and stores the chunk size; it does not check byte 2.
   - The driver tries up to 30 times, waiting 800 ms for a status each time and pausing 150 ms between tries. The status
     must be `00`.
2. **DATA**: `FF 68 <28 data bytes, zero padded> <sum16 of bytes 0–29>`, exactly 32 bytes. There is no ACK per packet.
3. **Header**: the 64-byte ABIN header as three packets (28 + 28 + 8 bytes, the last one zero padded). The driver waits
   5 s for `01`.
4. **Body**: from offset `0x40`, in 4096-byte slices of 147 packets each (the last packet carries 8 bytes and 20 zero
   bytes).
   - After each slice the driver waits 5 s for `02`, or `03` after the last slice.
   - The dongle receives 4116 bytes per 4096-byte slice, so it must count data bytes and drop the padding (hypothesis).
5. **Finish**: if `03` has not come yet, the driver waits up to five more times (3 s, then 1.5 s). `02` means keep
   waiting.
   - A timeout on the fifth wait is treated as **success** by the driver.
   - The driver then shows "Upgrade complete. Please re-pair the keyboard." and sends nothing more.

`0105.bin` takes 2668 DATA packets. Only START is retried. DATA packets and slices are never resent, and any other ACK
timeout aborts the update.

On macOS the driver sends every report in dongle mode twice: the packet, then an all-zero report
(`isMacDual32PacketMode`). How the dongle handles the zero report is unknown.

**Status reply (confirmed, dongle `0x1300B1CC`):** `FF 70 <status> <sum16 lo> <sum16 hi>` in a 32-byte input report on
interface 1. The driver also accepts `70 <status>` and ignores other input reports while it waits.

| Status | Meaning (dongle 1.05) |
|---|---|
| `00` | Started |
| `01` | Header accepted |
| `02` | Up to 4 KiB written |
| `03` | Done; sent just before the reset |
| `80` | Unknown error / aborted |
| `81` | Timeout (the receiving task waits 3 s per read) |
| `82` | Busy (an OTA is already running), no memory, no backup bank, or open failure |
| `83` | Payload length > `0x1DFC0` |
| `84` | Bad `ABIN` magic, header CRC or payload CRC, or bad START checksum ("chk err!") |
| `85` | Flash write error |

The driver handles only `00`–`03` and treats anything else as a failure.

**What the dongle does (confirmed, dongle 1.05 `0x1300D7CC`–`0x1300DB2E`):**

1. **Picks the backup bank** from its own bank (`hdr[0x38]` of the running image).
   - Running from `0x2000`: the backup is `0x20000`, if `0x2000 + 0x40 + length < 0x20000`.
   - Running from `0x20000`: the backup is `0x2000`.
   - Otherwise there is no backup bank: error `82`.
2. **Checks the header**: the `ABIN` magic, the header CRC-32 (ROM routine `0x4AC0`), and a payload length ≤ `0x1DFC0`.
   - It does **not** check the chip ID (`0x34`), the version or a signature.
   - The build time (`0x08`) is only logged.
   - The driver checks nothing beyond a file length of at least 64 bytes.
3. **Erases the whole backup bank** (`0x1E000` bytes).
4. **Writes the payload** to bank + `0x40` in slices of up to 4 KiB, reads it back, and compares its CRC-32 with
   `hdr[0x10]`.
5. **Writes the header** to bank + 0, with `bin_boot_ver` (`0x24`) = **1** and a recomputed header CRC.
6. **Rewrites the running bank's header** with `bin_boot_ver` = **0** (read-modify-write of its sector). The bootloader
   then boots the new bank.
7. **Erases the key-value store** `0x3E000`–`0x40000`. The pairing is probably lost (hypothesis: that `/srf/pair_info`
   lives there); this fits the driver's "please re-pair" message.
8. **Sends `FF 70 03` and resets through the PMU** (`0xB0710000` = 2). It does **not** use the boot-mode register
   `0xB0700008`, so the dongle comes back as `0x36B0:0x2002` from the new bank (hypothesis; the driver does not wait for
   it).

The update runs over USB to the dongle itself; nothing is relayed over 2.4 GHz. Other interface-1 commands (`0xF0` =
reboot into the ROM USB loader, `AA D0`, `AA D1`, forwarding to the keyboard) are listed in
[hardware.md](hardware.md#dongle-firmware-static-analysis-of-image-105-2026-11-14).

## keyboard-iap: separate bootloader (other products, for reference)

Used for devices marked `iapBoot` (e.g. `0x36B0_0x33FF_0`). It is **not known** whether the
CTRL87's boot stage implements this protocol.

- Application → bootloader: vendor frame with inner command `SWITCH_BOOT 0xC0`. The device
  re-enumerates as VID `0x36B0`, PID `0x33FF`, usage page `0xFF00`, usage 1.
- Bootloader commands: `START 0xA0` (with the first 128 bytes of the file), `FLASH_WRITE 0xA1`
  (block number, 32-bit offset, data), `SWITCH_APP 0xA4`, `ACK 0xB0`.
  There is **no read command**.
- Inner command CRC: CRC-16/MODBUS (init `0xFFFF`, poly `0xA001`). The two bytes are stored high byte first.
- Outer frame (63 bytes):
  - `AA 00 <frames_left> <0x80 if first> <len_lo> <len_hi> <≤56 payload bytes> <xor>`
  - `xor` is the XOR of bytes 1 … 5+len.
- Error codes include `HEADER_CHIP_ID_ERROR 0xF1`, `HEADER_HW_VERSION_ERROR 0xF3` and
  `HEADER_SW_VERSION_ERROR 0xF4`. So that bootloader validates chip ID and versions in the header.
