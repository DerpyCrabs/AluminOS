
#include "lease-cache.hpp"
#include <frg/sharded_slab.hpp>
#include <sys/mman.h>
#include <mutex>
#include <thread>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <atomic>
#include <initializer_list>
#include <signal.h>
#include <sys/wait.h>
#include <unistd.h>
#define __ensure(x) do{if(!(x))abort();}while(0)
using FutexLock=std::mutex;
struct Mapping{void*p;size_t n;};Mapping ledger[2048];std::mutex ledger_lock;size_t maps,unmaps;unsigned fail_remaining;size_t attempts,expected_attempts;bool force_misaligned;std::atomic<void*> blocked_base{};std::atomic<bool> blocked{},resume{};
int raw_map(size_t n,size_t a,void**out){std::lock_guard guard(ledger_lock);attempts++;if(fail_remaining){fail_remaining--;return 12;}size_t extra=force_misaligned?4194304:a;auto p=(uintptr_t)mmap(nullptr,n+extra,3,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);if(p==(uintptr_t)MAP_FAILED)return 12;auto q=(p+a-1)&~(a-1);if(force_misaligned){__ensure(a==4096);q=((p+2097151)&~uintptr_t(2097151))+4096;force_misaligned=false;}if(q>p)__ensure(!munmap((void*)p,q-p));if(p+n+extra>q+n)__ensure(!munmap((void*)(q+n),p+extra-q));for(auto&v:ledger)if(!v.p){v={(void*)q,n};maps++;*out=(void*)q;return 0;}abort();}
int raw_unmap(void*p,size_t n){if(blocked_base.load()==p){blocked=true;while(!resume.load())std::this_thread::yield();}std::lock_guard guard(ledger_lock);for(auto&v:ledger)if(v.p==p){__ensure(v.n==n);__ensure(!munmap(p,n));v={};unmaps++;return 0;}abort();}

namespace mlibc {struct AnonAllocate{};struct AnonFree{};template<class Tag>struct Dispatch;template<>struct Dispatch<AnonAllocate>{int operator()(size_t n,void**p){return raw_map(n,4096,p);}};template<>struct Dispatch<AnonFree>{int operator()(void*p,size_t n){return raw_unmap(p,n);}};template<class Tag>int sysdep(auto...args){return Dispatch<Tag>{}(args...);}}
using mlibc::AnonAllocate;using mlibc::AnonFree;
int aluminos_libc_v1_GetPid(){return 1;}
int aluminos_libc_v1_AnonAllocateAligned(size_t n,size_t a,void**p){return raw_map(n,a,p);}
struct ShardedSlabBasePolicy{void*map(size_t);void*map(size_t,size_t);void unmap(void*,size_t);};
namespace {
struct NativeLeaseRaw {
    static void unmap(void* p, size_t n) {
        __ensure(!mlibc::sysdep<AnonFree>(p, n));
    }
};
constinit aluminos_large_cache::Cache<FutexLock, NativeLeaseRaw> native_lease_cache;
}
extern "C" void aluminos_libc_large_cache_reclaim() { (void)aluminos_libc_v1_GetPid(); native_lease_cache.reclaim(); }
extern "C" size_t aluminos_libc_large_cache_retained() { (void)aluminos_libc_v1_GetPid(); return native_lease_cache.bytes(); }
void *ShardedSlabBasePolicy::map(size_t size) {
    (void)aluminos_libc_v1_GetPid();
    if (auto* p=native_lease_cache.take(size, 4096)) return p;
    void* ptr=nullptr;
    auto error=mlibc::sysdep<AnonAllocate>(size, &ptr);
    if (error) {
        native_lease_cache.reclaim();
        error=mlibc::sysdep<AnonAllocate>(size, &ptr);
    }
    __ensure(!error);
    return ptr;
}
void *ShardedSlabBasePolicy::map(size_t size, size_t alignment) {
    (void)aluminos_libc_v1_GetPid();
    if (auto* p=native_lease_cache.take(size, alignment)) return p;
    void* ptr=nullptr;
    auto error=aluminos_libc_v1_AnonAllocateAligned(size, alignment, &ptr);
    if (error) {
        native_lease_cache.reclaim();
        error=aluminos_libc_v1_AnonAllocateAligned(size, alignment, &ptr);
    }
    __ensure(!error);
    return ptr;
}
void ShardedSlabBasePolicy::unmap(void* ptr, size_t size) {
    (void)aluminos_libc_v1_GetPid();
    native_lease_cache.release(ptr, size);
}

struct Policy:ShardedSlabBasePolicy{using mutex_type=std::mutex;static constexpr bool support_overaligned=true;};
int main(){ShardedSlabBasePolicy policy;
 auto*p=policy.map(69632,262144);memset(p,0x63,69632);policy.unmap(p,69632);auto before=maps;auto*q=policy.map(69632,262144);__ensure(q==p&&maps==before);for(size_t i=0;i<69632;i++)__ensure(((unsigned char*)q)[i]==0x63);policy.unmap(q,69632);
 // Incompatible alignment cannot reuse a misaligned lease.
 aluminos_libc_large_cache_reclaim();force_misaligned=true;auto* small=policy.map(4096,4096);__ensure(((uintptr_t)small&2097151)==4096);policy.unmap(small,4096);before=maps;auto* aligned=policy.map(4096,2097152);__ensure(aligned!=small&&maps==before+1);__ensure(!((uintptr_t)aligned&2097151));policy.unmap(aligned,4096);
 // Native mapping failure performs bounded reclaim before retry.
 for(bool aligned_call:{false,true}){
 auto call=[&](){return aligned_call?policy.map(12288,4096):policy.map(12288);};
 fail_remaining=1;auto old_attempts=attempts;auto* retried=call();__ensure(retried&&attempts==old_attempts+2&&aluminos_libc_large_cache_retained()==0);policy.unmap(retried,12288);aluminos_libc_large_cache_reclaim();
 auto child=fork();__ensure(child>=0);if(!child){fail_remaining=2;expected_attempts=attempts+2;signal(SIGABRT,[](int){_exit(attempts==expected_attempts?99:98);});call();_exit(97);}int status;__ensure(waitpid(child,&status,0)==child&&WIFEXITED(status)&&WEXITSTATUS(status)==99);
 }
 // Slot-pressure eviction below byte cap, with exact-range accounting.
 void* tiny[256];for(auto&v:tiny)v=policy.map(4096,4096);for(auto v:tiny)policy.unmap(v,4096);
 auto old_unmaps=unmaps;auto* other=policy.map(8192,4096);policy.unmap(other,8192);__ensure(unmaps==old_unmaps+1);aluminos_libc_large_cache_reclaim();
 // Block eviction's raw disposal while cache operations proceed.
 for(auto&v:tiny)v=policy.map(4096,4096);for(auto v:tiny)policy.unmap(v,4096);
 auto* incoming=policy.map(2097152,4096);auto* victim=native_lease_cache.leases[native_lease_cache.cursor%256].base;
 blocked_base=victim;blocked=false;resume=false;
 std::thread evictor([&]{policy.unmap(incoming,2097152);});while(!blocked.load())std::this_thread::yield();
 __ensure(aluminos_libc_large_cache_retained()==1048576+2097152);
 __ensure(native_lease_cache.take(2097152,4096)==incoming);
 __ensure(aluminos_libc_large_cache_retained()==1048576); // detached4KiB still charged
 auto* oversized=policy.map(64*1024*1024,4096);policy.unmap(oversized,64*1024*1024);__ensure(aluminos_libc_large_cache_retained()==1048576);
 resume=true;evictor.join();blocked_base=nullptr;__ensure(aluminos_libc_large_cache_retained()==1048576-4096);
 policy.unmap(incoming,2097152);aluminos_libc_large_cache_reclaim();
 // Block reclaim disposal, concurrently take/release: pending bytes cannot be reused.
 auto* pending=policy.map(2097152,4096);policy.unmap(pending,2097152);blocked_base=pending;blocked=false;resume=false;
 std::thread reclaimer([]{aluminos_libc_large_cache_reclaim();});while(!blocked.load())std::this_thread::yield();
 __ensure(aluminos_libc_large_cache_retained()==2097152);__ensure(!native_lease_cache.take(2097152,4096));
 oversized=policy.map(64*1024*1024,4096);policy.unmap(oversized,64*1024*1024);__ensure(aluminos_libc_large_cache_retained()==2097152);
 resume=true;reclaimer.join();blocked_base=nullptr;__ensure(!aluminos_libc_large_cache_retained());
 // Slot/byte-cap pressure, exact leases only.
 void* leases[300];for(auto&v:leases)v=policy.map(262144,262144);for(auto v:leases){policy.unmap(v,262144);__ensure(aluminos_libc_large_cache_retained()<=64*1024*1024);}__ensure(aluminos_libc_large_cache_retained()==64*1024*1024);aluminos_libc_large_cache_reclaim();__ensure(!aluminos_libc_large_cache_retained());
 for(unsigned round=0;round<8;round++){void* big[40];for(auto&v:big)v=policy.map(2097152,262144);for(auto v:big){policy.unmap(v,2097152);__ensure(aluminos_libc_large_cache_retained()<=64*1024*1024);}aluminos_libc_large_cache_reclaim();}
 frg::sharded_slab::domain<Policy> domain;frg::sharded_slab::pool<Policy> owner{&domain};
 constexpr size_t sizes[]={8,24,64,256,1024,4096,16384,32768,65536,131072};
 void* objects[200];size_t lengths[200];
 for(unsigned round=0;round<6;round++){
 for(unsigned i=0;i<200;i++){lengths[i]=sizes[(i+round)%10];size_t a=i%7==0?524288:16;objects[i]=owner.allocate(lengths[i],a);__ensure(objects[i]&&!((uintptr_t)objects[i]&(a-1)));for(unsigned j=0;j<i;j++)__ensure(objects[i]!=objects[j]);memset(objects[i],i%251,lengths[i]);}
 std::thread remote([&]{frg::sharded_slab::pool<Policy> receiver{&domain};for(unsigned i=0;i<200;i++){for(size_t j=0;j<lengths[i];j++)__ensure(((unsigned char*)objects[i])[j]==i%251);receiver.deallocate(objects[i]);}});remote.join();}
 aluminos_libc_large_cache_reclaim();__ensure(!aluminos_libc_large_cache_retained());
 // Ordinary slab chunks remain frg-owned, so tear down only after all use.
 for(auto&v:ledger)if(v.p){__ensure(!munmap(v.p,v.n));v={};unmaps++;}
 __ensure(maps==unmaps);printf("PASS actual-source policy, exact leases, reuse/content, alignment, failure reclaim, slot/64MiB caps, mixed actual-frg cross-thread frees maps=%zu unmaps=%zu\n",maps,unmaps);
}
