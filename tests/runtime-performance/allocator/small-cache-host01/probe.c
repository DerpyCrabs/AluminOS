// Isolated host experiment against pinned mimalloc2.5.2; not a public override.
#include "src/static.c"
#if MI_PADDING || MI_GUARDED || MI_SECURE || MI_DEBUG
#error "probe must match the existing release allocator configuration"
#endif
#define NATIVE_CACHE_SLOTS 8
#define NATIVE_CACHE_MAX 1024
static _Thread_local struct {
  mi_heap_t* owner;
  void* entries[MI_BIN_HUGE][NATIVE_CACHE_SLOTS];
  unsigned char count[MI_BIN_HUGE];
  unsigned hits;
} native_cache;
void aluminos_small_cache_flush(void) {
  for (unsigned bin=0;bin<MI_BIN_HUGE;bin++) {
    while (native_cache.count[bin]) mi_free(native_cache.entries[bin][--native_cache.count[bin]]);
  }
  native_cache.owner=NULL;
  native_cache.hits=0;
}
void* aluminos_small_cache_malloc(size_t size) {
  if (size>NATIVE_CACHE_MAX) return mi_malloc(size);
  mi_heap_t* heap=mi_prim_get_default_heap();
  const size_t bin=_mi_bin(size);
  if (native_cache.owner==heap && native_cache.count[bin]) {
    // Force the upstream maintenance path at a bounded cadence even if a
    // program continually reuses only these cached objects.
    if (++native_cache.hits==256) {
      native_cache.hits=0;
      return _mi_malloc_generic(heap,size,false,0,NULL);
    }
    return native_cache.entries[bin][--native_cache.count[bin]];
  }
  return mi_malloc(size);
}
void aluminos_small_cache_free(void* p) {
  if (p==NULL) return;
  mi_segment_t* segment=_mi_ptr_segment(p);
  if (_mi_prim_thread_id()==mi_atomic_load_relaxed(&segment->thread_id)) {
    mi_page_t* page=_mi_segment_page_of(segment,p);
    if (page->flags.full_aligned==0 && page->block_size<=NATIVE_CACHE_MAX) {
      mi_heap_t* heap=mi_prim_get_default_heap();
      if (mi_page_heap(page)==heap) {
        if (native_cache.owner && native_cache.owner!=heap) aluminos_small_cache_flush();
        native_cache.owner=heap;
        const size_t bin=_mi_bin(page->block_size);
        if (native_cache.count[bin]<NATIVE_CACHE_SLOTS) {
          // Remains an allocated block owned by this heap until cache release.
          native_cache.entries[bin][native_cache.count[bin]++]=p;
          return;
        }
      }
    }
  }
  // Foreign-owner, aligned/full pages and overflow preserve upstream freeing.
  mi_free(p);
}
