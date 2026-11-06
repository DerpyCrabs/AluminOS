// SPDX-License-Identifier: MIT
#include "EventLoop.h"
#include <LibCore/EventLoop.h>
#include <stdint.h>
uint32_t current_native_video_surface_probe();
uint32_t current_media_service_probe();
uint32_t current_audio_service_probe();
uint32_t current_native_audio_probe();
extern "C" uint32_t aluminos_native_entry_v1()
{
    install_probe_event_loop();
    Core::EventLoop loop;
    if (auto error = current_native_video_surface_probe()) return error;
    if (auto error = current_media_service_probe()) return error;
    if (auto error = current_audio_service_probe()) return error;
    return current_native_audio_probe();
}
