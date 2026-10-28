#!/usr/bin/env python3
"""Run from an isolated source snapshot, never modify production allocator."""
from pathlib import Path
root = Path(__file__).resolve().parents[3]
source = (root / 'kernel/src/heap.rs').read_text()
start = source.index('fn units(layout: Layout)')
end = source.index('// SAFETY: reservation tracks', start)
body = source[start:end].replace('fn reserve(', 'pub fn reserve(')
(Path(__file__).parent / 'baseline.rs').write_text('use core::alloc::Layout;\nconst UNIT: usize = 16;\nconst WORD_BITS: usize = usize::BITS as usize;\n' + body)
