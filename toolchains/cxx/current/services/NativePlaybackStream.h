// SPDX-License-Identifier: MIT
#pragma once
#include "NativeAudioApi.h"
#include <LibAudio/AudioDevices.h>
namespace AluminOS {
// Installed before starting browser components; immutable until all have joined.
// Separate from the kernel exports so CPU integration fixtures can supply a device.
struct NativeAudioBackend {
    // Metadata only: discovery never acquires hardware authority.
    int32_t (*home)();
    int (*creation_home)(size_t, size_t*);
    uint64_t (*open)();
    uint32_t (*begin)(uint64_t);
    AluminOSAudioClock (*clock)(uint64_t);
    uint32_t (*submit)(uint64_t, int16_t const*, size_t);
    uint32_t (*set_level)(uint64_t, uint8_t, bool);
    uint32_t (*end)(uint64_t);
    uint32_t (*close)(uint64_t);
    // Per-source queue clock. Drain waits for all submitted contributions.
    bool completion_clock { false };
    // Explicit supported-device FIFO bound, in frames. Transfer completion
    // alone does not drain this queue. Zero for a hardware presentation clock.
    uint32_t drain_padding_frames { 0 };
};
void install_native_audio_backend(NativeAudioBackend const*, NativeAudioBackend const* usb = nullptr, NativeAudioBackend const* virtio = nullptr, bool controls = false);
void stop_diagnostic_tone();
Audio::AudioDeviceEnumeration native_audio_devices();
}
