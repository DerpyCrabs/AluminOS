/* Rare alignments at least one rpmalloc span. All backing remains rpmalloc-owned.
 * Ordinary rpmalloc results have a nonzero offset within their first span:
 * span/page headers occupy its beginning. This also holds for native direct
 * aligned results because their alignment is strictly below the span size.
 * Only this wrapper returns span-boundary pointers. Their private prefix is
 * inside the live base allocation, so no registry or foreign-family free exists.
 */
#include <rpmalloc.h>
#include <stdint.h>
#include <errno.h>
#include <string.h>
struct prefix {void* base;size_t capacity;};
void* aluminos_rpmalloc_large_aligned(size_t size,size_t alignment) {
    if(alignment < RPMALLOC_MAX_ALIGNMENT || (alignment&(alignment-1)) ||
       size>PTRDIFF_MAX || alignment>PTRDIFF_MAX-size ||
       sizeof(struct prefix)>PTRDIFF_MAX-size-alignment) {errno=ENOMEM;return 0;}
    void* base=rpmalloc(size+alignment+sizeof(struct prefix));
    if(!base){errno=ENOMEM;return 0;}
    uintptr_t address=((uintptr_t)base+sizeof(struct prefix)+alignment-1)&~(alignment-1);
    size_t capacity=rpmalloc_usable_size(base)-(address-(uintptr_t)base);
    struct prefix* header=(struct prefix*)address-1;
    header->base=base;header->capacity=capacity;
    return (void*)address;
}
void aluminos_rpmalloc_large_free(void* pointer) {rpfree(((struct prefix*)pointer-1)->base);}
size_t aluminos_rpmalloc_large_size(void* pointer) {return ((struct prefix*)pointer-1)->capacity;}
void* aluminos_rpmalloc_large_realloc(void* pointer,size_t size) {
    if(size>PTRDIFF_MAX){errno=ENOMEM;return 0;}
    void* p=rpmalloc(size);
    if(!p){errno=ENOMEM;return 0;}
    size_t old=((struct prefix*)pointer-1)->capacity;
    memcpy(p,pointer,size<old?size:old);
    aluminos_rpmalloc_large_free(pointer);
    return p;
}
