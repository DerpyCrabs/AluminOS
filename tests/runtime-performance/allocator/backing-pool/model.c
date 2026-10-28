/* Host service model for the exact native adapter, not native acceptance.
 * Run only on Sparks. Fake service owns exact aligned anonymous mappings;
 * tests exercise descriptor exhaustion/reuse, collisions and content recovery. */
#define _GNU_SOURCE
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>
#include <pthread.h>
#include <sys/mman.h>
#include <unistd.h>
#define PAGE 4096u
static const bool maps_coalesce=false, opt_retain=false;
typedef enum { thp_mode_not_supported } thp_mode_t;
static bool fail_maps;
static struct { void *p; size_t n; } leases[5000];
static size_t live_leases;
static int aluminos_libc_v1_AnonAllocateAligned(size_t n,size_t alignment,void **out) {
    if(fail_maps)return 12;
    size_t total=n+alignment;
    void *raw=mmap(NULL,total,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
    if(raw==MAP_FAILED)return 12;
    uintptr_t base=((uintptr_t)raw+alignment-1)&~(alignment-1);
    size_t prefix=base-(uintptr_t)raw,suffix=total-prefix-n;
    if(prefix)assert(!munmap(raw,prefix));
    if(suffix)assert(!munmap((void*)(base+n),suffix));
    unsigned i=0;while(i<5000&&leases[i].p)++i;assert(i<5000);
    leases[i].p=(void*)base;leases[i].n=n;++live_leases;*out=(void*)base;return 0;
}
static int aluminos_libc_v1_AnonFree(void *p,size_t n) {
    unsigned i=0;while(i<5000&&leases[i].p!=p)++i;
    assert(i<5000&&leases[i].n==n);assert(!munmap(p,n));leases[i].p=NULL;--live_leases;return 0;
}
static void aluminos_libc_v1_LibcPanic(void) { abort(); }
static int aluminos_libc_v1_Sysconf(int key,long *out) { assert(key==30);*out=PAGE;return 0; }
#include "native-pages.c"
static uint32_t rng=1234567;
static unsigned random_word(void) {rng^=rng<<13;rng^=rng>>17;rng^=rng<<5;return rng;}
static void *map_checked(size_t n,size_t align) {
    bool committed=false;void *p=pages_map(NULL,n,align,&committed);
    assert(p&&committed&&!((uintptr_t)p&(align-1)));return p;
}
int main(void) {
    assert(!pages_boot());
    bool commit=false;fail_maps=true;
    assert(!pages_map(NULL,PAGE,PAGE,&commit)&&!commit);fail_maps=false;
    /* Occupy every descriptor with an almost-full extent. The next request
     * must use the exact fallback; mixed-order release exercises hash chains. */
    static void *capacity[POOL_COUNT+1];
    for(unsigned i=0;i<POOL_COUNT+1;++i)capacity[i]=map_checked(POOL_BYTES-PAGE,PAGE);
    assert(live_leases==POOL_COUNT+1);
    for(unsigned i=0;i<POOL_COUNT+1;i+=2)pages_unmap(capacity[i],POOL_BYTES-PAGE);
    for(unsigned i=1;i<POOL_COUNT+1;i+=2)pages_unmap(capacity[i],POOL_BYTES-PAGE);
    assert(!live_leases);
    /* Full pools disappear from the allocation list and re-enter on free. */
    static void *small[9000];
    for(unsigned i=0;i<9000;++i){small[i]=map_checked(PAGE,PAGE);memset(small[i],0x6b,PAGE);}
    assert(live_leases==18);
    for(unsigned i=0;i<9000;i+=2)pages_unmap(small[i],PAGE);
    for(unsigned i=0;i<9000;i+=2){small[i]=map_checked(PAGE,PAGE);for(unsigned j=0;j<PAGE;++j)assert(!((unsigned char*)small[i])[j]);}
    for(unsigned i=1;i<9000;i+=2)for(unsigned j=0;j<PAGE;++j)assert(((unsigned char*)small[i])[j]==0x6b);
    for(unsigned i=0;i<9000;++i)pages_unmap(small[i],PAGE);
    assert(!live_leases);
    struct {void *p;size_t n;unsigned char tag;} slots[256]={0};
    for(unsigned step=0;step<30000;++step){
        unsigned i=random_word()%256;
        if(slots[i].p){
            for(size_t j=0;j<slots[i].n;++j)assert(((unsigned char*)slots[i].p)[j]==slots[i].tag);
            pages_unmap(slots[i].p,slots[i].n);slots[i].p=NULL;
        }else{
            size_t n=(1+random_word()%32)*PAGE,alignment=PAGE<<(random_word()%10);
            void *p=map_checked(n,alignment);
            for(size_t j=0;j<n;++j)assert(!((unsigned char*)p)[j]);
            slots[i].p=p;slots[i].n=n;slots[i].tag=(unsigned char)(i+1);memset(p,slots[i].tag,n);
        }
    }
    for(unsigned i=0;i<256;++i)if(slots[i].p)pages_unmap(slots[i].p,slots[i].n);
    assert(!live_leases);
    puts("PASS: capacity/fallback, descriptor reuse, full-pool transitions, 9000 extents, 30000 mixed content/alignment operations, exact backing recovery");
}
