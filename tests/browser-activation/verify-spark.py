#!/usr/bin/env python3
"""Focused production tar-parser tests; run only on Spark2/3. No guest claim."""
import os, socket, subprocess
from pathlib import Path
assert socket.gethostname() in ('spark-a862', 'spark-acb5')
root = Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/browser-activation-0077/source' in str(root)
os.environ['CARGO_BUILD_JOBS'] = '8'
e = root / 'tests/browser-activation/evidence'
e.mkdir(exist_ok=True)
source = (root / 'kernel/src/browser_guest.rs').read_text()
assert 'aluminos_filesystem::archive::parse(resources,96,MAX_RESOURCE_FILE)' in source
fixture = e / 'parser.rs'
archive = root / 'services/filesystem/src/archive.rs'
fixture.write_text('extern crate alloc;\n#[path="' + str(archive) + '"] mod archive;\n' + (root / 'tests/browser-activation/parser-tests.rs').read_text())
subprocess.run([str(Path.home()/'.cargo/bin/rustc'), '+nightly-2026-10-26', '--edition=2024', '--test', str(fixture), '-o', str(e/'parser-tests')], check=True)
subprocess.run([str(e/'parser-tests')], check=True)
