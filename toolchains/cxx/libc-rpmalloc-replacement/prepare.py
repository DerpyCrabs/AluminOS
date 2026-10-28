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
new='''// Opt-in allocation family: every inline consumer and OS bridge must rebuild.
#include <rpmalloc.h>
#include <errno.h>
#include <stdint.h>
extern "C" void aluminos_rpmalloc_ensure_ready() noexcept;
extern "C" void* aluminos_rpmalloc_large_aligned(size_t, size_t) noexcept;
extern "C" void aluminos_rpmalloc_large_free(void*) noexcept;
extern "C" void* aluminos_rpmalloc_large_realloc(void*, size_t) noexcept;
extern "C" size_t aluminos_rpmalloc_large_size(void*) noexcept;
struct MemoryAllocator {
    static bool wrapped(void* p) { return p && !(reinterpret_cast<uintptr_t>(p) & ((size_t(1) << 28)-1)); }
    static void* failed() { errno = ENOMEM; return nullptr; }
    void* allocate(size_t size) {
        aluminos_rpmalloc_ensure_ready();
        if (size > PTRDIFF_MAX) return failed();
        auto* p = rpmalloc(size); return p ? p : failed();
    }
    void* allocate(size_t size, size_t alignment) {
        aluminos_rpmalloc_ensure_ready();
        if (!alignment || (alignment & (alignment-1))) { errno=EINVAL; return nullptr; }
        if (size > PTRDIFF_MAX || alignment > PTRDIFF_MAX - size) return failed();
        auto* p = alignment >= (size_t(1) << 28) ? aluminos_rpmalloc_large_aligned(size, alignment) : rpaligned_alloc(alignment, size);
        return p ? p : failed();
    }
    void free(void* ptr) { aluminos_rpmalloc_ensure_ready(); if (wrapped(ptr)) aluminos_rpmalloc_large_free(ptr); else rpfree(ptr); }
    void deallocate(void* ptr, size_t) { free(ptr); }
    void* reallocate(void* ptr, size_t size) {
        aluminos_rpmalloc_ensure_ready();
        // Reject before the upstream API: its optional invalid-size path returns
        // the original pointer, which must not be exposed as realloc success.
        if (size > PTRDIFF_MAX) return failed();
        auto* p = wrapped(ptr) ? aluminos_rpmalloc_large_realloc(ptr, size) : rprealloc(ptr, size);
        return p ? p : failed();
    }
    size_t get_size(void* ptr) { aluminos_rpmalloc_ensure_ready(); return wrapped(ptr) ? aluminos_rpmalloc_large_size(ptr) : rpmalloc_usable_size(ptr); }
};'''
assert text.count(old)==1;text=text.replace(old,new)
# The metadata debug allocator is a different allocation family, not supported.
needle='#if !MLIBC_DEBUG_ALLOCATOR';assert text.count(needle)==1
text=text.replace(needle,'#if MLIBC_DEBUG_ALLOCATOR\n#error "rpmalloc replacement requires accepted MLIBC_DEBUG_ALLOCATOR=0"\n#endif\n\n'+needle)
out.parent.mkdir(parents=True,exist_ok=True);out.write_text(text)
out.with_suffix('.provenance.json').write_text(json.dumps({'input_sha256':PIN,'output_sha256':hashlib.sha256(out.read_bytes()).hexdigest(),'source':str(src),'transform_sha256':hashlib.sha256(pathlib.Path(__file__).read_bytes()).hexdigest()},indent=2)+'\n')
