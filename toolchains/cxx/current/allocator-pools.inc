// Native pool owners must not reside in a TCB which disappears at thread exit.
#include "AllocatorPools.h"
struct NativePoolBacking {
    static void* allocate(size_t bytes) {
        void* pointer = nullptr;
        bytes = (bytes + 4095) & ~size_t(4095);
        if (mlibc::sysdep<AnonAllocate>(bytes, &pointer)) return nullptr;
        return pointer;
    }
};
using NativePools = AluminOS::AllocatorPools<MemoryPool, FutexLock, NativePoolBacking>;
constinit NativePools native_pools;
constinit thread_local NativePools::Owner* native_pool_owner = nullptr;
MemoryPool& getMemoryPool() {
    if (!native_pool_owner) {
        native_pool_owner = native_pools.acquire(&global_memory_domain.get());
        __ensure(native_pool_owner);
    }
    return native_pool_owner->pool;
}
extern "C" void aluminos_retire_allocator_pool() {
    // Called only by final ThreadExit, after C++ TLS and pthread key destructors.
    native_pools.release(native_pool_owner);
}
