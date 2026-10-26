#!/usr/bin/env python3
"""Require real namespace/root/ECAM evidence before the completed guest result."""
import re
import sys
from pathlib import Path
for name in sys.argv[1:]:
    text = Path(name).read_text(errors='replace')
    lines = [line for line in text.splitlines() if line.startswith('AluminOS: ACPI namespace')]
    assert len(lines) == 1, 'missing or duplicate ACPI namespace evidence'
    match = re.fullmatch(r'AluminOS: ACPI namespace roots=(\d+) memory-windows=(\d+) bus-windows=(\d+) pci-reads=(\d+)', lines[0])
    assert match, 'incomplete ACPI namespace evidence'
    roots, memory, buses, reads = map(int, match.groups())
    assert 0 < roots <= 16 and memory >= roots and buses >= roots and reads == roots
    assert text.index('AluminOS: RUNTIME frequency=') < text.index(lines[0]) < text.index('AluminOS: TEST PASS')
    print(f'{name}: namespace resources and real ECAM reads verified')

    inventory = [line for line in text.splitlines() if line.startswith('AluminOS: PCI inventory')]
    assert len(inventory) == 1, 'missing or duplicate PCI inventory'
    match = re.fullmatch(r'AluminOS: PCI inventory roots=(\d+) buses=(\d+) functions=(\d+) reads=(\d+)', inventory[0])
    assert match, 'incomplete PCI inventory'
    scan_roots, scan_buses, functions, config_reads = map(int, match.groups())
    assert scan_roots == roots and scan_buses >= roots and 0 < functions <= 128 and config_reads > functions
    assert text.index(lines[0]) < text.index(inventory[0]) < text.index('AluminOS: TEST PASS')
    print(f'{name}: complete native PCI inventory verified')
