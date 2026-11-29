/* Link the RAM probe: an image that the mask ROM's USB loader runs from SRAM, so nothing is written to flash.
 *
 * tools/xloader.py run uploads NationalChip's stage 1 unchanged and sends this image in place of their stage 2.
 * Stage 1 stores it at the load address the host names (0x20002980, the data view of SRAM) and then always jumps to
 * 0x10002980 (stage-2 base 0x10002800 + 0x180; docs/xloader-protocol.md), so the entry point comes first. As in
 * link.x, code is linked for the 0x3000 view and everything else for the 0x2000 view; the load addresses (LMA) are the
 * 0x1000 view, so `objcopy -O binary` yields the bytes for 0x20002980 onwards. There is no XIP part.
 */
ENTRY(_entry)

ALIAS_DATA_TO_LOAD = 0x10000000;   /* 0x2000_xxxx - 0x1000_xxxx */
_stack_top = 0x20027F00;           /* the vendor firmware's initial sp, on the keyboard and the dongle */
/* While stage 1 receives the image, the mask ROM keeps its own data near 0x20023D48. NationalChip's stage 2
 * (0x20002800-0x20011DB0) shows that the range below is safe to load into. */
RAM_LOAD_END = 0x10011DB0;

PHDRS
{
  text PT_LOAD;
  rodata PT_LOAD;
  data PT_LOAD;
}

SECTIONS
{
  .text 0x30002980 : AT(0x10002980)
  {
    KEEP(*(.text.entry))
    *(.text .text.* .sram.text.* .xip .xip.text .xip.text.*)
  } :text

  .rodata ALIGN(ADDR(.text) + SIZEOF(.text) - ALIAS_DATA_TO_LOAD, 16) : AT(ADDR(.rodata) - ALIAS_DATA_TO_LOAD)
  {
    *(.sram.rodata .sram.rodata.*)
    *(.srodata .srodata.*)
    *(.rodata .rodata.* .xip.rodata .xip.rodata.*)
  } :rodata

  .data ALIGN(16) : AT(ADDR(.data) - ALIAS_DATA_TO_LOAD)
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

  /* Stage 1 runs from the first 10 KiB of SRAM and is done once it has jumped to us. Not loaded; `_start` zeroes it
   * like .bss. */
  .lowram 0x20000000 (NOLOAD) :
  {
    __lowram_start = .;
    *(.lowram .lowram.*)
    . = ALIGN(4);
    __lowram_end = .;
  } :NONE

  /* The crash record (src/crash.rs), as in link.x: above the initial stack pointer, not loaded and not zeroed. */
  .noinit _stack_top (NOLOAD) :
  {
    *(.noinit .noinit.*)
    __noinit_end = .;
  } :NONE

  /* An empty XIP range for src/xip.rs. */
  __xip_start = 0;
  __xip_end = 0;

  /DISCARD/ : { *(.eh_frame .eh_frame_hdr .riscv.attributes) }
}

ASSERT(__bss_end < _stack_top - 0x4000, "RAM full: less than 16 KiB left for the stack")
ASSERT(__lowram_end <= 0x20002800, ".lowram is larger than stage 1's 10 KiB")
ASSERT(__noinit_end <= 0x20028000, ".noinit runs past the end of SRAM")
ASSERT(_image_end_load <= RAM_LOAD_END, "the image runs past 0x20011DB0, beyond what stage 1 is known to load safely")
