"""Expose the native aligned page lease to the current mlibc/frg policy."""
HEADER_DECL = '\tvoid *map(size_t size);'
SOURCE_MARKER = 'void ShardedSlabBasePolicy::unmap(void *ptr, size_t size) {'
ALIGNED_MAP = '''extern "C" int aluminos_libc_v1_AnonAllocateAligned(size_t, size_t, void **);
void *ShardedSlabBasePolicy::map(size_t size, size_t alignment) {
    void *ptr = nullptr;
    __ensure(!aluminos_libc_v1_AnonAllocateAligned(size, alignment, &ptr));
    return ptr;
}

'''


def header(text):
    if text.count(HEADER_DECL) != 1:
        raise ValueError('current allocator policy declaration changed')
    return text.replace(HEADER_DECL, HEADER_DECL+'\n\tvoid *map(size_t size, size_t alignment);')


def source(text):
    if text.count(SOURCE_MARKER) != 1:
        raise ValueError('current allocator policy implementation changed')
    return text.replace(SOURCE_MARKER, ALIGNED_MAP+SOURCE_MARKER)
