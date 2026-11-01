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

## Open questions

Highest priority first:

1. **OTA receiver:** where does the vendor app write a new image, and how does the boot stage take it over? (Safety.)
2. **Boot stage recovery:** is there a recovery mode, e.g. a key at power-on, or bad CRC → wait for download? Which ABIN header fields does it check (`0x14`, `0x1C`, `0x24`, `0x34`)?
3. **Flash:** size, and the flash controller registers used to erase and program it.
4. **USB:** DWC2 base address, high speed vs full speed, PHY, FIFO configuration.
5. **Key matrix:** GPIO block, and which pins are rows and columns. Is the matrix scanned directly, or through shift registers or an IO expander?
6. **Peripherals:** GPIO, pinmux, clocks/reset, timers, UART (for a debug console), SPI/I2C for the dot-matrix display and LEDs, and the motor driver for the tilt mechanism.
7. **Debug port:** is JTAG/cJTAG exposed on the PCB? (Needs the case opened.)
8. **Chip identity:** the exact NationalChip part. Read the package marking.
9. **Ghidra:** add a SLEIGH language for the T-Head XThead extensions. They now decode as `custom0*`, which breaks some decompilation.
