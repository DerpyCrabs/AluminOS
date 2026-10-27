#!/usr/bin/env python3
import hashlib, json, socket, subprocess
from pathlib import Path
assert socket.gethostname() in ('spark-a862','spark-acb5')
r=Path(__file__).resolve().parents[2]
e=r/'tests/browser-activation/evidence';e.mkdir(exist_ok=True)
objects=list((r/'target/x86_64-unknown-none/release').rglob('aluminos_kernel.o'))
assert len(objects)==1,objects
p=subprocess.run(['llvm-nm',str(objects[0])],check=True,capture_output=True,text=True)
lines=[l for l in p.stdout.splitlines() if 'aluminos_libc_' in l or 'aluminos_browser_' in l or 'aluminos_native_entry' in l]
(e/'x86-symbols.log').write_text('\n'.join(lines)+'\n')
defined={l.split()[-1] for l in lines if len(l.split())>=3 and l.split()[-2]=='T'}
thread={'aluminos_libc_v1_'+n for n in ['AllocateTcb','PrepareStack','Clone','TcbSet','GetCurrentStackInfo','Exit']}
libc={s for s in defined if s.startswith('aluminos_libc_')}-thread
queue={'aluminos_browser_v1_'+n for n in ['enqueue','assert_owner_thread','enqueue_after','cancel_task','dispatch_one','request_quit','quit_requested']}
services={'aluminos_browser_v1_'+n for n in ['present','request_start','request_cancel']}
assert len(libc)==85 and thread<=defined and queue<=defined and services<=defined
assert len({s for s in defined if s.startswith('aluminos_browser_v1_')})==10
undefined={l.split()[-1] for l in lines if l.split()[-2]=='U'}
expected={'aluminos_browser_entry_v1_start','aluminos_browser_entry_v1_pump','aluminos_browser_v1_response_headers','aluminos_browser_v1_response_chunk','aluminos_browser_v1_response_finish','aluminos_libc_thread_enter_v1'}
assert expected<=undefined,expected-undefined
assert 'aluminos_native_entry_v1' not in undefined
(e/'export-check.txt').write_text('Actual Browser object: 85 libc + 6 thread + 7 queue + 3 browser service definitions. Genuine entry/response/thread helper unresolved dependencies; no small Cxx entry dependency. Object evidence only, final archive resolution and guest acceptance remain parent-owned.\n')
files=['kernel/src/browser_guest.rs','kernel/src/browser_owner.rs','kernel/src/browser_services.rs','kernel/src/personality_threads.rs','kernel/src/personality_backend.rs','kernel/src/main.rs','kernel/build.rs','kernel/Cargo.toml','kernel/scheduler/src/lib.rs','services/filesystem/src/archive.rs','Cargo.toml','Cargo.lock']
(e/'x86-tested.sha256').write_text(''.join(hashlib.sha256((r/f).read_bytes()).hexdigest()+'  '+f+'\n' for f in files))
(e/'object.sha256').write_text(hashlib.sha256(objects[0].read_bytes()).hexdigest()+'  '+str(objects[0])+'\n')
print((e/'export-check.txt').read_text())
