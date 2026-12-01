// SPDX-License-Identifier: MIT
#include "BrowserEventLoop.h"
#include "NativeEventLoop.h"
#include <AK/Atomic.h>
#include <AK/AtomicRefCounted.h>
#include <AK/HashMap.h>
#include <AK/ThreadID.h>
#include <AK/Time.h>
#include <AK/WeakPtr.h>
#include <LibCore/Event.h>
#include <LibCore/EventLoopImplementation.h>
#include <LibCore/EventReceiver.h>
#include <LibCore/ThreadEventQueue.h>
#include <errno.h>

namespace AluminOS {
namespace {
struct Wake final : AtomicRefCounted<Wake> {
    Atomic<bool> pending { false }, active { true };
};
class Manager;
class Loop final : public Core::EventLoopImplementation {
public:
    explicit Loop(Manager& manager) : m_manager(manager) { }
    ~Loop() override { Core::ThreadEventQueue::destroy_current(); }
    int exec() override;
    size_t pump(PumpMode) override;
    void quit(int code) override { request_exit(code); wake(); }
    void wake() override;
    bool was_exit_requested() const override;
private:
    Manager& m_manager;
};
class Manager final : public Core::EventLoopManager {
    struct Timer final : RefCounted<Timer> {
        Timer(Core::EventReceiver& r, intptr_t id, u64 interval, bool repeat)
            : receiver(r), generation(r.timer_generation()), id(id), interval(interval), repeat(repeat) { }
        WeakPtr<Core::EventReceiver> receiver;
        u64 generation;
        intptr_t id;
        u64 interval, token { 0 };
        bool repeat, active { true };
    };
public:
    AK_ALLOC_WITH_KMALLOC;
    explicit Manager(BrowserLoopDriver driver) : driver(driver) { driver.assert_owner(); }
    ~Manager() override
    {
        driver.assert_owner();
        m_wake->active.store(false);
        while (!m_timers.is_empty()) unregister_timer(m_timers.begin()->key);
    }
    NonnullOwnPtr<Core::EventLoopImplementation> make_implementation() override
    {
        if (!m_owner.is_current_thread()) return native_thread_loop_manager().make_implementation();
        driver.assert_owner();
        return make<Loop>(*this);
    }
    intptr_t register_timer(Core::EventReceiver& receiver, AK::Duration interval, bool repeat) override
    {
        if (!m_owner.is_current_thread()) return native_thread_loop_manager().register_timer(receiver, interval, repeat);
        driver.assert_owner();
        auto ns = interval.to_nanoseconds();
        VERIFY(ns >= 0 && m_next < INTPTR_MAX);
        auto timer = adopt_ref(*new Timer(receiver, m_next++, static_cast<u64>(ns), repeat));
        m_timers.set(timer->id, timer);
        arm(timer);
        return timer->id;
    }
    void unregister_timer(intptr_t id) override
    {
        if (!m_owner.is_current_thread()) { native_thread_loop_manager().unregister_timer(id); return; }
        driver.assert_owner();
        auto timer = m_timers.take(id);
        if (!timer.has_value()) return;
        timer.value()->active = false;
        auto token = exchange(timer.value()->token, 0);
        if (token) driver.cancel(token);
    }
    void wake()
    {
        if (!m_wake->active.load() || m_wake->pending.exchange(true)) return;
        struct Capture { NonnullRefPtr<Wake> state; bool ran { false }; };
        auto* capture = new Capture { m_wake };
        driver.enqueue({ capture, [](void* opaque) {
            auto& capture = *static_cast<Capture*>(opaque);
            capture.ran = true;
            capture.state->pending.store(false);
            if (capture.state->active.load()) Core::ThreadEventQueue::current().process();
        }, [](void* opaque) {
            auto* capture = static_cast<Capture*>(opaque);
            if (!capture->ran) capture->state->pending.store(false);
            delete capture;
        } });
    }
    void did_post_event() override
    {
        if (m_owner.is_current_thread()) wake();
        else native_thread_loop_manager().did_post_event();
    }
    void register_notifier(Core::Notifier& notifier) override { native_thread_loop_manager().register_notifier(notifier); }
    void unregister_notifier(Core::Notifier& notifier) override { native_thread_loop_manager().unregister_notifier(notifier); }
    int register_signal(int signal, Function<void(int)> callback) override { return native_thread_loop_manager().register_signal(signal, move(callback)); }
    void unregister_signal(int id) override { native_thread_loop_manager().unregister_signal(id); }
    BrowserLoopDriver const driver;
private:
    void arm(NonnullRefPtr<Timer> timer)
    {
        struct Capture { Manager& manager; NonnullRefPtr<Timer> timer; bool ran { false }; };
        auto* capture = new Capture { *this, timer };
        timer->token = driver.after_ns(timer->interval, { capture, [](void* opaque) {
            auto& capture = *static_cast<Capture*>(opaque);
            capture.ran = true;
            auto timer = capture.timer;
            timer->token = 0;
            auto receiver = timer->receiver.strong_ref();
            if (!timer->active || !receiver) { capture.manager.unregister_timer(timer->id); return; }
            if (!timer->repeat) capture.manager.unregister_timer(timer->id);
            Core::TimerEvent event(timer->generation);
            receiver->dispatch_event(event);
            if (timer->active && timer->repeat) capture.manager.arm(timer);
        }, [](void* opaque) {
            auto* capture = static_cast<Capture*>(opaque);
            if (!capture->ran) { capture->timer->token = 0; capture->timer->active = false; }
            delete capture;
        } });
        VERIFY(timer->token);
    }
    AK::ThreadID m_owner { AK::ThreadID::current() };
    NonnullRefPtr<Wake> m_wake { adopt_ref(*new Wake) };
    HashMap<intptr_t, NonnullRefPtr<Timer>> m_timers;
    intptr_t m_next { 1 };
};
int Loop::exec()
{
    while (!was_exit_requested()) pump(PumpMode::WaitForEvents);
    if (m_manager.driver.quit_requested()) pump(PumpMode::DontWaitForEvents);
    return exit_code_if_requested().value_or(0);
}
size_t Loop::pump(PumpMode mode)
{
    m_manager.driver.assert_owner();
    if (m_manager.driver.quit_requested()) {
        m_manager.driver.dispatch_one();
        m_thread_event_queue.discard_pending_events();
        return 0;
    }
    if (Core::EventLoopImplementation::was_exit_requested()) return 0;
    if (mode == PumpMode::WaitForEvents && !m_thread_event_queue.has_pending_events())
        m_manager.driver.dispatch_one();
    else
        m_manager.driver.dispatch_ready();
    if (m_manager.driver.quit_requested()) { m_thread_event_queue.discard_pending_events(); return 0; }
    return m_thread_event_queue.process();
}
void Loop::wake() { m_manager.wake(); }
bool Loop::was_exit_requested() const { return Core::EventLoopImplementation::was_exit_requested() || m_manager.driver.quit_requested(); }
}
ErrorOr<NonnullOwnPtr<Core::EventLoopManager>> create_browser_loop_manager(BrowserLoopDriver driver)
{
    if (!driver.assert_owner || !driver.enqueue || !driver.after_ns || !driver.cancel || !driver.dispatch_one || !driver.dispatch_ready || !driver.quit_requested)
        return Error::from_errno(EINVAL);
    return adopt_own(*new Manager(driver));
}
}
