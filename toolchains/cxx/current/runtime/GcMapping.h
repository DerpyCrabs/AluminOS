// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Mutex.h>
#include <AK/NeverDestroyed.h>
#include <aluminos/runtime-v1.h>

namespace AluminOS {
// All GC allocators share one reservation. Its commit preparation spans native
// calls outside the ledger lock, and excludes even disjoint commits/decommits.
// Do not hold allocator bookkeeping locks while waiting for this mapping lock.
inline Mutex& gc_mapping_mutex()
{
    static NeverDestroyed<Mutex> mutex;
    return mutex.get();
}
inline int gc_commit(void* block, size_t bytes)
{
    MutexLocker locker(gc_mapping_mutex());
    return aluminos_libc_v1_AnonCommit(block, bytes);
}
inline int gc_decommit(void* block, size_t bytes)
{
    MutexLocker locker(gc_mapping_mutex());
    return aluminos_libc_v1_AnonDecommit(block, bytes);
}
}
