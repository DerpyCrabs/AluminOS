#!/usr/bin/env python3
"""Pinned private derivative. Run on Spark2 only; host configure generates names only."""
import hashlib,json,pathlib,re,socket,subprocess,sys,tarfile,difflib
assert socket.gethostname().split('.')[0]=='spark-a862'
p=pathlib.Path(__file__).resolve().parent
archive,out=map(pathlib.Path,sys.argv[1:]); assert not out.exists()
assert hashlib.sha256(archive.read_bytes()).hexdigest()=='2db82d1e7119df3e71b7640219b6dfe84789bc0537983c3b7ac4f7189aecfeaa'
out.mkdir()
with tarfile.open(archive) as t:t.extractall(out,filter='data')
r=out/'jemalloc-5.3.0'
original={str(f.relative_to(r)):f.read_bytes() for f in r.rglob('*') if f.is_file()}
# Host feature results are NOT native configuration. Configure is used solely
# for upstream public/private namespace and version header generation.
cmd=['./configure','--with-jemalloc-prefix=aluminos_je_','--with-private-namespace=aluminos_je_private_','--disable-shared','--disable-cxx','--disable-stats','--disable-prof','--disable-libdl','--disable-cache-oblivious']
(out/'header-generation-command.json').write_text(json.dumps(cmd)+'\n')
with (out/'header-generation.log').open('w') as log:subprocess.run(cmd,cwd=r,stdout=log,stderr=log,check=True)
# Explicit ARMv8 / mlibc / runtime-v1 capability allowlist. Everything else in
# the upstream template stays undefined, irrespective of host configure probes.
defs={
'JEMALLOC_PREFIX':'"aluminos_je_"','JEMALLOC_CPREFIX':'"ALUMINOS_JE_"',
'JEMALLOC_PRIVATE_NAMESPACE':'aluminos_je_private_je_',
'CPU_SPINWAIT':'__asm__ volatile("yield")','HAVE_CPU_SPINWAIT':'1','LG_VADDR':'48',
'JEMALLOC_STRERROR_R_RETURNS_CHAR_WITH_GNU_SOURCE':'1','JEMALLOC_C11_ATOMICS':'1','JEMALLOC_HAVE_BUILTIN_CLZ':'1',
'JEMALLOC_HAVE_CLOCK_MONOTONIC':'1','JEMALLOC_HAVE_CLOCK_REALTIME':'1',
'JEMALLOC_TLS_MODEL':'__attribute__((tls_model("local-exec")))',
'JEMALLOC_EXPORT':'__attribute__((visibility("hidden")))','JEMALLOC_THREADED_INIT':'1','JEMALLOC_TLS':'1','JEMALLOC_HAVE_PTHREAD':'1','JEMALLOC_HAS_RESTRICT':'1',
'LG_QUANTUM':'4','LG_PAGE':'12','LG_HUGEPAGE':'21','CONFIG_LG_SLAB_MAXREGS':'9',
'LG_SIZEOF_INT':'2','LG_SIZEOF_LONG':'3','LG_SIZEOF_LONG_LONG':'3','LG_SIZEOF_INTMAX_T':'3',
'JEMALLOC_INTERNAL_UNREACHABLE':'__builtin_unreachable',
'JEMALLOC_INTERNAL_FFS':'__builtin_ffs','JEMALLOC_INTERNAL_FFSL':'__builtin_ffsl',
'JEMALLOC_INTERNAL_FFSLL':'__builtin_ffsll','JEMALLOC_INTERNAL_POPCOUNT':'__builtin_popcount',
'JEMALLOC_INTERNAL_POPCOUNTL':'__builtin_popcountl',
'JEMALLOC_CONFIG_MALLOC_CONF':'"retain:false,background_thread:false,dirty_decay_ms:0,muzzy_decay_ms:0,narenas:1"',
'JEMALLOC_ZERO_REALLOC_DEFAULT_FREE':'1'}
def generate(template,values):
 s=template.read_text(); known=set(re.findall(r'^#undef (\w+)',s,re.M));assert set(values)<=known,set(values)-known
 return re.sub(r'^#undef (\w+)',lambda m:'#define '+m[1]+' '+values[m[1]] if m[1] in values else '/* #undef '+m[1]+' */',s,flags=re.M)
(r/'include/jemalloc/internal/jemalloc_internal_defs.h').write_text(generate(r/'include/jemalloc/internal/jemalloc_internal_defs.h.in',defs))
public={k:'1' for k in ['JEMALLOC_HAVE_ATTR','JEMALLOC_HAVE_ATTR_ALLOC_SIZE','JEMALLOC_HAVE_ATTR_FORMAT_ARG','JEMALLOC_HAVE_ATTR_FORMAT_PRINTF','JEMALLOC_HAVE_ATTR_FALLTHROUGH','JEMALLOC_HAVE_ATTR_COLD','JEMALLOC_OVERRIDE_MEMALIGN','JEMALLOC_OVERRIDE_VALLOC']}
public.update(LG_SIZEOF_PTR='3',JEMALLOC_USABLE_SIZE_CONST='')
(r/'include/jemalloc/jemalloc_defs.h').write_text(generate(r/'include/jemalloc/jemalloc_defs.h.in',public))
# Reassemble public header using explicit public defs, not the host results.
(r/'include/jemalloc/jemalloc.h').unlink()
with (r/'include/jemalloc/jemalloc.h').open('w') as f:subprocess.run(['sh','include/jemalloc/jemalloc.sh',''],cwd=r,check=True,stdout=f)
def change(name,old,new):
 f=r/name;s=f.read_text();assert s.count(old)==1,(name,old);f.write_text(s.replace(old,new))
change('include/jemalloc/internal/jemalloc_internal_decls.h','#    include <sys/syscall.h>','#    if !defined(__aluminos__)\n#      include <sys/syscall.h>\n#    endif')
change('include/jemalloc/internal/jemalloc_preamble.h','#include "jemalloc/internal/jemalloc_internal_macros.h"','#include "bootstrap.h"\n#include "jemalloc/internal/jemalloc_internal_macros.h"')
# No dynamic configuration sources before libc constructors; hardcoded private
# config only, so callers cannot enable retain or unsupported facilities.
change('src/jemalloc.c','obtain_malloc_conf(unsigned which_source, char buf[PATH_MAX + 1]) {','obtain_malloc_conf(unsigned which_source, char buf[PATH_MAX + 1]) {\n#if defined(__aluminos__)\n\t(void)buf;\n\treturn which_source == 0 ? config_malloc_conf : NULL;\n#else')
change('src/jemalloc.c','\treturn ret;\n}\n\nstatic void\nmalloc_conf_init_helper','\treturn ret;\n#endif\n}\n\nstatic void\nmalloc_conf_init_helper')
change('src/jemalloc.c','#elif defined(CPU_COUNT)','#elif defined(__aluminos__)\n\tresult = sysconf(_SC_NPROCESSORS_ONLN);\n#elif defined(CPU_COUNT)')
# mlibc default NORMAL mutex initialization is allocation free. Avoid public
# attr functions and public init tracing, not its actual lock implementation.
change('src/mutex.c','#elif (defined(JEMALLOC_OS_UNFAIR_LOCK))','#elif defined(__aluminos__)\n\tif (aluminos_je_mutex_init(&mutex->lock)) return true;\n#elif (defined(JEMALLOC_OS_UNFAIR_LOCK))')
# A private archive must not initialize merely because it is linked. The first
# explicit prefixed API call performs upstream lazy initialization.
change('src/jemalloc.c','#ifndef JEMALLOC_JET\nJEMALLOC_ATTR(constructor)','#if !defined(JEMALLOC_JET) && !defined(__aluminos__)\nJEMALLOC_ATTR(constructor)')
(r/'src/pages.c').write_bytes((p/'native-pages.c').read_bytes())
patch=[]
for name,before in sorted(original.items()):
 f=r/name
 if f.exists() and f.read_bytes()!=before:
  try:patch.extend(difflib.unified_diff(before.decode().splitlines(True),f.read_text().splitlines(True),fromfile='upstream/'+name,tofile='prepared/'+name))
  except UnicodeDecodeError:raise
(out/'source-preparation.diff').write_text(''.join(patch))
(out/'native-capabilities.json').write_text(json.dumps({'internal':defs,'public':public},indent=2)+'\n')
(out/'prepared-hashes.json').write_text(json.dumps({str(f.relative_to(r)):hashlib.sha256(f.read_bytes()).hexdigest() for f in sorted(r.rglob('*')) if f.is_file()},indent=2)+'\n')
