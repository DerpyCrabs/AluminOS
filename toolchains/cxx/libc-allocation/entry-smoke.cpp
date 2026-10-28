#include "native-hooks.h"
#include <stdlib.h>
#include <string.h>
#include <pthread.h>
#include <time.h>
#include <retention-log.h>
namespace {
using Alloc=void*(*)(void*,size_t); using Free=void(*)(void*,void*);
Alloc volatile alloc_call; Free volatile free_call;
__attribute__((noinline)) void* wrapped(void*,size_t n){return malloc(n);}
__attribute__((noinline)) void released(void*,void* p){free(p);}
void* objects[1024];
struct Remote { Free free; bool ok; size_t size,live; };
void* remote(void* arg){auto& r=*static_cast<Remote*>(arg);auto* pool=aluminos_libc_allocation_pool();r.ok=true;for(size_t i=0;i<r.live;i++){for(size_t j=0;j<r.size;j++)if(static_cast<unsigned char*>(objects[i])[j]!=i%251)r.ok=false;r.free(pool,objects[i]);}return nullptr;}
bool api_check(){
 void* (*volatile aligned)(size_t,size_t)=aligned_alloc;
 int (*volatile posix)(void**,size_t,size_t)=posix_memalign;
 void* (*volatile zeroed)(size_t,size_t)=calloc;
 void* (*volatile resize)(void*,size_t)=realloc;
 void (*volatile release)(void*)=free;
 void* a=aligned(4096,8192);if(!a)return false;
 bool ok=(reinterpret_cast<uintptr_t>(a)&4095)==0;
 memset(a,0x53,8192);release(a);if(!ok)return false;
 void* b=nullptr;if(posix(&b,262144,256)||!b)return false;
 ok=(reinterpret_cast<uintptr_t>(b)&262143)==0;
 memset(b,0x37,256);release(b);if(!ok)return false;
 auto* p=static_cast<unsigned char*>(zeroed(8,8));if(!p)return false;
 for(size_t i=0;i<64;i++)if(p[i]){release(p);return false;}
 for(size_t i=0;i<64;i++)p[i]=static_cast<unsigned char>(i+1);
 auto* grown=static_cast<unsigned char*>(resize(p,8192));if(!grown){release(p);return false;}
 for(size_t i=0;i<64;i++)if(grown[i]!=i+1){release(grown);return false;}
 auto* shrunk=static_cast<unsigned char*>(resize(grown,32));if(!shrunk){release(grown);return false;}
 for(size_t i=0;i<32;i++)if(shrunk[i]!=i+1){release(shrunk);return false;}
 release(shrunk);return true;
}
bool now(uint64_t& n){timespec t{};if(clock_gettime(CLOCK_MONOTONIC,&t))return false;n=uint64_t(t.tv_sec)*1000000000+t.tv_nsec;return true;}
bool check(Alloc a,Free f,void* pool,size_t n,size_t live){for(size_t i=0;i<live;i++){objects[i]=a(pool,n);if(!objects[i]||(reinterpret_cast<uintptr_t>(objects[i])&7))return false;for(size_t j=0;j<i;j++)if(objects[i]==objects[j])return false;memset(objects[i],i%251,n);}Remote r{f,false,n,live};pthread_t thread;if(pthread_create(&thread,nullptr,remote,&r)||pthread_join(thread,nullptr))return false;return r.ok;}
}
extern "C" uint32_t aluminos_libc_allocation_smoke(){
 AluminosRetention12::Log begin("AluminOS-libc-allocation BEGIN");begin.emit();
 AluminosRetention12::Log debug_begin("AluminOS-libc-allocation DEBUG BEGIN");debug_begin.emit();
 auto debug_status=aluminos_libc_allocation_debug_check();
 AluminosRetention12::Log debug_end(debug_status ? "AluminOS-libc-allocation DEBUG FAIL" : "AluminOS-libc-allocation DEBUG PASS");debug_end.emit();
 if(debug_status)return 9;
 bool api_ok=api_check();
 AluminosRetention12::Log api_end(api_ok ? "AluminOS-libc-allocation API PASS" : "AluminOS-libc-allocation API FAIL");api_end.emit();
 if(!api_ok)return 10;
 auto* pool=aluminos_libc_allocation_pool();
 Alloc allocations[]={wrapped,aluminos_libc_allocation_allocator,aluminos_libc_allocation_tls,aluminos_libc_allocation_direct};
 Free frees[]={released,aluminos_libc_allocation_allocator_release,aluminos_libc_allocation_tls_release,aluminos_libc_allocation_release};
 const size_t sizes[]={8,16,24,32,48,64,96,128,192,256,512,1024,4096};const size_t lives[]={1,64,1024};
 uint64_t total_start;if(!now(total_start))return 1;
 // Rotate backend order by repetition to reduce monotonic drift.
 for(unsigned rep=0;rep<3;rep++)for(unsigned b=0;b<4;b++){unsigned mode=(b+rep)%4;alloc_call=allocations[mode];free_call=frees[mode];
 for(auto n:sizes)for(auto live:lives){if(rep==0 && n==4096 && live==1024 && !check(allocations[mode],frees[mode],pool,n,live))return 2;
 for(size_t i=0;i<live;i++)objects[i]=alloc_call(pool,n);
 for(unsigned i=0;i<4096;i++){auto& p=objects[i%live];free_call(pool,p);p=alloc_call(pool,n);if(!p)return 3;}
 uint64_t start,end;if(!now(start))return 4;
 constexpr unsigned count=32768;
 for(unsigned i=0;i<count;i++){auto& p=objects[i%live];free_call(pool,p);p=alloc_call(pool,n);}
 if(!now(end))return 5;
 for(size_t i=0;i<live;i++){if(!objects[i])return 6;memset(objects[i],i%251,n);}
 for(size_t i=0;i<live;i++){for(size_t j=0;j<n;j++)if(static_cast<unsigned char*>(objects[i])[j]!=i%251)return 7;free_call(pool,objects[i]);}
 AluminosRetention12::Log row("AluminOS-libc-allocation SAMPLE");row.field("mode",mode);row.field("size",n);row.field("live",live);row.field("repeat",rep);row.field("pairs",count);row.field("ns",end-start);row.emit();
 uint64_t current;if(!now(current)||current-total_start>30'000'000'000ULL)return 8;
 }}
 AluminosRetention12::Log done("AluminOS-libc-allocation PASS");done.emit();return 0;
}
