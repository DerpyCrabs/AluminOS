#include "profile.h"
#include <atomic>
#ifndef ALUMINOS_PROFILE_EXTERNAL_CLOCK
#include <time.h>
#endif

namespace AluminosRuntimeProfile {
static_assert(std::atomic<uint64_t>::is_always_lock_free, "Profiler requires lock-free 64-bit counters");
namespace {
struct Aggregate {
    std::atomic<uint64_t> count { 0 }, inclusive { 0 }, exclusive { 0 }, maximum { 0 };
};
Aggregate totals[category_count];
std::atomic<uint64_t> overflows { 0 }, errors { 0 };
struct Frame {
    Category category;
    uint64_t start, children;
    bool valid, outermost;
};
struct ThreadState {
    Frame frames[stack_capacity] {};
    size_t depth { 0 };
    uint64_t last_timestamp { 0 };
    bool has_timestamp { false };
};
thread_local ThreadState state;
bool checked_now(uint64_t& now)
{
    if (!monotonic_now_ns(now))
        return false;
    bool valid = !state.has_timestamp || now >= state.last_timestamp;
    state.last_timestamp = now;
    state.has_timestamp = true;
    return valid;
}
void invalidate()
{
    errors.fetch_add(1, std::memory_order_relaxed);
    for (size_t i = 0; i < state.depth; ++i)
        state.frames[i].valid = false;
}
void update_max(std::atomic<uint64_t>& target, uint64_t value)
{
    auto old = target.load(std::memory_order_relaxed);
    while (old < value && !target.compare_exchange_weak(old, value, std::memory_order_relaxed)) { }
}
}
#ifndef ALUMINOS_PROFILE_EXTERNAL_CLOCK
bool monotonic_now_ns(uint64_t& result)
{
    timespec value {};
    if (clock_gettime(CLOCK_MONOTONIC, &value) != 0 || value.tv_sec < 0
        || value.tv_nsec < 0 || value.tv_nsec >= 1000000000)
        return false;
    auto seconds = static_cast<uint64_t>(value.tv_sec);
    auto nanos = static_cast<uint64_t>(value.tv_nsec);
    if (seconds > (UINT64_MAX - nanos) / 1000000000)
        return false;
    result = seconds * 1000000000 + nanos;
    return true;
}
#endif
Scope::Scope(Category category) noexcept
{
    auto index = static_cast<size_t>(category);
    if (index >= category_count)
        return;
    if (state.depth && state.frames[state.depth - 1].category == category)
        return;
    if (state.depth == stack_capacity) {
        overflows.fetch_add(1, std::memory_order_relaxed);
        return;
    }
    bool outermost = true;
    for (size_t i = 0; i < state.depth; ++i)
        outermost &= state.frames[i].category != category;
    uint64_t now = 0;
    bool valid = checked_now(now);
    if (!valid || (state.depth && now < state.frames[state.depth - 1].start)) {
        invalidate();
        valid = false;
    }
    state.frames[state.depth++] = { category, now, 0, valid, outermost };
    m_pushed = true;
}
Scope::~Scope() noexcept
{
    if (!m_pushed)
        return;
    auto& frame = state.frames[state.depth - 1];
    uint64_t now = 0;
    if (!checked_now(now) || now < frame.start)
        invalidate();
    if (frame.valid) {
        auto elapsed = now - frame.start;
        if (frame.children > elapsed) {
            invalidate();
        } else {
            auto& total = totals[static_cast<size_t>(frame.category)];
            total.exclusive.fetch_add(elapsed - frame.children, std::memory_order_relaxed);
            if (frame.outermost) {
                total.count.fetch_add(1, std::memory_order_relaxed);
                total.inclusive.fetch_add(elapsed, std::memory_order_relaxed);
                update_max(total.maximum, elapsed);
            }
            if (state.depth > 1)
                state.frames[state.depth - 2].children += elapsed;
        }
    }
    --state.depth;
}
Snapshot snapshot() noexcept
{
    Snapshot result {};
    for (size_t i = 0; i < category_count; ++i) {
        auto& t = totals[i];
        result.categories[i] = { t.count.load(std::memory_order_relaxed),
            t.inclusive.load(std::memory_order_relaxed), t.exclusive.load(std::memory_order_relaxed),
            t.maximum.load(std::memory_order_relaxed) };
    }
    result.stack_overflows = overflows.load(std::memory_order_relaxed);
    result.clock_errors = errors.load(std::memory_order_relaxed);
    return result;
}
}
