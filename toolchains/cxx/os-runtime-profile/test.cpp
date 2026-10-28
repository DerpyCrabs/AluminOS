#include "allocation-profile.h"
#include <cassert>
#include <cerrno>
#include <cstdint>

using namespace os_runtime_profile;
static uint64_t ticks;
static unsigned reads, call_index;
static unsigned positions[4];
static bool invalid_clock, regressed_clock, recurse;
static bool fake_clock(uint64_t& out) noexcept
{
    if ((reads & 1) == 0 && reads / 2 < 4)
        positions[reads / 2] = call_index;
    ++reads;
    errno = EDOM;
    if (recurse) {
        Scope nested(Category::Free, 900);
    }
    out = regressed_clock ? 1000 - reads : (ticks += 17);
    return !invalid_clock;
}
static void reset()
{
    reset_for_testing();
    set_clock_for_testing(fake_clock);
    ticks = reads = call_index = 0;
    invalid_clock = regressed_clock = recurse = false;
}
static void calls(Category category, unsigned count, uint64_t bytes = 7)
{
    for (unsigned i = 0; i < count; ++i) {
        call_index = i;
        Scope scope(category, bytes);
    }
}
int main()
{
    reset();
    errno = ERANGE;
    calls(Category::Malloc, 256);
    auto s = snapshot(Category::Malloc);
    assert(errno == ERANGE);
    assert(s.calls == 256 && s.requested_bytes == 1792);
    assert(s.samples == 1 && s.elapsed_ns == 17 && s.max_ns == 17 && s.clock_errors == 0);
    calls(Category::Malloc, 256);
    assert(reads == 4 && positions[0] != positions[1]);
    s = snapshot(Category::Malloc);
    assert(s.calls == 512 && s.samples == 2 && s.elapsed_ns == 34);

    reset();
    calls(Category::Calloc, 255);
    assert(snapshot(Category::Calloc).calls == 0);
    flush_current_thread();
    assert(snapshot(Category::Calloc).calls == 255);
    calls(Category::Calloc, 1);
    assert(snapshot(Category::Calloc).calls == 256);
    assert(snapshot(Category::Calloc).samples == 1);

    reset();
    {
        Scope outer(Category::Malloc, 11);
        Scope same_category(Category::Malloc, 99);
        Scope other_category(Category::Free, 0);
        flush_current_thread();
        assert(snapshot(Category::Malloc).calls == 0);
        assert(snapshot(Category::Free).calls == 0);
    }
    flush_current_thread();
    assert(snapshot(Category::Malloc).calls == 1);
    assert(snapshot(Category::Malloc).requested_bytes == 11);
    assert(snapshot(Category::Free).calls == 1);

    reset();
    recurse = true;
    calls(Category::Malloc, 256);
    flush_current_thread();
    assert(snapshot(Category::Malloc).samples == 1);
    assert(snapshot(Category::Free).calls == 0);

    reset();
    invalid_clock = true;
    calls(Category::Realloc, 256);
    s = snapshot(Category::Realloc);
    assert(s.samples == 0 && s.elapsed_ns == 0 && s.clock_errors == 1 && reads == 1);
    reset();
    regressed_clock = true;
    calls(Category::AlignedAlloc, 256);
    s = snapshot(Category::AlignedAlloc);
    assert(s.samples == 0 && s.max_ns == 0 && s.clock_errors == 1 && reads == 2);

    reset();
    for (unsigned c = 0; c < static_cast<unsigned>(Category::Count); ++c)
        calls(static_cast<Category>(c), 512);
    for (unsigned c = 0; c < static_cast<unsigned>(Category::Count); ++c) {
        s = snapshot(static_cast<Category>(c));
        assert(s.calls == 512 && s.samples == 2 && s.clock_errors == 0);
    }
}
