#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <sys/syscall.h>
// Test-only observation of the configured QEMU WAV stream. No audio data is
// copied or changed. Records are native-endian u64: begin, end, offset, bytes.
static size_t (*next_write)(const void *,size_t,size_t,FILE *);
static const char *target;
static int trace_fd=-1;
static void emit(const void *p,size_t size) {
    const char *bytes=p;
    while(size) {
        ssize_t n=syscall(SYS_write,trace_fd,bytes,size);
        if(n<0 && errno==EINTR)continue;
        if(n<=0)_exit(126);
        bytes+=n;size-=(size_t)n;
    }
}
__attribute__((constructor)) static void initialize(void) {
    next_write=dlsym(RTLD_NEXT,"fwrite");
    target=getenv("ALUMINOS_AUDIO_OBSERVER_WAV");
    const char *path=getenv("ALUMINOS_AUDIO_OBSERVER_TRACE");
    if(!next_write || !target || !path)_exit(126);
    trace_fd=open(path,O_WRONLY|O_CREAT|O_EXCL|O_CLOEXEC,0600);
    if(trace_fd<0)_exit(126);
    emit("AWTRACE1",8);
}
static uint64_t now(void) {
    struct timespec t;if(clock_gettime(CLOCK_MONOTONIC,&t))_exit(126);
    return (uint64_t)t.tv_sec*1000000000+(uint64_t)t.tv_nsec;
}
size_t fwrite(const void *p,size_t size,size_t count,FILE *stream) {
    int saved=errno;
    char link[64],path[4096];
    snprintf(link,sizeof(link),"/proc/self/fd/%d",fileno(stream));
    ssize_t n=readlink(link,path,sizeof(path)-1);
    int observed=n>=0 && n<(ssize_t)sizeof(path)-1;
    if(observed){path[n]=0;observed=!strcmp(path,target);}
    errno=saved;
    if(!observed)return next_write(p,size,count,stream);
    flockfile(stream);
    off_t offset=ftello(stream);uint64_t begin=now();
    size_t result=next_write(p,size,count,stream);int error=errno;
    uint64_t record[4]={begin,now(),(uint64_t)offset,(uint64_t)result*size};
    if(offset<0)_exit(126);
    emit(record,sizeof(record));funlockfile(stream);errno=error;
    return result;
}
