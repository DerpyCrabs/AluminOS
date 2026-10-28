/* Private opt-in mimalloc2.5.2 primitives. No public allocator override. */
#include <aluminos/runtime-v1.h>
#include <pthread.h>
#include <errno.h>
#include <string.h>
static pthread_key_t native_heap_key;
static bool native_key_ready;
static size_t native_page_size=4096;
static _Atomic(size_t) native_maps, native_unmaps, native_bytes;
static _Atomic(size_t) native_thread_cleanups;
/* Relaxed diagnostic snapshot; coherent after joined workers, no allocator use. */
static _Atomic(size_t) native_probe[10];
static int native_unsupported(unsigned bit){atomic_fetch_add_explicit(&native_probe[5],1,memory_order_relaxed);atomic_fetch_or_explicit(&native_probe[9],(size_t)1<<bit,memory_order_relaxed);return ENOTSUP;}
size_t aluminos_mimalloc_probe(unsigned field){
 if(field<10)return atomic_load_explicit(&native_probe[field],memory_order_relaxed);
 mi_heap_t*h=mi_prim_get_default_heap();
 switch(field){case 10:return (size_t)h;case 11:return h?h->thread_id:0;case 12:return _mi_thread_id();case 13:return (size_t)&_mi_heap_main;case 14:return _mi_heap_main.thread_id;case 15:return _mi_process_is_initialized;case 16:return h&&mi_heap_is_initialized(h);default:return 0;}
}

static void native_context(void) { (void)aluminos_libc_v1_GetPid(); }
static void native_fatal(void) { aluminos_libc_v1_LibcPanic(); }
void _mi_prim_mem_init(mi_os_mem_config_t* c) {
 atomic_fetch_add_explicit(&native_probe[6],1,memory_order_relaxed);native_context();long page=0,pages=0;
 if(aluminos_libc_v1_Sysconf(30,&page)||page<=0||((size_t)page&((size_t)page-1)))native_fatal();
 native_page_size=(size_t)page;c->page_size=native_page_size;c->large_page_size=0;c->alloc_granularity=native_page_size;
 c->physical_memory_in_kib=0;
 if(!aluminos_libc_v1_Sysconf(85,&pages)&&pages>0&&(size_t)pages<=SIZE_MAX/native_page_size)c->physical_memory_in_kib=((size_t)pages*native_page_size)/1024; c->virtual_address_bits=48;
 c->has_overcommit=false; c->has_partial_free=false; c->has_virtual_reserve=false;
}
int _mi_prim_alloc(void* hint,size_t n,size_t alignment,bool commit,bool large,bool* is_large,bool* zero,void** out) {
 (void)hint;(void)large;
 atomic_fetch_add_explicit(&native_probe[0],1,memory_order_relaxed);
 atomic_store_explicit(&native_probe[1],n,memory_order_relaxed);atomic_store_explicit(&native_probe[2],alignment,memory_order_relaxed);atomic_store_explicit(&native_probe[3],commit,memory_order_relaxed);atomic_store_explicit(&native_probe[4],0,memory_order_relaxed);
 native_context();*out=NULL;*is_large=false;*zero=false;
 if(!commit){atomic_store_explicit(&native_probe[4],ENOTSUP,memory_order_relaxed);return native_unsupported(0);}
 if(alignment<native_page_size)alignment=native_page_size;
 if(!n || n%native_page_size || (alignment&(alignment-1))){atomic_store_explicit(&native_probe[4],EINVAL,memory_order_relaxed);return EINVAL;}
 atomic_fetch_add_explicit(&native_probe[7],1,memory_order_relaxed);
 int e=aluminos_libc_v1_AnonAllocateAligned(n,alignment,out);
 atomic_store_explicit(&native_probe[4],e,memory_order_relaxed);atomic_store_explicit(&native_probe[8],e,memory_order_relaxed);
 if(!e){
  /* PageLease guarantees fresh zero bytes, including reused physical frames. */
  *zero=true;
  atomic_fetch_add_explicit(&native_maps,1,memory_order_relaxed);
  atomic_fetch_add_explicit(&native_bytes,n,memory_order_relaxed);
 }return e;
}
int _mi_prim_free(void*p,size_t n){native_context();int e=aluminos_libc_v1_AnonFree(p,n);if(!e){atomic_fetch_add_explicit(&native_unmaps,1,memory_order_relaxed);atomic_fetch_sub_explicit(&native_bytes,n,memory_order_relaxed);}return e;}
int _mi_prim_commit(void*p,size_t n,bool*z){(void)p;(void)n;*z=false;return native_unsupported(1);}
int _mi_prim_decommit(void*p,size_t n,bool*r){(void)p;(void)n;*r=true;return native_unsupported(2);}
int _mi_prim_reset(void*p,size_t n){(void)p;(void)n;return native_unsupported(3);}
int _mi_prim_reuse(void*p,size_t n){(void)p;(void)n;return native_unsupported(4);}
int _mi_prim_protect(void*p,size_t n,bool protect){(void)p;(void)n;(void)protect;return native_unsupported(5);}
int _mi_prim_alloc_huge_os_pages(void*h,size_t n,int node,bool*z,void**p){(void)h;(void)n;(void)node;*z=false;*p=NULL;return native_unsupported(6);}
size_t _mi_prim_numa_node(void){return 0;}size_t _mi_prim_numa_node_count(void){return 1;}
mi_msecs_t _mi_prim_clock_now(void){time_t s;long n;native_context();if(aluminos_libc_v1_ClockGet(CLOCK_MONOTONIC,&s,&n))return 0;return (mi_msecs_t)s*1000+n/1000000;}
void _mi_prim_process_info(mi_process_info_t*p){memset(p,0,sizeof(*p));}
void _mi_prim_out_stderr(const char*s){native_context();aluminos_libc_v1_LibcLog(s);}
int _mi_prim_getenv(const char*name,char*out,size_t cap){
 /* Fixed prototype policy: eager exact leases, no virtual arena reservation or purge. */
 const char*value=NULL;
 if(_mi_strnicmp(name,"MIMALLOC_EAGER_COMMIT_DELAY",sizeof("MIMALLOC_EAGER_COMMIT_DELAY"))==0)value="0";
 else if(_mi_strnicmp(name,"MIMALLOC_EAGER_COMMIT",sizeof("MIMALLOC_EAGER_COMMIT"))==0)value="1";
 else if(_mi_strnicmp(name,"MIMALLOC_ARENA_RESERVE",sizeof("MIMALLOC_ARENA_RESERVE"))==0)value="0";
 else if(_mi_strnicmp(name,"MIMALLOC_PURGE_DELAY",sizeof("MIMALLOC_PURGE_DELAY"))==0)value="-1";
 if(!value)return 0;size_t n=strlen(value)+1;if(n>cap)return -1;memcpy(out,value,n);return 1;
}
bool _mi_prim_random_buf(void*p,size_t n){
 native_context();unsigned char*out=(unsigned char*)p;
 while(n){size_t count=n>256?256:n;if(aluminos_libc_v1_GetEntropy(out,count))return false;out+=count;n-=count;}return true;
}
static void native_heap_done(void*p){if(p){_mi_thread_done((mi_heap_t*)p);atomic_fetch_add_explicit(&native_thread_cleanups,1,memory_order_relaxed);}}
void _mi_prim_thread_init_auto_done(void){native_context();if(pthread_key_create(&native_heap_key,native_heap_done))native_fatal();native_key_ready=true;}
void _mi_prim_thread_done_auto_done(void){if(native_key_ready){if(pthread_key_delete(native_heap_key))native_fatal();native_key_ready=false;}}
void _mi_prim_thread_associate_default_heap(mi_heap_t*h){if(native_key_ready&&pthread_setspecific(native_heap_key,h))native_fatal();}
size_t aluminos_mimalloc_maps(void){return atomic_load_explicit(&native_maps,memory_order_relaxed);}
size_t aluminos_mimalloc_unmaps(void){return atomic_load_explicit(&native_unmaps,memory_order_relaxed);}
size_t aluminos_mimalloc_bytes(void){return atomic_load_explicit(&native_bytes,memory_order_relaxed);}
size_t aluminos_mimalloc_thread_cleanups(void){return atomic_load_explicit(&native_thread_cleanups,memory_order_relaxed);}
