#!/usr/bin/env python3
"""Focused host execution and freestanding x86 compilation, isolated Spark only."""
import hashlib, json, os, socket, subprocess
from pathlib import Path
root = Path(__file__).resolve().parents[2]
assert socket.gethostname() in ('spark-a862', 'spark-acb5')
assert '/AluminOS-runs/browser-interaction-' in str(root)
evidence = root/'tests/browser-interaction/evidence'
evidence.mkdir(exist_ok=True)
cargo = [str(Path.home()/'.cargo/bin/cargo'), '+nightly-2026-10-26']
manifest = ['--manifest-path', str(root/'tests/browser-interaction/Cargo.toml')]
def run(name, args, success=True):
    p = subprocess.run(args, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (evidence/name).write_bytes(('COMMAND '+repr(args)+'\n').encode()+p.stdout+f'\nEXIT {p.returncode}\n'.encode())
    print(name, p.returncode, p.stdout.decode()[-5000:], flush=True)
    assert (p.returncode == 0) == success
    return p.stdout
source = root/'personality/browser-interaction/src/lib.rs'
original = source.read_text()
try:
    assert 'u32::from(i.is_current(id))' in original
    source.write_text(original.replace('u32::from(i.is_current(id))', '1'))
    (evidence/'red-mutation.txt').write_text('Replace real service is_current result with constant 1. External owner focus must invalidate the cached session.\n')
    run('red.log', cargo+['test']+manifest+['-j8','real_exports_and_ownership','--','--nocapture'], False)
finally:
    source.write_text(original)
run('green.log', cargo+['test']+manifest+['-j8'])
obj = root/'interaction-exports.o'
run('x86.log', cargo+['rustc']+manifest+['--lib','--target','x86_64-unknown-none','-j8','--','--emit=obj='+str(obj),'-C','codegen-units=1'])
symbols = run('symbols.log', ['llvm-nm','--defined-only',str(obj)])
for name in ['focus','is_current','key','commit','cancel','command']:
    assert (' T aluminos_browser_v1_interaction_'+name+'\n').encode() in symbols
run('c-layout.log', ['clang','--target=x86_64-unknown-none','-ffreestanding','-std=c11','-Wall','-Werror','-I'+str(root/'personality/libc/browser/include'),'-c',str(root/'tests/browser-interaction/abi.c'),'-o',str(root/'abi.o')])
paths = sorted(p for base in ['personality/browser-interaction','tests/browser-interaction','services/interaction'] for p in (root/base).rglob('*') if p.is_file() and 'target' not in p.parts and 'evidence' not in p.parts)
paths += [root/'personality/libc/browser/include/aluminos/interaction-v1.h']
(evidence/'source.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(root))+'\n' for p in paths))
(evidence/'provenance.txt').write_text(socket.gethostname()+'\n'+str(root)+'\n'+subprocess.check_output([cargo[0], cargo[1], '--version'],text=True)+subprocess.check_output([str(Path.home()/'.cargo/bin/rustc'),cargo[1],'--version','--verbose'],text=True))
(evidence/'objects.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+p.name+'\n' for p in [obj,root/'abi.o']))
