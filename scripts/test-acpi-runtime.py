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

    if 'AluminOS: DISPLAY ready' in text:
        input_lines = [line for line in text.splitlines() if line.startswith('AluminOS: PCI input')]
        assert input_lines == ['AluminOS: PCI input functions=2 modern-regions=complete'], 'missing modern input device descriptors'
        assert text.index(inventory[0]) < text.index(input_lines[0]) < text.index('AluminOS: DISPLAY ready')

    dma_lines = [line for line in text.splitlines() if line.startswith('AluminOS: DMA namespace')]
    assert len(dma_lines) == 1, 'missing or duplicate authenticated DMA namespace evidence'
    match = re.fullmatch(r'AluminOS: DMA namespace roots=(\d+) nodes=(\d+) definitions=(\d+) coherent=(\d+)', dma_lines[0])
    assert match, 'incomplete DMA namespace evidence'
    dma_roots, nodes, definitions, coherent = map(int, match.groups())
    assert dma_roots == roots and roots <= nodes <= 32 * roots and definitions <= nodes and coherent <= roots
    assert text.index(inventory[0]) < text.index(dma_lines[0]) < text.index('AluminOS: TEST PASS')

    launch = [line for line in text.splitlines() if line.startswith('AluminOS: LAUNCH ')]
    assert launch == ['AluminOS: LAUNCH contract=verified'], 'missing/ambiguous trusted launch module'
    assert text.index(launch[0]) < text.index(lines[0])
    if 'AluminOS: DISPLAY ready' in text:
        device_lines = [line for line in text.splitlines() if line.startswith('AluminOS: DEVICES ')]
        expected_devices = ('AluminOS: DEVICES claimed=2 queues=4 dma=active'
                            if ('AluminOS: INPUT ready keyboard=1 pointer=1' in text or 'AluminOS: TEXT ready editors=2' in text)
                            else 'AluminOS: DEVICES claimed=2 reset=2 dma-buffers=2 reclaimed=2')
        assert device_lines == [expected_devices], 'missing genuine device/DMA evidence'
        assert text.index(dma_lines[0]) < text.index(device_lines[0]) < text.index('AluminOS: DISPLAY ready')
