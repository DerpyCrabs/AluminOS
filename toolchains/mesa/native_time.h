/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_MESA_NATIVE_TIME_H
#define ALUMINOS_MESA_NATIVE_TIME_H
#include <errno.h>
#include <stdint.h>
#include <time.h>

/* libc routes sleeps to the native scheduler. Preserve remaining time on EINTR. */
static inline void
aluminos_mesa_sleep_us(int64_t usecs)
{
   if (usecs <= 0)
      return;
   struct timespec delay = { usecs / 1000000, (usecs % 1000000) * 1000 };
   while (nanosleep(&delay, &delay) != 0 && errno == EINTR) { }
}
#endif
