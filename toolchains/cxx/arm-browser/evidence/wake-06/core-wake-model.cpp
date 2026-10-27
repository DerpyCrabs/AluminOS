// Host-only model of the native owner queue. The helper under test is copied
// verbatim from the production TU by wake.py, never reimplemented here.
#include <aluminos/browser-v1.h>
#include <cassert>
#include <functional>
#include <mutex>
#include <thread>
#include <vector>
static std::mutex queue_mutex;
static std::vector<AluminosBrowserTask> queue;
static std::function<void()> on_process;
static size_t processed;
static std::thread::id owner;
extern "C" void aluminos_browser_v1_enqueue(AluminosBrowserTask task) {
    std::lock_guard lock(queue_mutex); queue.push_back(task);
}
namespace Core {
struct ThreadEventQueue {
    static ThreadEventQueue& current() { assert(std::this_thread::get_id()==owner); static ThreadEventQueue queue; return queue; }
    void process() { ++processed; if(on_process) on_process(); }
};
}
namespace AluminOSBrowser {
namespace {
// One engine owner and one component lifetime, matching install_core_loop().
// Producers only reserve a wake and transfer its capture to the native queue.
// This state outlives every loop/capture, including shutdown retirement.
bool core_wake_pending { false };
void schedule_core_wake()
{
    if (__atomic_exchange_n(&core_wake_pending, true, __ATOMIC_ACQ_REL))
        return;
    struct Capture { bool ran { false }; };
    auto* capture = new Capture;
    aluminos_browser_v1_enqueue({ capture,
        [](void* pointer) {
            auto& capture = *static_cast<Capture*>(pointer);
            capture.ran = true;
            // Clear BEFORE callbacks: a callback/reentrant producer may post
            // more events and must reserve a subsequent owner-queue wake.
            __atomic_store_n(&core_wake_pending, false, __ATOMIC_RELEASE);
            Core::ThreadEventQueue::current().process();
        },
        [](void* pointer) {
            auto* capture = static_cast<Capture*>(pointer);
            // Queue quit destroys unrun captures on the owner. A completed
            // capture must not clear a newer wake posted while it processed.
            if (!capture->ran)
                __atomic_store_n(&core_wake_pending, false, __ATOMIC_RELEASE);
            delete capture;
        } });
}
}
}

static AluminosBrowserTask pop() {
    std::lock_guard lock(queue_mutex);assert(!queue.empty());auto task=queue.front();queue.erase(queue.begin());return task;
}
static void run(AluminosBrowserTask task) { task.run(task.capture);task.destroy(task.capture); }
int main() {
    using namespace AluminOSBrowser;
    owner=std::this_thread::get_id();
    std::vector<std::thread> producers;
    for(unsigned i=0;i<8;++i) producers.emplace_back([] {for(unsigned n=0;n<10000;++n) schedule_core_wake();});
    for(auto& thread:producers) thread.join();
    assert(queue.size()==1); // Flood consumes one owner queue slot.
    Core::ThreadEventQueue::current().process(); // Direct pump leaves wake owned.
    schedule_core_wake();assert(queue.size()==1);
    bool reposted=false;
    on_process=[&] {if(!reposted) {reposted=true;schedule_core_wake();}};
    auto first=pop();first.run(first.capture); // Repost after clear, before old destruction.
    assert(queue.size()==1);
    first.destroy(first.capture);
    schedule_core_wake();assert(queue.size()==1); // Old destructor preserved new gate.
    on_process={};run(pop());assert(queue.empty());
    assert(processed==3);
    schedule_core_wake();auto unrun=pop();unrun.destroy(unrun.capture);
    assert(!core_wake_pending); // Owner shutdown retirement, not queue restart.
    assert(queue.empty());
}
