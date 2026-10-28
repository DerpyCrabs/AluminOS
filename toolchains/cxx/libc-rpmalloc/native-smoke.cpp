// Private allocator diagnostic, never a public malloc override.
#include <rpmalloc.h>
#include <pthread.h>
#include <stdint.h>
#include <string.h>
#include <retention-log.h>
extern "C" void aluminos_rpmalloc_ensure_ready();
extern "C" size_t aluminos_rpmalloc_probe(unsigned);
namespace {
bool bytes(void*p,size_t n,unsigned char value){for(size_t i=0;i<n;i++)if(static_cast<unsigned char*>(p)[i]!=value)return false;return true;}
struct Handoff {void*p;unsigned error;};
void* creator(void*arg){auto*h=static_cast<Handoff*>(arg);h->p=rpmalloc(8192);if(!h->p){h->error=1;return nullptr;}memset(h->p,0x39,8192);return nullptr;}
void* receiver(void*arg){auto*h=static_cast<Handoff*>(arg);if(!bytes(h->p,8192,0x39)){h->error=2;return nullptr;}rpfree(h->p);h->p=nullptr;return nullptr;}
uint32_t run(){
 aluminos_rpmalloc_ensure_ready();
 AluminosRetention12::Log begin("AluminOS-rpmalloc BEGIN");begin.field("page_size",rpmalloc_config()->page_size);begin.field("disable_decommit",rpmalloc_config()->disable_decommit);begin.emit();
 rpfree(nullptr);
 const size_t sizes[]={0,1,15,16,31,257,4095,4096,8192,32769,262145,2097153};
 for(size_t n:sizes){void*p=rpmalloc(n);if(!p)return 1;if(reinterpret_cast<uintptr_t>(p)%16||rpmalloc_usable_size(p)<n)return 2;memset(p,0x5a,n);void*q=rprealloc(p,n+513);if(!q){rpfree(p);return 3;}if(!bytes(q,n,0x5a))return 4;rpfree(q);}
 for(size_t alignment=16;alignment<=65536;alignment*=4){void*p=rpaligned_alloc(alignment,513);if(!p||reinterpret_cast<uintptr_t>(p)%alignment)return 5;memset(p,0xc7,513);if(!bytes(p,513,0xc7))return 6;rpfree(p);}
 const size_t zero_sizes[]={3007,8192,1024*1024};
 for(size_t n:zero_sizes)for(unsigned i=0;i<3;i++){void*p=rpmalloc(n);if(!p)return 7;memset(p,0xc7,n);rpfree(p);p=rpcalloc(1,n);if(!p||!bytes(p,n,0))return 8;rpfree(p);}
 void*live[64]{};for(unsigned i=0;i<64;i++){live[i]=rpmalloc(64+i*37);if(!live[i])return 9;memset(live[i],i,64+i*37);for(unsigned j=0;j<i;j++)if(live[j]==live[i])return 10;}
 for(unsigned i=0;i<64;i++){if(!bytes(live[i],64+i*37,i))return 11;rpfree(live[i]);}
 Handoff remote{rpmalloc(8192),0};if(!remote.p)return 12;memset(remote.p,0x39,8192);pthread_t t;
 if(pthread_create(&t,nullptr,receiver,&remote)||pthread_join(t,nullptr)||remote.error||remote.p)return 13;
 // Repeated owner exit, late foreign free, and released-heap reuse.
 for(unsigned i=0;i<4;i++){
  Handoff h{};size_t before=aluminos_rpmalloc_probe(3);
  if(pthread_create(&t,nullptr,creator,&h)||pthread_join(t,nullptr)||h.error||!h.p)return 14;
  if(aluminos_rpmalloc_probe(3)<=before)return 15;
  if(pthread_create(&t,nullptr,receiver,&h)||pthread_join(t,nullptr)||h.error||h.p)return 16;
 }
 size_t released=aluminos_rpmalloc_probe(1);constexpr size_t large=64*1024*1024;
 void*p=rpmalloc(large);if(!p)return 17;memset(p,0x24,large);if(!bytes(p,large,0x24))return 18;rpfree(p);
 if(aluminos_rpmalloc_probe(1)<=released)return 19;
 return 0;
}
}
extern "C" uint32_t aluminos_libc_rpmalloc_smoke(){
 uint32_t status=run();AluminosRetention12::Log log(status?"AluminOS-rpmalloc FAIL":"AluminOS-rpmalloc PASS");
 log.field("status",status);log.field("maps",aluminos_rpmalloc_probe(0));log.field("unmaps",aluminos_rpmalloc_probe(1));log.field("bytes",aluminos_rpmalloc_probe(2));log.field("thread_cleanups",aluminos_rpmalloc_probe(3));log.emit();return status;
}
