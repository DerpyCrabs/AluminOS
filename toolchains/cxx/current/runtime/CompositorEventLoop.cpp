// SPDX-License-Identifier: MIT
#include "CompositorEventLoop.h"
#include "NativeEventLoop.h"
#include <LibCore/EventLoop.h>
namespace AluminOS {
CompositorEventLoop::CompositorEventLoop(Core::EventLoop& loop, CompositorLoopDriver driver)
    : m_loop(loop), m_driver(driver)
{
    VERIFY(driver.assert_owner && driver.notify && driver.deadline);
    m_driver.assert_owner();
    native_thread_loop_set_wake_hook(m_driver.notify);
    m_driver.deadline(native_thread_loop_next_deadline().value_or(0));
}
CompositorEventLoop::~CompositorEventLoop()
{
    m_driver.assert_owner();
    native_thread_loop_set_wake_hook(nullptr);
    m_driver.deadline(0);
}
size_t CompositorEventLoop::pump()
{
    m_driver.assert_owner();
    auto count = m_loop.pump(Core::EventLoop::WaitMode::PollForEvents);
    m_driver.deadline(native_thread_loop_next_deadline().value_or(0));
    return count;
}
}
