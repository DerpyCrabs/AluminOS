// SPDX-License-Identifier: MIT
#include "EventLoop.h"
#include "../runtime/NativeEventLoop.h"
#include <LibCore/EventLoopImplementation.h>
void install_probe_event_loop()
{
    static bool installed = false;
    if (!installed) {
        Core::EventLoopManager::install(native_thread_loop_manager());
        installed = true;
    }
}
