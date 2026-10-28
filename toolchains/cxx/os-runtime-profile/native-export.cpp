#include "allocation-profile.h"
#include "native-export.h"
#include <retention-log.h>
#include <time.h>
#include <errno.h>

extern "C" void aluminos_os_runtime_profile_sample()
{
    static uint64_t previous = 0;
    int saved_errno = errno;
    timespec time {};
    int result = clock_gettime(CLOCK_MONOTONIC, &time);
    errno = saved_errno;
    if (result || time.tv_sec < 0 || time.tv_nsec < 0 || time.tv_nsec >= 1000000000)
        return;
    uint64_t now = static_cast<uint64_t>(time.tv_sec) * 1000000000 + time.tv_nsec;
    if (now < previous || now - previous < 5'000'000'000ULL)
        return;
    previous = now;
    os_runtime_profile::flush_current_thread();
    constexpr char const* names[] = { "malloc", "free", "calloc", "realloc", "aligned-alloc", "posix-memalign", "futex-wait", "futex-wake" };
    static_assert(sizeof(names)/sizeof(*names) == static_cast<unsigned>(os_runtime_profile::Category::Count));
    for (unsigned i=0; i<static_cast<unsigned>(os_runtime_profile::Category::Count); ++i) {
        auto s=os_runtime_profile::snapshot(static_cast<os_runtime_profile::Category>(i));
        AluminosRetention12::Log log("AluminOS-os-runtime-profile");
        log.field("sample-ns", now); log.text(" category="); log.text(names[i]);
        log.field("calls", s.calls); log.field("requested-bytes", s.requested_bytes);
        log.field("samples", s.samples); log.field("sampled-ns", s.elapsed_ns);
        log.field("max-sampled-ns", s.max_ns); log.field("clock-errors", s.clock_errors);
        log.emit();
    }
}
