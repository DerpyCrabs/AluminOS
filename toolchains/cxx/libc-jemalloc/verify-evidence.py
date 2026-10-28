#!/usr/bin/env python3
"""Compile evidence checks, not a native lifecycle test. Spark2 only."""
import json,pathlib,shlex,socket,sys
assert socket.gethostname().split('.')[0]=='spark-a862'
out=pathlib.Path(sys.argv[1]).resolve()
commands=json.loads((out/'commands.json').read_text())
baseline=json.loads((out/'baseline.json').read_text())
cwd=pathlib.Path(baseline['record']['directory'])
port=pathlib.Path(__file__).resolve().parent
work=pathlib.Path('/home/crab/Projects/AluminOS-closure15-normal01/work')
assert not json.loads((out/'failures.json').read_text())
for c in commands:
 a=c['argv'];assert '-march=armv8-a' in a and '-mno-outline-atomics' in a
 assert not any('march=native' in x or 'mcpu=native' in x for x in a)
names=[x.split()[-1] for x in (out/'defined-symbols.txt').read_text().splitlines() if x.strip()]
assert names and all(n.startswith('aluminos_je_') for n in names)
assert 'aluminos_je_malloc' in names and 'aluminos_je_free' in names
undefined={x.split()[-1] for x in (out/'undefined-symbols.txt').read_text().splitlines()}
for n in ['mmap','munmap','madvise','mprotect','syscall','getenv','readlink','pthread_mutex_init','pthread_mutex_lock','pthread_key_create','sysconf','clock_gettime']:
 assert n not in undefined,n
headers=set()
for f in out.glob('final/*.d'):
 text=f.read_text().replace('\\\n',' ')
 for item in shlex.split(text.split(':',1)[1]):
  h=pathlib.Path(item);h=(h if h.is_absolute() else cwd/h).resolve()
  # Every input is the private source, pinned accepted baseline, or the
  # explicitly verified Clang toolchain inside that baseline.
  assert h.is_relative_to(port) or h.is_relative_to(out) or h.is_relative_to(work),str(h)
  assert h.exists(),str(h)
  headers.add(str(h))
(out/'dependency-inputs.txt').write_text(''.join(h+'\n' for h in sorted(headers)))
result={'compile_translation_units':len(commands)//2,'namespace_passes':2,'private_prefix_definitions':len(names),'dependency_inputs':len(headers),'host_header_leakage':False,'public_interposition':False,'runtime_executed':False,'final_link_exit_code':json.loads((out/'closure-status.json').read_text())['exit_code']}
(out/'verification.json').write_text(json.dumps(result,indent=2)+'\n')
print(json.dumps(result))
