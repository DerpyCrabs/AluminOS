#!/usr/bin/env python3
"""Focused integration wiring checks, not privileged execution evidence."""
from pathlib import Path
import re, runpy
root = Path(__file__).resolve().parents[2]
scheduler = (root/'kernel/scheduler/src/lib.rs').read_text()
assert 'target_arch' not in scheduler, 'generic scheduler must use build-time backend selection'
assert 'backend.rs' in scheduler
adapter = (root/'kernel/src/thread_runtime.rs').read_text()
disable = adapter.split('fn disable(&self)', 1)[1].split('fn restore', 1)[0]
assert 'native_threads_allowed()' in disable, 'real adapter must gate every scheduler mask'
assert 'fatal("thread-panic-boundary")' in disable
assert disable.index('native_threads_allowed()') < disable.index('disable_interrupts()')
panic = (root/'kernel/src/component_runtime.rs').read_text()
gate = panic.split('fn native_threads_allowed()', 1)[1].split('\n}', 1)[0]
for expression in ['!BOUNDARY.load(Ordering::SeqCst)', '!PANICKING.load(Ordering::SeqCst)', 'FATAL.load(Ordering::SeqCst).is_null()']:
    assert expression in gate, f'production gate must require {expression}'
main = (root/'kernel/src/main.rs').read_text()
assert 'mod thread_smoke;' in main and 'thread_smoke::run(' in main, 'real main must call smoke'
manifest = (root/'kernel/Cargo.toml').read_text()
assert 'test-threads = ["test-display", "dep:aluminos-scheduler"]' in manifest
smoke = (root/'kernel/src/thread_smoke.rs').read_text()
assert smoke.index('drop(setup_mask)') < smoke.index('scheduler.run(8)')
assert smoke.index('let cleanup_mask') < smoke.index('drop(scheduler)') < smoke.index('drop(cleanup_mask)')
assert 'Frames' in smoke and 'BootstrapHost' in smoke and 'ProbeTls::allocate' in smoke
assert 'aarch64/context.rs' not in (root/'tests/architecture/src/context_tests.rs').read_text()
print('PASS: production main/feature, real three-state panic gate, Host adapter, bounded dispatch and masked heap ownership; no runtime claim')

code_only = runpy.run_path(str(root/'scripts/arch-check.py'))['code_only']
ceilings = {
    'kernel/scheduler/build.rs': 0, 'kernel/scheduler/src/lib.rs': 22,
    'kernel/scheduler/src/model_context.rs': 2, 'kernel/scheduler/src/tests.rs': 12,
    'kernel/src/thread_runtime.rs': 3, 'kernel/src/thread_smoke.rs': 9,
    'arch/x86_64/context.rs': 13, 'tests/architecture/src/context_tests.rs': 1,
}
for path, ceiling in ceilings.items():
    observed = len(re.findall(r'\bunsafe\b', code_only((root/path).read_text())))
    assert observed == ceiling, (path, observed, ceiling)
print('PASS: exact owned-file unsafe ceilings match ADR0034')
