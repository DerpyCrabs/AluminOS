#!/usr/bin/env python3
import pathlib,hashlib,sys
PIN='49e9fafe787ac45fea47b3b5b5e4247a3c4ab82920c7d309ba30fb7e6c15deb1'
def transform(text):
 start=text.index('void *ShardedSlabBasePolicy::map(size_t size) {')
 end=text.index('\n#if !MLIBC_DEBUG_ALLOCATOR',start)
 original=text[start:end]
 assert original.count('void *ShardedSlabBasePolicy::map(')==2 and original.count('void ShardedSlabBasePolicy::unmap(')==1
 replacement='''namespace {
struct NativeLeaseRaw {
    static void unmap(void* p, size_t n) {
        __ensure(!mlibc::sysdep<AnonFree>(p, n));
    }
};
constinit aluminos_large_cache::Cache<FutexLock, NativeLeaseRaw> native_lease_cache;
}
extern "C" void aluminos_libc_large_cache_reclaim() { (void)aluminos_libc_v1_GetPid(); native_lease_cache.reclaim(); }
extern "C" size_t aluminos_libc_large_cache_retained() { (void)aluminos_libc_v1_GetPid(); return native_lease_cache.bytes(); }
void *ShardedSlabBasePolicy::map(size_t size) {
    (void)aluminos_libc_v1_GetPid();
    if (auto* p=native_lease_cache.take(size, 4096)) return p;
    void* ptr=nullptr;
    auto error=mlibc::sysdep<AnonAllocate>(size, &ptr);
    if (error) {
        native_lease_cache.reclaim();
        error=mlibc::sysdep<AnonAllocate>(size, &ptr);
    }
    __ensure(!error);
    return ptr;
}
void *ShardedSlabBasePolicy::map(size_t size, size_t alignment) {
    (void)aluminos_libc_v1_GetPid();
    if (auto* p=native_lease_cache.take(size, alignment)) return p;
    void* ptr=nullptr;
    auto error=aluminos_libc_v1_AnonAllocateAligned(size, alignment, &ptr);
    if (error) {
        native_lease_cache.reclaim();
        error=aluminos_libc_v1_AnonAllocateAligned(size, alignment, &ptr);
    }
    __ensure(!error);
    return ptr;
}
void ShardedSlabBasePolicy::unmap(void* ptr, size_t size) {
    (void)aluminos_libc_v1_GetPid();
    native_lease_cache.release(ptr, size);
}
'''
 return '#include "lease-cache.hpp"\n'+text[:start]+replacement+text[end:]
if __name__=='__main__':
 src=pathlib.Path(sys.argv[1]);out=pathlib.Path(sys.argv[2]);data=src.read_bytes();assert hashlib.sha256(data).hexdigest()==PIN;assert not out.exists();out.write_text(transform(data.decode()))
