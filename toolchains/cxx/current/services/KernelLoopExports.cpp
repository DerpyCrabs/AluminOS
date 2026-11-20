// SPDX-License-Identifier: MIT
#include "../runtime/BrowserEventLoop.h"
#include <LibCore/EventLoopImplementation.h>
namespace AluminOS {
ErrorOr<NonnullOwnPtr<Core::EventLoopManager>> create_kernel_browser_loop_manager()
{
    return create_browser_loop_manager({ aluminos_browser_v1_assert_owner_thread,
        aluminos_browser_v1_enqueue, aluminos_browser_v1_enqueue_after_ns,
        aluminos_browser_v1_cancel_task, aluminos_browser_v1_dispatch_one,
        aluminos_browser_v1_dispatch_ready, aluminos_browser_v1_quit_requested });
}
}
