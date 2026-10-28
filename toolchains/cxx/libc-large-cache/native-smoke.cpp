// Compile with actual allocator.cpp flags, headers and accepted retention-log.h.
#include <mlibc/allocator.hpp>
#include <stdlib.h>
#include <initializer_list>
#include <string.h>
#include <pthread.h>
#include <time.h>
#include <retention-log.h>
#ifndef ALUMINOS_CACHE_EXPECT_REUSE
#error define ALUMINOS_CACHE_EXPECT_REUSE to 0 or 1
#endif
#if ALUMINOS_CACHE_EXPECT_REUSE
extern "C" void aluminos_libc_large_cache_reclaim();
extern "C" size_t aluminos_libc_large_cache_retained();
#else
namespace {
void aluminos_libc_large_cache_reclaim() {}
size_t aluminos_libc_large_cache_retained() { return 0; }
}
#endif
namespace {
constexpr size_t limit=64*1024*1024;
void* (*volatile allocate)(size_t)=malloc;
void (*volatile release)(void*)=free;
void* (*volatile resize)(void*,size_t)=realloc;
void* (*volatile zeroed)(size_t,size_t)=calloc;
int (*volatile aligned)(void**,size_t,size_t)=posix_memalign;
void* objects[16];
bool now(uint64_t& n){timespec t{};if(clock_gettime(CLOCK_MONOTONIC,&t))return false;n=uint64_t(t.tv_sec)*1000000000+t.tv_nsec;return true;}
bool contents(void*p,size_t n,unsigned char value){for(size_t i=0;i<n;i++)if(static_cast<unsigned char*>(p)[i]!=value)return false;return true;}
struct Handoff{void*p;bool ok;};
void* remote(void*arg){auto& h=*static_cast<Handoff*>(arg);h.ok=contents(h.p,65536,0x57);release(h.p);return nullptr;}
bool contract(){
 ShardedSlabBasePolicy policy;aluminos_libc_large_cache_reclaim();if(aluminos_libc_large_cache_retained())return false;
 constexpr size_t n=69632,a=262144;
 auto*p=policy.map(n,a);if(!p||(reinterpret_cast<uintptr_t>(p)&(a-1)))return false;memset(p,0x61,n);policy.unmap(p,n);
#if ALUMINOS_CACHE_EXPECT_REUSE
 if(aluminos_libc_large_cache_retained()!=n)return false;
#endif
 auto*q=policy.map(n,a);if(!q||(reinterpret_cast<uintptr_t>(q)&(a-1)))return false;
#if ALUMINOS_CACHE_EXPECT_REUSE
 if(q!=p||!contents(q,n,0x61))return false;
#endif
 policy.unmap(q,n);aluminos_libc_large_cache_reclaim();if(aluminos_libc_large_cache_retained())return false;
 // Ordinary mapping overload, no assumption about payload contents on baseline.
 p=policy.map(8192);if(!p)return false;memset(p,0x72,8192);policy.unmap(p,8192);q=policy.map(8192);if(!q)return false;
#if ALUMINOS_CACHE_EXPECT_REUSE
 if(q!=p||!contents(q,8192,0x72))return false;
#endif
 policy.unmap(q,8192);aluminos_libc_large_cache_reclaim();
 // Retain no more than64MiB; simultaneous leases force genuine distinct ownership.
 void* leases[40];for(auto& v:leases){v=policy.map(2*1024*1024,a);if(!v)return false;}
 for(auto v:leases){policy.unmap(v,2*1024*1024);if(aluminos_libc_large_cache_retained()>limit)return false;}
#if ALUMINOS_CACHE_EXPECT_REUSE
 if(aluminos_libc_large_cache_retained()!=limit)return false;
#endif
 aluminos_libc_large_cache_reclaim();return aluminos_libc_large_cache_retained()==0;
}
bool api(){
 auto*p=static_cast<unsigned char*>(zeroed(8,8192));if(!p||!contents(p,65536,0))return false;memset(p,0x38,65536);
 auto*q=resize(p,262144);if(!q){release(p);return false;}if(!contents(q,65536,0x38)){release(q);return false;}
 auto*r=resize(q,65536);if(!r){release(q);return false;}bool ok=contents(r,65536,0x38);release(r);if(!ok)return false;
 void* a=nullptr;if(aligned(&a,524288,65536)||!a)return false;ok=(reinterpret_cast<uintptr_t>(a)&524287)==0;memset(a,0x49,65536);release(a);if(!ok)return false;
 Handoff h{allocate(65536),false};if(!h.p)return false;memset(h.p,0x57,65536);pthread_t thread;if(pthread_create(&thread,nullptr,remote,&h)){release(h.p);return false;}if(pthread_join(thread,nullptr)||!h.ok)return false;
 aluminos_libc_large_cache_reclaim();return !aluminos_libc_large_cache_retained();
}
}
extern "C" uint32_t aluminos_libc_large_cache_smoke(){
 AluminosRetention12::Log begin("AluminOS-libc-large-cache BEGIN");begin.field("expect-reuse",ALUMINOS_CACHE_EXPECT_REUSE);begin.emit();
 uint64_t total;if(!now(total))return 1;
 if(!contract())return 2;
 if(!api())return 3;
 for(size_t n:{size_t(65536),size_t(262144),size_t(1048576)})for(size_t live:{size_t(1),size_t(16)}){
 for(size_t i=0;i<live;i++){objects[i]=allocate(n);if(!objects[i])return 4;memset(objects[i],0x31,n);}
 for(size_t i=0;i<live;i++)if(!contents(objects[i],n,0x31))return 5;
 for(unsigned i=0;i<64;i++){auto& p=objects[i%live];release(p);p=allocate(n);if(!p)return 6;}
 for(unsigned rep=0;rep<3;rep++){
 uint64_t start,end;if(!now(start))return 7;
 for(unsigned i=0;i<256;i++){auto& p=objects[i%live];release(p);p=allocate(n);}
 if(!now(end))return 8;
 for(size_t i=0;i<live;i++){if(!objects[i])return 9;memset(objects[i],0x42,n);}
 for(size_t i=0;i<live;i++){if(!contents(objects[i],n,0x42))return 10;for(size_t j=0;j<i;j++)if(objects[i]==objects[j])return 11;}
 AluminosRetention12::Log row("AluminOS-libc-large-cache SAMPLE");row.field("size",n);row.field("live",live);row.field("repeat",rep);row.field("pairs",256);row.field("ns",end-start);row.field("retained",aluminos_libc_large_cache_retained());row.emit();
 uint64_t current;if(!now(current)||current-total>30'000'000'000ULL)return 12;
 }
 for(size_t i=0;i<live;i++)release(objects[i]);
 aluminos_libc_large_cache_reclaim();if(aluminos_libc_large_cache_retained())return 13;
 }
 aluminos_libc_large_cache_reclaim();if(aluminos_libc_large_cache_retained())return 14;
 AluminosRetention12::Log done("AluminOS-libc-large-cache PASS");done.emit();return 0;
}
