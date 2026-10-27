// Host-only ownership test, compiled/run on Spark 2. This backend is a test
// fixture, never linked into target archives and never claims service success.
#include <AluminOSBrowser/OwnedTask.h>
#include <assert.h>
struct Capture {
    int* destroyed;
    int* invoked;
    Capture(int& d, int& i) : destroyed(&d), invoked(&i) { }
    Capture(Capture&& other) : destroyed(other.destroyed), invoked(other.invoked) { other.destroyed = nullptr; }
    Capture(Capture const&) = delete;
    ~Capture() { if (destroyed) ++*destroyed; }
    void operator()() { ++*invoked; }
};
int main()
{
    int destroyed = 0, invoked = 0;
    auto cancelled = AluminOSBrowser::owned_task(Capture(destroyed, invoked));
    assert(!destroyed && !invoked); // enqueue/capture construction does not run it
    cancelled.destroy(cancelled.capture);
    assert(destroyed == 1 && invoked == 0);
    auto delivered = AluminOSBrowser::owned_task(Capture(destroyed, invoked));
    delivered.run(delivered.capture);
    assert(destroyed == 1 && invoked == 1); // callback stays alive until release
    delivered.destroy(delivered.capture);
    assert(destroyed == 2 && invoked == 1);
}
