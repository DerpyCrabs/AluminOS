/* Actual allocator objects; bounded typed host backing, never a public malloc override. */
#define _GNU_SOURCE
#include <aluminos/runtime-v1.h>
#include <rpmalloc.h>
#include <assert.h>
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#define PAGE 4096
#define SPAN (256UL*1024*1024)
#define LIMIT (16UL*1024*1024)
struct region {void* p;size_t size,committed;unsigned char pages[SPAN/PAGE/8];};
static struct region regions[32];
static size_t live,peak,total,reserved,eager,commits,releases,failures,largest_eager;
static int deny_commit;
extern void aluminos_rpmalloc_ensure_ready(void);
extern void* public_allocate(size_t);
extern void* public_reallocate(void*,size_t);
extern void public_free(void*);
extern size_t aluminos_rpmalloc_probe(unsigned);
/* Host TLS storage implementing the production mlibc errno symbol. */
_Thread_local int __mlibc_errno;
int aluminos_rpmalloc_key_create(pthread_key_t*k,void(*d)(void*)){return pthread_key_create(k,d);}
int aluminos_rpmalloc_key_delete(pthread_key_t k){return pthread_key_delete(k);}
int aluminos_rpmalloc_key_set(pthread_key_t k,const void*p){return pthread_setspecific(k,p);}
void aluminos_libc_v1_LibcPanic(void){fputs("unexpected native panic\n",stderr);abort();}
pid_t aluminos_libc_v1_GetPid(void){return getpid();}
int aluminos_libc_v1_Sysconf(int n,long*out){assert(n==30);*out=PAGE;return 0;}
int aluminos_libc_v1_ClockGet(int id,time_t*s,long*n){struct timespec t;if(clock_gettime(id,&t))return errno;*s=t.tv_sec;*n=t.tv_nsec;return 0;}
void aluminos_libc_v1_Yield(void){sched_yield();}
static struct region* containing(void*p,size_t size){
 for(size_t i=0;i<32;i++)if(regions[i].p&&(uintptr_t)p>=(uintptr_t)regions[i].p&&size<=regions[i].size&&
   (uintptr_t)p-(uintptr_t)regions[i].p<=regions[i].size-size)return &regions[i];
 return 0;
}
static int map(size_t size,size_t alignment,void**out,int committed){
 assert(size&&size%PAGE==0&&alignment>=PAGE&&(alignment&(alignment-1))==0);
 *out=0;if(committed){if(size>largest_eager)largest_eager=size;if(size>LIMIT-live){++failures;return ENOMEM;}}
 struct region*r=0;for(size_t i=0;i<32;i++)if(!regions[i].p){r=&regions[i];break;}assert(r&&size<=SPAN);
 void*raw=mmap(0,size+alignment,PROT_NONE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);assert(raw!=MAP_FAILED);
 uintptr_t begin=((uintptr_t)raw+alignment-1)&~(alignment-1);
 size_t prefix=begin-(uintptr_t)raw,suffix=alignment-prefix;
 if(prefix)assert(!munmap(raw,prefix));if(suffix)assert(!munmap((void*)(begin+size),suffix));
 r->p=(void*)begin;r->size=size;r->committed=0;memset(r->pages,0,sizeof(r->pages));reserved+=size;
 if(committed){assert(!mprotect(r->p,size,PROT_READ|PROT_WRITE));r->committed=size;memset(r->pages,255,size/PAGE/8);live+=size;total+=size;eager+=size;if(live>peak)peak=live;}
 *out=r->p;return 0;
}
int aluminos_libc_v1_AnonReserve(size_t s,size_t a,void**p){return map(s,a,p,0);}
int aluminos_libc_v1_AnonAllocateAligned(size_t s,size_t a,void**p){return map(s,a,p,1);}
int aluminos_libc_v1_AnonCommit(void*p,size_t size){
 assert((uintptr_t)p%PAGE==0&&size&&size%PAGE==0);struct region*r=containing(p,size);assert(r);
 size_t first=((uintptr_t)p-(uintptr_t)r->p)/PAGE,count=size/PAGE;
 for(size_t i=first;i<first+count;i++)assert(!(r->pages[i/8]&(1U<<(i%8))));
 if(deny_commit||size>LIMIT-live){++failures;fprintf(stderr,"commit refused size=%zu live=%zu deny=%d\n",size,live,deny_commit);return ENOMEM;}
 assert(!mprotect(p,size,PROT_READ|PROT_WRITE));for(size_t i=first;i<first+count;i++)r->pages[i/8]|=1U<<(i%8);
 r->committed+=size;live+=size;total+=size;++commits;if(live>peak)peak=live;return 0;
}
static int release(void*p,size_t size){struct region*r=containing(p,size);assert(r&&r->p==p&&r->size==size);assert(!munmap(p,size));live-=r->committed;r->p=0;++releases;return 0;}
int aluminos_libc_v1_AnonRelease(void*p,size_t size){return release(p,size);}
int aluminos_libc_v1_AnonFree(void*p,size_t size){return release(p,size);}
static void content(void*p,size_t size,unsigned char byte){for(size_t i=0;i<size;i++)assert(((unsigned char*)p)[i]==byte);}
static void* worker(void*ignored){(void)ignored;void*p=public_allocate(257);assert(p);memset(p,0x61,257);return p;}
int main(int argc,char**argv){
 assert(argc==2);int reserve=strcmp(argv[1],"eager")!=0;__mlibc_errno=EDOM;aluminos_rpmalloc_ensure_ready();assert(__mlibc_errno==EDOM);
 void*p=public_allocate(1024);
 if(!reserve){assert(!p&&__mlibc_errno==ENOMEM&&largest_eager==SPAN&&failures);printf("{\"policy\":\"eager\",\"rejected_span_bytes\":%zu,\"limit\":%lu}\n",largest_eager,LIMIT);return 0;}
 assert(p&&reserved>=SPAN&&eager==0&&live<LIMIT);memset(p,0x5a,1024);
 if(!strcmp(argv[1],"reserve-retry")) {
  void*held[128];size_t count=0,before=total,probe=aluminos_rpmalloc_probe(4),calls=commits;
  deny_commit=1;__mlibc_errno=EDOM;
  while(count<128&&(held[count]=public_allocate(1024)))++count;
  assert(count>0&&count<128&&__mlibc_errno==ENOMEM&&total==before&&aluminos_rpmalloc_probe(4)==probe);content(p,1024,0x5a);
  deny_commit=0;void*retry=public_allocate(1024);assert(retry&&commits==calls+1);content(p,1024,0x5a);public_free(retry);
  for(size_t i=0;i<count;i++)public_free(held[i]);
  before=total;probe=aluminos_rpmalloc_probe(4);size_t released=releases;
  deny_commit=1;__mlibc_errno=EDOM;retry=public_reallocate(p,200000);
  assert(!retry&&__mlibc_errno==ENOMEM&&total==before&&aluminos_rpmalloc_probe(4)==probe&&releases>released);content(p,1024,0x5a);
  deny_commit=0;retry=public_reallocate(p,200000);assert(retry);content(retry,1024,0x5a);public_free(retry);
  assert(total==aluminos_rpmalloc_probe(4)&&peak<LIMIT);
  printf("{\"policy\":\"reserve-retry\",\"same_page_retry\":true,\"fresh_span_retry\":true,\"held_blocks\":%zu,\"peak_committed\":%zu}\n",count,peak);return 0;
 }

 void*items[512];for(size_t i=0;i<512;i++){size_t n=32+i*13;items[i]=rpmalloc(n);assert(items[i]);memset(items[i],(unsigned char)i,n);}
 for(size_t i=0;i<512;i++){content(items[i],32+i*13,(unsigned char)i);rpfree(items[i]);}
 for(size_t alignment=16;alignment<=65536;alignment*=4){void*q=rpaligned_alloc(alignment,513);assert(q&&(uintptr_t)q%alignment==0);memset(q,0xc7,513);content(q,513,0xc7);rpfree(q);}
 for(size_t i=0;i<4;i++){void*q=rpmalloc(4096);assert(q);memset(q,0xce,4096);rpfree(q);q=rpcalloc(1,4096);assert(q);content(q,4096,0);rpfree(q);}
 size_t cleanups=aluminos_rpmalloc_probe(3);pthread_t thread;void*remote=0;
 assert(!pthread_create(&thread,0,worker,0)&&!pthread_join(thread,&remote));assert(remote);content(remote,257,0x61);public_free(remote);assert(aluminos_rpmalloc_probe(3)>cleanups);
 size_t before_total=total,before_probe=aluminos_rpmalloc_probe(4),before_failures=failures,before_releases=releases;
 deny_commit=1;__mlibc_errno=EDOM;void*q=public_reallocate(p,32UL*1024*1024);assert(!q&&__mlibc_errno==ENOMEM&&failures>before_failures);content(p,1024,0x5a);
 assert(total==before_total&&aluminos_rpmalloc_probe(4)==before_probe&&releases>before_releases);deny_commit=0;
 q=public_reallocate(p,8192);assert(q);content(q,1024,0x5a);public_free(q);
 __mlibc_errno=EDOM;void*large=public_allocate(1024*1024);assert(!large&&__mlibc_errno==ENOMEM);
 assert(aluminos_rpmalloc_probe(4)==total&&aluminos_rpmalloc_probe(5)==commits&&peak<=LIMIT&&peak<SPAN);
 printf("{\"policy\":\"reserve\",\"reserved_bytes\":%zu,\"peak_committed\":%zu,\"successful_commit_bytes\":%zu,\"commits\":%zu,\"failures\":%zu,\"releases\":%zu,\"preservation\":true,\"accounting\":true}\n",reserved,peak,total,commits,failures,releases);
}
