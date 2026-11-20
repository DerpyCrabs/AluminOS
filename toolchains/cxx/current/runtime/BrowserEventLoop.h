// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Error.h>
#include <AK/NonnullOwnPtr.h>
#include <aluminos/browser-v1.h>
namespace Core { class EventLoopManager; }
namespace AluminOS {
struct BrowserLoopDriver {
    void (*assert_owner)();
    void (*enqueue)(AluminosBrowserTask); // Cross-thread; runs/destroys on owner.
    uint64_t (*after_ns)(uint64_t, AluminosBrowserTask);
    void (*cancel)(uint64_t);
    void (*dispatch_one)();
    void (*dispatch_ready)();
    uint32_t (*quit_requested)();
};
// Create/install on the BrowserOwner before starting component threads. This
// manager and its driver outlive all loops. Other owners use native thread waits.
ErrorOr<NonnullOwnPtr<Core::EventLoopManager>> create_browser_loop_manager(BrowserLoopDriver);
ErrorOr<NonnullOwnPtr<Core::EventLoopManager>> create_kernel_browser_loop_manager();
}
