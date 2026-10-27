#pragma once
#include <LibWeb/Platform/EventLoopPlugin.h>
namespace AluminOSBrowser {
class EventLoop final : public Web::Platform::EventLoopPlugin {
public:
    virtual void spin_until(GC::Root<GC::Function<bool()>>) override;
    virtual void deferred_invoke(GC::Root<GC::Function<void()>>) override;
    virtual GC::Ref<Web::Platform::Timer> create_timer(GC::Heap&) override;
    virtual void quit() override;
};
}
