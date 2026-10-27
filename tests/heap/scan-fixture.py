#!/usr/bin/env python3
"""Generate an instrumented exact heap copy; run only on an isolated Spark host.
Usage: scan-fixture.py ROOT OUTPUT. No original source is changed.
"""
import pathlib
import sys
root, out = map(pathlib.Path, sys.argv[1:3])
plain = "--plain" in sys.argv[3:]
out.mkdir(parents=True, exist_ok=True)
source = (root / 'kernel/src/heap.rs').read_text()
original = source
# Count actual search bitmap reads and candidate iterations, with no allocations.
source += '''
std::thread_local! {
    static WORK: core::cell::Cell<(u64, u64)> = const { core::cell::Cell::new((0, 0)) };
}
pub fn work() -> (u64, u64) { WORK.with(|c| c.get()) }
fn read_work() { WORK.with(|c| { let (r, n) = c.get(); c.set((r + 1, n)); }); }
fn candidate_work() { WORK.with(|c| { let (r, n) = c.get(); c.set((r, n + 1)); }); }
'''
source = source.replace('while candidate <= last {', 'while candidate <= last {\n        candidate_work();')
if 'fn occupied(' in source:
    source = source.replace('    used[index / WORD_BITS] &', '    read_work();\n    used[index / WORD_BITS] &')
else:
    assert 'let word = used[start / WORD_BITS];' in source
    source = source.replace('let word = used[start / WORD_BITS];', 'read_work();\n        let word = used[start / WORD_BITS];')
source += '\n#[cfg(test)] mod scan_tests { use super::*; include!("' + str(root / 'tests/heap/scan-tests.rs') + '"); }\n'
if plain:
    source = original + "\npub fn work() -> (u64, u64) { (0, 0) }\n"
(out / 'heap.rs').write_text(source)
(out / 'main.rs').write_text((root / 'tests/heap/scan-benchmark.rs').read_text())
(out / 'Cargo.toml').write_text('''[package]
name = "heap-scan-benchmark"
version = "0.0.0"
edition = "2024"
[workspace]
[[bin]]
name = "heap-scan-benchmark"
path = "main.rs"
[dependencies]
fontdue = { version = "=0.9.5", default-features = false, features = ["hashbrown"] }
''')
