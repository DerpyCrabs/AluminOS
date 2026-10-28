#pragma once
/* Consumer-only Normal-RAM interface. Preserve the underlying ABI declarations
 * and symbol addresses; GNU extern inline emits no competing libc definition. */
#include_next <string.h>
#if defined(ALUMINOS_MEMORY_BUILTINS) && ALUMINOS_MEMORY_BUILTINS == 1 \
    && defined(__aluminos__) && !defined(__MLIBC_BUILDING_MLIBC) \
    && !defined(__MLIBC_ABI_ONLY)
#if !defined(__clang__) || !__has_builtin(__builtin_memcpy) \
    || !__has_builtin(__builtin_memmove) || !__has_builtin(__builtin_memset)
#error "AluminOS memory interface requires the pinned Clang memory builtins"
#endif
#ifdef __cplusplus
extern "C" {
#endif
/* Clang19 suppresses a freestanding extern-inline definition that directly
 * calls its own __builtin_NAME. Private helpers keep the intrinsic separate
 * from the ABI wrapper; all helpers must disappear during inlining. */
static __inline__ __attribute__((__always_inline__)) void *__aluminos_memory_copy(void *dst,const void *src,size_t n) {
    return __builtin_memcpy(dst,src,n);
}
static __inline__ __attribute__((__always_inline__)) void *__aluminos_memory_move(void *dst,const void *src,size_t n) {
    return __builtin_memmove(dst,src,n);
}
static __inline__ __attribute__((__always_inline__)) void *__aluminos_memory_fill(void *dst,int value,size_t n) {
    return __builtin_memset(dst,value,n);
}
#define __ALUMINOS_MEMORY_INLINE extern __inline__ __attribute__((__always_inline__,__gnu_inline__,__artificial__))
__ALUMINOS_MEMORY_INLINE void *memcpy(void *__restrict dst,const void *__restrict src,size_t n) {
    return __aluminos_memory_copy(dst,src,n);
}
__ALUMINOS_MEMORY_INLINE void *memmove(void *dst,const void *src,size_t n) {
    return __aluminos_memory_move(dst,src,n);
}
__ALUMINOS_MEMORY_INLINE void *memset(void *dst,int value,size_t n) {
    return __aluminos_memory_fill(dst,value,n);
}
#undef __ALUMINOS_MEMORY_INLINE
#ifdef __cplusplus
}
#endif
#endif
