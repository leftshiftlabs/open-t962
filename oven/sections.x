/* The boot ROM's flash routines use the last 32 bytes of RAM. */
ENTRY(_start)
SECTIONS {
  .text : {
    KEEP(*(.start))
    *(.text*)
    *(.rodata*)
    . = ALIGN(4);
  } > FLASH
  /* Exception vectors have to be the first 64 bytes. */
  .vectors (NOLOAD) : { . += 64; } > RAM
  .low (NOLOAD) : { *(.low) } > RAM
  /* 0x40000200 to 0x4000020F is `STAY` and the words after it in lib.rs. */
  .data 0x40000210 : ALIGN(4) { *(.data*) . = ALIGN(4); } > RAM AT > FLASH
  .bss (NOLOAD) : ALIGN(4) { *(.bss*) *(COMMON) . = ALIGN(4); } > RAM
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
}
_data_from = LOADADDR(.data); _data = ADDR(.data); _data_end = ADDR(.data) + SIZEOF(.data);
_bss = ADDR(.bss); _bss_end = ADDR(.bss) + SIZEOF(.bss);
_irq_stack = 0x40003fe0;
_stack = _irq_stack - 160;
ASSERT(SIZEOF(.low) <= 448, "too much in .low")
