/* Exercise upstream allocation against the exact native whole-owner contract. */
#include <assert.h>
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include "mimalloc/static.c"

struct owner { void *base; size_t bytes; };
static struct owner owners[128];
static pthread_mutex_t ledger = PTHREAD_MUTEX_INITIALIZER;
static size_t live, allocations;
static int reject_alloc;
int aluminos_libc_v1_AnonAllocateAligned(size_t n,size_t alignment,void **out) {
    if(reject_alloc)return ENOMEM;
    assert(n && n%4096==0 && alignment>=4096 && !(alignment&(alignment-1)));
    pthread_mutex_lock(&ledger);
    size_t slot=0;while(slot<128 && owners[slot].base)++slot;
    if(slot==128){pthread_mutex_unlock(&ledger);return ENOMEM;}
    size_t total=n+alignment;
    void *raw=mmap(NULL,total,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
    if(raw==MAP_FAILED){pthread_mutex_unlock(&ledger);return ENOMEM;}
    uintptr_t p=((uintptr_t)raw+alignment-1)&~(alignment-1);
    size_t prefix=p-(uintptr_t)raw,suffix=total-prefix-n;
    if(prefix)assert(!munmap(raw,prefix));
    if(suffix)assert(!munmap((void*)(p+n),suffix));
    owners[slot]=(struct owner){(void*)p,n};++live;++allocations;*out=(void*)p;
    pthread_mutex_unlock(&ledger);return 0;
}
int aluminos_libc_v1_AnonFree(void *p,size_t n) {
    pthread_mutex_lock(&ledger);
    size_t slot=0;while(slot<128 && owners[slot].base!=p)++slot;
    assert(slot<128 && owners[slot].bytes==n);
    assert(!munmap(p,n));owners[slot]=(struct owner){0};--live;
    pthread_mutex_unlock(&ledger);return 0;
}
void aluminos_libc_v1_LibcPanic(void){abort();}
static void *worker(void *p) {
    mi_free(p);
    for(int i=0;i<1000;++i){void *q=mi_malloc(17+i%257);assert(q);memset(q,0xa5,17+i%257);mi_free(q);}
    mi_thread_done();return NULL;
}
int main(void) {
    void *raw=(void*)1;bool large=true,zero=true,recommit=true;
    reject_alloc=1;
    assert(_mi_prim_alloc(NULL,65536,65536,false,false,&large,&zero,&raw)==ENOMEM);
    assert(!raw && !large && !zero);reject_alloc=0;
    assert(!_mi_prim_alloc(NULL,65536,65536,false,false,&large,&zero,&raw));
    assert(raw && zero && !large && !((uintptr_t)raw%65536));
    memset(raw,0x73,65536);
    assert(!_mi_prim_commit(raw,32768,&zero) && !zero);
    assert(!_mi_prim_commit((char*)raw+16384,32768,&zero) && !zero);
    assert(!_mi_prim_decommit(raw,65536,&recommit) && !recommit);
    assert(!_mi_prim_reset(raw,65536));
    assert(!_mi_prim_commit(raw,65536,&zero) && !zero);
    for(size_t i=0;i<65536;++i)assert(((unsigned char*)raw)[i]==0x73);
    assert(_mi_prim_protect(raw,65536,true)==ENOSYS);
    assert(!_mi_prim_free(raw,65536) && live==0);
    mi_option_set(mi_option_destroy_on_exit,1);
    _mi_auto_process_init();
    for(int pass=0;pass<3;++pass){
        unsigned char *p=mi_malloc(413117);assert(p);memset(p,0x5a,413117);
        p=mi_realloc(p,900000);assert(p);
        for(size_t i=0;i<413117;++i)assert(p[i]==0x5a);
        pthread_t t;assert(!pthread_create(&t,NULL,worker,p));assert(!pthread_join(t,NULL));
        unsigned char *zero=mi_calloc(413117,1);assert(zero);
        for(size_t i=0;i<413117;++i)assert(!zero[i]);mi_free(zero);
        void *aligned=mi_malloc_aligned(123456,65536);assert(aligned && !((uintptr_t)aligned%65536));mi_free(aligned);
        mi_collect(true);
    }
    assert(allocations && live);
    _mi_auto_process_done();
    assert(live==0);
}
