#pragma once
#include <stddef.h>
#include <stdint.h>
struct DerpCreateResult { uint32_t status; uint32_t producer; uint32_t runtime; };
extern "C" DerpCreateResult aluminos_derp_v1_create(uint64_t runtime,uint64_t view,uint32_t width,uint32_t height,uint8_t const* url,size_t length);
extern "C" uint32_t aluminos_derp_v1_stop(uint64_t view);
extern "C" uint32_t aluminos_derp_v1_quiescent(uint64_t view);
extern "C" void aluminos_derp_v1_forget(uint64_t view);
extern "C" uint32_t aluminos_derp_v1_request_close(uint64_t view);

extern "C" uint32_t aluminos_derp_v1_retire_runtime(uint64_t runtime);
