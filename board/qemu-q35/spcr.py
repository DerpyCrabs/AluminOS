#!/usr/bin/env python3
"""Q35 COM1 fixture: emit both QEMU UART configuration and matching ACPI SPCR.

SPCR revision 2, 16550-compatible, system I/O, IRQ 4, 115200 baud.
The board is the sole owner of the UART address. No kernel fallback is needed.
"""
from pathlib import Path
import struct
import sys

UART_BASE = 0x3F8
UART_IRQ = 4

def generate(destination):
    destination = Path(destination)
    destination.mkdir(parents=True, exist_ok=True)
    table = bytearray(80)
    struct.pack_into('<4sIBB6s8sI4sI', table, 0,
                     b'SPCR', 80, 2, 0, b'ALUMIN', b'Q35UART ', 1, b'ALUM', 1)
    table[36] = 0  # full 16550 interface
    struct.pack_into('<BBBBQ', table, 40, 1, 8, 0, 1, UART_BASE)
    table[52] = 1  # legacy 8259 interrupt
    table[53] = UART_IRQ
    table[58] = 7  # 115200
    table[60] = 1  # one stop bit
    struct.pack_into('<HH', table, 64, 0xFFFF, 0xFFFF)  # not PCI
    table[9] = (-sum(table)) & 0xFF
    (destination / 'spcr.bin').write_bytes(table)
    (destination / 'uart.args').write_text('\n'.join([
        '-serial', 'none', '-chardev', 'stdio,id=uart',
        '-device', f'isa-serial,chardev=uart,iobase={UART_BASE:#x},irq={UART_IRQ}',
        '-acpitable', f'file={destination / "spcr.bin"}'
    ]))

if __name__ == '__main__':
    generate(sys.argv[1])
