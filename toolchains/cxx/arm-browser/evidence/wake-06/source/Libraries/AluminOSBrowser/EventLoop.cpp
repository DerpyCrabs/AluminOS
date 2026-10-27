#include <AluminOSBrowser/EventLoop.h>
#include <AluminOSBrowser/OwnedTask.h>
#include <LibCore/EventLoop.h>
#include <LibGC/CellAllocator.h>
#include <LibGC/Heap.h>
#include <LibGC/Weak.h>
#include <LibGC/WeakInlines.h>
#include <LibWeb/Platform/Timer.h>

namespace AluminOSBrowser {
class Timer final : public Web::Platform::Timer {
    GC_CELL(Timer, Web::Platform::Timer);
    GC_DECLARE_ALLOCATOR(Timer);
public:
    Timer() = default;
    virtual ~Timer() override { stop(); }
    virtual void start() override { if (!m_active) { m_active = true; arm(); } }
    virtual void start(int ms) override { set_interval(ms); start(); }
    virtual void restart() override { stop(); start(); }
    virtual void restart(int ms) override { stop(); set_interval(ms); start(); }
    virtual void stop() override
    {
        aluminos_browser_v1_assert_owner_thread();
        m_active = false;
        VERIFY(++m_generation != 0);
        auto token = exchange(m_token, 0);
        if (token) aluminos_browser_v1_cancel_task(token);
    }
    virtual void set_active(bool value) override { if (value) start(); else stop(); }
    virtual bool is_active() const override { return m_active; }
    virtual int interval() const override { return m_interval; }
    virtual void set_interval(int ms) override
    {
        VERIFY(ms >= 0);
        m_interval = ms;
        if (m_active) restart();
    }
    virtual bool is_single_shot() const override { return m_single; }
    virtual void set_single_shot(bool value) override { m_single = value; }
private:
    void arm()
    {
        aluminos_browser_v1_assert_owner_thread();
        struct Callback { GC::Weak<Timer> weak; uint64_t generation; bool ran { false }; };
        auto* capture = new Callback { GC::Weak<Timer>(*this), m_generation };
        m_token = aluminos_browser_v1_enqueue_after(m_interval, { capture,
            [](void* p) {
                auto& callback = *static_cast<Callback*>(p);
                callback.ran = true;
                auto& weak = callback.weak;
                auto generation = callback.generation;
                if (!weak || !weak->m_active || weak->m_generation != generation) return;
                auto self = GC::make_root(*weak);
                self->m_token = 0; // task already dispatched; no cancellation of consumed token
                if (self->m_single) self->m_active = false;
                if (self->on_timeout) self->on_timeout->function()();
                // Callback may stop, restart, change interval, or collect other cells.
                if (self->m_active && self->m_generation == generation) self->arm();
            },
            [](void* p) {
                auto* callback = static_cast<Callback*>(p);
                // Shutdown may discard a timer without running it. Its token is
                // consumed, so a later GC finalizer must not cancel it again.
                if (!callback->ran && callback->weak && callback->weak->m_generation == callback->generation) {
                    callback->weak->m_active = false;
                    callback->weak->m_token = 0;
                }
                delete callback;
            } });
        VERIFY(m_token != 0);
    }
    uint64_t m_token { 0 }, m_generation { 1 };
    int m_interval { 0 };
    bool m_active { false }, m_single { false };
};
GC_DEFINE_ALLOCATOR(Timer);
void EventLoop::spin_until(GC::Root<GC::Function<bool()>> goal)
{
    aluminos_browser_v1_assert_owner_thread();
    for (;;) {
        // Upstream deliberately exits when quit interrupts spin_until, before
        // evaluating the predicate. Native component termination is unsupported:
        // fail explicitly here, never pretend the predicate succeeded. Ordinary
        // quit/pump/exec still return normally for caller-owned teardown.
        if (Core::EventLoop::current().was_exit_requested() || aluminos_browser_v1_quit_requested())
            VERIFY_NOT_REACHED();
        if (goal->function()()) return;
        aluminos_browser_v1_dispatch_one();
    }
}
void EventLoop::deferred_invoke(GC::Root<GC::Function<void()>> function)
{
    aluminos_browser_v1_assert_owner_thread();
    aluminos_browser_v1_enqueue(owned_task([function = move(function)] { function->function()(); }));
}
GC::Ref<Web::Platform::Timer> EventLoop::create_timer(GC::Heap& heap) { return heap.allocate<Timer>(); }
void EventLoop::quit()
{
    // Preserve Core's pending-job cancellation and local exit-code semantics.
    Core::EventLoop::current().quit(0);
    aluminos_browser_v1_request_quit();
}
}
