#!/usr/bin/env python3
"""Spark-only pure tests and real x86 adapter compilation. Never boots a VM."""
import os, socket, subprocess, hashlib, sys
from pathlib import Path
assert socket.gethostname() in ('spark-a862','spark-acb5')
root=Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/personality-threads-0073/source' in str(root)
os.chdir(root);os.environ['CARGO_BUILD_JOBS']='8'
e=root/'tests/personality-threads/evidence';e.mkdir(exist_ok=True)
cargo=[str(Path.home()/'.cargo/bin/cargo'),'+nightly-2026-10-26']
def run(name,args,ok=True):
    p=subprocess.run(args,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
    (e/name).write_bytes(p.stdout);print(name,p.returncode,flush=True)
    assert (p.returncode==0)==ok,p.stdout.decode()[-10000:]
    if not ok:assert b'test result: FAILED' in p.stdout
if not any(flag in sys.argv for flag in ('--x86-only','--object-only','--symbols-only')):
    source=root/'personality/libc/thread-runtime/src/lib.rs';old=source.read_text()
    try:
        source.write_text(old.replace('if raw != 0 || guard > 4096','if guard > 4096'))
        run('red-raw-authority.log',cargo+['test','--manifest-path','tests/personality-threads/Cargo.toml','-j8'],False)
    finally:source.write_text(old)
    run('green-host.log',cargo+['test','--manifest-path','tests/personality-threads/Cargo.toml','-j8'])
# Fixture edits stay in this isolated copy and are restored. Skip archive-input
# discovery in build.rs only: cargo check emits no final link and needs no C++
# archive at all. Actual Rust feature=test-cxx Host/mapping/TLS code is compiled.
paths=[root/'kernel/src/main.rs',root/'kernel/Cargo.toml',root/'kernel/build.rs',root/'Cargo.toml']
original=[p.read_text() for p in paths]
fixture='''
mod personality_threads;
extern "C" fn thread_fixture_fatal()->! { component_runtime::fatal("thread-compile-fixture") }
aluminos_libc_thread_runtime::export_threads!(THREAD_FIXTURE,personality_threads::Backend,thread_fixture_fatal);
'''
try:
    paths[0].write_text(original[0]+fixture)
    paths[1].write_text(original[1]+'\naluminos-libc-thread-runtime = { path = "../personality/libc/thread-runtime" }\n')
    paths[2].write_text(original[2].replace('if cxx {','if false {',1))
    paths[3].write_text(original[3].replace('exclude = [','exclude = ["personality/libc/thread-runtime",',1))
    if '--object-only' not in sys.argv and '--symbols-only' not in sys.argv:
        run('x86-check.log',cargo+['check','-p','aluminos-kernel','--features','test-cxx','--target','x86_64-unknown-none','-j8'])
    if '--symbols-only' not in sys.argv: run('x86-object.log',cargo+['rustc','-p','aluminos-kernel','--features','test-cxx','--target','x86_64-unknown-none','-j8','--','--emit=obj','-Zno-link'])
    objects=list((root/'target/x86_64-unknown-none/debug').rglob('aluminos_kernel.o'))
    assert objects
    run('x86-symbols.log',['llvm-nm']+list(map(str,objects)))
    symbols=(e/'x86-symbols.log').read_text()
    symbols='\n'.join(line for line in symbols.splitlines() if 'aluminos_libc_' in line or 'personality_threads' in line)+'\n'
    (e/'x86-symbols.log').write_text(symbols)
    for name in ['AllocateTcb','PrepareStack','Clone','TcbSet','GetCurrentStackInfo','Exit']:
        assert any(line.split()[-2:] == ['T','aluminos_libc_v1_'+name] for line in symbols.splitlines())
    assert 'U aluminos_libc_thread_enter_v1' in symbols
    (e/'export-check.txt').write_text('Six pinned thread exports defined; genuine upstream thread_enter_v1 is an unresolved link dependency. Actual native adapter object only, no C++ final link or guest claim.\n')
finally:
    for p,s in zip(paths,original):p.write_text(s)
(e/'fixture.rs.txt').write_text(fixture)
files=['kernel/src/personality_threads.rs','arch/x86_64/personality_tls.rs','personality/libc/thread-runtime/src/lib.rs','personality/libc/thread-runtime/src/mapping.rs','kernel/src/personality_backend.rs','kernel/scheduler/src/lib.rs','tests/personality-threads/src/lib.rs','tests/personality-threads/verify-spark.py']
(e/'tested.sha256').write_text(''.join(hashlib.sha256((root/p).read_bytes()).hexdigest()+'  '+p+'\n' for p in files))
