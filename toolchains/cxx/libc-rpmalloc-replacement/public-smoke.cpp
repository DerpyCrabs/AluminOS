#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <errno.h>
#include <pthread.h>
#include <mlibc/allocator.hpp>
#include <retention-log.h>
extern "C" size_t aluminos_rpmalloc_probe(unsigned);
namespace {
void* (*volatile allocate)(size_t)=malloc;
void* (*volatile resize)(void*,size_t)=realloc;
void* (*volatile zeroed)(size_t,size_t)=calloc;
int (*volatile aligned)(void**,size_t,size_t)=posix_memalign;
void (*volatile release)(void*)=free;
bool content(void*p,size_t n,unsigned char c){for(size_t i=0;i<n;i++)if(static_cast<unsigned char*>(p)[i]!=c)return false;return true;}
struct Hand {void*p;unsigned error;};
void* create(void*arg){auto&h=*static_cast<Hand*>(arg);h.p=allocate(8192);if(!h.p){h.error=1;return nullptr;}memset(h.p,0x39,8192);return nullptr;}
void* consume(void*arg){auto&h=*static_cast<Hand*>(arg);if(!content(h.p,8192,0x39)){h.error=2;return nullptr;}release(h.p);h.p=nullptr;return nullptr;}
void stage(unsigned id,size_t alignment=0,size_t size=0){AluminosRetention12::Log log("AluminOS-rpmalloc PUBLIC STAGE");log.field("id",id);log.field("alignment",alignment);log.field("size",size);log.emit();}
uint32_t run(){
 stage(1);
 errno=EDOM;void*p=allocate(64);if(!p||errno!=EDOM)return 1;memset(p,0x5a,64);
 stage(2);errno=EDOM;if(resize(p,SIZE_MAX)||errno!=ENOMEM||!content(p,64,0x5a))return 2;
 stage(3);errno=EDOM;if(resize(p,PTRDIFF_MAX)||errno!=ENOMEM||!content(p,64,0x5a))return 3;
 stage(4);void*q=resize(p,8192);if(!q||!content(q,64,0x5a))return 4;p=resize(q,32);if(!p||!content(p,32,0x5a))return 5;
 errno=EDOM;release(p);if(errno!=EDOM)return 6;release(nullptr);
 errno=EDOM;if(allocate(SIZE_MAX)||errno!=ENOMEM)return 7;
 errno=EDOM;if(zeroed(SIZE_MAX,2)||errno!=ENOMEM)return 8;
 void*sentinel=reinterpret_cast<void*>(uintptr_t(17));errno=EDOM;
 if(aligned(&sentinel,3,64)!=EINVAL||sentinel!=reinterpret_cast<void*>(uintptr_t(17))||errno!=EDOM)return 9;
 const size_t aligns[]={16,4096,262144,1048576,134217728,268435456,536870912};
 const size_t lengths[]={0,513};
 for(size_t alignment:aligns)for(size_t n:lengths){
  stage(10,alignment,n);p=nullptr;if(aligned(&p,alignment,n)||!p||reinterpret_cast<uintptr_t>(p)%alignment)return 10;
  stage(11,alignment,n);if(getAllocator().get_size(p)<n)return 11;
  memset(p,0xc7,n);
  errno=EDOM;if(resize(p,SIZE_MAX)||errno!=ENOMEM||!content(p,n,0xc7))return 12;
  stage(13,alignment,n);q=resize(p,8192);if(!q||!content(q,n,0xc7))return 13;release(q);
  stage(14,alignment,n);p=nullptr;if(aligned(&p,alignment,n)||!p)return 14;errno=EDOM;release(p);if(errno!=EDOM)return 15;
 }
 stage(16);for(unsigned i=0;i<3;i++){p=allocate(8192);if(!p)return 16;memset(p,0xad,8192);release(p);p=zeroed(128,64);if(!p||!content(p,8192,0))return 17;release(p);}
 p=resize(nullptr,0);if(!p)return 18;release(p);
 stage(19);Hand h{};pthread_t t;size_t before=aluminos_rpmalloc_probe(3);
 if(pthread_create(&t,nullptr,create,&h)||pthread_join(t,nullptr)||h.error||!h.p)return 19;
 if(aluminos_rpmalloc_probe(3)<=before)return 20;
 if(pthread_create(&t,nullptr,consume,&h)||pthread_join(t,nullptr)||h.error||h.p)return 21;
 return 0;
}
}
extern "C" uint32_t aluminos_rpmalloc_public_smoke(){
 auto status=run();AluminosRetention12::Log log(status?"AluminOS-rpmalloc PUBLIC FAIL":"AluminOS-rpmalloc PUBLIC PASS");log.field("status",status);log.field("maps",aluminos_rpmalloc_probe(0));log.field("unmaps",aluminos_rpmalloc_probe(1));log.field("bytes",aluminos_rpmalloc_probe(2));log.field("cleanups",aluminos_rpmalloc_probe(3));log.emit();return status;
}
