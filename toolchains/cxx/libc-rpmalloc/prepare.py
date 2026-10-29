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
	// Require the selected native contract; never select POSIX mmap implicitly.
	if (!memory_interface || !memory_interface->memory_map || !memory_interface->memory_unmap ||
	    global_config.enable_huge_pages || global_config.enable_thp)
		aluminos_libc_v1_LibcPanic();
#if defined(ALUMINOS_RPMALLOC_RESERVE_COMMIT) && ALUMINOS_RPMALLOC_RESERVE_COMMIT
#if !ENABLE_DECOMMIT
#error Native reserve/commit requires allocator commitment callbacks
#endif
	if (global_config.disable_decommit || !memory_interface->memory_commit || !memory_interface->memory_decommit)
		aluminos_libc_v1_LibcPanic();
#else
	if (!global_config.disable_decommit)
		aluminos_libc_v1_LibcPanic();
#endif
#endif
	global_memory_interface = memory_interface ? memory_interface : &global_memory_interface_default;''')
for call in ['pthread_setspecific(pthread_key, heap)','pthread_key_create(&pthread_key, rpmalloc_thread_destructor)','pthread_key_delete(pthread_key)']:
 replace('\t'+call+';', '\tif ('+call+') {\n#if defined(__aluminos__)\n\t\taluminos_libc_v1_LibcPanic();\n#else\n\t\tabort();\n#endif\n\t}')
replace('\tif (value)\n\t\trpmalloc_thread_finalize();', '\tif (value) {\n\t\trpmalloc_thread_finalize();\n#if defined(__aluminos__)\n\t\taluminos_rpmalloc_thread_cleanup();\n#endif\n\t}')
replace('#define SPAN_SIZE (256 * 1024 * 1024)', '#define SPAN_SIZE (256 * 1024 * 1024)\n_Static_assert(RPMALLOC_MAX_ALIGNMENT == SPAN_SIZE, \"native alignment classification must match span geometry\");')
# Fallible commitment must return allocation failure, leaving the page retryable.
replace('\t\tpage = span_allocate_page(span);\n\t\tif (heap_make_free_page_available(page->heap, size_class, page) != 0)',
        '\t\tpage = span_allocate_page(span);\n\t\tif (!page || heap_make_free_page_available(page->heap, size_class, page) != 0)')
# Global configuration may be ready while this thread has no heap. Keep the
# immutable fallback on metadata failure; report failure from initialization and
# stop lazy allocation after one failed attempt rather than recursing forever.
replace('\theap_t* heap = heap_allocate(0);\n\tset_thread_heap(heap);\n\treturn heap;',
        '\theap_t* heap = heap_allocate(0);\n\tif (heap)\n\t\tset_thread_heap(heap);\n\treturn heap;')
replace('\t\tif (config)\n\t\t\t*config = global_config;\n\t\treturn 0;',
        '\t\tif (config)\n\t\t\t*config = global_config;\n\t\treturn rpmalloc_is_thread_initialized() ? 0 : -1;')
replace('\t\t\trpmalloc_thread_initialize();\n\t\t\treturn 0;',
        '\t\t\trpmalloc_thread_initialize();\n\t\t\treturn rpmalloc_is_thread_initialized() ? 0 : -1;')
replace('\trpmalloc_thread_initialize();\n\n\treturn 0;',
        '\trpmalloc_thread_initialize();\n\n\treturn rpmalloc_is_thread_initialized() ? 0 : -1;')
replace('\t\trpmalloc_initialize(0);\n\t\treturn heap_get_page(get_thread_heap(), size_class);',
        '\t\tif (rpmalloc_initialize(0) != 0)\n\t\t\treturn 0;\n\t\treturn heap_get_page(get_thread_heap(), size_class);')
replace('\t\trpmalloc_initialize(0);\n\t\theap = get_thread_heap();',
        '\t\tif (rpmalloc_initialize(0) != 0)\n\t\t\treturn 0;\n\t\theap = get_thread_heap();')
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
