// SPDX-License-Identifier: MIT
#include "NativeEventLoop.h"
#include <AK/HashMap.h>
#include <AK/Time.h>
#include <AK/WeakPtr.h>
#include <LibCore/Event.h>
#include <LibCore/EventLoopImplementation.h>
#include <LibCore/EventReceiver.h>
#include <LibCore/ThreadEventQueue.h>
#include <errno.h>
#include <pthread.h>
#include <time.h>

namespace {
u64 now()
{
    timespec t {};
    VERIFY(clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    return static_cast<u64>(t.tv_sec) * 1000000000 + t.tv_nsec;
}
class OwnerState;
class Loop final : public Core::EventLoopImplementation {
public:
    explicit Loop(OwnerState& manager) : m_manager(manager) { }
    ~Loop() override { Core::ThreadEventQueue::destroy_current(); }
    int exec() override;
    size_t pump(PumpMode) override;
    void quit(int code) override { request_exit(code); wake(); }
    void wake() override;
private:
    OwnerState& m_manager;
};
// Each component thread owns its queue and timers. Cross-thread wakeups only
// signal that owner; callbacks and cancellation remain on the receiving thread.
class OwnerState {
public:
    AK_ALLOC_WITH_KMALLOC;
private:
    struct Timer { WeakPtr<Core::EventReceiver> receiver; u64 generation; u64 due; u64 interval; bool repeat; };
public:
    OwnerState() : m_owner(pthread_self())
    {
        VERIFY(pthread_mutex_init(&m_mutex, nullptr) == 0);
        pthread_condattr_t attr;
        VERIFY(pthread_condattr_init(&attr) == 0);
        VERIFY(pthread_condattr_setclock(&attr, CLOCK_MONOTONIC) == 0);
        VERIFY(pthread_cond_init(&m_cv, &attr) == 0);
        VERIFY(pthread_condattr_destroy(&attr) == 0);
    }
    ~OwnerState()
    {
        owner();
        m_timers.clear();
        VERIFY(pthread_cond_destroy(&m_cv) == 0);
        VERIFY(pthread_mutex_destroy(&m_mutex) == 0);
    }
    void owner() { VERIFY(pthread_equal(m_owner, pthread_self())); }
    NonnullOwnPtr<Core::EventLoopImplementation> make_implementation() { owner(); return make<Loop>(*this); }
    intptr_t register_timer(Core::EventReceiver& receiver, AK::Duration interval, bool repeat)
    {
        owner();
        auto ns = interval.to_nanoseconds();
        VERIFY(ns >= 0 && m_next < INTPTR_MAX);
        auto id = m_next++;
        auto due = now() + static_cast<u64>(ns);
        VERIFY(due >= static_cast<u64>(ns));
        m_timers.set(id, Timer { receiver, receiver.timer_generation(), due, static_cast<u64>(ns), repeat });
        wake();
        return id;
    }
    void unregister_timer(intptr_t id) { owner(); m_timers.remove(id); }
    void wake()
    {
        VERIFY(pthread_mutex_lock(&m_mutex) == 0);
        ++m_generation;
        VERIFY(pthread_cond_broadcast(&m_cv) == 0);
        if (m_external_wake) m_external_wake();
        VERIFY(pthread_mutex_unlock(&m_mutex) == 0);
    }
    void set_wake_hook(void (*hook)())
    {
        owner();
        VERIFY(pthread_mutex_lock(&m_mutex) == 0);
        m_external_wake = hook;
        // Existing queued work/timers must also wake a newly attached driver.
        if (hook) hook();
        VERIFY(pthread_mutex_unlock(&m_mutex) == 0);
    }
    Optional<u64> next_deadline()
    {
        owner();
        Optional<u64> deadline;
        for (auto const& t : m_timers)
            if (!deadline.has_value() || t.value.due < *deadline) deadline = t.value.due;
        return deadline;
    }
    u64 generation()
    {
        VERIFY(pthread_mutex_lock(&m_mutex) == 0);
        auto generation = m_generation;
        VERIFY(pthread_mutex_unlock(&m_mutex) == 0);
        return generation;
    }
    size_t timers()
    {
        owner();
        Vector<intptr_t> due;
        auto time = now();
        for (auto const& t : m_timers) if (t.value.due <= time) due.append(t.key);
        size_t fired = 0;
        for (auto id : due) {
            auto entry = m_timers.get(id);
            if (!entry.has_value()) continue;
            auto receiver = entry->receiver.strong_ref();
            auto generation = entry->generation;
            if (!receiver || !entry->repeat) m_timers.remove(id);
            else m_timers.find(id)->value.due = now() + entry->interval;
            if (receiver) { Core::TimerEvent event(generation); receiver->dispatch_event(event); ++fired; }
        }
        return fired;
    }
    void wait(u64 generation)
    {
        owner();
        auto deadline = next_deadline();
        VERIFY(pthread_mutex_lock(&m_mutex) == 0);
        // A producer arriving during dispatch must prevent sleeping afterwards.
        if (generation == m_generation) {
            int result;
            if (deadline.has_value()) {
                timespec t { static_cast<time_t>(*deadline / 1000000000), static_cast<long>(*deadline % 1000000000) };
                result = pthread_cond_timedwait(&m_cv, &m_mutex, &t);
            } else result = pthread_cond_wait(&m_cv, &m_mutex);
            VERIFY(result == 0 || result == ETIMEDOUT);
        }
        VERIFY(pthread_mutex_unlock(&m_mutex) == 0);
    }
private:
    pthread_t m_owner;
    pthread_mutex_t m_mutex;
    pthread_cond_t m_cv;
    u64 m_generation { 0 };
    void (*m_external_wake)() { nullptr };
    HashMap<intptr_t, Timer> m_timers;
    intptr_t m_next { 1 };
};
int Loop::exec()
{
    while (!was_exit_requested()) pump(PumpMode::WaitForEvents);
    return exit_code_if_requested().value_or(0);
}
size_t Loop::pump(PumpMode mode)
{
    m_manager.owner();
    auto generation = m_manager.generation();
    auto count = m_manager.timers() + m_thread_event_queue.process();
    if (!count && mode == PumpMode::WaitForEvents && !was_exit_requested()) {
        m_manager.wait(generation);
        count += m_manager.timers() + m_thread_event_queue.process();
    }
    return count;
}
void Loop::wake() { m_manager.wake(); }
thread_local OwnPtr<OwnerState> s_owner;
OwnerState& owner_state()
{
    if (!s_owner) s_owner = adopt_own(*new OwnerState);
    return *s_owner;
}
class Manager final : public Core::EventLoopManager {
public:
    NonnullOwnPtr<Core::EventLoopImplementation> make_implementation() override { return owner_state().make_implementation(); }
    intptr_t register_timer(Core::EventReceiver& r, AK::Duration d, bool repeat) override { return owner_state().register_timer(r, d, repeat); }
    void unregister_timer(intptr_t id) override { owner_state().unregister_timer(id); }
    void did_post_event() override { if (s_owner) s_owner->wake(); }
    void register_notifier(Core::Notifier&) override { VERIFY_NOT_REACHED(); }
    void unregister_notifier(Core::Notifier&) override { VERIFY_NOT_REACHED(); }
    int register_signal(int, Function<void(int)>) override { return -1; }
    void unregister_signal(int) override { VERIFY_NOT_REACHED(); }
};
}
Core::EventLoopManager& native_thread_loop_manager()
{
    static Manager manager;
    return manager;
}
void native_thread_loop_set_wake_hook(void (*hook)()) { owner_state().set_wake_hook(hook); }
Optional<u64> native_thread_loop_next_deadline() { return owner_state().next_deadline(); }
