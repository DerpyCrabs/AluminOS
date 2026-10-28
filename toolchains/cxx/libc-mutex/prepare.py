#!/usr/bin/env python3
"""Generate exact-source mutex functions; refuses any unreviewed source revision."""
from pathlib import Path
import hashlib, difflib
p=Path(__file__).resolve().parent
src=(p/'upstream-threads.cpp').read_text()
assert hashlib.sha256(src.encode()).hexdigest()=='a7497b58bd8d89a24e8831347e62d282acc80ef73979c602e852de2e93725e40'
old='&expected, this_tid | __mlibc_mutex::mutex_waiters_bit, false, __ATOMIC_ACQUIRE, __ATOMIC_ACQUIRE)'
new='&expected, this_tid, false, __ATOMIC_ACQUIRE, __ATOMIC_ACQUIRE)'
assert src.count(old)==1
candidate=src.replace(old,new)
(p/'candidate.patch').write_text(''.join(difflib.unified_diff(src.splitlines(True),candidate.splitlines(True),fromfile='a/options/internal/generic/threads.cpp',tofile='b/options/internal/generic/threads.cpp')))
for name,text in [('baseline',src),('candidate',candidate)]:
    functions=text[text.index('int thread_mutex_timedlock('):text.index('int thread_mutexattr_gettype(')]
    (p/(name+'.inc')).write_text('namespace '+name+' {\nusing namespace mlibc;\n'+functions+'}\n')
