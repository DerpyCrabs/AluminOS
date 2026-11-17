// SPDX-License-Identifier: MIT
#include <atomic>
#include <cassert>
#include <cerrno>
#include <climits>
#include <cstdlib>
#include <mutex>
#include <thread>
#include <vector>
#include <linux/futex.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>
#define __ensure(x) assert(x)
struct __mlibc_cond { std::atomic<unsigned> __mlibc_seq {0}; };
struct __mlibc_mutex { std::mutex value; };
struct FutexWait {};
struct FutexWake {};
namespace frg { inline int endlog; }
std::atomic<bool> hold_before_wait, reached_wait, release_wait;
std::atomic<unsigned> wait_calls;
namespace mlibc {
struct Logger { template<class T> Logger& operator<<(T) { return *this; } ~Logger() { abort(); } };
Logger panicLogger() { return {}; }
void thread_testcancel() {}
int thread_mutex_lock(__mlibc_mutex* m) { m->value.lock(); return 0; }
int thread_mutex_unlock(__mlibc_mutex* m) { m->value.unlock(); return 0; }
bool time_absolute_to_relative(clockid_t clock, timespec const* absolute, timespec* relative)
{
    timespec now; assert(!clock_gettime(clock,&now));
    auto ns=(absolute->tv_sec-now.tv_sec)*1000000000LL+absolute->tv_nsec-now.tv_nsec;
    if(ns<0)ns=0;
    *relative={ns/1000000000,ns%1000000000}; return true;
}
template<class Op> int sysdep(int* word,int expected,timespec const* timeout)
{
    static_assert(std::is_same_v<Op,FutexWait>);
    wait_calls.fetch_add(1);
    if(hold_before_wait.load()) {
        reached_wait.store(true);
        while(!release_wait.load())std::this_thread::yield();
    }
    auto result=syscall(SYS_futex,word,FUTEX_WAIT_PRIVATE,expected,timeout,nullptr,0);
    return result<0?errno:0;
}
template<class Op> int sysdep(int* word,bool all)
{
    static_assert(std::is_same_v<Op,FutexWake>);
    auto result=syscall(SYS_futex,word,FUTEX_WAKE_PRIVATE,all?INT_MAX:1,nullptr,nullptr,0);
    return result<0?errno:0;
}
/* CONDITION */
}
int main()
{
    // Force a signal in the unlock-to-futex gap, then exercise ordinary races.
    for(unsigned round=0;round<1000;++round) {
        __mlibc_cond cv; __mlibc_mutex mutex; bool stop=false;
        hold_before_wait.store(round==0);reached_wait.store(false);release_wait.store(false);
        auto before=wait_calls.load();
        std::thread worker([&] {
            mlibc::thread_mutex_lock(&mutex);
            while(!stop)assert(!mlibc::thread_cond_timedwait(&cv,&mutex,nullptr,CLOCK_MONOTONIC));
            mlibc::thread_mutex_unlock(&mutex);
        });
        while(wait_calls.load()==before)std::this_thread::yield();
        if(round==0)while(!reached_wait.load())std::this_thread::yield();
        mlibc::thread_mutex_lock(&mutex);stop=true;
        assert(!mlibc::thread_cond_signal(&cv));
        mlibc::thread_mutex_unlock(&mutex);release_wait.store(true);
        worker.join();
    }
    hold_before_wait.store(false);
    __mlibc_cond cv;__mlibc_mutex mutex;bool stop=false;
    std::atomic<unsigned> ready {0},exited {0};std::vector<std::thread> workers;
    for(unsigned i=0;i<8;++i)workers.emplace_back([&] {
        mlibc::thread_mutex_lock(&mutex);ready.fetch_add(1);
        while(!stop)assert(!mlibc::thread_cond_timedwait(&cv,&mutex,nullptr,CLOCK_MONOTONIC));
        exited.fetch_add(1);mlibc::thread_mutex_unlock(&mutex);
    });
    while(ready.load()!=8)std::this_thread::yield();
    mlibc::thread_mutex_lock(&mutex);stop=true;assert(!mlibc::thread_cond_broadcast(&cv));mlibc::thread_mutex_unlock(&mutex);
    for(auto& w:workers)w.join();
    assert(exited.load()==8);
    mlibc::thread_mutex_lock(&mutex);timespec expired {0,0};
    assert(mlibc::thread_cond_timedwait(&cv,&mutex,&expired,CLOCK_MONOTONIC)==ETIMEDOUT);
    timespec invalid {0,1000000000};assert(mlibc::thread_cond_timedwait(&cv,&mutex,&invalid,CLOCK_MONOTONIC)==EINVAL);
    mlibc::thread_mutex_unlock(&mutex);
}
