#include "string-profile.h"
namespace libc_string_profile {
unsigned enabled;
Counter counters[static_cast<unsigned>(Category::Count)];
void enable(bool value) noexcept { __atomic_store_n(&enabled, unsigned(value), __ATOMIC_RELAXED); }
Counter snapshot(Category category) noexcept
{
    auto& c = counters[static_cast<unsigned>(category)];
    return { __atomic_load_n(&c.calls, __ATOMIC_RELAXED), __atomic_load_n(&c.bound_bytes, __ATOMIC_RELAXED) };
}
}
