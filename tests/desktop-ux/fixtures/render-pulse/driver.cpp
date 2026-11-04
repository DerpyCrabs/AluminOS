#include <algorithm>
#include <cassert>
#include <cstdint>
#include <functional>
#include <memory>
#include <vector>
using u64 = uint64_t;
#define VERIFY(x) assert(x)
template<class T> using RefPtr = std::shared_ptr<T>;
template<class T> struct Vector : std::vector<T> {
    bool contains_slow(T value) const { return std::find(this->begin(),this->end(),value)!=this->end(); }
    void append(T value) { this->push_back(value); }
    bool is_empty() const { return this->empty(); }
    template<class F> void remove_first_matching(F f) {
        auto it=std::find_if(this->begin(),this->end(),f);
        if(it!=this->end()) this->erase(it);
    }
};
namespace Core {
struct Timer {
    inline static std::vector<std::weak_ptr<Timer>> timers;
    std::function<void()> callback;
    bool active=false;
    static RefPtr<Timer> create_repeating(int interval, std::function<void()> callback) {
        assert(interval==16);
        auto timer=std::make_shared<Timer>(); timer->callback=callback;
        timers.push_back(timer); return timer;
    }
    void start() { active=true; }
    void stop() { active=false; }
    static void tick() {
        auto snapshot=timers;
        for(auto weak:snapshot) if(auto timer=weak.lock();timer&&timer->active) timer->callback();
    }
};
}
namespace Web::HTML {
struct Loop { int frames=0; void queue_task_to_update_the_rendering(){++frames;} };
Loop& main_thread_event_loop(){static Loop loop;return loop;}
}
static int refreshes=0;
void refresh_desktop(){++refreshes;}
std::function<void(u64)> input;
void poll_input_key(u64 id){input(id);}
#include "pulse.inc"
int main() {
    RenderPulse pulse;
    std::vector<u64> seen;
    input=[&](u64 id){seen.push_back(id);};
    pulse.add(1); pulse.add(2); pulse.add(3);
    Core::Timer::tick();
    assert((seen==std::vector<u64>{1,2,3}));
    assert(Web::HTML::main_thread_event_loop().frames==1);
    assert(refreshes==1);
    seen.clear();
    input=[&](u64 id){seen.push_back(id);if(id==1){pulse.remove(2);pulse.add(4);}};
    Core::Timer::tick();
    assert((seen==std::vector<u64>{1,3}));
    assert(Web::HTML::main_thread_event_loop().frames==2);
    assert(refreshes==2);
    pulse.remove(1);pulse.remove(3);pulse.remove(4);pulse.remove(4);
    Core::Timer::tick();
    assert(Web::HTML::main_thread_event_loop().frames==2);
    assert(refreshes==2);
    pulse.add(5); seen.clear();
    input=[&](u64 id){seen.push_back(id);pulse.remove(id);};
    Core::Timer::tick();
    assert((seen==std::vector<u64>{5}));
    assert(Web::HTML::main_thread_event_loop().frames==2);
    assert(refreshes==2);
}
