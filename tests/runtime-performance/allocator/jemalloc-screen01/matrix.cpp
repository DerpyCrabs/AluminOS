#include <frg/sharded_slab.hpp>
#if ALLOC_VARIANT == 0
#include <mimalloc.h>
#define PRIVATE_ALLOC mi_malloc
#define PRIVATE_FREE mi_free
#elif ALLOC_VARIANT == 1
#include <snmalloc/snmalloc.h>
#define PRIVATE_ALLOC snmalloc::alloc
#define PRIVATE_FREE snmalloc::dealloc
#elif ALLOC_VARIANT == 3
extern "C" void* aluminos_je_malloc(size_t);
extern "C" void aluminos_je_free(void*);
#define PRIVATE_ALLOC aluminos_je_malloc
#define PRIVATE_FREE aluminos_je_free
#else
#include <rpmalloc.h>
#define PRIVATE_ALLOC rpmalloc
#define PRIVATE_FREE rpfree
#endif
#include <sys/mman.h>
#include <sys/resource.h>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <thread>
#include <vector>
#include <algorithm>
static size_t backing,peak;constexpr size_t cap=1536ull*1024*1024;
struct Policy{using mutex_type=std::mutex;static constexpr bool support_overaligned=true;
 void* map(size_t n){if(backing+n>cap)abort();void*p=mmap(nullptr,n,3,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);if(p==MAP_FAILED)abort();backing+=n;peak=std::max(peak,backing);return p;}
 void* map(size_t n,size_t a){if(backing+n+a>cap)abort();uintptr_t p=(uintptr_t)mmap(nullptr,n+a,3,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);if(p==(uintptr_t)MAP_FAILED)abort();auto q=(p+a-1)&~(a-1);if(q>p)munmap((void*)p,q-p);if(p+n+a>q+n)munmap((void*)(q+n),p+a-q);backing+=n;peak=std::max(peak,backing);return(void*)q;}
 void unmap(void*p,size_t n){if(munmap(p,n))abort();backing-=n;}};
frg::sharded_slab::domain<Policy> domain;thread_local frg::sharded_slab::pool<Policy> pool{&domain};
__attribute__((noinline)) void* fa(size_t n){return pool.allocate(n);}__attribute__((noinline))void ff(void*p){pool.deallocate(p);}
__attribute__((noinline)) void* ga(size_t n){return malloc(n);}__attribute__((noinline))void gf(void*p){free(p);}
__attribute__((noinline)) void* ma(size_t n){return PRIVATE_ALLOC(n);}
__attribute__((noinline)) void mf(void*p){PRIVATE_FREE(p);}
using A=void*(*)(size_t);using F=void(*)(void*);A volatile ap;F volatile fp;
static uint64_t rng=0x7cb452cd31;uint64_t random_word(){rng^=rng<<13;rng^=rng>>7;rng^=rng<<17;return rng;}
struct Op{unsigned slot;size_t size;};struct Obj{void*p;size_t n;unsigned char tag;};
void fill(Obj& o){memset(o.p,o.tag,o.n);}void verify(Obj& o){for(size_t j=0;j<o.n;j++)if(((unsigned char*)o.p)[j]!=o.tag)abort();}
void ownership(std::vector<Obj>&v){std::vector<uintptr_t>p;for(auto&o:v){if(!o.p)abort();p.push_back((uintptr_t)o.p);}std::sort(p.begin(),p.end());if(std::adjacent_find(p.begin(),p.end())!=p.end())abort();}

// Same slot-size assignment throughout churn keeps occupancy stable. Sizes span
// 64..32768, all slab-backed, with uniform class probability.
int main(int argc,char**argv){if(argc!=5)return 1;
#if ALLOC_VARIANT == 2
 if(rpmalloc_initialize(nullptr))abort();
#endif
 int backend=atoi(argv[1]);if(backend<0||backend>2)return 3;bool frg=backend==1,burst=atoi(argv[3]),inside=atoi(argv[4]);size_t mib=atoi(argv[2]);
 // No virtual-address/RAM cap: compare allocator performance, not allocation limits.
 ap=backend==2?ma:frg?fa:ga;fp=backend==2?mf:frg?ff:gf;
 const size_t sizes[]={64,128,256,512,1024,2048,4096,8192,16384,32768};
 std::vector<Obj>v;size_t bytes=0;while(bytes<mib*1024*1024){size_t n=sizes[random_word()%10];v.push_back({nullptr,n,(unsigned char)(v.size()%251)});bytes+=n;}
 size_t live=v.size(),count=std::max(size_t(65536),live);count=(count+63)/64*64;
 std::vector<unsigned> order(live);for(size_t i=0;i<live;i++)order[i]=i;
 for(size_t i=live;i>1;i--)std::swap(order[i-1],order[random_word()%i]);
 std::vector<unsigned> trace(count);for(size_t i=0;i<count;i++)trace[i]=burst?order[i%live]:random_word()%live;
 // Make burst blocks distinct even across permutation wrap, by rounding live down.
 if(burst){size_t usable=live/64*64;for(size_t i=0;i<count;i++)trace[i]=order[i%usable];}
 for(auto&o:v){o.p=ap(o.n);if(!o.p)abort();fill(o);}ownership(v);for(auto&o:v)verify(o);
 std::thread remote([&]{
#if ALLOC_VARIANT == 2
 rpmalloc_thread_initialize();
#endif
 for(size_t i=0;i<std::min(size_t(256),live);i++){verify(v[i]);fp(v[i].p);}
#if ALLOC_VARIANT == 2
 rpmalloc_thread_finalize();
#endif
 });remote.join();
 for(size_t i=0;i<std::min(size_t(256),live);i++){v[i].p=ap(v[i].n);fill(v[i]);}
 for(size_t i=0;i<4096;i++){auto&o=v[trace[i]];verify(o);fp(o.p);o.p=ap(o.n);if(!o.p)abort();fill(o);}
 auto touch=[](Obj&o){ // Touch every payload cache line, not merely the head.
  auto*p=(volatile unsigned char*)o.p;for(size_t j=0;j<o.n;j+=64)p[j]=o.tag;
 };
 auto replay=[&]{for(size_t i=0;i<count;){size_t batch=burst?64:1;
  for(size_t j=0;j<batch;j++)fp(v[trace[i+j]].p);
  for(size_t j=0;j<batch;j++){auto&o=v[trace[i+j]];o.p=ap(o.n);if(!o.p)abort();if(inside)touch(o);}i+=batch;}};
 // Out-of-timing variant still physically touches the entire live payload once
 // per sample. Its timed churn has no payload traffic and is a separate control.
 replay();puts("backend,mib,live,bytes,workload,touch,repeat,pairs,ns");
 for(unsigned rep=0;rep<3;rep++){for(auto&o:v)touch(o);
  auto t=std::chrono::steady_clock::now();replay();auto e=std::chrono::steady_clock::now();
  printf("%s,%zu,%zu,%zu,%s,%s,%u,%zu,%.0f\n",backend==2?"private_allocator":frg?"accepted_frg":"host_glibc",mib,live,bytes,burst?"burst64":"random_replace",inside?"inside":"outside",rep,count,std::chrono::duration<double,std::nano>(e-t).count());}
 ownership(v);for(auto&o:v){if(inside){auto*p=(volatile unsigned char*)o.p;for(size_t j=0;j<o.n;j+=64)if(p[j]!=o.tag)abort();}fill(o);verify(o);fp(o.p);}rusage usage{};getrusage(RUSAGE_SELF,&usage);fprintf(stderr,"PASS mib=%zu backend=%d burst=%d inside=%d peak_frg_backing=%zu rss_kib=%ld\n",mib,backend,burst,inside,peak,usage.ru_maxrss);

#if ALLOC_VARIANT == 2
 rpmalloc_thread_finalize();rpmalloc_finalize();
#endif
}
