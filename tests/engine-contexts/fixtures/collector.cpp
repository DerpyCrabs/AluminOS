// Real LibGC: independently collect shared cell types on overlapping heaps.
#include <LibGC/Heap.h>
#include "GCSafepoint.h"
#include <array>
#include <atomic>
#include <barrier>
#include <mutex>
#include <thread>

static thread_local unsigned owner;
static thread_local unsigned live;
class TestCell final : public GC::Cell {
    GC_CELL(TestCell, GC::Cell);
    GC_DECLARE_ALLOCATOR(TestCell);
public:
    TestCell() : m_owner(owner) { ++live; }
    ~TestCell() override { VERIFY(m_owner == owner); VERIFY(live); --live; }
private:
    unsigned m_owner;
    // Real web cells exceed the collector's freelist entry minimum as well.
    [[maybe_unused]] std::array<unsigned long, 8> m_payload {};
};
GC_DEFINE_ALLOCATOR(TestCell);

int main()
{
    constexpr unsigned threads = 8;
    std::barrier rendezvous(threads);
    std::mutex construction;
    std::array<std::thread, threads> workers;
    for (unsigned id = 0; id < threads; ++id) {
        workers[id] = std::thread([&, id] {
            owner = id;
            for (unsigned lifetime = 0; lifetime < 20; ++lifetime) {
                // Constructor serialization makes the global-current-heap negative
                // control fail deterministically, without relying on a data race.
                construction.lock();
                auto heap = std::make_unique<GC::Heap>([](auto&) {});
                construction.unlock();
                rendezvous.arrive_and_wait();
                VERIFY(&GC::Heap::the() == heap.get());
                GC::Root<TestCell> keep;
                {
                    std::lock_guard lock(construction);
                    keep = GC::make_root(heap->allocate<TestCell>());
                    VERIFY(&keep->heap() == heap.get());
                }
                rendezvous.arrive_and_wait();
                for (unsigned round = 0; round < 50; ++round) {
                    for (unsigned i = 0; i < 128; ++i) {
                        auto cell = heap->allocate<TestCell>();
                        VERIFY(&cell->heap() == heap.get());
                    }
                    AluminOSShell::collect_at_safepoint(*heap);
                    VERIFY(live == 1);
                    VERIFY(&keep->heap() == heap.get());
                }
                keep = {};
                AluminOSShell::collect_at_safepoint(*heap);
                VERIFY(live == 0);
                rendezvous.arrive_and_wait();
                heap.reset();
                rendezvous.arrive_and_wait();
            }
        });
    }
    for (auto& worker : workers)
        worker.join();
}
