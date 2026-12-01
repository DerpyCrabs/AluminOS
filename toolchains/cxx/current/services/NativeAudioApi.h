// SPDX-License-Identifier: MIT
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Trusted native worker ABI. Each token belongs to its opening CPU0 worker.
// PCM: 48 kHz, stereo signed i16. Submit copies exactly one period; it never
// retains the source or grants access to DMA memory. Status: 0 OK, 1 not ready,
// 2 device/authority failure, 3 invalid input. Only close releases authority.
typedef struct AluminOSAudioClock {
    uint64_t observed_ns;
    uint64_t played_frames; // HDA link position; USB backend uses completed transfer frames.
    uint64_t next_frame; // Timeline position of the next submitted period.
    uint32_t period_frames;
    uint32_t buffer_frames;
    uint32_t writable;
    uint32_t status;
} AluminOSAudioClock;
#ifdef __cplusplus
static_assert(sizeof(AluminOSAudioClock) == 40);
extern "C" {
#else
_Static_assert(sizeof(AluminOSAudioClock) == 40, "native audio ABI");
#endif
// Owning scheduler home, or -1 when no device is installed. Discovery is safe
// from application workers; the resulting placement does not grant a token.
int32_t aluminos_hda_v1_home(void);
uint64_t aluminos_hda_v1_open(void);
uint32_t aluminos_hda_v1_begin(uint64_t);
AluminOSAudioClock aluminos_hda_v1_clock(uint64_t);
uint32_t aluminos_hda_v1_submit(uint64_t, int16_t const*, size_t);
uint32_t aluminos_hda_v1_set_level(uint64_t token, uint8_t gain, bool muted);
uint32_t aluminos_hda_v1_end(uint64_t);
uint32_t aluminos_hda_v1_close(uint64_t);

uint32_t aluminos_audio_controls_requested(void);
int32_t aluminos_virtio_audio_v1_home(void);
uint64_t aluminos_virtio_audio_v1_open(void);
uint32_t aluminos_virtio_audio_v1_begin(uint64_t);
AluminOSAudioClock aluminos_virtio_audio_v1_clock(uint64_t);
uint32_t aluminos_virtio_audio_v1_submit(uint64_t, int16_t const*, size_t);
uint32_t aluminos_virtio_audio_v1_set_level(uint64_t token, uint8_t gain, bool muted);
uint32_t aluminos_virtio_audio_v1_end(uint64_t);
uint32_t aluminos_virtio_audio_v1_close(uint64_t);

// USB completion clock reports transport retirement, not audible presentation.
int32_t aluminos_usb_audio_v1_home(void);
uint64_t aluminos_usb_audio_v1_open(void);
uint32_t aluminos_usb_audio_v1_begin(uint64_t);
AluminOSAudioClock aluminos_usb_audio_v1_clock(uint64_t);
uint32_t aluminos_usb_audio_v1_submit(uint64_t, int16_t const*, size_t);
uint32_t aluminos_usb_audio_v1_set_level(uint64_t token, uint8_t gain, bool muted);
uint32_t aluminos_usb_audio_v1_end(uint64_t);
uint32_t aluminos_usb_audio_v1_close(uint64_t);
#ifdef __cplusplus
}
#endif
