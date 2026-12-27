/* The app follows the bootloader (8 KB), saved settings (8 KB) and the page
   that holds its own header. */
MEMORY {
  FLASH (rx) : ORIGIN = 0x4100, LENGTH = 128K - 0x4100
  RAM (rwx) : ORIGIN = 0x40000000, LENGTH = 16K - 32
}
INCLUDE sections.x
