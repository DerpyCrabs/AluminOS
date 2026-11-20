"""Exercise the prepared sem_trywait with the waiter hint left set by sem_wait."""
from pathlib import Path
import subprocess
import sys

source, output, compiler = sys.argv[1:]
text = Path(source).read_text()
def method(name):
    start = text.index("int " + name + "(")
    return text[start:text.index("\n}", start) + 2]

constants = [line for line in text.splitlines() if line.startswith("static constexpr unsigned int semaphore")]
fixture = Path(output) / "trywait.cpp"
fixture.write_text("""
#include <cassert>
#include <cerrno>
#include <cstdint>
struct sem_t { unsigned int __mlibc_count; };
enum { FutexWake };
constexpr unsigned SEM_VALUE_MAX = INT32_MAX;
#define __ensure assert
static unsigned wake_calls;
namespace mlibc {
template<int> int sysdep(int *, bool all) {
    assert(!all);
    ++wake_calls;
    return 0;
}
}
""" + "\n".join(constants) + "\n" + (method("sem_trywait") + "\n" + method("sem_post")) + """
int main() {
    unsigned hints[] = {0u, semaphoreHasWaiters};
    for (unsigned hint : hints) {
        sem_t semaphore{hint};
        wake_calls = 0;
        assert(sem_post(&semaphore) == 0 && sem_post(&semaphore) == 0);
        assert(wake_calls == (hint ? 2u : 0u));
        assert(sem_trywait(&semaphore) == 0);
        assert(sem_trywait(&semaphore) == 0);
        assert(semaphore.__mlibc_count == hint);
        assert(sem_trywait(&semaphore) == -1 && errno == EAGAIN);
    }
}
""")
binary = fixture.with_suffix("")
subprocess.run([compiler, "-std=c++20", str(fixture), "-o", str(binary)], check=True)
subprocess.run([str(binary.resolve())], check=True)
