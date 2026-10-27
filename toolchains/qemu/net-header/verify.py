#!/usr/bin/env python3
"""Verify source isolation and artifact identity on Spark2 after focused proof."""
import hashlib
import json
from pathlib import Path
import socket
import subprocess

assert socket.gethostname().split('.')[0] == 'spark-a862'
root = Path('/home/crab/qemu-tsc-deadline-net-header')
old = Path('/home/crab/qemu-tsc-deadline-slirp')
proof = root / 'proof'
scripts = Path(__file__).resolve().parent


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def source_diff(a, b):
    # Bytecode embeds the source root; it is not a QEMU C source input.
    return sorted(k for k in a.keys() | b.keys()
                  if '__pycache__' not in Path(k).parts and not k.endswith('.pyc')
                  and a.get(k) != b.get(k))


before = json.loads((proof / 'old-source-before.json').read_text())
after = json.loads((proof / 'old-source-after.json').read_text())
assert before == after, 'old source was changed'
for phase in ['before', 'after']:
    new = json.loads((proof / f'new-source-{phase}.json').read_text())
    changed = source_diff(before, new)
    assert changed == ['hw/net/virtio-net.c'], changed
    print(f'Source delta {phase}: {changed}; old source full inventory unchanged')

subprocess.run(['python3', str(scripts / 'rom-snapshot.py'),
                str(root / 'src/qemu-8.2.2/pc-bios'), str(root / 'output/pc-bios'),
                str(proof / 'qemu-roms.json')], check=True)
romhash = sha(proof / 'qemu-roms.json')
assert romhash == 'ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4'
assert sha(old / 'build/qemu-system-x86_64') == 'a958341cffa899c9303db4891598f8e84c823544e6131e2a4cb46a8178517072'
binaryhash = sha(root / 'build/qemu-system-x86_64')
assert binaryhash == sha(root / 'output/qemu-system-x86_64')
assert sha(root / 'sysroot/usr/lib/aarch64-linux-gnu/libslirp.a') == '7e0af01f606c4aa66a0cd13ae1c8dc44cab69c502ba27553bd714140ea2fa1c8'
assert (root / 'build/config-host.h').read_bytes() == (old / 'build/config-host.h').read_bytes()
deps = subprocess.check_output(['ldd', str(root / 'output/qemu-system-x86_64')], text=True)
assert 'libslirp' not in deps and 'not found' not in deps
artifact = {'root': str(root), 'executable': str(root / 'build/qemu-system-x86_64'),
            'sha256': binaryhash, 'rom_path': str(root / 'src/qemu-8.2.2/pc-bios'),
            'rom_manifest_sha256': romhash,
            'old_binary_sha256': sha(old / 'build/qemu-system-x86_64'),
            'patch_sha256': sha(root / 'downloads/0004-modern-rx-num-buffers.patch'),
            'source_sha256': sha(root / 'src/qemu-8.2.2/hw/net/virtio-net.c'),
            'source_delta': ['hw/net/virtio-net.c'],
            'libslirp_static_sha256': sha(root / 'sysroot/usr/lib/aarch64-linux-gnu/libslirp.a')}
(proof / 'artifact.json').write_text(json.dumps(artifact, indent=2) + '\n')
print(json.dumps(artifact, indent=2))
