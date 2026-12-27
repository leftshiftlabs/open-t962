/* Loaded by the chip's boot ROM, which keeps the RAM below this for itself. */
MEMORY {
  FLASH (rwx) : ORIGIN = 0x40000200, LENGTH = 4K
  RAM (rwx) : ORIGIN = 0x40001200, LENGTH = 16K - 32 - 0x1200
}
ENTRY(_start)
SECTIONS {
  .text : { KEEP(*(.start)) *(.text*) *(.rodata*) *(.data*) } > FLASH
  .bss (NOLOAD) : ALIGN(4) { *(.low) *(.bss*) *(COMMON) . = ALIGN(4); } > RAM
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
}
_data_from = 0; _data = 0; _data_end = 0;
_bss = ADDR(.bss); _bss_end = ADDR(.bss) + SIZEOF(.bss);
_stack = 0x40003fe0 - 160;
_irq_stack = 0x40003fe0;
