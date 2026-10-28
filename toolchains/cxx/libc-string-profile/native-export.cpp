#include "string-profile.h"
#include "native-export.h"
#include <retention-log.h>
#include <time.h>
#include <errno.h>
extern "C" void aluminos_libc_string_profile_enable() { libc_string_profile::enable(true); }
extern "C" void aluminos_libc_string_profile_sample()
{
    if (!__atomic_load_n(&libc_string_profile::enabled, __ATOMIC_RELAXED)) return;
    static uint64_t previous;
    int saved_errno = errno;
    timespec time {};
    int result = clock_gettime(CLOCK_MONOTONIC, &time);
    errno = saved_errno;
    if (result || time.tv_sec < 0 || time.tv_nsec < 0 || time.tv_nsec >= 1000000000) return;
    uint64_t now = static_cast<uint64_t>(time.tv_sec) * 1000000000 + time.tv_nsec;
    if (now < previous || now - previous < 5'000'000'000ULL) return;
    previous = now;
    constexpr char const* names[] = { "strlen", "memchr", "strcmp", "strncmp", "strchr", "strnlen", "strrchr" };
    static_assert(sizeof(names)/sizeof(*names) == static_cast<unsigned>(libc_string_profile::Category::Count));
    // Capture all categories before formatting; exporter calls enter the following interval.
    libc_string_profile::Counter values[static_cast<unsigned>(libc_string_profile::Category::Count)];
    for (unsigned i=0; i<static_cast<unsigned>(libc_string_profile::Category::Count); ++i)
        values[i] = libc_string_profile::snapshot(static_cast<libc_string_profile::Category>(i));
    for (unsigned i=0; i<static_cast<unsigned>(libc_string_profile::Category::Count); ++i) {
        AluminosRetention12::Log log("AluminOS-libc-string-profile");
        log.field("sample-ns", now); log.text(" category="); log.text(names[i]);
        log.field("calls", values[i].calls); log.field("bound-bytes", values[i].bound_bytes); log.emit();
    }
}
