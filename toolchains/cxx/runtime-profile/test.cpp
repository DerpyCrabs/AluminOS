// Compile profile.cpp and this file with ALUMINOS_PROFILE_EXTERNAL_CLOCK.
#include "profile.h"
#include <cassert>
using namespace AluminosRuntimeProfile;
static uint64_t ticks, reads;
static bool fail;
bool AluminosRuntimeProfile::monotonic_now_ns(uint64_t& result)
{
    ++reads;
    result = ticks;
    return !fail;
}
static Counter counter(Category c) { return snapshot().categories[static_cast<size_t>(c)]; }
static void overflow_test(size_t depth)
{
    Scope scope(depth % 2 ? Category::Raster : Category::PaintRecord);
    ++ticks;
    if (depth)
        overflow_test(depth - 1);
    ++ticks;
}
int main()
{
    {
        Scope js(Category::JS);
        auto before = reads;
        { Scope duplicate(Category::JS); }
        assert(reads == before);
        ticks = 20;
        {
            Scope layout(Category::Layout);
            ticks = 30;
            { Scope reentry(Category::JS); ticks = 40; }
            ticks = 60;
        }
        ticks = 100;
    }
    auto js = counter(Category::JS);
    auto layout = counter(Category::Layout);
    assert(js.count == 1 && js.inclusive_ns == 100 && js.exclusive_ns == 70 && js.max_inclusive_ns == 100);
    assert(layout.count == 1 && layout.inclusive_ns == 40 && layout.exclusive_ns == 30);
    {
        Scope gc(Category::GC);
        ++ticks;
        fail = true;
    }
    fail = false;
    assert(snapshot().clock_errors == 1 && counter(Category::GC).count == 0);
    {
        Scope gc(Category::GC);
        ticks -= 1; // A successful clock call can still regress.
    }
    assert(snapshot().clock_errors == 2 && counter(Category::GC).count == 0);
    {
        fail = true;
        Scope gc(Category::GC);
        fail = false;
        ++ticks;
    }
    assert(snapshot().clock_errors == 3 && counter(Category::GC).count == 0);
    {
        Scope gc(Category::GC);
        ++ticks;
    }
    assert(counter(Category::GC).count == 1 && counter(Category::GC).inclusive_ns == 1);
    overflow_test(stack_capacity);
    assert(snapshot().stack_overflows == 1);
    // Ordinary scopes still work after overflow unwinds.
    { Scope present(Category::Presentation); ticks += 2; }
    assert(counter(Category::Presentation).inclusive_ns == 2);
}
