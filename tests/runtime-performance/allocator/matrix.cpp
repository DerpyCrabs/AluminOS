#include <frg/sharded_slab.hpp>
#include <sys/mman.h>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <thread>
#include <vector>
#include <algorithm>
struct Policy {
 using mutex_type=std::mutex; static constexpr bool support_overaligned=true;
 void *map(size_t n) { auto p=mmap(nullptr,n,3,MAP_PRIVATE|MAP_ANONYMOUS,-1,0); return p==MAP_FAILED?nullptr:p; }
 void *map(size_t n,size_t a) { size_t total=n+a; auto p=(uintptr_t)map(total); if(!p)return nullptr; auto q=(p+a-1)&~(a-1); if(q>p)munmap((void*)p,q-p); if(p+total>q+n)munmap((void*)(q+n),p+total-q-n); return (void*)q; }
 void unmap(void *p,size_t n) { if(munmap(p,n))abort(); }
};
frg::sharded_slab::domain<Policy> domain;
thread_local frg::sharded_slab::pool<Policy> pool{&domain};
__attribute__((noinline)) void *fa(size_t n){return pool.allocate(n);}
__attribute__((noinline)) void ff(void*p){pool.deallocate(p);}
__attribute__((noinline)) void *ga(size_t n){return malloc(n);}
__attribute__((noinline)) void gf(void*p){free(p);}
using A=void*(*)(size_t); using F=void(*)(void*);
A volatile ap; F volatile fp;
void verify(A a,F f,size_t n,size_t live) {std::vector<void*> v(live); for(size_t i=0;i<live;i++){v[i]=a(n);if(!v[i]||((uintptr_t)v[i]&7))abort();memset(v[i],i%251,n);} for(size_t i=0;i<live;i++){for(size_t j=0;j<n;j++)if(((unsigned char*)v[i])[j]!=i%251)abort();for(size_t k=0;k<i;k++)if(v[k]==v[i])abort();} std::thread t([&]{for(auto p:v)f(p);});t.join();}
int main(){puts("allocator,size,live,repeat,ns_per_pair");for(int backend=0;backend<2;backend++){ap=backend?fa:ga;fp=backend?ff:gf; for(size_t n:{8,16,24,32,48,64,96,128,192,256,512,1024,4096})for(size_t live:{1,64,1024}){auto a=ap;auto f=fp;verify(a,f,n,live);std::vector<void*> v(live);for(auto &p:v)p=a(n);for(size_t i=0;i<20000;i++){auto &p=v[i%live];f(p);p=a(n);}constexpr size_t count=200000;for(int rep=0;rep<5;rep++){auto start=std::chrono::steady_clock::now();for(size_t i=0;i<count;i++){auto &p=v[i%live];fp(p);p=ap(n);}auto stop=std::chrono::steady_clock::now();printf("%s,%zu,%zu,%d,%.4f\n",backend?"accepted_frg":"host_glibc",n,live,rep,std::chrono::duration<double,std::nano>(stop-start).count()/count);}for(auto p:v)f(p);}}}
