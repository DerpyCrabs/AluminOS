#!/usr/bin/env python3
"""Require the completed heap-backed filesystem guest interaction."""
import sys
from pathlib import Path

def verify(text):
    marker = 'AluminOS: RAM-FS create/write/read/truncate/remove=ok'
    assert text.splitlines().count(marker) == 1, 'missing or duplicate filesystem interaction'
    assert text.index('AluminOS: ACPI reread checksum=ok') < text.index(marker) < text.index('AluminOS: TEST ')


if __name__ == "__main__":
    for argument in sys.argv[1:]:
        verify(Path(argument).read_text(errors="replace"))
        print(f"{argument}: filesystem evidence verified")
