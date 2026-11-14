#!/usr/bin/env python3
import json, os, re, shlex, socket, subprocess, sys
from pathlib import Path
if socket.gethostname().split('.')[0] not in ('spark-a862','lunarempire'): raise SystemExit('Use an admitted build runner')
a=sys.argv[1]
if a not in ('aarch64','x86_64'): raise SystemExit('Bad arch')
w=Path(os.environ.get('CXX_WORK',str(Path(__file__).resolve().parents[2]/'target/current-sdk')))
l=w/'host/usr/lib/llvm-19/bin'
c=[str(l/'clang'),*shlex.split(os.environ['BROWSER_TARGET_CFLAGS'])]
cpp=[str(l/'clang++'),*shlex.split(os.environ['BROWSER_TARGET_CXXFLAGS'])]
# Verify target definitions before overriding checks that cannot fully link yet.
symbols=set()
for library in ('libc.a','libfreetype.a'):
    path=w/f'sysroots/{a}/usr/lib'/library
    text=subprocess.check_output([str(l/'llvm-nm'),'--defined-only','--format=posix',str(path)],text=True)
    symbols.update(parts[0] for line in text.splitlines() if len(parts:=line.split())>=3 and parts[1] in ('T','W'))
source=(w/'native-source/fontconfig/meson.build').read_text()
checks=source[source.index('check_funcs ='):source.index('check_header_symbols =')]
names=re.findall(r"\['([A-Za-z0-9_]+)'",checks)
# dav1d's static cross check cannot link through unresolved personality adapters.
# Only override functions actually defined by the native libc archive.
names += ['clock_gettime', 'posix_memalign', 'aligned_alloc', 'alloca', 'strndup', 'fmemopen', 'nl_langinfo']
verified=sorted(set(names)&symbols)
properties='\n'.join('has_function_'+name+' = true' for name in verified)
(w/f'logs/browser/{a}/font-function-definitions.json').write_text(json.dumps(verified,indent=2)+'\n')
(w/f'build/{a}-browser.ini').write_text(f'''[binaries]
c = {c!r}
cpp = {cpp!r}
ar = '{l}/llvm-ar'
strip = '{l}/llvm-strip'
pkg-config = '/usr/bin/pkg-config'
[host_machine]
system = 'aluminos'
cpu_family = '{a}'
cpu = '{a}'
endian = 'little'
[properties]
needs_exe_wrapper = true
{properties}
[built-in options]
default_library = 'static'
b_staticpic = false
c_args = ['-O2']
cpp_args = ['-O2']
c_link_args = ['-nostdlib', '-static', '-fuse-ld=lld', '-Wl,-e,main', '-L{w}/sysroots/{a}/usr/lib']
cpp_link_args = ['-nostdlib', '-static', '-fuse-ld=lld', '-Wl,-e,main', '-L{w}/sysroots/{a}/usr/lib']
''')
