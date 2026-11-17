#include "NativeDiagnostic.h"
#include <assert.h>
#include <string>
#include <vector>

static std::vector<std::string> records;
static int interrupted;
static bool partial;
extern "C" ssize_t __wrap_write(int fd, void const* data, size_t size)
{
    assert(fd == STDERR_FILENO);
    if (interrupted) {
        --interrupted;
        errno = EINTR;
        return -1;
    }
    records.emplace_back(static_cast<char const*>(data), size);
    return partial ? static_cast<ssize_t>(size / 2) : static_cast<ssize_t>(size);
}
int main()
{
    using AluminOS::native_diagnostic;
    assert(native_diagnostic("AluminOS: current-browser title=%.*s\n", 12, "about:srcdoc!"));
    assert(records.size() == 1);
    assert(records.back() == "AluminOS: current-browser title=about:srcdoc\n");
    // Long titles must remain a single record without truncation.
    std::string title(8192, 'x');
    assert(native_diagnostic("title=%s status=%d\n", title.c_str(), 42));
    assert(records.size() == 2);
    assert(records.back() == "title=" + title + " status=42\n");
    interrupted = 2;
    assert(native_diagnostic("worker-close token=%llu\n", 123ULL));
    assert(records.size() == 3);
    assert(records.back() == "worker-close token=123\n");
    partial = true;
    assert(!native_diagnostic("incomplete\n"));
    assert(records.size() == 4); // No second write appends a fragment.
}
