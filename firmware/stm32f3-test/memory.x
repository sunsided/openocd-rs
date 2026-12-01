/* STM32F303VCT6: 256 KiB flash, 40 KiB SRAM. The 8 KiB CCM RAM is not used. */
MEMORY
{
  FLASH : ORIGIN = 0x08000000, LENGTH = 256K
  /* `STATE` of the firmware, at a fixed address for the hardware tests. */
  STATE : ORIGIN = 0x20000000, LENGTH = 256
  /* Free for the tests: the firmware never reads or writes these 256 bytes. */
  SCRATCH : ORIGIN = 0x20000100, LENGTH = 256
  RAM : ORIGIN = 0x20000200, LENGTH = 40K - 512
}

SECTIONS
{
  /* Not loaded and not zeroed: the firmware writes each field at its start. */
  .state (NOLOAD) : ALIGN(4)
  {
    KEEP(*(.state .state.*));
  } > STATE
} INSERT AFTER .uninit;
