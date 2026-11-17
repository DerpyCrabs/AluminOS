/* SPDX-License-Identifier: MIT */
#include "anv_native_wait.h"
#include <assert.h>
static int reply;
static uint32_t word;
int aluminos_libc_v1_FutexWait(int *address, int expected, const struct timespec *time)
{
   assert(address == (int *)&word && expected == 123);
   assert(time && time->tv_sec == 1 && time->tv_nsec == 0);
   return reply;
}
int aluminos_libc_v1_FutexWake(int *address, bool all)
{
   assert(address == (int *)&word && all);
   return reply;
}
int main(void)
{
   const int statuses[] = {0, EINTR, EAGAIN, ETIMEDOUT, EINVAL, EFAULT, ENOSYS};
   for (unsigned i = 0; i < sizeof(statuses) / sizeof(statuses[0]); i++) {
      reply = statuses[i];
      assert(anv_native_wait(&word, 123) == (i < 3));
      assert(anv_native_wake(&word) == (reply == 0));
   }
   return 0;
}
