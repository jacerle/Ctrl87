# Vendor update protocol

Source: the vendor web driver's JS bundle, read statically. **Nothing here has been sent to
the keyboard by us.** The driver uses WebHID.

The driver has four update modules: `keyboard-iap`, `keyboard-8k`, `screen-ota` and
`dongle-iap`. It chooses one by device class. A device-table suffix of 48–63 (the CTRL87 is
`0x36B0_0x2009_48`) or protocol "键盘8K" means **keyboard-8k**.

## keyboard-8k: in-application OTA (used by the CTRL87)

There is **no re-enumeration into a separate bootloader device**. The running vendor
application receives the new image over its vendor HID channel and writes it to flash.

Packets go through the driver's generic command channel (`sendDeviceDataNoWait`). The
channel prefixes a `0x00` byte, probably the report ID. The checksum `sum16` is the 16-bit
sum of the listed bytes, stored little endian.

1. **START**, 63 bytes:
   - `FF 64 01 <chunk_lo> <chunk_hi> 00 ...`
   - `sum16(bytes[0..17])` in bytes 18–19.
   - `chunk` = 48 (data bytes per packet).
   - Retried up to 10 times. The reply is a status frame `70 <s>` or `FF 70 <s>`.
2. **Header**: the first 64 bytes of the file (the ABIN header) are sent as DATA packets.
   The driver waits for `FF 70 01` ("header check passed").
3. **Body**: the rest of the file is sent in 4096-byte slices, each split into DATA packets:
   - `FF 68 <48 data bytes, zero padded> <sum16 of the preceding 50 bytes>`.
   - After every 4096 bytes and at the end, the driver waits for `FF 70 02` ("block written").
4. **Finish**: the driver waits up to 5 s for `FF 70 03` ("firmware write complete").

Status codes in the driver:
- command `0x64`: `0` = start accepted;
- status `0x70`: `0` = start ready, `1` = header OK, `2` = block written, `3` = write complete.

The same modal also contains a variant with 28-byte chunks and 20-byte START packets. It is
probably used for the dongle path. Not analysed further.

Related commands for the dot-matrix image transfer: `0x61` IMAGE_ERASE, `0x65` IMAGE_START, `0x66` IMAGE_DATA.

**Open:**
- where the application writes the incoming image (in place, or to a staging area that the boot stage copies);
- what makes it boot the new image;
- what happens if the transfer is interrupted.

See [safety.md](safety.md).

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
