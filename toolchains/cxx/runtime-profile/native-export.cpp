#include "profile.h"
#include "native-export.h"
#include <retention-log.h>

// Diagnostic builds only. Call on the browser owner after dispatch, never in
// an IRQ. This is a cumulative, non-transactional sample, not a final report.
extern "C" void aluminos_runtime_profile_sample()
{
    static uint64_t previous = 0;
    uint64_t now;
    if (!AluminosRuntimeProfile::monotonic_now_ns(now) || now < previous
        || now - previous < 5'000'000'000ULL)
        return;
    previous = now;
    auto sample = AluminosRuntimeProfile::snapshot();
    constexpr char const* names[] = { "js", "gc", "style", "layout", "paint-record", "raster", "presentation" };
    for (size_t i = 0; i < AluminosRuntimeProfile::category_count; ++i) {
        AluminosRetention12::Log log("AluminOS-runtime-profile");
        log.field("sample-ns", now);
        log.text(" category=");
        log.text(names[i]);
        log.field("count", sample.categories[i].count);
        log.field("inclusive-ns", sample.categories[i].inclusive_ns);
        log.field("exclusive-ns", sample.categories[i].exclusive_ns);
        log.field("max-ns", sample.categories[i].max_inclusive_ns);
        log.field("overflow", sample.stack_overflows);
        log.field("clock-errors", sample.clock_errors);
        log.emit();
    }
}
