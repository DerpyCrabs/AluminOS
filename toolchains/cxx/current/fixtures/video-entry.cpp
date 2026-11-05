// SPDX-License-Identifier: MIT
#include "EventLoop.h"
#include <LibCore/EventLoop.h>
#include <stdint.h>
uint32_t current_native_video_surface_probe();
extern "C" uint32_t aluminos_native_entry_v1()
{
    install_probe_event_loop();
    Core::EventLoop loop;
    return current_native_video_surface_probe();
}
