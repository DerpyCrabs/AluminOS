#!/usr/bin/env python3
"""Compile two allocator-port members on Spark2 using the frozen parent's flags."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('parent', type=Path)
p.add_argument('output', type=Path)
a = p.parse_args()
if platform.node() != 'spark-a862':
    p.error('This pinned compiler recipe runs only on spark-2.')
source = Path(__file__).resolve().parent
project = source.parents[2]
parent = a.parent.resolve(strict=True)
output = a.output.resolve()
sha = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
assert sha(parent/'descriptor.json') == 'd9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c'
descriptor = json.loads((parent/'descriptor.json').read_text())
provenance = json.loads((parent/'member-provenance.json').read_text())
assert provenance['libc_sha256'] == next(r['sha256'] for r in descriptor['archives'] if r['name'] == 'libc.a')
for name, digest in provenance['members'].items(): assert sha(parent/name) == digest
recorded = json.loads((parent/'os-derivative.json').read_text())['commands']
output.mkdir()
subprocess.run(['python3', str(source/'prepare.py'), str(source/'rpmalloc-2.0.1.tar.gz'), str(output/'prepared')], check=True)
prepared = output/'prepared/rpmalloc-beef233c176b235587c0145f765e4316e5ca60d1/rpmalloc'
commands = []
for name, src in [('rpmalloc-rpmalloc.o', prepared/'rpmalloc.c'), ('rpmalloc-native.o', source/'native.c')]:
    record, = [c for c in recorded if '-c' in c['argv'] and Path(c['argv'][-1]).name == name]
    argv = record['argv'][:]
    cc = Path(argv[0])
    assert sha(cc) == '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
    assert argv.count('-DENABLE_DECOMMIT=0') == 1
    argv[argv.index('-DENABLE_DECOMMIT=0')] = '-DENABLE_DECOMMIT=1'
    argv[argv.index('-c')+1] = str(src)
    argv[argv.index('-o')+1] = str(output/name)
    argv[argv.index('-MF')+1] = str(output/(name+'.d'))
    argv[1:1] = ['-I'+str(project/'personality/libc/include'), '-I'+str(prepared), '-DALUMINOS_RPMALLOC_RESERVE_COMMIT=1']
    env = dict(os.environ, LD_LIBRARY_PATH='/home/crab/Projects/AluminOS-closure15-normal01/work/host/usr/lib/aarch64-linux-gnu')
    result = subprocess.run(argv, cwd=record['cwd'], env=env, capture_output=True, text=True, timeout=60)
    (output/(name+'.log')).write_text(result.stdout+result.stderr)
    commands.append(dict(argv=argv, cwd=record['cwd'], exit=result.returncode))
    (output/'commands.json').write_text(json.dumps(commands, indent=2)+'\n')
    result.check_returncode()
    nm = cc.with_name('llvm-nm')
    def undefined(path):
        raw = subprocess.check_output([str(nm), '-u', str(path)], env=env, text=True)
        return sorted(line.split()[-1] for line in raw.splitlines() if line.strip())
    old, new = undefined(parent/name), undefined(output/name)
    added = sorted(set(new)-set(old))
    assert set(added) <= {'aluminos_libc_v1_AnonReserve', 'aluminos_libc_v1_AnonCommit', 'aluminos_libc_v1_AnonRelease'}, added
    commands[-1].update(old_undefined=old, new_undefined=new, added_undefined=added)
proof = dict(parent_descriptor_sha256=sha(parent/'descriptor.json'), parent_libc_sha256=provenance['libc_sha256'],
    members={name:sha(output/name) for name in provenance['members']}, commands=commands,
    inputs={str(f.relative_to(project)):sha(f) for f in [source/'prepare.py', source/'native.c', source/'rpmalloc-2.0.1.tar.gz', project/'personality/libc/include/aluminos/runtime-v1.h', Path(__file__).resolve()]},
    scope='Only two allocator implementation members compiled; no Ladybird or public allocator header changes. No guest/performance acceptance.')
(output/'proof.json').write_text(json.dumps(proof, indent=2)+'\n')
print(json.dumps(dict(status='compiled', members=proof['members'], evidence=str(output/'proof.json'))))
