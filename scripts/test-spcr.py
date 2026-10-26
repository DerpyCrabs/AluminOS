#!/usr/bin/env python3
"""Check the board-generated ACPI payload independently of its encoder."""
import importlib.util
from pathlib import Path
import struct
import tempfile
import unittest

class SpcrTests(unittest.TestCase):
    def test_uart_and_acpi_agree(self):
        path = Path(__file__).resolve().parents[1] / 'board/qemu-q35/spcr.py'
        spec = importlib.util.spec_from_file_location('spcr', path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as directory:
            module.generate(directory)
            data = (Path(directory) / 'spcr.bin').read_bytes()
            args = (Path(directory) / 'uart.args').read_text().splitlines()
            self.assertEqual(data[:4], b'SPCR')
            self.assertEqual(struct.unpack_from('<I', data, 4)[0], len(data))
            self.assertEqual(sum(data) % 256, 0)
            self.assertEqual(data[36], 0)
            self.assertEqual(data[40:44], bytes([1, 8, 0, 1]))
            base = struct.unpack_from('<Q', data, 44)[0]
            self.assertIn(f'isa-serial,chardev=uart,iobase={base:#x},irq={data[53]}', args)
            self.assertEqual(data[58], 7)
            self.assertIn(f'file={directory}/spcr.bin', args)

if __name__ == '__main__':
    unittest.main()
