/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_ANV_NATIVE_WAIT_H
#define ALUMINOS_ANV_NATIVE_WAIT_H
#include <aluminos/runtime-v1.h>
#include <errno.h>
#include <stdint.h>
/* Native futex ABI returns errno values, not Linux waiter counts. An internal
 * allocation wait is bounded; errors must leave the Vulkan device failed. */
static inline bool anv_native_wait(uint32_t *address, uint32_t value)
{
   const struct timespec timeout = {.tv_sec = 1, .tv_nsec = 0};
   int status = aluminos_libc_v1_FutexWait((int *)address, (int)value, &timeout);
   return status == 0 || status == EINTR || status == EAGAIN;
}
static inline bool anv_native_wake(uint32_t *address)
{
   return aluminos_libc_v1_FutexWake((int *)address, true) == 0;
}
#endif
