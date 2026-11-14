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
    uint32_t (*end)(uint64_t);
    uint32_t (*close)(uint64_t);
};
void install_native_audio_backend(NativeAudioBackend const*);
Audio::AudioDeviceEnumeration native_audio_devices();
}
