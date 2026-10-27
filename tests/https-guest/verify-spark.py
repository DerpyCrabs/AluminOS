#!/usr/bin/env python3
"""Focused host tests on an isolated Spark only. No VM or ARM target build."""
import os
import pathlib
import socket
import subprocess

root = pathlib.Path(__file__).resolve().parents[2]
assert socket.gethostname() in ('spark-a862', 'spark-acb5'), 'Spark 2/3 only'
assert root.name.startswith('https-guest.'), 'isolated snapshot required'
os.chdir(root)
os.environ['PATH'] = str(pathlib.Path.home() / '.cargo/bin') + ':' + os.environ['PATH']
os.environ['CARGO_BUILD_JOBS'] = '8'
evidence = root / 'tests/https-guest/evidence'
evidence.mkdir(exist_ok=True)
source = root / 'kernel/src/network_guest.rs'
original = source.read_text()
command = ['cargo', '+nightly-2026-10-26', 'test', '-j', '8', '--manifest-path',
           'tests/https-guest/Cargo.toml', '--lib']

def run(name, success):
    result = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=120)
    (evidence / name).write_text(result.stdout)
    print(name, result.returncode, flush=True)
    assert (result.returncode == 0) == success, result.stdout
    return result.stdout

# Mutation-red checks use the exact production helper source in this disposable
# snapshot, then restore it. Require assertion failures, not compiler failures.
mutations = {
    'red-status.log': ('!status.starts_with("HTTP/1.1 200 ")', '!status.starts_with("HTTP/1.1 ")'),
    'red-body.log': ('self.expected.get(self.body_len) != Some(&byte)', 'self.body_len >= BODY_LEN'),
    'red-backpressure.log': ('self.chunks.push_front(chunk); Ok(())', 'self.bytes -= len; drop(chunk); Ok(())'),
}
try:
    for name, (before, after) in mutations.items():
        assert original.count(before) == 1
        source.write_text(original.replace(before, after))
        log = run(name, False)
        assert 'test result: FAILED' in log and 'panicked at' in log, log
finally:
    source.write_text(original)
run('green.log', True)
print('PASS: production HTTP/reassembly/backpressure helpers; actual TLS driver guest pending')
