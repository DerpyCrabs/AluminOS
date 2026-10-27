// Compile against the pinned mlibc internal headers, never host libc++/libc.
// The pin declares getAllocator() in global namespace (mlibc's internal allocator).
#include <mlibc/allocator.hpp>
#include <stddef.h>
extern "C" void *aluminos_personality_path_allocate(size_t bytes) noexcept {
    return getAllocator().allocate(bytes);
}
extern "C" void aluminos_personality_path_free(void *pointer) noexcept {
    getAllocator().free(pointer);
}
