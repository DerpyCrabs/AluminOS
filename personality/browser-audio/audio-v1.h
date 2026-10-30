#pragma once
#include <stddef.h>
#include <stdint.h>
// Direct calls into the native owner; no device fd or byte protocol.
extern "C" {
struct AluminosAudioClock { uint64_t now_ns; uint64_t submitted_frames; uint64_t completed_frames; uint32_t queued_frames; uint32_t reserved; };
uint64_t aluminos_audio_v1_open();
uint32_t aluminos_audio_v1_bind(uint64_t);
uint32_t aluminos_audio_v1_begin(uint64_t);
uint32_t aluminos_audio_v1_submit(uint64_t,int16_t const*,size_t);
uint32_t aluminos_audio_v1_poll(uint64_t);
uint32_t aluminos_audio_v1_end(uint64_t,uint32_t discard);
uint32_t aluminos_audio_v1_close(uint64_t);
AluminosAudioClock aluminos_audio_v1_clock(uint64_t);
}

static_assert(sizeof(AluminosAudioClock)==32);
