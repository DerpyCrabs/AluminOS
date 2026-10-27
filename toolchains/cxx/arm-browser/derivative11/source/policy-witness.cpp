// Compile-only genuine ARM policy witness. Never a host allocator or guest result.
#include <mlibc/allocator.hpp>
static_assert(frg::sharded_slab::aligned_map_policy<ShardedSlabPolicy>);
static_assert(frg::sharded_slab::aligned_map_policy<ShardedSlabBasePolicy>);
extern "C" [[gnu::used, gnu::noinline]] void* aluminos_aligned_policy_map_witness() {
    ShardedSlabBasePolicy policy;
    return policy.map(4096, 262144);
}
extern "C" [[gnu::used, gnu::noinline]] void aluminos_aligned_policy_free_witness(void* pointer) {
    ShardedSlabBasePolicy policy;
    policy.unmap(pointer, 4096);
}
extern "C" [[gnu::used, gnu::noinline]] void* aluminos_aligned_pool_witness() {
    return getMemoryPool().allocate(4096, 262144);
}
