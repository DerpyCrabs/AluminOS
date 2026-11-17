// SPDX-License-Identifier: MIT
#pragma once
#include <stdint.h>

namespace AluminOS {
// Subtraction avoids wrapping a target near the end of the frame counter.
inline bool native_audio_drain_complete(uint64_t completed, uint64_t last_data, uint32_t padding)
{
    return last_data == 0 || (completed >= last_data && completed - last_data >= padding);
}
inline bool native_audio_drain_ready(uint64_t completed, uint64_t submitted, uint64_t last_data, uint32_t padding, bool queued)
{
    return native_audio_drain_complete(completed, last_data, padding) && (!queued || completed == submitted);
}
}
