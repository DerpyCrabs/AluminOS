#!/usr/bin/env python3
"""Compile and run the bounded production namespace extraction fixture on a runner."""
from pathlib import Path
import subprocess
import tempfile
root = Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory(prefix='aluminos-namespace-') as directory:
    binary = Path(directory) / 'namespace-test'
    subprocess.run(['clang', '-std=c11', '-Wall', '-Wextra', '-Werror', '-O1',
                    '-ffunction-sections', '-fdata-sections', '-DEXPECT_NAMESPACE_EVIDENCE',
                    '-I', str(root / 'firmware/acpi/vendor/uacpi/include'),
                    str(root / 'firmware/acpi/tests/namespace_dma.c'),
                    '-Wl,--gc-sections', '-o', str(binary)], check=True)
    subprocess.run([str(binary)], check=True)
