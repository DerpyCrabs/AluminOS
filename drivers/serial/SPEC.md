# Early polling serial

- Arm PrimeCell UART PL011 Technical Reference Manual DDI0183, UARTDR (0x00),
  UARTFR (0x18), TXFF bit 5 and BUSY bit 3.
  https://developer.arm.com/documentation/ddi0183/latest/
- TI PC16550D datasheet SNLS378, Line Status Register bits THRE (5), TEMT (6),
  Transmitter Holding Register (offset 0).
  https://www.ti.com/lit/ds/symlink/pc16550d.pdf
- Microsoft SPCR: GAS and interface type identify the firmware-initialized port.
  https://learn.microsoft.com/en-us/windows-hardware/drivers/bringup/serial-port-console-redirection-table

The generic driver preserves the firmware baud/divisor and line control. It never
probes an address. Register access is a platform trait: volatile Device-nGnRnE
MMIO with explicit ARM barriers, or ordered x86 port instructions. Poll limits
are failure bounds, not a timer or a claimed time duration. No interrupts yet.
