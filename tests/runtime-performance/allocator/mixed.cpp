#include <frg/sharded_slab.hpp>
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
static size_t backing,peak;constexpr size_t cap=96*1024*1024;
struct Policy{using mutex_type=std::mutex;static constexpr bool support_overaligned=true;
 void* map(size_t n){if(backing+n>cap)abort();void*p=mmap(nullptr,n,3,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);if(p==MAP_FAILED)abort();backing+=n;peak=std::max(peak,backing);return p;}
 void* map(size_t n,size_t a){if(backing+n+a>cap)abort();uintptr_t p=(uintptr_t)mmap(nullptr,n+a,3,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);if(p==(uintptr_t)MAP_FAILED)abort();auto q=(p+a-1)&~(a-1);if(q>p)munmap((void*)p,q-p);if(p+n+a>q+n)munmap((void*)(q+n),p+a-q);backing+=n;peak=std::max(peak,backing);return(void*)q;}
 void unmap(void*p,size_t n){if(munmap(p,n))abort();backing-=n;}};
frg::sharded_slab::domain<Policy> domain;thread_local frg::sharded_slab::pool<Policy> pool{&domain};
__attribute__((noinline)) void* fa(size_t n){return pool.allocate(n);}__attribute__((noinline))void ff(void*p){pool.deallocate(p);}
__attribute__((noinline)) void* ga(size_t n){return malloc(n);}__attribute__((noinline))void gf(void*p){free(p);}
using A=void*(*)(size_t);using F=void(*)(void*);A volatile ap;F volatile fp;
static uint64_t rng=0x7cb452cd31;uint64_t random_word(){rng^=rng<<13;rng^=rng>>7;rng^=rng<<17;return rng;}
struct Op{unsigned slot;size_t size;};struct Obj{void*p;size_t n;unsigned char tag;};
void fill(Obj& o){memset(o.p,o.tag,o.n);}void verify(Obj& o){for(size_t j=0;j<o.n;j++)if(((unsigned char*)o.p)[j]!=o.tag)abort();}
void ownership(std::vector<Obj>&v){std::vector<uintptr_t>p;for(auto&o:v){if(!o.p)abort();p.push_back((uintptr_t)o.p);}std::sort(p.begin(),p.end());if(std::adjacent_find(p.begin(),p.end())!=p.end())abort();}
int main(int argc,char**argv){if(argc!=6&&argc!=7)return 1;rlimit limit{128*1024*1024,128*1024*1024};if(setrlimit(RLIMIT_AS,&limit))return 2;
 bool frg=atoi(argv[1]),geometric=atoi(argv[2]),burst=atoi(argv[3]),touch=atoi(argv[5]);size_t live=atoi(argv[4]);ap=frg?fa:ga;fp=frg?ff:gf;
 unsigned classes=argc==7?atoi(argv[6]):18;if(classes<1||classes>18)return 3;
 const size_t sizes[]={8,16,24,32,48,64,96,128,192,256,512,1024,2048,4096,8192,16384,32768,65536};
 auto size=[&](){auto r=random_word();unsigned index;if(geometric){index=0;while(index+1<classes&&(r&3)==0){index++;r>>=2;}}else index=r%classes;return sizes[index];};
 constexpr size_t count=131072;std::vector<Op>trace;for(size_t i=0;i<count;i++)trace.push_back({unsigned(burst?i%live:random_word()%live),size()});
 std::vector<Obj>v(live);for(size_t i=0;i<live;i++){v[i]={nullptr,size(),(unsigned char)(i%251)};v[i].p=ap(v[i].n);if(!v[i].p)abort();fill(v[i]);}
 // Correctness replay with full payload validation, entirely outside timing.
 for(size_t i=0;i<4096;i++){auto op=trace[i];auto&o=v[op.slot];verify(o);fp(o.p);o={ap(op.size),op.size,(unsigned char)(i%251)};if(!o.p)abort();fill(o);}ownership(v);for(auto&o:v)verify(o);
 // Actual cross-thread handoff, using the receiving thread's own frg pool.
 std::thread remote([&]{for(auto&o:v){verify(o);fp(o.p);}});remote.join();for(auto&o:v){o.p=ap(o.n);if(!o.p)abort();}
 // Warm exact trace once. Burst changes free ordering by releasing 64 before refilling.
 auto replay=[&](){for(size_t i=0;i<count;){size_t batch=burst?std::min(size_t(64),count-i):1;for(size_t j=0;j<batch;j++)fp(v[trace[i+j].slot].p);for(size_t j=0;j<batch;j++){auto op=trace[i+j];auto&o=v[op.slot];o.p=ap(op.size);o.n=op.size;if(touch)memset(o.p,0x5a,std::min(size_t(64),o.n));}i+=batch;}};
 replay();puts("backend,mix,workload,live,touch,repeat,pairs,ns");for(unsigned rep=0;rep<5;rep++){auto t=std::chrono::steady_clock::now();replay();auto e=std::chrono::steady_clock::now();printf("%s,%s,%s,%zu,%d,%u,%zu,%.0f\n",frg?"accepted_frg":"host_glibc",geometric?"geometric":"uniform",burst?"burst64":"random_replace",live,touch,rep,count,std::chrono::duration<double,std::nano>(e-t).count());}
 ownership(v);for(auto&o:v){if(touch)for(size_t j=0;j<std::min(size_t(64),o.n);j++)if(((unsigned char*)o.p)[j]!=0x5a)abort();fill(o);verify(o);fp(o.p);}rusage usage{};getrusage(RUSAGE_SELF,&usage);fprintf(stderr,"PASS peak_frg_backing=%zu rss_kib=%ld\n",peak,usage.ru_maxrss);
}
