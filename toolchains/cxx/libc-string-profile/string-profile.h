#pragma once
#include <stdint.h>

namespace libc_string_profile {
enum class Category : unsigned { Strlen, Memchr, Strcmp, Strncmp, Strchr, Strnlen, Strrchr, Count };
struct Counter { uint64_t calls; uint64_t bound_bytes; };
extern unsigned enabled;
extern Counter counters[static_cast<unsigned>(Category::Count)];
// No TLS, allocation, clocks, string access, or libc calls, including before TLS exists.
inline void count(Category category, uint64_t bound = 0) noexcept
{
    if (!__atomic_load_n(&enabled, __ATOMIC_RELAXED)) return;
    auto& c = counters[static_cast<unsigned>(category)];
    __atomic_fetch_add(&c.calls, uint64_t(1), __ATOMIC_RELAXED);
    if (bound) __atomic_fetch_add(&c.bound_bytes, bound, __ATOMIC_RELAXED);
}
void enable(bool) noexcept;
Counter snapshot(Category) noexcept;
}
