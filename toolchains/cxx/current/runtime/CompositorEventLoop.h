// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Types.h>
namespace Core { class EventLoop; }
namespace AluminOS {
struct CompositorLoopDriver {
    void (*assert_owner)();
    void (*notify)();
    void (*deadline)(u64); // Absolute monotonic ns, or zero when no timer remains.
};
// The dedicated GPU owner creates Core's loop and keeps it alive until all
// hosted components stop. Pump between native GPU polls, outside native locks.
class CompositorEventLoop {
public:
    CompositorEventLoop(Core::EventLoop&, CompositorLoopDriver);
    ~CompositorEventLoop();
    CompositorEventLoop(CompositorEventLoop const&) = delete;
    CompositorEventLoop& operator=(CompositorEventLoop const&) = delete;
    size_t pump();
private:
    Core::EventLoop& m_loop;
    CompositorLoopDriver m_driver;
};
CompositorLoopDriver kernel_compositor_loop_driver();
}
