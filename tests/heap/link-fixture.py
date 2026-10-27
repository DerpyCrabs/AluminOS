#!/usr/bin/env python3
"""Install the parent hook in an ISOLATED runner checkout, never the workspace.
Then link the actual x86 kernel; no substitute Active/Frames or guest execution.
"""
import pathlib
import sys

root = pathlib.Path(sys.argv[1]).resolve()
assert str(root).startswith('/tmp/aluminos-heap.'), 'isolated Spark fixture required'
main = root / 'kernel/src/main.rs'
source = main.read_text()
assert 'mod heap_growth;' not in source, 'fixture already installed; inspect parent hook instead'
assert source.count('mod heap;') == 1
assert source.count('let (frames, active) = resources.split();') == 1
source = source.replace('mod heap;', 'mod heap;\nmod heap_growth;')
source = source.replace('let (frames, active) = resources.split();', '''let (frames, active) = resources.split();
        // SAFETY: actual static FrameOwner, sole CPU, masked bootstrap interrupts.
        unsafe { heap_growth::grow(&HEAP, frames, 32 * 1024 * 1024) }
            .expect("owned heap growth fixture");''')
main.write_text(source)
