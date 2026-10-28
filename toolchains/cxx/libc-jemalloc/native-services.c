#include <aluminos/runtime-v1.h>
#include <errno.h>
#include <time.h>
#include <unistd.h>
long aluminos_je_sysconf(int name) {
    long value; int error=aluminos_libc_v1_Sysconf(name,&value);
    if(error) {errno=error; return -1;} return value;
}
int aluminos_je_clock_gettime(clockid_t clock,struct timespec *t) {
    int error=aluminos_libc_v1_ClockGet(clock,&t->tv_sec,&t->tv_nsec);
    if(error) {errno=error; return -1;} return 0;
}
ssize_t aluminos_je_write(int fd,const void *p,size_t n) {
    ssize_t result; int error=aluminos_libc_v1_Write(fd,p,n,&result);
    if(error) {errno=error; return -1;} return result;
}
int aluminos_je_sched_yield(void) {aluminos_libc_v1_Yield(); return 0;}
_Noreturn void aluminos_je_abort(void) {aluminos_libc_v1_LibcPanic(); __builtin_unreachable();}
