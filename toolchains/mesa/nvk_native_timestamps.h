/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_TIMESTAMPS_H
#define ALUMINOS_NVK_NATIVE_TIMESTAMPS_H
#include <stdbool.h>
#include <stdint.h>
/* Vulkan timestamps wrap at the queue's reported valid-bit count. */
static inline bool aluminos_nvk_timestamp_ns(uint64_t begin, uint64_t end,
   uint32_t bits, float period, uint64_t *ns)
{
   if (!bits || bits > 64 || !(period > 0)) return false;
   uint64_t mask = UINT64_MAX >> (64 - bits);
   double value = (double)((end - begin) & mask) * (double)period;
   if (!(value >= 0 && value < 18446744073709551616.0)) return false;
   *ns = (uint64_t)value;
   return true;
}
#endif
