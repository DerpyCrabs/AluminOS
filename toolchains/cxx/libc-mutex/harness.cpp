#include <atomic>
#include <cassert>
#include <chrono>
#include <cerrno>
#include <climits>
#include <cstdio>
#include <cstdlib>
#include <thread>
#include <vector>
#include <algorithm>
#include <unistd.h>
#include <sys/syscall.h>
#include <linux/futex.h>
#include <time.h>
#include <sched.h>
#define __ensure(x) assert(x)
// Exact mutex fields/constants from pinned thread-types.hpp; conversion helpers
// and ABI padding are omitted because host pthread_mutex_t is a different ABI.
struct __mlibc_mutex {
 static constexpr unsigned mutexRecursive=1, mutexErrorCheck=2, mutexShared=4;
 static constexpr unsigned mutex_owner_mask=(1u<<30)-1, mutex_waiters_bit=1u<<31;
 unsigned __mlibc_state=0, __mlibc_recursion=0, __mlibc_flags=0;
 int __mlibc_prioceiling=0;
};
namespace mlibc {
struct FutexWait{}; struct FutexWake{};
std::atomic<unsigned long> waits{0}, wakes{0}, mismatches{0};
std::atomic<int> inject{0};
std::atomic<bool> delay_park{false};
std::atomic<int> park_gate{0};
unsigned this_tid(){static thread_local unsigned t=syscall(SYS_gettid);return t;}
struct Logger {template<class T> Logger& operator<<(T const&){std::abort();}};
Logger panicLogger(){return {};}
bool time_absolute_to_relative(clockid_t id,const timespec*abs,timespec*out){
 if(abs->tv_nsec<0||abs->tv_nsec>=1000000000)return false;
 timespec now;if(clock_gettime(id,&now))return false;
 out->tv_sec=abs->tv_sec-now.tv_sec;out->tv_nsec=abs->tv_nsec-now.tv_nsec;
 if(out->tv_nsec<0){--out->tv_sec;out->tv_nsec+=1000000000;}
 if(out->tv_sec<0)*out={0,0};return true;
}
template<class T> int sysdep(int*word,int expected,const timespec*timeout){
 waits.fetch_add(1,std::memory_order_relaxed);
 int e=inject.exchange(0);if(e)return e;
 if(park_gate.load()==1){park_gate=2;while(park_gate.load()==2)std::this_thread::yield();}
 if(delay_park.load())sched_yield();
 int r=syscall(SYS_futex,word,FUTEX_WAIT_PRIVATE,expected,timeout,nullptr,0);
 if(r==0)return 0;e=errno;if(e==EAGAIN)++mismatches;return e;
}
template<class T> int sysdep(int*word,bool all){
 assert(all);wakes.fetch_add(1,std::memory_order_relaxed);
 int r=syscall(SYS_futex,word,FUTEX_WAKE_PRIVATE,INT_MAX,nullptr,nullptr,0);return r<0?errno:0;
}
}
namespace frg {constexpr int endlog=0;}
#include "baseline.inc"
#include "candidate.inc"
struct API {const char*name;int(*lock)(__mlibc_mutex*);int(*trylock)(__mlibc_mutex*);int(*unlock)(__mlibc_mutex*);int(*timed)(__mlibc_mutex*,const timespec*,clockid_t);};
API apis[]={{"baseline",baseline::thread_mutex_lock,baseline::thread_mutex_trylock,baseline::thread_mutex_unlock,baseline::thread_mutex_timedlock},{"candidate",candidate::thread_mutex_lock,candidate::thread_mutex_trylock,candidate::thread_mutex_unlock,candidate::thread_mutex_timedlock}};
timespec deadline(long ns){timespec t;clock_gettime(CLOCK_MONOTONIC,&t);t.tv_nsec+=ns;if(t.tv_nsec>=1000000000){++t.tv_sec;t.tv_nsec-=1000000000;}return t;}
void check(API a){
 for(unsigned flags:{0u,1u,2u}){
  __mlibc_mutex m;m.__mlibc_flags=flags;auto w=mlibc::wakes.load();
  for(int i=0;i<1000;++i){assert(!a.lock(&m));if(flags==1){assert(!a.lock(&m));assert(!a.trylock(&m));assert(!a.unlock(&m));assert(!a.unlock(&m));}else{assert(a.lock(&m)==EDEADLK);assert(a.trylock(&m)==EBUSY);}assert(!a.unlock(&m));}
  assert(mlibc::wakes-w==(a.name[0]=='b'?1000u:0u));
  assert(!a.trylock(&m));assert(!a.unlock(&m));
  if(flags){assert(!a.lock(&m));std::thread other([&]{assert(a.unlock(&m)==EPERM);assert(a.trylock(&m)==EBUSY);});other.join();assert(!a.unlock(&m));}
 }
 __mlibc_mutex m;assert(!a.lock(&m));
 std::thread timed([&]{auto past=deadline(0);assert(a.timed(&m,&past,CLOCK_MONOTONIC)==ETIMEDOUT);auto bad=deadline(1000000);bad.tv_nsec=1000000000;assert(a.timed(&m,&bad,CLOCK_MONOTONIC)==EINVAL);auto d=deadline(2000000);assert(a.timed(&m,&d,CLOCK_MONOTONIC)==ETIMEDOUT);});timed.join();assert(!a.unlock(&m));
 for(int error:{EINTR,EAGAIN}){assert(!a.lock(&m));mlibc::inject=error;std::thread t([&]{assert(!a.lock(&m));assert(!a.unlock(&m));});while(mlibc::inject.load())std::this_thread::yield();assert(!a.unlock(&m));t.join();}
 // Force unlock after observed waiter state but before compare-and-park.
 assert(!a.lock(&m));mlibc::park_gate=1;auto mismatches=mlibc::mismatches.load();
 std::thread late([&]{assert(!a.lock(&m));assert(!a.unlock(&m));});
 while(mlibc::park_gate.load()!=2)std::this_thread::yield();
 assert(!a.unlock(&m));mlibc::park_gate=3;late.join();mlibc::park_gate=0;
 assert(mlibc::mismatches.load()>mismatches);
 // Successful timed acquisition, including CLOCK_REALTIME conversion.
 assert(!a.lock(&m));std::thread success([&]{timespec d;clock_gettime(CLOCK_REALTIME,&d);++d.tv_sec;assert(!a.timed(&m,&d,CLOCK_REALTIME));assert(!a.unlock(&m));});
 std::this_thread::sleep_for(std::chrono::milliseconds(2));assert(!a.unlock(&m));success.join();
 // Multiple waiters, overlapping unlock/park, mutual exclusion and ordinary
 // protected writes. Each thread must complete; no wake-one substitution.
 for(bool delay:{false,true}){mlibc::delay_park=delay;long counter=0;std::atomic<bool>go{false};std::vector<std::thread> ts;for(int k=0;k<6;k++)ts.emplace_back([&]{while(!go){}for(int i=0;i<12000;i++){assert(!a.lock(&m));long c=counter;if((i&31)==0)sched_yield();counter=c+1;assert(!a.unlock(&m));}});go=true;for(auto&t:ts)t.join();assert(counter==72000);}
 mlibc::delay_park=false;
 // Producer/consumer payload is deliberately non-atomic and visibility relies
 // on the tested acquire/release mutex operations.
 int sequence=0,payload=0;std::thread producer([&]{for(int i=1;i<=20000;i++){for(;;){assert(!a.lock(&m));if(sequence==0){payload=i*7;sequence=i;assert(!a.unlock(&m));break;}assert(!a.unlock(&m));} }});
 for(int i=1;i<=20000;i++){for(;;){assert(!a.lock(&m));if(sequence==i){assert(payload==i*7);sequence=0;assert(!a.unlock(&m));break;}assert(!a.unlock(&m));}}
 producer.join();
 std::printf("check,%s,ok,waits=%lu,wakes=%lu,mismatches=%lu\n",a.name,mlibc::waits.load(),mlibc::wakes.load(),mlibc::mismatches.load());
}
int main(){alarm(90);for(auto a:apis)check(a);for(int round=0;round<12;round++){for(int j=0;j<2;j++){auto a=apis[(round+j)%2];__mlibc_mutex m;auto w=mlibc::wakes.load();auto begin=std::chrono::steady_clock::now();for(int i=0;i<200000;i++){assert(!a.lock(&m));assert(!a.unlock(&m));}auto ns=std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now()-begin).count();std::printf("bench,%s,%d,%ld,%lu\n",a.name,round,ns,mlibc::wakes.load()-w);}}}
