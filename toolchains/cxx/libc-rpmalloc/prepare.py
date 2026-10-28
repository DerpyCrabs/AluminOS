#!/usr/bin/env python3
"""Private pinned rpmalloc source derivative; no accepted archive mutation."""
import pathlib,hashlib,tarfile,json,sys
archive,out=map(pathlib.Path,sys.argv[1:]);assert not out.exists()
assert hashlib.sha256(archive.read_bytes()).hexdigest()=='085182699f556b8aa303bd99592e21a04e4348b36ff30045bb694cc7ff151410'
out.mkdir()
with tarfile.open(archive) as t:t.extractall(out,filter='data')
root=out/'rpmalloc-beef233c176b235587c0145f765e4316e5ca60d1'
p=root/'rpmalloc/rpmalloc.c';s=p.read_text()
def replace(old,new):
 global s
 assert s.count(old)==1,old
 s=s.replace(old,new,1)
s='#if defined(__aluminos__)\n#include <aluminos/runtime-v1.h>\nextern void aluminos_rpmalloc_thread_cleanup(void);\n#endif\n'+s
replace('get_thread_id(void) {\n#if defined(_WIN32)', 'get_thread_id(void) {\n#if defined(__aluminos__)\n\treturn (uintptr_t)&global_thread_heap;\n#elif defined(_WIN32)')
replace('#if defined(CLOCK_MONOTONIC_COARSE)', '#if defined(CLOCK_MONOTONIC_COARSE) && !defined(__aluminos__)')
replace('\tglobal_memory_interface = memory_interface ? memory_interface : &global_memory_interface_default;', '''#if defined(__aluminos__)
	// Native backing is eager, exact and owned. Never silently select POSIX mmap
	// or claim reserve/decommit support. Thread initialization after DONE can
	// still use the upstream null-interface fast path above this point.
	if (!memory_interface || !memory_interface->memory_map || !memory_interface->memory_unmap ||
	    !global_config.disable_decommit || global_config.enable_huge_pages || global_config.enable_thp)
		aluminos_libc_v1_LibcPanic();
#endif
	global_memory_interface = memory_interface ? memory_interface : &global_memory_interface_default;''')
for call in ['pthread_setspecific(pthread_key, heap)','pthread_key_create(&pthread_key, rpmalloc_thread_destructor)','pthread_key_delete(pthread_key)']:
 replace('\t'+call+';', '\tif ('+call+') {\n#if defined(__aluminos__)\n\t\taluminos_libc_v1_LibcPanic();\n#else\n\t\tabort();\n#endif\n\t}')
replace('\tif (value)\n\t\trpmalloc_thread_finalize();', '\tif (value) {\n\t\trpmalloc_thread_finalize();\n#if defined(__aluminos__)\n\t\taluminos_rpmalloc_thread_cleanup();\n#endif\n\t}')
replace('#define SPAN_SIZE (256 * 1024 * 1024)', '#define SPAN_SIZE (256 * 1024 * 1024)\n_Static_assert(RPMALLOC_MAX_ALIGNMENT == SPAN_SIZE, \"native alignment classification must match span geometry\");')
# Huge allocation's metadata belongs to its first span, including a returned
# aligned pointer farther than one large page from the mapping base.
replace('\t\tspan->page_address_mask = LARGE_PAGE_MASK;', '\t\tspan->page_address_mask = SPAN_MASK;')
p.write_text(s)
# The native interface handles alignments >= one span separately. Smaller
# alignments stay within the span containing the allocation's first byte.
h=root/'rpmalloc/rpmalloc.h';v=h.read_text()
assert v.count('#define RPMALLOC_MAX_ALIGNMENT (256 * 1024)')==1
v=v.replace('#define RPMALLOC_MAX_ALIGNMENT (256 * 1024)', '#define RPMALLOC_MAX_ALIGNMENT (256 * 1024 * 1024)')
h.write_text(v)

(out/'prepared-hashes.json').write_text(json.dumps({str(f.relative_to(out)):hashlib.sha256(f.read_bytes()).hexdigest() for f in sorted(out.rglob('*')) if f.is_file()},indent=2)+'\n')
