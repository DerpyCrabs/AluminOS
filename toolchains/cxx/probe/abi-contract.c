/* Compile-only ABI checks against the actual installed mlibc headers. */
#include <mlibc-config.h>
#include <stddef.h>
#include <stdint.h>
#include <limits.h>
#include <errno.h>
#include <pthread.h>
#include <sys/stat.h>
#include <sys/socket.h>
#include <time.h>
#if defined(__linux__) || defined(__gnu_linux__) || !defined(__aluminos__)
#error Wrong target OS
#endif
#if __MLIBC_LINUX_OPTION || __MLIBC_ABI != 7
#error Wrong mlibc personality configuration
#endif
_Static_assert(__STDC_HOSTED__ == 0, "freestanding target");
_Static_assert(sizeof(void *) == 8 && sizeof(long) == 8, "LP64");
_Static_assert(sizeof(time_t) == 8 && sizeof(off_t) == 8, "64-bit time and offsets");
_Static_assert(sizeof(struct timespec) == 16, "timespec ABI");
_Static_assert(sizeof(socklen_t) == 4 && sizeof(pthread_t) == sizeof(void *), "POSIX ABI");
_Static_assert(offsetof(struct stat, st_size) == 48, "stat size offset");
#if defined(__aarch64__)
_Static_assert(sizeof(struct stat) == 128 && offsetof(struct stat, st_mode) == 16, "AArch64 stat ABI");
#elif defined(__x86_64__)
_Static_assert(sizeof(struct stat) == 144 && offsetof(struct stat, st_mode) == 24, "x86-64 stat ABI");
#endif
_Static_assert(PATH_MAX == 4096 && EINVAL == 22 && ENOSYS == 38, "adopted mlibc ABI constants");
_Thread_local unsigned long aluminos_personality_tls_probe;
unsigned long *aluminos_personality_tls_address(void);
unsigned long *aluminos_personality_tls_address(void) { return &aluminos_personality_tls_probe; }
