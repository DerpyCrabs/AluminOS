// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Optional.h>
#include <AK/Span.h>
#include <AK/Types.h>
#include <LibGfx/Rect.h>

namespace AluminOS {
// Largest visible window area selects its scheduling display. Keep the current
// display on equal overlap, avoiding oscillation at a monitor boundary.
inline size_t display_for_window(ReadonlySpan<Gfx::IntRect> screens, Gfx::IntRect window, Optional<size_t> current = {})
{
    VERIFY(!screens.is_empty());
    size_t selected = current.has_value() && current.value() < screens.size() ? current.value() : 0;
    auto area = [&](size_t index) -> u64 {
        auto overlap = screens[index].intersected(window);
        return overlap.is_empty() ? 0 : static_cast<u64>(overlap.width()) * static_cast<u64>(overlap.height());
    };
    u64 largest = area(selected);
    for (size_t i = 0; i < screens.size(); ++i) {
        auto visible = area(i);
        if (visible > largest) { selected = i; largest = visible; }
    }
    return selected;
}
}
