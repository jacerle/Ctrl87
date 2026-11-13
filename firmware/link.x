/* Link the CTRL87 firmware to run entirely from SRAM.
 *
 * The bootloader copies the whole ABIN image (64-byte header + this payload) to 0x10002000 and jumps to hdr[0x14].
 * The same SRAM is visible at 0x10000000 (entry), 0x30000000 (code) and 0x20000000 (data), like the vendor firmware
 * uses it (docs/hardware.md, "Memory map"). Code is linked for the 0x3000 view and everything else for the 0x2000 view;
 * the load addresses (LMA) are the 0x1000 view, so `objcopy -O binary` yields the payload that starts at 0x10002040.
 */
ENTRY(_entry)

ALIAS_CODE_TO_LOAD = 0x20000000;   /* 0x3000_xxxx - 0x1000_xxxx */
ALIAS_DATA_TO_LOAD = 0x10000000;   /* 0x2000_xxxx - 0x1000_xxxx */
_stack_top = 0x20027F00;           /* the vendor firmware's initial sp */

PHDRS
{
  text PT_LOAD;
  rodata PT_LOAD;
  data PT_LOAD;
}

SECTIONS
{
  .text 0x30002040 : AT(0x10002040)
  {
    KEEP(*(.text.entry))
    *(.text .text.*)
  } :text

  .rodata ALIGN(ADDR(.text) + SIZEOF(.text) - ALIAS_DATA_TO_LOAD, 16) : AT(ADDR(.rodata) - ALIAS_DATA_TO_LOAD)
  {
    *(.srodata .srodata.*)
    *(.rodata .rodata.*)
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

  /* The bootloader runs from the first 8 KiB of SRAM and leaves it unused once it has jumped to us. Not loaded;
   * `_start` zeroes it like .bss. */
  .lowram 0x20000000 (NOLOAD) :
  {
    __lowram_start = .;
    *(.lowram .lowram.*)
    . = ALIGN(4);
    __lowram_end = .;
  } :NONE

  /DISCARD/ : { *(.eh_frame .eh_frame_hdr .riscv.attributes) }
}

ASSERT(__bss_end < _stack_top - 0x4000, "RAM full: less than 16 KiB left for the stack")
ASSERT(__lowram_end <= 0x20002000, ".lowram is larger than the bootloader's 8 KiB")
