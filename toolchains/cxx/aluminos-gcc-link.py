#!/usr/bin/env python3
"""Clang's generic x86 AluminOS driver delegates linking to <triple>-gcc.
Translate that driver dialect to real LLD; never invoke host GCC or Linux CRT.
This tool only handles the static freestanding link dialect used by Meson.
"""
import os
from pathlib import Path
import sys
llvm = Path(os.environ['ALUMINOS_LLVM'])
args = []
it = iter(sys.argv[1:])
for arg in it:
    if arg in ('-m64', '-nostdlib', '-fuse-ld=lld'):
        continue
    if arg.startswith('-Wl,'):
        args.extend(arg[4:].split(','))
    elif arg == '-Xlinker':
        args.append(next(it))
    elif arg in ('-o', '-L', '-l'):
        args.extend((arg, next(it)))
    elif arg in ('-static', '-r', '--version') or arg.startswith(('-L', '-l', '--sysroot=')):
        args.append(arg)
    elif not arg.startswith('-') and arg.endswith(('.o', '.a')):
        args.append(arg)
    else:
        raise SystemExit('Unsupported AluminOS link argument: ' + arg)
os.execv(llvm / 'ld.lld', ['ld.lld', *args])
