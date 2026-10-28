#include "allocation-profile.h"

#include <atomic>
#include <cerrno>
#include <climits>
#include <ctime>

namespace os_runtime_profile {
namespace {
constexpr unsigned category_count = static_cast<unsigned>(Category::Count);
static_assert(std::atomic<uint64_t>::is_always_lock_free, "profiling requires lock-free 64-bit atomics");
struct Global {
    std::atomic<uint64_t> calls { 0 }, bytes { 0 }, samples { 0 }, elapsed { 0 }, maximum { 0 }, errors { 0 };
};
struct Local {
    uint64_t calls {}, bytes {}, samples {}, elapsed {}, maximum {}, errors {};
    uint32_t random {};
    unsigned position {}, index {};
    bool active {};
};
Global globals[category_count];
thread_local Local locals[category_count];
thread_local bool reading_clock;
#ifdef ALUMINOS_ALLOCATION_PROFILE_TEST
NowFunction test_clock;
#endif
uint32_t next_random(uint32_t& state) noexcept
{
    state ^= state << 13;
    state ^= state >> 17;
    state ^= state << 5;
    return state;
}
bool now(uint64_t& value) noexcept
{
    int saved_errno = errno;
    reading_clock = true;
    bool valid;
#ifdef ALUMINOS_ALLOCATION_PROFILE_TEST
    if (test_clock) {
        valid = test_clock(value);
    } else
#endif
    {
        timespec time {};
        valid = clock_gettime(CLOCK_MONOTONIC, &time) == 0
            && time.tv_sec >= 0 && time.tv_nsec >= 0 && time.tv_nsec < 1000000000
            && static_cast<uint64_t>(time.tv_sec) <= (UINT64_MAX - static_cast<uint64_t>(time.tv_nsec)) / 1000000000;
        if (valid)
            value = static_cast<uint64_t>(time.tv_sec) * 1000000000 + static_cast<uint64_t>(time.tv_nsec);
    }
    reading_clock = false;
    errno = saved_errno;
    return valid;
}
void publish(unsigned category) noexcept
{
    auto& l = locals[category];
    auto& g = globals[category];
    g.calls.fetch_add(l.calls, std::memory_order_relaxed);
    g.bytes.fetch_add(l.bytes, std::memory_order_relaxed);
    g.samples.fetch_add(l.samples, std::memory_order_relaxed);
    g.elapsed.fetch_add(l.elapsed, std::memory_order_relaxed);
    g.errors.fetch_add(l.errors, std::memory_order_relaxed);
    auto previous = g.maximum.load(std::memory_order_relaxed);
    while (previous < l.maximum && !g.maximum.compare_exchange_weak(previous, l.maximum, std::memory_order_relaxed)) { }
    l.calls = l.bytes = l.samples = l.elapsed = l.maximum = l.errors = 0;
}
}
Scope::Scope(Category category, uint64_t bytes) noexcept
    : category_(static_cast<unsigned>(category))
{
    if (reading_clock || category_ >= category_count)
        return;
    auto& l = locals[category_];
    if (l.active)
        return;
    active_ = l.active = true;
    if (!l.random) {
        l.random = 0x9e3779b9U ^ (category_ + 1);
        l.position = next_random(l.random) & 255;
    }
    ++l.calls;
    l.bytes += bytes;
    sampled_ = l.index == l.position;
    if (sampled_)
        clock_valid_ = now(start_);
}
Scope::~Scope() noexcept
{
    if (!active_)
        return;
    auto& l = locals[category_];
    if (sampled_) {
        uint64_t end;
        if (clock_valid_ && now(end) && end >= start_) {
            ++l.samples;
            auto elapsed = end - start_;
            l.elapsed += elapsed;
            if (elapsed > l.maximum)
                l.maximum = elapsed;
        } else {
            ++l.errors;
        }
    }
    l.active = false;
    if (++l.index == 256) {
        l.index = 0;
        l.position = next_random(l.random) & 255;
        publish(category_);
    }
}
Snapshot snapshot(Category category) noexcept
{
    auto i = static_cast<unsigned>(category);
    if (i >= category_count)
        return {};
    auto& g = globals[i];
    return { g.calls.load(std::memory_order_relaxed), g.bytes.load(std::memory_order_relaxed),
        g.samples.load(std::memory_order_relaxed), g.elapsed.load(std::memory_order_relaxed),
        g.maximum.load(std::memory_order_relaxed), g.errors.load(std::memory_order_relaxed) };
}
void flush_current_thread() noexcept
{
    for (unsigned i = 0; i < category_count; ++i)
        if (!locals[i].active && locals[i].calls)
            publish(i);
}
#ifdef ALUMINOS_ALLOCATION_PROFILE_TEST
void set_clock_for_testing(NowFunction function) noexcept { test_clock = function; }
void reset_for_testing() noexcept
{
    for (unsigned i = 0; i < category_count; ++i) {
        locals[i] = {};
        auto& g = globals[i];
        g.calls.store(0); g.bytes.store(0); g.samples.store(0);
        g.elapsed.store(0); g.maximum.store(0); g.errors.store(0);
    }
    reading_clock = false;
}
#endif
}
