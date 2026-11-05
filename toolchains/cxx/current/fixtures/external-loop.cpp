// SPDX-License-Identifier: MIT
#include "../runtime/NativeEventLoop.h"
#include "../runtime/NativeComponent.h"
#include "../runtime/CompositorEventLoop.h"
#include <AK/ThreadID.h>
#include <LibCore/EventLoop.h>
#include <LibCore/EventLoopImplementation.h>
#include <LibCore/Timer.h>
#include <pthread.h>
#include <stdio.h>

namespace {
struct Dispatcher {
    pthread_mutex_t mutex;
    pthread_cond_t cv;
    u64 epoch { 0 }, skipped { 0 }, sleeps { 0 };
    u64 timer { 0 };
    AK::ThreadID owner { AK::ThreadID::current() };
    Dispatcher()
    {
        VERIFY(!pthread_mutex_init(&mutex, nullptr));
        pthread_condattr_t attr;
        VERIFY(!pthread_condattr_init(&attr));
        VERIFY(!pthread_condattr_setclock(&attr, CLOCK_MONOTONIC));
        VERIFY(!pthread_cond_init(&cv, &attr));
        VERIFY(!pthread_condattr_destroy(&attr));
    }
    ~Dispatcher() { VERIFY(!pthread_cond_destroy(&cv)); VERIFY(!pthread_mutex_destroy(&mutex)); }
    void notify()
    {
        VERIFY(!pthread_mutex_lock(&mutex));
        ++epoch;
        VERIFY(!pthread_cond_signal(&cv));
        VERIFY(!pthread_mutex_unlock(&mutex));
    }
    u64 observe()
    {
        VERIFY(!pthread_mutex_lock(&mutex));
        auto value = epoch;
        VERIFY(!pthread_mutex_unlock(&mutex));
        return value;
    }
    void wait(u64 observed, u64 deadline)
    {
        VERIFY(!pthread_mutex_lock(&mutex));
        if (epoch == observed) {
            ++sleeps;
            timespec time { time_t(deadline / 1000000000), long(deadline % 1000000000) };
            auto status = pthread_cond_timedwait(&cv, &mutex, &time);
            VERIFY(!status || status == ETIMEDOUT);
        } else ++skipped;
        VERIFY(!pthread_mutex_unlock(&mutex));
    }
};
Dispatcher* dispatcher;
class Worker final : public AluminOS::ComponentService {
public:
    void shutdown() override { }
};
}

void current_external_loop_probe()
{
    auto& loop = Core::EventLoop::current();
    Dispatcher driver;
    dispatcher = &driver;
    Optional<AluminOS::CompositorEventLoop> adapter;
    adapter.emplace(loop, AluminOS::CompositorLoopDriver {
        [] { VERIFY(dispatcher->owner.is_current_thread()); },
        [] { dispatcher->notify(); },
        [](u64 deadline) { VERIFY(dispatcher->owner.is_current_thread()); dispatcher->timer = deadline; }
    });
    auto owner = AK::ThreadID::current();
    unsigned received = 0, ticks = 0;
    bool timeout = false, raced = false;
    auto cancelled = Core::Timer::create_single_shot(AK::Duration::from_nanoseconds(1), [] { VERIFY_NOT_REACHED(); });
    cancelled->start();
    VERIFY(native_thread_loop_next_deadline().has_value());
    cancelled->stop();
    VERIFY(!native_thread_loop_next_deadline().has_value());
    auto watchdog = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { timeout = true; });
    RefPtr<Core::Timer> timer;
    timer = Core::Timer::create_repeating(AK::Duration::from_nanoseconds(125000), [&] {
        VERIFY(owner.is_current_thread());
        if (++ticks == 3) timer->stop();
    });
    watchdog->start(); timer->start();
    auto worker = MUST(AluminOS::NativeComponent::start([target = Core::EventLoop::current_weak(), &received, owner]() -> AluminOS::NativeComponent::InitResult {
        VERIFY(!owner.is_current_thread());
        for (unsigned i = 0; i < 16; ++i)
            target->take()->deferred_invoke([&received, owner] { VERIFY(owner.is_current_thread()); ++received; });
        Core::deferred_invoke([] { AluminOS::NativeComponent::request_exit(0); });
        return make<Worker>();
    }, 2 * MiB));
    // Force an arrival between the empty poll and external wait registration.
    auto observed = driver.observe();
    adapter->pump();
    Core::deferred_invoke([&] { raced = true; });
    VERIFY(driver.timer);
    driver.wait(observed, driver.timer);
    VERIFY(driver.skipped);
    while ((received != 16 || ticks != 3 || !raced) && !timeout) {
        observed = driver.observe();
        adapter->pump();
        if (received == 16 && ticks == 3 && raced) break;
        if (timeout) break;
        VERIFY(driver.timer);
        driver.wait(observed, driver.timer);
    }
    VERIFY(!timeout && MUST(worker->join(AK::Duration::from_seconds(1))) == 0);
    watchdog->stop();
    VERIFY(!native_thread_loop_next_deadline().has_value());
    adapter.clear();
    VERIFY(!driver.timer);
    auto detached = driver.observe();
    Core::deferred_invoke([] { });
    loop.pump(Core::EventLoop::WaitMode::PollForEvents);
    VERIFY(driver.observe() == detached);
    dispatcher = nullptr;
    fprintf(stderr, "current-external-loop: cross-owner=16 timer-ns=125000 timer-ticks=3 cancellation=verified poll-wait-race=verified detach=verified worker=joined compositor-adapter=verified deadline-publication=verified\n");
}
