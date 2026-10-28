#!/usr/bin/env python3
"""Transform only a private accepted mlibc header; no archive mutation."""
import hashlib,pathlib,sys,json
PIN='09dde11f4cedc23df5228bc9f73f61f1e7da1775e69f591e491f47479f4bf1e0'
src=pathlib.Path(sys.argv[1]);out=pathlib.Path(sys.argv[2]);assert not out.exists()
data=src.read_bytes();assert hashlib.sha256(data).hexdigest()==PIN
text=data.decode();old='''struct MemoryAllocator {
\tvoid *allocate(size_t size) { return getMemoryPool().allocate(size); }
\tvoid *allocate(size_t size, size_t alignment) { return getMemoryPool().allocate(size, alignment); }
\tvoid free(void *ptr) { getMemoryPool().deallocate(ptr); }
\tvoid deallocate(void *ptr, size_t) { getMemoryPool().deallocate(ptr); }
\tvoid *reallocate(void *ptr, size_t size) { return getMemoryPool().reallocate(ptr, size); }
\tsize_t get_size(void *ptr) { return getMemoryPool().get_size(ptr); }
};'''
new='''// Explicit candidate: all inline-header consumers and OS bridge rebuild together.
#include <mimalloc.h>
extern "C" void aluminos_mimalloc_ensure_ready() noexcept;
struct MemoryAllocator {
\tvoid *allocate(size_t size) { aluminos_mimalloc_ensure_ready(); return mi_malloc(size); }
\tvoid *allocate(size_t size, size_t alignment) { aluminos_mimalloc_ensure_ready(); return mi_malloc_aligned(size, alignment); }
\tvoid free(void *ptr) { aluminos_mimalloc_ensure_ready(); mi_free(ptr); }
\tvoid deallocate(void *ptr, size_t) { aluminos_mimalloc_ensure_ready(); mi_free(ptr); }
\tvoid *reallocate(void *ptr, size_t size) { aluminos_mimalloc_ensure_ready(); return mi_realloc(ptr, size); }
\tsize_t get_size(void *ptr) { aluminos_mimalloc_ensure_ready(); return mi_usable_size(ptr); }
};'''
assert text.count(old)==1;text=text.replace(old,new)
# The metadata debug allocator is a different allocation family, not supported.
needle='#if !MLIBC_DEBUG_ALLOCATOR';assert text.count(needle)==1
text=text.replace(needle,'#if MLIBC_DEBUG_ALLOCATOR\n#error "mimalloc replacement requires accepted MLIBC_DEBUG_ALLOCATOR=0"\n#endif\n\n'+needle)
out.parent.mkdir(parents=True,exist_ok=True);out.write_text(text)
out.with_suffix('.provenance.json').write_text(json.dumps({'input_sha256':PIN,'output_sha256':hashlib.sha256(out.read_bytes()).hexdigest(),'source':str(src),'transform_sha256':hashlib.sha256(pathlib.Path(__file__).read_bytes()).hexdigest()},indent=2)+'\n')
