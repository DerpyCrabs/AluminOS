// Compile with the actual mlibc allocator.cpp compilation flags and includes.
#include <mlibc/allocator.hpp>
#include "native-hooks.h"
extern "C" void* aluminos_libc_allocation_pool() { return &getMemoryPool(); }
extern "C" __attribute__((noinline)) void* aluminos_libc_allocation_direct(void* p, size_t n) { return static_cast<MemoryPool*>(p)->allocate(n); }
extern "C" __attribute__((noinline)) void aluminos_libc_allocation_release(void* p, void* q) { static_cast<MemoryPool*>(p)->deallocate(q); }
extern "C" __attribute__((noinline)) void* aluminos_libc_allocation_tls(void*, size_t n) { return getMemoryPool().allocate(n); }
extern "C" __attribute__((noinline)) void aluminos_libc_allocation_tls_release(void*, void* q) { getMemoryPool().deallocate(q); }
extern "C" __attribute__((noinline)) void* aluminos_libc_allocation_allocator(void*, size_t n) { return getAllocator().allocate(n); }
extern "C" __attribute__((noinline)) void aluminos_libc_allocation_allocator_release(void*, void* q) { getAllocator().free(q); }

#include <mlibc/global-config.hpp>
#include <stdlib.h>
extern "C" uint32_t aluminos_libc_allocation_debug_check() {
    // Entry-owner-only diagnostic, before any workers. The underlying object
    // was constructed non-const by lazy_eternal; only its API view is const.
    auto& config = const_cast<mlibc::GlobalConfig&>(mlibc::globalConfig());
    struct Restore { bool& field; bool saved; ~Restore() { field=saved; } } restore{config.debugMalloc,config.debugMalloc};
    config.debugMalloc=true;
    void* (*volatile allocate)(size_t)=malloc;
    void (*volatile release)(void*)=free;
    auto* p=static_cast<unsigned char*>(allocate(64));
    if (!p) { release(nullptr); return 1; }
    for (size_t i=0;i<64;i++) p[i]=static_cast<unsigned char>(i+19);
    bool ok=true;
    for (size_t i=0;i<64;i++) if (p[i]!=static_cast<unsigned char>(i+19)) ok=false;
    release(p);
    release(nullptr);
    return ok ? 0 : 2;
}
