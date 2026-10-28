#pragma once

#include <cstddef>
#include <cstdint>

namespace AluminosRuntimeProfile {
enum class Category : uint8_t { JS, GC, Style, Layout, PaintRecord, Raster, Presentation, Count };
constexpr size_t category_count = static_cast<size_t>(Category::Count);
constexpr size_t stack_capacity = 32;
struct Counter {
    uint64_t count;
    uint64_t inclusive_ns;
    uint64_t exclusive_ns;
    uint64_t max_inclusive_ns;
};
struct Snapshot {
    Counter categories[category_count];
    uint64_t stack_overflows;
    uint64_t clock_errors;
};
// Returns false on failure. Override at compile time with
// -DALUMINOS_PROFILE_EXTERNAL_CLOCK and provide this function before execution.
bool monotonic_now_ns(uint64_t&);
Snapshot snapshot() noexcept;
class Scope {
public:
    explicit Scope(Category) noexcept;
    ~Scope() noexcept;
    Scope(Scope const&) = delete;
    Scope& operator=(Scope const&) = delete;
    Scope(Scope&&) = delete;
    Scope& operator=(Scope&&) = delete;
private:
    bool m_pushed { false };
};
}
