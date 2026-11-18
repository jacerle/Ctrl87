/* Link the CTRL87 firmware: an SRAM part and an XIP part.
 *
 * SRAM part: the bootloader copies the ABIN image's first hdr[0x1C] bytes (64-byte header + this part) to 0x10002000
 * and jumps to hdr[0x14]. The same SRAM is visible at 0x10000000 (entry), 0x30000000 (code) and 0x20000000 (data),
 * like the vendor firmware uses it (docs/hardware.md, "Memory map"). Code is linked for the 0x3000 view and everything
 * else for the 0x2000 view; the load addresses (LMA) are the 0x1000 view, so `objcopy -O binary` yields the payload
 * that starts at 0x10002040.
 *
 * XIP part: code that runs in place from flash, at a fixed image offset beyond any SRAM part. In bank A (flash
 * 0x2000) the image is visible at 0x13002000, so image offset o runs at 0x13002000 + o. Its LMA continues the
 * 0x1000 view (0x10002000 + o), so objcopy puts it at the right image offset (the gap is zero-filled). Which input
 * sections go there is chosen per binary in link/<app>/xip-sections.x (build.rs adds that directory to the search
 * path), plus every `.xip.*` section (src/xip.rs).
 */
ENTRY(_entry)

ALIAS_CODE_TO_LOAD = 0x20000000;   /* 0x3000_xxxx - 0x1000_xxxx */
ALIAS_DATA_TO_LOAD = 0x10000000;   /* 0x2000_xxxx - 0x1000_xxxx */
_stack_top = 0x20027F00;           /* the vendor firmware's initial sp */
XIP_IMAGE_OFFSET = 0x28000;        /* past the end of SRAM (0x28000 - 0x2000 bytes from 0x10002000) */
XIP_END_LIMIT = 0x1306F000;        /* bank A's settings sector starts at flash 0x6F000 (src/flash.rs) */

PHDRS
{
  xip PT_LOAD;
  text PT_LOAD;
  rodata PT_LOAD;
  data PT_LOAD;
}

SECTIONS
{
  /* First, so that its input section patterns take precedence over `.text.*` below. */
  .xip 0x13002000 + XIP_IMAGE_OFFSET : AT(0x10002000 + XIP_IMAGE_OFFSET)
  {
    __xip_start = .;
    *(.xip .xip.*)
    INCLUDE xip-sections.x
    . = ALIGN(4);
    __xip_end = .;
  } :xip

  .text 0x30002040 : AT(0x10002040)
  {
    KEEP(*(.text.entry))
    *(.text .text.* .sram.text.*)
  } :text

  .rodata ALIGN(ADDR(.text) + SIZEOF(.text) - ALIAS_DATA_TO_LOAD, 16) : AT(ADDR(.rodata) - ALIAS_DATA_TO_LOAD)
  {
    *(.srodata .srodata.*)
    *(.rodata .rodata.*)
  } :rodata

  /* 32: whole data-cache lines for statics that need them (radio::RxBuf, a DMA buffer). */
  .data ALIGN(32) : AT(ADDR(.data) - ALIAS_DATA_TO_LOAD)
  {
    *(.sdata .sdata.*)
    *(.data .data.*)
    . = ALIGN(16);
  } :data
  _image_end_load = ADDR(.data) + SIZEOF(.data) - ALIAS_DATA_TO_LOAD;

  .bss (NOLOAD) : ALIGN(16)
  {
    __bss_start = .;
    *(.sbss .sbss.*)
    *(.bss .bss.*)
    . = ALIGN(4);
    __bss_end = .;
  } :NONE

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
   * keeps its address; then the others (`.noinit.*`: M3's tilt estimate). */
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
ASSERT(_image_end_load <= 0x10002000 + XIP_IMAGE_OFFSET, "the SRAM part runs into the XIP part")
ASSERT(__xip_end <= XIP_END_LIMIT, "the XIP part runs into the keymap partition")
