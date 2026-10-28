/* Native extent backing. Small extents share affine 2 MiB owned leases.
 * Only the last returned extent permits releasing the whole backing lease.
 * Jemalloc still sees exact, zeroed extents and cannot split/merge them. */
#include "jemalloc/internal/jemalloc_preamble.h"
#include "jemalloc/internal/jemalloc_internal_includes.h"
#include "jemalloc/internal/pages.h"
#include <aluminos/runtime-v1.h>
#include <stdatomic.h>

#ifdef ALUMINOS_JEMALLOC_BACKING_PROBE
static _Atomic(size_t) native_maps, native_unmaps, native_bytes;
#define COUNT_ADD(c,n) atomic_fetch_add_explicit(&(c),(n),memory_order_relaxed)
#define COUNT_SUB(c,n) atomic_fetch_sub_explicit(&(c),(n),memory_order_relaxed)
size_t aluminos_je_backing_probe(unsigned field) {
    switch(field) {
    case 0: return atomic_load_explicit(&native_maps,memory_order_relaxed);
    case 1: return atomic_load_explicit(&native_unmaps,memory_order_relaxed);
    case 2: return atomic_load_explicit(&native_bytes,memory_order_relaxed);
    default: return 0;
    }
}
#else
#define COUNT_ADD(c,n) ((void)0)
#define COUNT_SUB(c,n) ((void)0)
#endif

#define POOL_PAGES 512u
#define POOL_BYTES (POOL_PAGES * PAGE)
#define POOL_COUNT 4096u
struct native_pool {
    void *base;
    uint64_t used[POOL_PAGES / 64];
    uint64_t dirty[POOL_PAGES / 64];
    uint16_t lengths[POOL_PAGES];
    unsigned free_pages;
    unsigned available_prev, available_next, hash_next;
};
static struct native_pool pools[POOL_COUNT];
/* Links use slot+1: zero-initialized storage needs no eager constructor.
 * Only non-full pools participate in allocation searches. Retired descriptors
 * form a free list; the address index contains only live backing leases. */
static unsigned available_head, recycled_head, next_unused;
static unsigned address_buckets[POOL_COUNT];
static unsigned address_bucket(uintptr_t address) {
    uint64_t page = address / POOL_BYTES;
    return (unsigned)((page * UINT64_C(11400714819323198485)) >> 52);
}
static void available_insert(unsigned id) {
    struct native_pool *pool = &pools[id-1];
    pool->available_prev = 0;
    pool->available_next = available_head;
    if (available_head) pools[available_head-1].available_prev = id;
    available_head = id;
}
static void available_remove(unsigned id) {
    struct native_pool *pool = &pools[id-1];
    if (pool->available_prev)
        pools[pool->available_prev-1].available_next = pool->available_next;
    else available_head = pool->available_next;
    if (pool->available_next)
        pools[pool->available_next-1].available_prev = pool->available_prev;
    pool->available_prev = pool->available_next = 0;
}
static pthread_mutex_t pool_lock = PTHREAD_MUTEX_INITIALIZER;

static void *owned_map(size_t n,size_t alignment) {
    void *p=NULL;
    if(aluminos_libc_v1_AnonAllocateAligned(n,alignment,&p))return NULL;
    COUNT_ADD(native_maps,1);COUNT_ADD(native_bytes,n);
    return p;
}
static void owned_free(void *p,size_t n) {
    if(aluminos_libc_v1_AnonFree(p,n))aluminos_libc_v1_LibcPanic();
    COUNT_ADD(native_unmaps,1);COUNT_SUB(native_bytes,n);
}
static uint64_t range_mask(unsigned first,unsigned count) {
    return count==64 ? UINT64_MAX : ((UINT64_C(1)<<count)-1)<<first;
}
/* Range walkers never shift by 64 and never address outside this pool. */
static bool overlaps(const uint64_t *bits,unsigned start,unsigned n) {
    while(n){unsigned take=64-(start%64);if(take>n)take=n;
        if(bits[start/64]&range_mask(start%64,take))return true;
        start+=take;n-=take;
    }return false;
}
static void change_bits(uint64_t *bits,unsigned start,unsigned n,bool set) {
    while(n){unsigned take=64-(start%64);if(take>n)take=n;
        uint64_t mask=range_mask(start%64,take);
        if(set)bits[start/64]|=mask;else bits[start/64]&=~mask;
        start+=take;n-=take;
    }
}
static void *take_extent(struct native_pool *pool,unsigned n,unsigned alignment) {
    if(!pool->base || pool->free_pages<n)return NULL;
    for(unsigned start=0;start<=POOL_PAGES-n;start+=alignment){
        if(overlaps(pool->used,start,n))continue;
        void *p=(char*)pool->base+start*PAGE;
        /* New backing is already zero. Reused bytes must be cleared before
         * extent_alloc_mmap is allowed to report its zero guarantee. */
        if(overlaps(pool->dirty,start,n))memset(p,0,n*PAGE);
        change_bits(pool->used,start,n,true);change_bits(pool->dirty,start,n,true);
        pool->lengths[start]=(uint16_t)n;pool->free_pages-=n;
        return p;
    }return NULL;
}

const char *thp_mode_names[] = {"default", "always", "never", "not supported"};
thp_mode_t opt_thp = thp_mode_not_supported;
thp_mode_t init_system_thp_mode = thp_mode_not_supported;
void *pages_map(void *addr,size_t size,size_t alignment,bool *commit) {
    if(addr || !size || size%PAGE || alignment<PAGE || (alignment&(alignment-1)))return NULL;
    void *p=NULL;
    if(size<POOL_BYTES && alignment<=POOL_BYTES){
        pthread_mutex_lock(&pool_lock);
        for (unsigned id=available_head; id; id=pools[id-1].available_next) {
            struct native_pool *pool=&pools[id-1];
            p=take_extent(pool,(unsigned)(size/PAGE),(unsigned)(alignment/PAGE));
            if (p) {
                available_remove(id);
                if (pool->free_pages) available_insert(id);
                break;
            }
        }
        if (!p && (recycled_head || next_unused<POOL_COUNT)) {
            void *base=owned_map(POOL_BYTES,POOL_BYTES);
            if (base) {
                unsigned id;
                if (recycled_head) {
                    id=recycled_head;
                    recycled_head=pools[id-1].available_next;
                } else id=++next_unused;
                struct native_pool *pool=&pools[id-1];
                memset(pool,0,sizeof(*pool));
                pool->base=base;pool->free_pages=POOL_PAGES;
                unsigned bucket=address_bucket((uintptr_t)base);
                pool->hash_next=address_buckets[bucket];address_buckets[bucket]=id;
                p=take_extent(pool,(unsigned)(size/PAGE),(unsigned)(alignment/PAGE));
                if (!p) aluminos_libc_v1_LibcPanic();
                available_insert(id); /* A newly pooled extent is < POOL_BYTES. */
            }
        }
        pthread_mutex_unlock(&pool_lock);
    }
    /* Large/high-alignment requests and pool-admission failure retain the
     * exact original owned-allocation path, including normal OOM behavior. */
    if(!p)p=owned_map(size,alignment);
    if(p)*commit=true;
    return p;
}
void pages_unmap(void *p,size_t size) {
    uintptr_t address=(uintptr_t)p;
    pthread_mutex_lock(&pool_lock);
    unsigned *link=&address_buckets[address_bucket(address)];
    while (*link) {
        unsigned id=*link;
        struct native_pool *pool=&pools[id-1];uintptr_t base=(uintptr_t)pool->base;
        if (address<base || address-base>=POOL_BYTES) {
            link=&pool->hash_next;continue;
        }
        size_t offset=address-base;
        if(offset%PAGE || !size || size%PAGE || size>POOL_BYTES-offset)
            aluminos_libc_v1_LibcPanic();
        unsigned start=(unsigned)(offset/PAGE),n=(unsigned)(size/PAGE);
        if(pool->lengths[start]!=n)aluminos_libc_v1_LibcPanic();
        if (!pool->free_pages) available_insert(id);
        pool->lengths[start]=0;change_bits(pool->used,start,n,false);pool->free_pages+=n;
        if(pool->free_pages==POOL_PAGES){
            owned_free(pool->base,POOL_BYTES);
            *link=pool->hash_next;
            available_remove(id);
            memset(pool,0,sizeof(*pool));
            pool->available_next=recycled_head;recycled_head=id;
        }
        pthread_mutex_unlock(&pool_lock);return;
    }
    pthread_mutex_unlock(&pool_lock);
    owned_free(p,size);
}
bool pages_commit(void *p,size_t n){(void)p;(void)n;return true;}
bool pages_decommit(void *p,size_t n){(void)p;(void)n;return true;}
bool pages_purge_lazy(void *p,size_t n){(void)p;(void)n;return true;}
bool pages_purge_forced(void *p,size_t n){(void)p;(void)n;return true;}
bool pages_huge(void *p,size_t n){(void)p;(void)n;return true;}
bool pages_nohuge(void *p,size_t n){(void)p;(void)n;return true;}
bool pages_dontdump(void *p,size_t n){(void)p;(void)n;return true;}
bool pages_dodump(void *p,size_t n){(void)p;(void)n;return true;}
void pages_mark_guards(void*h,void*t){(void)h;(void)t;aluminos_libc_v1_LibcPanic();}
void pages_unmark_guards(void*h,void*t){(void)h;(void)t;aluminos_libc_v1_LibcPanic();}
void pages_set_thp_state(void*p,size_t n){(void)p;(void)n;aluminos_libc_v1_LibcPanic();}
bool pages_boot(void){long page=0;return aluminos_libc_v1_Sysconf(30,&page)||page!=PAGE||maps_coalesce||opt_retain;}
