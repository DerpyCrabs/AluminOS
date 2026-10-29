/* OS-owned private experiment. Not wired into public malloc until native acceptance. */
#include <aluminos/runtime-v1.h>
#include <rpmalloc.h>
#include <errno.h>
#include <stdint.h>
#include <stdatomic.h>
#include <time.h>
#ifndef ALUMINOS_RPMALLOC_RESERVE_COMMIT
#define ALUMINOS_RPMALLOC_RESERVE_COMMIT 0
#endif
static size_t native_page_size;
static _Atomic(unsigned) ready;
static _Atomic(size_t) maps, unmaps, mapped_bytes, cleanups, committed_total, commit_calls;
static void* native_map(size_t size,size_t alignment,size_t* offset,size_t* mapped_size) {
    void* p=0; *offset=0; *mapped_size=0;
    if(!native_page_size || !size || size%native_page_size)return 0;
    if(alignment<native_page_size)alignment=native_page_size;
    if(alignment&(alignment-1))return 0;
#if ALUMINOS_RPMALLOC_RESERVE_COMMIT
    if(aluminos_libc_v1_AnonReserve(size,alignment,&p))return 0;
#else
    if(aluminos_libc_v1_AnonAllocateAligned(size,alignment,&p))return 0;
    atomic_fetch_add_explicit(&committed_total,size,memory_order_relaxed);
    atomic_fetch_add_explicit(&commit_calls,1,memory_order_relaxed);
#endif
    *mapped_size=size;
    atomic_fetch_add_explicit(&maps,1,memory_order_relaxed);
    atomic_fetch_add_explicit(&mapped_bytes,size,memory_order_relaxed);
    return p;
}
static void native_unmap(void* p,size_t offset,size_t size) {
#if ALUMINOS_RPMALLOC_RESERVE_COMMIT
    if(offset || aluminos_libc_v1_AnonRelease(p,size))aluminos_libc_v1_LibcPanic();
#else
    if(offset || aluminos_libc_v1_AnonFree(p,size))aluminos_libc_v1_LibcPanic();
#endif
    atomic_fetch_add_explicit(&unmaps,1,memory_order_relaxed);
    atomic_fetch_sub_explicit(&mapped_bytes,size,memory_order_relaxed);
}
#if ALUMINOS_RPMALLOC_RESERVE_COMMIT
static int native_commit(void* p,size_t size) {
    if(aluminos_libc_v1_AnonCommit(p,size))return 1;
    atomic_fetch_add_explicit(&committed_total,size,memory_order_relaxed);
    atomic_fetch_add_explicit(&commit_calls,1,memory_order_relaxed);
    return 0;
}
#endif
static int unsupported_commit(void* p,size_t size) {
    (void)p;(void)size;
    /* Explicit refusal preserves backing. Never fabricate decommit success. */
    return 1;
}
static rpmalloc_interface_t native_interface={
    .memory_map=native_map,.memory_unmap=native_unmap,
#if ALUMINOS_RPMALLOC_RESERVE_COMMIT
    .memory_commit=native_commit,
#else
    .memory_commit=unsupported_commit,
#endif
    .memory_decommit=unsupported_commit,
};
void aluminos_rpmalloc_ensure_ready(void) {
    if(atomic_load_explicit(&ready,memory_order_acquire)==2)return;
    unsigned expected=0;
    if(!atomic_compare_exchange_strong_explicit(&ready,&expected,1,memory_order_acq_rel,memory_order_acquire)) {
        if(expected==2)return;
        /* Like the accepted allocator: sole initial owner before workers exist. */
        aluminos_libc_v1_LibcPanic();
    }
    int saved_errno=errno;long page=0;
    (void)aluminos_libc_v1_GetPid();
    if(aluminos_libc_v1_Sysconf(30,&page) || page<=0 || ((size_t)page&((size_t)page-1)))
        aluminos_libc_v1_LibcPanic();
    native_page_size=(size_t)page;
    rpmalloc_config_t config={.page_size=(size_t)page,.disable_decommit=!ALUMINOS_RPMALLOC_RESERVE_COMMIT,.unmap_on_finalize=0};
    if(rpmalloc_initialize_config(&native_interface,&config))aluminos_libc_v1_LibcPanic();
    errno=saved_errno;
    atomic_store_explicit(&ready,2,memory_order_release);
}
/* Bootstrap-safe service calls: no public libc tracing/config initialization. */
long aluminos_rpmalloc_sysconf(int name) {
    long value=0;int error=aluminos_libc_v1_Sysconf(name,&value);
    if(error){errno=error;return -1;}return value;
}
int aluminos_rpmalloc_clock_gettime(int clock,struct timespec* result) {
    int error=aluminos_libc_v1_ClockGet(clock,&result->tv_sec,&result->tv_nsec);
    if(error){errno=error;return -1;}return 0;
}
int aluminos_rpmalloc_sched_yield(void) {aluminos_libc_v1_Yield();return 0;}
void aluminos_rpmalloc_thread_cleanup(void) { atomic_fetch_add_explicit(&cleanups,1,memory_order_relaxed); }
size_t aluminos_rpmalloc_probe(unsigned field) {
    switch(field) {
    case 0:return atomic_load_explicit(&maps,memory_order_relaxed);
    case 1:return atomic_load_explicit(&unmaps,memory_order_relaxed);
    /* 2 is live mapped/reserved VA, not committed physical memory. 4 is
     * cumulative successful commitment bytes, not a live working-set estimate. */
    case 2:return atomic_load_explicit(&mapped_bytes,memory_order_relaxed);
    case 3:return atomic_load_explicit(&cleanups,memory_order_relaxed);
    case 4:return atomic_load_explicit(&committed_total,memory_order_relaxed);
    case 5:return atomic_load_explicit(&commit_calls,memory_order_relaxed);
    default:return 0;
    }
}
