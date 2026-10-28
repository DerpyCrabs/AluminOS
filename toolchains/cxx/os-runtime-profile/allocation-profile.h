#pragma once

#include <stdint.h>

namespace os_runtime_profile {
enum class Category : unsigned { Malloc, Free, Calloc, Realloc, AlignedAlloc, PosixMemalign, FutexWait, FutexWake, Count };
struct Snapshot {
    uint64_t calls;
    uint64_t requested_bytes;
    uint64_t samples;
    uint64_t elapsed_ns;
    uint64_t max_ns;
    uint64_t clock_errors;
};

class Scope {
public:
    Scope(Category, uint64_t requested_bytes) noexcept;
    ~Scope() noexcept;
    Scope(Scope const&) = delete;
    Scope& operator=(Scope const&) = delete;
private:
    unsigned category_;
    bool active_ { false };
    bool sampled_ { false };
    bool clock_valid_ { false };
    uint64_t start_ { 0 };
};
Snapshot snapshot(Category) noexcept;
// Publish completed calls on this thread, without ending its sampling strata.
void flush_current_thread() noexcept;
#ifdef ALUMINOS_ALLOCATION_PROFILE_TEST
using NowFunction = bool (*)(uint64_t&) noexcept;
// Tests only: require no active scopes and no other accessing threads.
void set_clock_for_testing(NowFunction) noexcept;
void reset_for_testing() noexcept;
#endif
}
