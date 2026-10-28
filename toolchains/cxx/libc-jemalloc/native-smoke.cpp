// Private native execution probe; never installs a public allocation facade.
#include <pthread.h>
#include <initializer_list>
#include <stdint.h>
#include <string.h>
#include <errno.h>
#include <retention-log.h>
#include "interface.h"
extern "C" {
void* aluminos_je_malloc(size_t);
void* aluminos_je_calloc(size_t,size_t);
void* aluminos_je_realloc(void*,size_t);
void aluminos_je_free(void*);
int aluminos_je_posix_memalign(void**,size_t,size_t);
size_t aluminos_je_malloc_usable_size(void*);
int aluminos_je_mallctl(const char*,void*,size_t*,void*,size_t);
size_t aluminos_je_backing_probe(unsigned);
void* aluminos_je_private_je_pages_map(void*,size_t,size_t,bool*);
void aluminos_je_private_je_pages_unmap(void*,size_t);
}
namespace {
bool bytes(void*p,size_t n,unsigned char c){for(size_t i=0;i<n;++i)if(static_cast<unsigned char*>(p)[i]!=c)return false;return true;}
struct Handoff{void*p;unsigned error;};
void* creator(void*arg){auto*h=static_cast<Handoff*>(arg);h->p=aluminos_je_malloc(8192);if(!h->p){h->error=1;return nullptr;}memset(h->p,0x39,8192);return nullptr;}
void* receiver(void*arg){auto*h=static_cast<Handoff*>(arg);if(!bytes(h->p,8192,0x39)){h->error=2;return nullptr;}aluminos_je_free(h->p);h->p=nullptr;return nullptr;}
// Exercise more simultaneous extents than the old mapping manifest admitted.
static void* extents[9000];
unsigned backing_pressure(){
 size_t before=aluminos_je_backing_probe(2),maps=aluminos_je_backing_probe(0);
 bool committed=false;
 if(aluminos_je_private_je_pages_map(reinterpret_cast<void*>(4096),4096,4096,&committed)||committed)return 30;
 for(unsigned i=0;i<9000;++i){committed=false;extents[i]=aluminos_je_private_je_pages_map(nullptr,4096,4096,&committed);if(!extents[i]||!committed||!bytes(extents[i],4096,0))return 31;memset(extents[i],i%251+1,4096);}
 if(aluminos_je_backing_probe(0)-maps>64)return 32;
 for(unsigned i=0;i<9000;i+=2){if(!bytes(extents[i],4096,i%251+1))return 33;aluminos_je_private_je_pages_unmap(extents[i],4096);extents[i]=nullptr;}
 for(unsigned i=0;i<9000;i+=2){committed=false;extents[i]=aluminos_je_private_je_pages_map(nullptr,4096,4096,&committed);if(!extents[i]||!committed||!bytes(extents[i],4096,0))return 34;memset(extents[i],i%251+1,4096);}
 for(unsigned i=0;i<9000;++i){if(!bytes(extents[i],4096,i%251+1))return 35;aluminos_je_private_je_pages_unmap(extents[i],4096);extents[i]=nullptr;}
 if(aluminos_je_backing_probe(2)!=before)return 36;
 AluminosRetention12::Log log("AluminOS-jemalloc BACKING PASS");log.field("extents",9000);log.field("maps",aluminos_je_backing_probe(0)-maps);log.field("bytes_after",aluminos_je_backing_probe(2));log.emit();return 0;
}
unsigned run(){
 AluminosRetention12::Log begin("AluminOS-jemalloc BEGIN");begin.emit();
 aluminos_je_free(nullptr);
 for(size_t n:{size_t(0),size_t(1),size_t(15),size_t(16),size_t(31),size_t(257),size_t(4095),size_t(4096),size_t(8192),size_t(32769),size_t(262145),size_t(2097153)}){
  void*p=aluminos_je_malloc(n);if(!p)return 1;if(reinterpret_cast<uintptr_t>(p)%16||aluminos_je_malloc_usable_size(p)<n)return 2;
  memset(p,0x5a,n);void*q=aluminos_je_realloc(p,n+513);if(!q){aluminos_je_free(p);return 3;}if(!bytes(q,n,0x5a))return 4;aluminos_je_free(q);
 }
 for(size_t a=16;a<=65536;a*=4){void*p=nullptr;if(aluminos_je_posix_memalign(&p,a,513)||!p||reinterpret_cast<uintptr_t>(p)%a)return 5;memset(p,0xc7,513);if(!bytes(p,513,0xc7))return 6;aluminos_je_free(p);}
 for(size_t n:{size_t(3007),size_t(8192),size_t(1048576)})for(unsigned i=0;i<3;++i){void*p=aluminos_je_malloc(n);if(!p)return 7;memset(p,0xc7,n);aluminos_je_free(p);p=aluminos_je_calloc(1,n);if(!p||!bytes(p,n,0))return 8;aluminos_je_free(p);}
 void*live[64]{};for(unsigned i=0;i<64;++i){live[i]=aluminos_je_malloc(64+i*37);if(!live[i])return 9;memset(live[i],i,64+i*37);for(unsigned j=0;j<i;++j)if(live[j]==live[i])return 10;}
 for(unsigned i=0;i<64;++i){if(!bytes(live[i],64+i*37,i))return 11;aluminos_je_free(live[i]);}
 void*p=aluminos_je_malloc(257);if(!p)return 12;memset(p,0x73,257);volatile size_t impossible=SIZE_MAX;errno=0;
 AluminosJemallocAllocator facade;
 if(facade.reallocate(p,impossible)!=nullptr||errno!=ENOMEM||!bytes(p,257,0x73))return 13;aluminos_je_free(p);
 for(unsigned i=0;i<4;++i){pthread_t t;Handoff h{};if(pthread_create(&t,nullptr,creator,&h)||pthread_join(t,nullptr)||h.error||!h.p)return 14;if(pthread_create(&t,nullptr,receiver,&h)||pthread_join(t,nullptr)||h.error||h.p)return 15;}
 if(aluminos_je_mallctl("thread.tcache.flush",nullptr,nullptr,nullptr,0))return 16;
 size_t released=aluminos_je_backing_probe(1);constexpr size_t large=64*1024*1024;
 p=aluminos_je_malloc(large);if(!p)return 17;memset(p,0x24,large);if(!bytes(p,large,0x24))return 18;size_t peak=aluminos_je_backing_probe(2);aluminos_je_free(p);
 size_t after=aluminos_je_backing_probe(2);
 if(aluminos_je_backing_probe(1)<=released||after>peak||peak-after<large)return 19;
 return backing_pressure();
}
}
extern "C" uint32_t aluminos_libc_jemalloc_smoke(){unsigned status=run();AluminosRetention12::Log log(status?"AluminOS-jemalloc FAIL":"AluminOS-jemalloc PASS");log.field("status",status);log.field("maps",aluminos_je_backing_probe(0));log.field("unmaps",aluminos_je_backing_probe(1));log.field("bytes",aluminos_je_backing_probe(2));log.emit();return status;}
