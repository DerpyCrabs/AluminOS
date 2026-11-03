/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include "native_time.h"

static int calls;
static int fail;
int nanosleep(const struct timespec *request, struct timespec *remaining)
{
   if (fail) { calls++; errno = EINVAL; return -1; }
   if (calls++ == 0) {
      assert(request->tv_sec == 2 && request->tv_nsec == 345678000);
      remaining->tv_sec = 1;
      remaining->tv_nsec = 123;
      errno = EINTR;
      return -1;
   }
   assert(request->tv_sec == 1 && request->tv_nsec == 123);
   return 0;
}
int main(void)
{
   aluminos_mesa_sleep_us(0);
   aluminos_mesa_sleep_us(-1);
   assert(calls == 0);
   aluminos_mesa_sleep_us(2345678);
   assert(calls == 2);
   fail = 1;
   aluminos_mesa_sleep_us(100);
   assert(calls == 3);
   return 0;
}
