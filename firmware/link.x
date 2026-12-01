/* Link the CTRL87 firmware: an SRAM part and an XIP part (XIP-by-default).
 *
 * SRAM part: the bootloader copies the ABIN image's first hdr[0x1C] bytes (64-byte header + this part) to 0x10002000
 * and jumps to hdr[0x14]. The same SRAM is visible at 0x10000000 (entry), 0x30000000 (code) and 0x20000000 (data),
 * like the vendor firmware uses it (docs/hardware.md, "Memory map"). Code is linked for the 0x3000 view and everything
 * else for the 0x2000 view; the load addresses (LMA) are the 0x1000 view, so `objcopy -O binary` yields the payload
 * that starts at 0x10002040.
 *
 * XIP part: code and `.rodata` run in place from flash by default, placed immediately after the SRAM part (`_image_end_load`).
 * In bank A (flash 0x2000) an LMA `a` is visible in the XIP window at `a + 0x03000000` (`0x13002000 + (a - 0x10002000)`).
 * Only mandatory SRAM roots (`.sram.text.*`, `.sram.rodata.*`, `link/sram-common.x`) and per-app hot paths
 * (`link/<app>/sram-sections.x`) are placed in SRAM; `tools/check-xip.py` verifies that SRAM-only roots reach neither
 * XIP code nor XIP `.rodata`.
 */
ENTRY(_entry)

ALIAS_CODE_TO_LOAD = 0x20000000;   /* 0x3000_xxxx - 0x1000_xxxx */
ALIAS_DATA_TO_LOAD = 0x10000000;   /* 0x2000_xxxx - 0x1000_xxxx */
ALIAS_XIP_TO_LOAD  = 0x03000000;   /* 0x1300_xxxx - 0x1000_xxxx */
_stack_top = 0x20027F00;           /* the vendor firmware's initial sp */
XIP_END_LIMIT = 0x1306E000;        /* bank A's battery sector starts at flash 0x6E000 (src/flash.rs) */

PHDRS
{
  text PT_LOAD;
  rodata PT_LOAD;
  data PT_LOAD;
  xip PT_LOAD;
}

SECTIONS
{
  /* SRAM code first so its patterns take precedence over the XIP default below. */
  .text 0x30002040 : AT(0x10002040)
  {
    KEEP(*(.text.entry))
    *(.text._start .text._trap .text.pmu_wfi)
    *(.sram.text .sram.text.*)
    INCLUDE sram-common.x
    INCLUDE sram-sections.x
  } :text

  .rodata ALIGN(ADDR(.text) + SIZEOF(.text) - ALIAS_DATA_TO_LOAD, 16) : AT(ADDR(.rodata) - ALIAS_DATA_TO_LOAD)
  {
    *(.sram.rodata .sram.rodata.*)
    . = ALIGN(16);
  } :rodata

  /* 32: whole data-cache lines for statics that need them (radio::RxBuf, a DMA buffer). */
  .data ALIGN(ADDR(.rodata) + SIZEOF(.rodata), 32) : AT(ADDR(.data) - ALIAS_DATA_TO_LOAD)
  {
    *(.sdata .sdata.*)
    *(.data .data.*)
    . = ALIGN(32);
  } :data
  _image_end_load = ADDR(.data) + SIZEOF(.data) - ALIAS_DATA_TO_LOAD;

  .bss ALIGN(ADDR(.data) + SIZEOF(.data), 256) (NOLOAD) :
  {
    __bss_start = .;
    *(.sbss .sbss.*)
    *(.bss .bss.*)
    . = ALIGN(4);
    __bss_end = .;
  } :NONE

  /* Everything else runs in place from flash XIP, immediately after the SRAM copy in the binary. */
  .xip (_image_end_load + ALIAS_XIP_TO_LOAD) : AT(_image_end_load)
  {
    __xip_start = .;
    *(.xip .xip.text .xip.text.*)
    *(.text .text.*)
    . = ALIGN(16);
  } :xip

  .xip.rodata ALIGN(16) : AT(ADDR(.xip.rodata) - ALIAS_XIP_TO_LOAD)
  {
    __xip_rodata_start = .;
    *(.xip.rodata .xip.rodata.*)
    *(.srodata .srodata.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
    __xip_end = .;
  } :xip

  /* The bootloader runs from the first 8 KiB of SRAM and leaves it unused once it has jumped to us. Not loaded;
   * `_start` zeroes it like .bss. */
  .lowram 0x20000000 (NOLOAD) :
  {
    __lowram_start = .;
    *(.lowram .lowram.*)
    . = ALIGN(4);
    __lowram_end = .;
  } :NONE

  /* The crash record (src/crash.rs): the 256 bytes above the initial stack pointer, which neither the mask ROM nor the
   * bootloader touches (they held random contents after a power-on, docs/hardware.md "Memory map"). Not loaded and
   * not zeroed, so the record survives a reset that keeps SRAM powered. The crash record (`.noinit`) first, so that it
   * keeps its address; then the others (`.noinit.*`: M3's tilt estimate, RMK's full-speed request in src/usb.rs). */
  .noinit _stack_top (NOLOAD) :
  {
    *(.noinit)
    *(.noinit.*)
    __noinit_end = .;
  } :NONE

  /DISCARD/ : { *(.eh_frame .eh_frame_hdr .riscv.attributes) }
}

ASSERT(__bss_end < _stack_top - 0x4000, "RAM full: less than 16 KiB left for the stack")
ASSERT(__lowram_end <= 0x20002000, ".lowram is larger than the bootloader's 8 KiB")
ASSERT(__noinit_end <= 0x20028000, ".noinit runs past the end of SRAM")
ASSERT(_image_end_load <= 0x10028000, "the SRAM part runs past the end of SRAM")
ASSERT(__xip_end <= XIP_END_LIMIT, "the XIP part runs into the battery/keymap partition")
