#include <pthread.h>
#include <sched.h>
#include <errno.h>
#include <stdint.h>
#include <time.h>
#include <retention-log.h>

extern "C" uint32_t aluminos_os_runtime_mutex_smoke();
namespace {
pthread_mutex_t mutex = PTHREAD_MUTEX_INITIALIZER;
pthread_cond_t condition = PTHREAD_COND_INITIALIZER;
unsigned counter;
bool ready;
int payload;
void* worker(void*)
{
    for (unsigned i=0; i<200; ++i) {
        if (pthread_mutex_lock(&mutex)) return reinterpret_cast<void*>(1);
        ++counter;
        if ((i&7)==0) sched_yield(); // Force real contenders while ownership is held.
        if (pthread_mutex_unlock(&mutex)) return reinterpret_cast<void*>(2);
    }
    return nullptr;
}
void* producer(void*)
{
    if (pthread_mutex_lock(&mutex)) return reinterpret_cast<void*>(3);
    payload=173;ready=true;
    if (pthread_cond_broadcast(&condition)) return reinterpret_cast<void*>(4);
    sched_yield();
    if (pthread_mutex_unlock(&mutex)) return reinterpret_cast<void*>(5);
    return nullptr;
}
void* timed_waiter(void*)
{
    timespec deadline {};
    if (clock_gettime(CLOCK_REALTIME,&deadline)) return reinterpret_cast<void*>(6);
    deadline.tv_nsec+=50'000'000;
    if (deadline.tv_nsec>=1'000'000'000) {++deadline.tv_sec;deadline.tv_nsec-=1'000'000'000;}
    auto result=pthread_mutex_timedlock(&mutex,&deadline);
    if (!result) pthread_mutex_unlock(&mutex);
    return reinterpret_cast<void*>(static_cast<uintptr_t>(result==ETIMEDOUT ? 0 : 7));
}
bool joined(pthread_t thread)
{
    void* result=nullptr;
    return pthread_join(thread,&result)==0 && result==nullptr;
}
bool check()
{
    pthread_t threads[4];
    for (auto& t:threads) if (pthread_create(&t,nullptr,worker,nullptr)) return false;
    for (auto t:threads) if (!joined(t)) return false;
    if (counter!=800) return false;
    if (pthread_mutex_lock(&mutex)) return false;
    pthread_t p;
    if (pthread_create(&p,nullptr,producer,nullptr)) return false;
    while (!ready) if (pthread_cond_wait(&condition,&mutex)) return false;
    if (payload!=173 || pthread_mutex_unlock(&mutex) || !joined(p)) return false;
    if (pthread_mutex_lock(&mutex)) return false;
    if (pthread_create(&p,nullptr,timed_waiter,nullptr)) return false;
    if (!joined(p) || pthread_mutex_unlock(&mutex)) return false;
    pthread_mutexattr_t attr;
    if (pthread_mutexattr_init(&attr)) return false;
    int types[] = {PTHREAD_MUTEX_RECURSIVE,PTHREAD_MUTEX_ERRORCHECK};
    for (int type : types) {
        pthread_mutex_t m;
        if (pthread_mutexattr_settype(&attr,type) || pthread_mutex_init(&m,&attr)) return false;
        if (pthread_mutex_lock(&m)) return false;
        if (type==PTHREAD_MUTEX_RECURSIVE) {
            if (pthread_mutex_lock(&m) || pthread_mutex_unlock(&m)) return false;
        } else if (pthread_mutex_lock(&m)!=EDEADLK || pthread_mutex_trylock(&m)!=EBUSY) return false;
        if (pthread_mutex_unlock(&m) || pthread_mutex_destroy(&m)) return false;
    }
    return pthread_mutexattr_destroy(&attr)==0 && pthread_cond_destroy(&condition)==0
        && pthread_mutex_destroy(&mutex)==0;
}
}
extern "C" uint32_t aluminos_os_runtime_mutex_smoke()
{
    AluminosRetention12::Log begin("AluminOS-os-runtime MUTEX-SMOKE BEGIN");begin.emit();
    bool ok=check();
    AluminosRetention12::Log end(ok ? "AluminOS-os-runtime MUTEX-SMOKE PASS" : "AluminOS-os-runtime MUTEX-SMOKE FAIL");
    end.field("counter",counter);end.field("payload",payload);end.emit();
    return ok ? 0 : 1;
}
