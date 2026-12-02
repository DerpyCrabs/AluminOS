#!/usr/bin/env python3
"""Generate C type checks from the Rust export declarations (no compilation)."""
from pathlib import Path
import re
root=Path(__file__).resolve().parents[1]
text=(root/'src/exports.rs').read_text()
base={'i32':'int','u32':'unsigned int','i64':'long','isize':'long','usize':'unsigned long','bool':'bool','()':'void','!':'void','core::ffi::c_void':'void','core::ffi::c_char':'char'}
base.update({'$crate::abi::'+n:'struct '+c for n,c in [('Stat','stat'),('Timespec','timespec'),('Sockaddr','sockaddr'),('Msghdr','msghdr'),('Pollfd','pollfd'),('Termios','termios'),('Rusage','rusage'),('Rlimit','rlimit')]})
base['$crate::abi::Sigset']='sigset_t'
base.update({'$crate::vectored::IoVec':'struct iovec','$crate::abi::Statvfs':'struct statvfs'})
def ctype(t):
 t=t.strip()
 if t.startswith('*mut '):return ctype(t[5:])+' *'
 if t.startswith('*const '):return 'const '+ctype(t[7:])+' *'
 return base[t]
lines=['/* Generated from src/exports.rs; compare every declaration with the pin. */']
for name,args,result in re.findall(r'pub unsafe extern "C" fn (\w+)\((.*?)\)\s*->\s*([^\{]+)\{',text,re.S):
 types=[ctype(a.split(':',1)[1]) for a in args.split(',') if a.strip()]
 lines.append('_Static_assert(__builtin_types_compatible_p(__typeof__(&'+name+'),'+ctype(result)+' (*)('+(','.join(types) if types else 'void')+')),"'+name+'");')
(root/'abi/exports.inc').write_text('\n'.join(lines)+'\n')
