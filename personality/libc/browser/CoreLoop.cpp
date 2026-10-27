#include <AluminOSBrowser/CoreLoop.h>
#include <AluminOSBrowser/OwnedTask.h>
#include <AK/HashMap.h>
#include <AK/RefCounted.h>
#include <AK/WeakPtr.h>
#include <LibCore/Event.h>
#include <LibCore/EventLoop.h>
#include <LibCore/EventLoopImplementation.h>
#include <LibCore/EventReceiver.h>
#include <LibCore/ThreadEventQueue.h>

namespace AluminOSBrowser {
class CoreLoop final : public Core::EventLoopImplementation {
public:
    virtual int exec() override
    {
        while (!was_exit_requested()) pump(PumpMode::WaitForEvents);
        if (aluminos_browser_v1_quit_requested()) aluminos_browser_v1_dispatch_one();
        return m_code;
    }
    virtual size_t pump(PumpMode mode) override
    {
        aluminos_browser_v1_assert_owner_thread();
        if (was_exit_requested()) {
            if (aluminos_browser_v1_quit_requested()) aluminos_browser_v1_dispatch_one();
            return 0;
        }
        if (mode == PumpMode::WaitForEvents && !m_thread_event_queue.has_pending_events())
            aluminos_browser_v1_dispatch_one();
        if (was_exit_requested()) return 0;
        return m_thread_event_queue.process();
    }
    virtual void quit(int code) override { m_code = code; m_exit = true; wake(); }
    virtual void wake() override { aluminos_browser_v1_enqueue(owned_task([] { Core::ThreadEventQueue::current().process(); })); }
    virtual bool was_exit_requested() const override { return m_exit || aluminos_browser_v1_quit_requested(); }
    // Cross-thread producer transfers an owned Function directly. Parent queues
    // it to the engine owner; it never executes or destroys it on the producer.
    virtual void deferred_invoke(Function<void()>&& callback) override
    {
        aluminos_browser_v1_enqueue(owned_task([callback = move(callback)] { callback(); }));
    }
private:
    bool m_exit { false };
    int m_code { 0 };
};
class CoreLoopManager final : public Core::EventLoopManager {
    struct Timer : RefCounted<Timer> {
        WeakPtr<Core::EventReceiver> receiver;
        intptr_t id;
        int interval;
        bool reload, active { true };
        uint64_t token { 0 };
        Timer(Core::EventReceiver& r, intptr_t i, int ms, bool repeat)
            : receiver(r), id(i), interval(ms), reload(repeat) { }
    };
public:
    virtual NonnullOwnPtr<Core::EventLoopImplementation> make_implementation() override
    {
        aluminos_browser_v1_assert_owner_thread();
        return make<CoreLoop>();
    }
    virtual intptr_t register_timer(Core::EventReceiver& receiver, int ms, bool reload) override
    {
        aluminos_browser_v1_assert_owner_thread();
        VERIFY(ms >= 0 && m_next_id < INTPTR_MAX);
        auto timer = adopt_ref(*new Timer(receiver, m_next_id++, ms, reload));
        m_timers.set(timer->id, timer);
        arm(timer);
        return timer->id;
    }
    virtual void unregister_timer(intptr_t id) override
    {
        aluminos_browser_v1_assert_owner_thread();
        auto entry = m_timers.get(id);
        if (!entry.has_value()) return;
        auto timer = entry.value();
        timer->active = false;
        auto token = exchange(timer->token, 0);
        m_timers.remove(id);
        if (token) aluminos_browser_v1_cancel_task(token);
    }
    virtual void did_post_event() override
    {
        aluminos_browser_v1_enqueue(owned_task([] { Core::ThreadEventQueue::current().process(); }));
    }
    // No fd readiness or process-signal transport exists in this native engine
    // profile. These void APIs cannot report unsupported; fail if accidentally
    // requested rather than silently registering a notifier which never fires.
    virtual void register_notifier(Core::Notifier&) override { VERIFY_NOT_REACHED(); }
    virtual void unregister_notifier(Core::Notifier&) override { VERIFY_NOT_REACHED(); }
    virtual int register_signal(int, Function<void(int)>) override { return -1; }
    virtual void unregister_signal(int) override { VERIFY_NOT_REACHED(); }
private:
    void arm(NonnullRefPtr<Timer> timer)
    {
        struct Capture { CoreLoopManager* manager; NonnullRefPtr<Timer> timer; bool ran { false }; };
        auto* capture = new Capture { this, timer };
        timer->token = aluminos_browser_v1_enqueue_after(timer->interval, { capture,
            [](void* p) {
                auto& c = *static_cast<Capture*>(p); c.ran = true;
                auto timer = c.timer;
                timer->token = 0;
                if (!timer->active || !timer->receiver) { c.manager->unregister_timer(timer->id); return; }
                auto receiver = timer->receiver.strong_ref();
                if (!timer->reload) c.manager->unregister_timer(timer->id);
                Core::TimerEvent event;
                receiver->dispatch_event(event);
                if (timer->active && timer->reload) c.manager->arm(timer);
            },
            [](void* p) {
                auto* c = static_cast<Capture*>(p);
                if (!c->ran) { c->timer->token = 0; c->timer->active = false; }
                delete c;
            } });
        VERIFY(timer->token);
    }
    HashMap<intptr_t, NonnullRefPtr<Timer>> m_timers;
    intptr_t m_next_id { 1 };
};
void install_core_loop()
{
    static CoreLoopManager manager;
    Core::EventLoopManager::install(manager);
    // Upstream rendering uses EventLoop::current(). It remains alive throughout
    // the single engine component, including compositor callback teardown.
    static Core::EventLoop loop;
}
}
