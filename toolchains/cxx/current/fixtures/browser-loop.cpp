// SPDX-License-Identifier: MIT
#include "../runtime/BrowserEventLoop.h"
#include "../runtime/NativeComponent.h"
#include <AK/Atomic.h>
#include <AK/ThreadID.h>
#include <AK/Vector.h>
#include <LibCore/EventLoop.h>
#include <LibCore/EventLoopImplementation.h>
#include <LibCore/Timer.h>
#include <pthread.h>
#include <time.h>
#include <stdio.h>

namespace {
u64 now()
{
    timespec value {}; VERIFY(!clock_gettime(CLOCK_MONOTONIC, &value));
    return u64(value.tv_sec) * 1000000000 + value.tv_nsec;
}
// Deterministic BrowserOwner queue contract; no network implementation. Its
// condition wait is separate from Core, so the test cannot wake itself by using
// the same Core queue for both sides of the adapter.
class Driver {
    struct Task { u64 id, due; AluminosBrowserTask callback; };
public:
    Driver()
    {
        VERIFY(!pthread_mutex_init(&mutex, nullptr));
        pthread_condattr_t attr; VERIFY(!pthread_condattr_init(&attr));
        VERIFY(!pthread_condattr_setclock(&attr, CLOCK_MONOTONIC));
        VERIFY(!pthread_cond_init(&cv, &attr)); VERIFY(!pthread_condattr_destroy(&attr));
    }
    ~Driver() { VERIFY(tasks.is_empty()); VERIFY(!pthread_cond_destroy(&cv)); VERIFY(!pthread_mutex_destroy(&mutex)); }
    void assert_owner() { VERIFY(owner.is_current_thread()); }
    u64 put(u64 delay, AluminosBrowserTask callback)
    {
        VERIFY(!pthread_mutex_lock(&mutex));
        auto id = next++;
        tasks.append({id, now() + delay, callback});
        VERIFY(!pthread_cond_signal(&cv)); VERIFY(!pthread_mutex_unlock(&mutex));
        return id;
    }
    void cancel(u64 id)
    {
        assert_owner(); VERIFY(!pthread_mutex_lock(&mutex));
        for (size_t i = 0; i < tasks.size(); ++i) if (tasks[i].id == id) {
            auto task = tasks.take(i); VERIFY(!pthread_mutex_unlock(&mutex));
            task.callback.destroy(task.callback.capture); ++cancelled; return;
        }
        VERIFY_NOT_REACHED();
    }
    void dispatch(bool may_wait = true)
    {
        assert_owner(); VERIFY(!pthread_mutex_lock(&mutex));
        if (quit) {
            auto discarded = move(tasks); VERIFY(!pthread_mutex_unlock(&mutex));
            for (auto& task : discarded) task.callback.destroy(task.callback.capture);
            return;
        }
        for (;;) {
            Optional<size_t> earliest;
            for (size_t i = 0; i < tasks.size(); ++i) if (!earliest.has_value() || tasks[i].due < tasks[*earliest].due) earliest = i;
            if (earliest.has_value() && tasks[*earliest].due <= now()) {
                auto task = tasks.take(*earliest); VERIFY(!pthread_mutex_unlock(&mutex));
                task.callback.run(task.callback.capture); task.callback.destroy(task.callback.capture); return;
            }
            if (!may_wait) { VERIFY(!pthread_mutex_unlock(&mutex)); return; }
            ++waits;
            int status;
            if (earliest.has_value()) {
                auto ns = tasks[*earliest].due;
                timespec deadline {time_t(ns / 1000000000), long(ns % 1000000000)};
                status = pthread_cond_timedwait(&cv, &mutex, &deadline);
            } else status = pthread_cond_wait(&cv, &mutex);
            VERIFY(!status || status == ETIMEDOUT);
        }
    }
    AK::ThreadID owner { AK::ThreadID::current() };
    bool quit { false }, sub_ms { false };
    unsigned waits { 0 }, cancelled { 0 };
private:
    pthread_mutex_t mutex;
    pthread_cond_t cv;
    Vector<Task> tasks;
    u64 next { 1 };
};
Driver* driver;
struct State {
    Core::EventLoop& loop;
    unsigned ticks { 0 }, core { 0 }, native { 0 }, releases { 0 }, exits { 0 };
    void ready() { driver->assert_owner(); if (ticks == 3 && core == 8 && native == 1 && releases == 1 && exits == 1) loop.quit(0); }
};
class Worker final : public AluminOS::ComponentService {
public:
    Worker(NonnullRefPtr<Core::WeakEventLoopReference> owner, State& state)
    {
        VERIFY(!driver->owner.is_current_thread());
        m_timer = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(2), [owner, &state, exit = AluminOS::NativeComponent::exit_handler()] {
            VERIFY(!driver->owner.is_current_thread());
            for (unsigned i = 0; i < 8; ++i) owner->take()->deferred_invoke([&state] { ++state.core; state.ready(); });
            struct Capture { State& state; };
            auto* capture = new Capture {state};
            driver->put(0, {capture, [](void* p) {
                auto& state = static_cast<Capture*>(p)->state; driver->assert_owner(); ++state.native; state.ready();
            }, [](void* p) {
                auto* capture = static_cast<Capture*>(p); driver->assert_owner(); ++capture->state.releases; capture->state.ready(); delete capture;
            }});
            exit(0);
        });
        m_timer->start();
    }
    void shutdown() override { VERIFY(!driver->owner.is_current_thread()); m_timer->stop(); m_timer = nullptr; }
private:
    RefPtr<Core::Timer> m_timer;
};
}
void current_external_loop_probe();
extern "C" uint32_t aluminos_native_entry_v1()
{
    static Driver queue;
    driver = &queue;
    static auto manager = MUST(AluminOS::create_browser_loop_manager({
        [] { driver->assert_owner(); },
        [](AluminosBrowserTask task) { driver->put(0, task); },
        [](u64 ns, AluminosBrowserTask task) { driver->assert_owner(); if (ns == 125000) driver->sub_ms = true; return driver->put(ns, task); },
        [](u64 id) { driver->cancel(id); }, [] { driver->dispatch(); }, [] { driver->dispatch(false); }, [] { driver->assert_owner(); return u32(driver->quit); }
    }));
    Core::EventLoopManager::install(*manager);
    {
        Core::EventLoop loop;
        bool native_ran = false;
        bool core_ran = false;
        driver->put(0, { &native_ran, [](void* p) { *static_cast<bool*>(p) = true; }, [](void*) {} });
        loop.deferred_invoke([&] { core_ran = true; });
        loop.pump(Core::EventLoop::WaitMode::PollForEvents);
        VERIFY(native_ran && core_ran);
        bool timeout = false;
        auto external = MUST(AluminOS::NativeComponent::start([]() -> AluminOS::NativeComponent::InitResult {
            current_external_loop_probe();
            class External final : public AluminOS::ComponentService { public: void shutdown() override { } };
            Core::deferred_invoke([] { AluminOS::NativeComponent::request_exit(0); });
            return make<External>();
        }, 2 * MiB));
        auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(3), [&] { timeout = true; loop.quit(1); });
        external->on_exit([&](int status) { loop.quit(status); });
        deadline->start();
        VERIFY(loop.exec() == 0 && !timeout && MUST(external->join(AK::Duration::from_seconds(1))) == 0);
        deadline->stop();
    }
    {
        Core::EventLoop loop;
        State state {loop};
        bool timeout = false;
        auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { timeout = true; loop.quit(1); });
        auto cancelled = Core::Timer::create_single_shot(AK::Duration::from_seconds(1), [] { VERIFY_NOT_REACHED(); });
        cancelled->start(); cancelled->stop();
        RefPtr<Core::Timer> repeating;
        repeating = Core::Timer::create_repeating(AK::Duration::from_nanoseconds(125000), [&] {
            driver->assert_owner();
            if (++state.ticks == 3) repeating->stop();
            state.ready();
        });
        auto worker = MUST(AluminOS::NativeComponent::start([owner = Core::EventLoop::current_weak(), &state]() -> AluminOS::NativeComponent::InitResult {
            return make<Worker>(owner, state);
        }, 2 * MiB));
        worker->on_exit([&](int status) { VERIFY(!status); ++state.exits; state.ready(); });
        deadline->start(); repeating->start();
        VERIFY(loop.exec() == 0 && !timeout);
        VERIFY(MUST(worker->join(AK::Duration::from_seconds(2))) == 0);
        deadline->stop();
        VERIFY(driver->sub_ms && driver->waits && driver->cancelled >= 2);
        unsigned dropped = 0;
        struct Capture { AK_ALLOC_WITH_KMALLOC; unsigned& dropped; ~Capture() { ++dropped; } };
        loop.deferred_invoke([capture = make<Capture>(dropped)] { VERIFY_NOT_REACHED(); });
        driver->quit = true;
        loop.pump(Core::EventLoop::WaitMode::PollForEvents);
        VERIFY(dropped == 1);
    }
    driver->dispatch();
    fprintf(stderr, "current-browser-loop: owner-queue=verified external-input=verified cross-owner-wake=verified worker-timers=independent exact-ns=verified cancellation=verified quit-drops-captures=verified polling=none\n");
    return 0;
}
