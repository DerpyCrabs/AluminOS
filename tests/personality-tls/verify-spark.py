#!/usr/bin/env python3
"""Run only in an isolated Spark2/3 source copy. No linking/VM or fake provider."""
from pathlib import Path
import os
import socket
import subprocess

assert socket.gethostname() in ('spark-a862', 'spark-acb5')
root = Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/personality-tls-0059/source' in str(root)
os.chdir(root)
evidence = root / 'tests/personality-tls/evidence'
evidence.mkdir(exist_ok=True)
cargo = str(Path.home() / '.cargo/bin/cargo')
base = [cargo, '+nightly-2026-10-26']
tests = base + ['test', '--manifest-path', 'tests/personality-tls/Cargo.toml', '-j8']
def run(name, command, success):
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (evidence / name).write_bytes(result.stdout)
    assert (result.returncode == 0) == success, result.stdout.decode()
    if not success:
        assert b'test result: FAILED' in result.stdout, result.stdout.decode()
source = root / 'arch/x86_64/personality_tls.rs'
original = source.read_text()
# Behavioral negative controls, not just a missing-module compilation failure.
mutations = {
    'red-overlap.log': ('if *self != expected', 'if false && *self != expected'),
    'red-padding.log': ('let tcb_offset = round(tls_span, alignment)?;', 'let tcb_offset = tls_span;'),
    'red-overflow.log': ('a.checked_add(b).ok_or(Error::Overflow)', 'Ok(a.wrapping_add(b))'),
    'red-tpoff.log': ('let tls_offset = tcb_offset - tls_span;', 'let tls_offset = 0;'),
}
try:
    for name, (before, after) in mutations.items():
        assert before in original
        source.write_text(original.replace(before, after, 1))
        run(name, tests, False)
finally:
    source.write_text(original)
run('green.log', tests, True)
# Only the isolated copy receives a module hook. This compiles the production
# Frames/Pages implementation and real owner, with no synthetic Active authority.
main = root / 'kernel/src/main.rs'
old = main.read_text()
fixture = '''
#[path = "../../arch/x86_64/personality_tls.rs"]
mod personality_tls_fixture;
#[allow(dead_code)]
fn personality_tls_owner_boundary<'a>(
    frames: &'a frame_owner::Frames,
    image: personality_tls_fixture::TlsMetadata,
    bytes: &[u8],
    descriptor: &personality_tls_fixture::TcbLayoutV1,
    thread: personality_tls_fixture::InitialThread,
) {
    // Type-check only: no invocation, no fake backing and no activation proof.
    let _constructor: unsafe fn(_, _, _, _, _) -> Result<personality_tls_fixture::Owner<'a>, personality_tls_fixture::Error>
        = personality_tls_fixture::Owner::construct;
    let _ = (frames, image, bytes, descriptor, thread);
}
'''
try:
    main.write_text(old + fixture)
    run('x86-check.log', base + ['check', '-p', 'aluminos-kernel', '--target', 'x86_64-unknown-none', '-j8'], True)
finally:
    main.write_text(old)
(evidence / 'fixture.rs.txt').write_text(fixture)
