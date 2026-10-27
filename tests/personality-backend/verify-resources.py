#!/usr/bin/env python3
"""Spark3-only resource import regressions; no guest and no fabricated authority."""
from pathlib import Path
import socket, subprocess, json, hashlib, posixpath
assert socket.gethostname() == 'spark-acb5'
root = Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/personality-backend-0060/source' in str(root)
source = root/'kernel/src/personality_backend.rs'
evidence = root/'tests/personality-backend/evidence'
original = source.read_text()
command = [str(Path.home()/'.cargo/bin/cargo'), '+nightly-2026-10-26', 'test', '--manifest-path', 'tests/personality-backend/Cargo.toml', '-j8']
records = []
def run(name, cmd, success):
    p = subprocess.run(cmd, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (evidence/name).write_bytes(p.stdout)
    records.append({'command':cmd, 'log':name, 'exit':p.returncode})
    (evidence/'resource-commands.json').write_text(json.dumps(records, indent=2)+'\n')
    print(name, p.returncode, flush=True)
    assert (p.returncode == 0) == success, p.stdout.decode()[-6000:]
    if not success: assert b'test result: FAILED' in p.stdout, p.stdout.decode()
mutations = {
    'red-resource-readonly.log': ('let permissions = Permissions { read: true, write: false, execute: kind == FileKind::Directory };', 'let permissions = Permissions { read: true, write: true, execute: kind == FileKind::Directory };'),
    'red-resource-owned-copy.log': ('candidate.fs.write(p, 0, bytes).map_err(fs_error)?', 'candidate.fs.write(p, 0, &[]).map_err(fs_error)?'),
    'red-resource-capacity.log': ('if plan.len() + 1 >= FILE_LIMIT', 'if false'),
    'red-resource-atomicity.log': ('candidate.fs.create_dir(p).map_err(fs_error)?;', 'self.fs.create_dir(p).map_err(fs_error)?; return Err(Error::Io);'),
}
try:
    for name, (before, after) in mutations.items():
        assert before in original
        source.write_text(original.replace(before, after, 1))
        run(name, command, False)
finally:
    source.write_text(original)
run('green-resources.log', command, True)
run('resource-x86-driver.log', ['python3', 'tests/personality-backend/verify-spark.py', '--x86-only'], True)
manifest = root/'personality/libc/browser-entry/resources.lock.json'
files = json.loads(manifest.read_text()); directories = {'/'}
for f in files:
    p = posixpath.dirname(f['destination'])
    while p != '/':
        directories.add(p); p = posixpath.dirname(p)
measurement = dict(files=len(files), directories_including_root=len(directories), objects=len(files)+len(directories), bytes=sum(f['bytes'] for f in files), maximum_file_bytes=max(f['bytes'] for f in files), object_limit=128, manifest_sha256=hashlib.sha256(manifest.read_bytes()).hexdigest())
assert measurement['objects'] <= measurement['object_limit']
(evidence/'resource-layout.json').write_text(json.dumps(measurement, indent=2)+'\n')
(evidence/'resource-api.txt').write_text("pub struct ResourceFile<'a> { pub path: &'a [u8], pub data: &'a [u8] }\npub fn Backend::install_resources(&mut self, files: &[ResourceFile<'_>]) -> native::Result<()>\nbackend_sha256="+hashlib.sha256(source.read_bytes()).hexdigest()+'\n')
