#!/usr/bin/env python3
"""Cross-configure symbol availability; never claim runtime behavior from a link probe.
ICU otherwise reports implemented libc functions absent because native adapter
imports intentionally prevent complete links. Verify real archive definitions.
"""
import json, os, socket, subprocess, sys
from pathlib import Path
if socket.gethostname().split('.')[0] not in ('spark-a862','lunarempire'): raise SystemExit('Use an admitted build runner')
arch=sys.argv[1]
if arch not in ('aarch64','x86_64'): raise SystemExit('Bad architecture')
w=Path(os.environ.get('CXX_WORK',str(Path(__file__).resolve().parents[2]/'target/current-sdk')))
nm=subprocess.check_output([str(w/'host/usr/lib/llvm-19/bin/llvm-nm'),'--defined-only','--format=posix',str(w/f'sysroots/{arch}/usr/lib/libc.a')],text=True)
defined={s.split()[0] for s in nm.splitlines() if len(s.split())>=3}
checks={'ac_cv_func_gettimeofday':'gettimeofday','ac_cv_func_nl_langinfo':'nl_langinfo',
        'ac_cv_func_mmap_ok':'mmap','ac_cv_func_tzset':'tzset','ac_cv_var_tzname':'tzname',
        'ac_cv_var_timezone':'timezone','ac_cv_func_pthread_mutex_lock':'pthread_mutex_lock',
        'ac_cv_search_pthread_mutex_destroy':'pthread_mutex_destroy','ac_cv_search_wcscpy':'wcscpy'}
for key,symbol in checks.items():
    if symbol not in defined: raise SystemExit('Missing actual libc definition: '+symbol)
cache=''.join(k+"='"+('none required' if k.startswith('ac_cv_search_') else 'yes')+"'\n" for k in checks)
# CODESET is in the pinned mlibc header, not inferred from host langinfo.
if 'CODESET' not in (w/f'sysroots/{arch}/usr/include/bits/nl_item.h').read_text():
    raise SystemExit('Missing CODESET')
cache+="ac_cv_nl_langinfo_codeset=CODESET\n"
(w/f'build/{arch}-icu/libc-capabilities.cache').write_text(cache)
(w/f'logs/browser/{arch}/icu-capabilities.json').write_text(json.dumps(checks,indent=2)+'\n')
