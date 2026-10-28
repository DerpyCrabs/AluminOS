// Opt-in foreground diagnostic. No public malloc override.
#include <mimalloc.h>
#include <aluminos/runtime-v1.h>
#include <pthread.h>
#include <sys/mman.h>
#include <stdint.h>
#include <string.h>
#include <time.h>
#include <errno.h>
#include <retention-log.h>
extern "C" void _mi_auto_process_init(void);
extern "C" size_t aluminos_mimalloc_probe(unsigned);
extern "C" int _mi_prim_alloc(void*,size_t,size_t,bool,bool,bool*,bool*,void**);
extern "C" int _mi_prim_free(void*,size_t);
extern "C" size_t aluminos_mimalloc_maps(void),aluminos_mimalloc_unmaps(void),aluminos_mimalloc_bytes(void),aluminos_mimalloc_thread_cleanups(void);
namespace {
struct Handoff{void*p;unsigned error;};
bool contents(void*p,size_t n,unsigned char c){for(size_t j=0;j<n;j++)if(static_cast<unsigned char*>(p)[j]!=c)return false;return true;}
void* creator(void*arg){auto*h=static_cast<Handoff*>(arg);h->p=mi_malloc(8192);if(!h->p){h->error=1;return nullptr;}memset(h->p,0x39,8192);return nullptr;}
void* receiver(void*arg){auto*h=static_cast<Handoff*>(arg);if(!contents(h->p,8192,0x39)){h->error=2;return nullptr;}mi_free(h->p);h->p=nullptr;return nullptr;}
uint32_t fresh_zero(){
 long page=0;if(aluminos_libc_v1_Sysconf(30,&page)||page<=0)return 38;
 constexpr size_t bytes=256*1024;
 const size_t alignments[]={static_cast<size_t>(page),256*1024};
 for(size_t alignment:alignments){
  // Scan every byte of a multi-page lease, not just endpoints.
  if(!alignment||(alignment&(alignment-1))||!bytes||bytes%static_cast<size_t>(page))return 39;
  for(unsigned round=0;round<3;round++){
   bool large=true,zero=false;void*p=nullptr;
   if(_mi_prim_alloc(nullptr,bytes,alignment,true,false,&large,&zero,&p))return 40;
   uint32_t status=0;
   if(!p||reinterpret_cast<uintptr_t>(p)%alignment||large||!zero)status=41;
   else if(!contents(p,bytes,0))status=42;
   if(!status){memset(p,0xa5,bytes);if(!contents(p,bytes,0xa5))status=43;}
   if(_mi_prim_free(p,bytes))return 44;
   if(status)return status;
  }
 }
 // Each rejection must reset every allocation output before returning.
 for(unsigned kind=0;kind<3;kind++){
  bool large=true,zero=true;void*p=reinterpret_cast<void*>(uintptr_t(1));
  size_t bytes=kind==1?0:static_cast<size_t>(page);
  size_t alignment=kind==2?static_cast<size_t>(page)*3:static_cast<size_t>(page);
  int error=_mi_prim_alloc(nullptr,bytes,alignment,kind!=0,false,&large,&zero,&p);
  if(error!=(kind==0?ENOTSUP:EINVAL)||p||large||zero)return 45;
 }
 AluminosRetention12::Log pass("AluminOS-libc-mimalloc FRESH-ZERO PASS");pass.field("rounds",3);pass.field("bytes",bytes);pass.field("page_alignment",alignments[0]);pass.field("large_alignment",alignments[1]);pass.emit();return 0;
}
uint32_t dirty_calloc(){
 const size_t sizes[]={31*97,8192,1024*1024};
 for(size_t bytes:sizes)for(unsigned round=0;round<3;round++){
  void*p=mi_malloc(bytes);if(!p)return 46;
  memset(p,0xc7,bytes);if(!contents(p,bytes,0xc7)){mi_free(p);return 47;}mi_free(p);
  p=mi_calloc(1,bytes);if(!p)return 48;
  bool zero=contents(p,bytes,0);mi_free(p);if(!zero)return 49;
 }
 return 0;
}
uint32_t large_view(){
 constexpr size_t bytes=64*1024*1024;long page=0;
 if(aluminos_libc_v1_Sysconf(30,&page)||page<=0||bytes%static_cast<size_t>(page))return 30;
 const size_t stride=static_cast<size_t>(page);
 void*base=mmap(nullptr,bytes,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
 if(base==MAP_FAILED)return 31;
 auto*p=static_cast<volatile unsigned char*>(base);
 auto cleanup=[&](uint32_t status){return munmap(base,bytes)?uint32_t(37):status;};
 // Both sides of every page boundary are exercised, with distinct page tags.
 for(size_t offset=0;offset<bytes;offset+=stride){unsigned char tag=(offset/stride)%251;p[offset]=tag;p[offset+stride-1]=tag;}
 for(size_t offset=0;offset<bytes;offset+=stride){unsigned char tag=(offset/stride)%251;if(p[offset]!=tag||p[offset+stride-1]!=tag)return cleanup(32);}
 if(mprotect(base,bytes,PROT_READ))return cleanup(33);
 for(size_t offset=0;offset<bytes;offset+=stride){unsigned char tag=(offset/stride)%251;if(p[offset]!=tag||p[offset+stride-1]!=tag)return cleanup(34);}
 if(mprotect(base,bytes,PROT_READ|PROT_WRITE))return cleanup(35);
 for(size_t offset=0;offset<bytes;offset+=stride){unsigned char tag=255-((offset/stride)%251);p[offset]=tag;p[offset+stride-1]=tag;}
 for(size_t offset=0;offset<bytes;offset+=stride){unsigned char tag=255-((offset/stride)%251);if(p[offset]!=tag||p[offset+stride-1]!=tag)return cleanup(36);}
 if(munmap(base,bytes))return 37;
 AluminosRetention12::Log pass("AluminOS-libc-mimalloc LARGE-VIEW PASS");pass.field("bytes",bytes);pass.field("pages",bytes/stride);pass.field("page_size",stride);pass.emit();return 0;
}
bool now(uint64_t&n){timespec t{};if(clock_gettime(CLOCK_MONOTONIC,&t))return false;n=uint64_t(t.tv_sec)*1000000000+t.tv_nsec;return true;}
}
static uint32_t run(){
 (void)aluminos_libc_v1_GetPid();
 _mi_auto_process_init();mi_thread_init();
 AluminosRetention12::Log begin("AluminOS-libc-mimalloc BEGIN");begin.field("version",mi_version());begin.emit();
 AluminosRetention12::Log options("AluminOS-libc-mimalloc OPTIONS");options.field("eager",mi_option_get(mi_option_eager_commit));options.field("eager_delay",mi_option_get(mi_option_eager_commit_delay));options.field("arena_reserve",mi_option_get(mi_option_arena_reserve));options.field("purge_delay",static_cast<uint64_t>(mi_option_get(mi_option_purge_delay)));options.field("disallow_os",mi_option_get(mi_option_disallow_os_alloc));options.emit();
 AluminosRetention12::Log heap_state("AluminOS-libc-mimalloc HEAP");const char*heap_names[]={"heap","heap_tid","current_tid","main_heap","main_tid","process_init","heap_init"};for(unsigned i=0;i<7;i++)heap_state.field(heap_names[i],aluminos_mimalloc_probe(10+i));heap_state.emit();
 if(uint32_t status=fresh_zero())return status;
 if(uint32_t status=dirty_calloc())return status;
 void*p=mi_malloc(257);if(!p)return 1;memset(p,0x5a,257);
 void*q=mi_realloc(p,8192);if(!q){mi_free(p);return 2;}if(!contents(q,257,0x5a)){mi_free(q);return 3;}mi_free(q);
 p=mi_calloc(31,97);if(!p)return 4;if(!contents(p,31*97,0)){mi_free(p);return 5;}mi_free(p);
 for(size_t alignment=16;alignment<=65536;alignment*=4){p=mi_malloc_aligned(513,alignment);if(!p)return 6;if(reinterpret_cast<uintptr_t>(p)%alignment){mi_free(p);return 7;}memset(p,0xc7,513);if(!contents(p,513,0xc7)){mi_free(p);return 8;}mi_free(p);}
 void*live[64]{};for(unsigned i=0;i<64;i++){live[i]=mi_malloc(64+i*37);if(!live[i]){for(unsigned j=0;j<i;j++)mi_free(live[j]);return 9;}memset(live[i],i,64+i*37);for(unsigned j=0;j<i;j++)if(live[j]==live[i])return 10;}
 for(unsigned i=0;i<64;i++){if(!contents(live[i],64+i*37,i))return 11;mi_free(live[i]);}
 // A live main-thread allocation is released by another thread first.
 Handoff remote{};remote.p=mi_malloc(8192);if(!remote.p)return 26;memset(remote.p,0x39,8192);
 pthread_t remote_thread;if(pthread_create(&remote_thread,nullptr,receiver,&remote)){mi_free(remote.p);return 27;}
 if(pthread_join(remote_thread,nullptr)||remote.error||remote.p)return 28;
 // Creator exits normally: mlibc pthread-key destructor must abandon its heap.
 size_t cleaned=aluminos_mimalloc_thread_cleanups();Handoff hand{};pthread_t a,b;
 if(pthread_create(&a,nullptr,creator,&hand))return 12;
 if(pthread_join(a,nullptr))return 13;
 if(hand.error||!hand.p)return 14;
 if(aluminos_mimalloc_thread_cleanups()<=cleaned)return 15;
 if(pthread_create(&b,nullptr,receiver,&hand))return 16;
 if(pthread_join(b,nullptr)||hand.error||hand.p)return 17;
 // Isolated heap release and a large direct OS allocation force observable leases.
 size_t released=aluminos_mimalloc_unmaps();mi_heap_t*heap=mi_heap_new();if(!heap)return 18;
 p=mi_heap_malloc(heap,128*1024*1024);if(!p){mi_heap_delete(heap);return 19;}memset(p,0x24,128*1024*1024);
 if(!contents(p,128*1024*1024,0x24)){mi_free(p);mi_heap_delete(heap);return 20;}
 mi_free(p);mi_heap_collect(heap,true);mi_heap_delete(heap);mi_collect(true);
 if(aluminos_mimalloc_unmaps()<=released)return 21;
 if(uint32_t status=large_view())return status;
 uint64_t start,end;if(!now(start))return 22;
 for(unsigned i=0;i<4096;i++){p=mi_malloc(64+(i%16)*64);if(!p)return 23;memset(p,i,64+(i%16)*64);if(!contents(p,64+(i%16)*64,static_cast<unsigned char>(i))){mi_free(p);return 24;}mi_free(p);}
 if(!now(end))return 25;mi_collect(true);
 AluminosRetention12::Log done("AluminOS-libc-mimalloc PASS");done.field("pairs",4096);done.field("ns",end-start);done.field("maps",aluminos_mimalloc_maps());done.field("unmaps",aluminos_mimalloc_unmaps());done.field("bytes",aluminos_mimalloc_bytes());done.field("thread_cleanups",aluminos_mimalloc_thread_cleanups());done.emit();return 0;
}

extern "C" uint32_t aluminos_libc_mimalloc_smoke(){
 uint32_t status=run();
 if(status){AluminosRetention12::Log fail("AluminOS-libc-mimalloc FAIL");fail.field("status",status);fail.field("maps",aluminos_mimalloc_maps());fail.field("unmaps",aluminos_mimalloc_unmaps());fail.field("bytes",aluminos_mimalloc_bytes());fail.field("thread_cleanups",aluminos_mimalloc_thread_cleanups());fail.emit();
 AluminosRetention12::Log raw("AluminOS-libc-mimalloc RAW");const char*names[]={"attempts","size","alignment","commit","error","unsupported","mem_init","backend_attempts","backend_error","unsupported_mask"};for(unsigned i=0;i<10;i++)raw.field(names[i],aluminos_mimalloc_probe(i));raw.emit();}
 return status;
}
