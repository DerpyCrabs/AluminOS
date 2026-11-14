/* SPDX-License-Identifier: MIT */
#ifndef NVK_NATIVE_CACHE_H
#define NVK_NATIVE_CACHE_H

#if !defined(__x86_64__)
#error "x86 WC fences require an x86_64 target"
#endif

/* Drain writes on the CPU which performed them, before publishing work. */
static inline void
aluminos_nvk_wc_store_fence(void)
{
   __asm__ __volatile__("sfence" ::: "memory");
}

/* GPU completion is established by the caller before this CPU read fence. */
static inline void
aluminos_nvk_wc_load_fence(void)
{
   __asm__ __volatile__("mfence" ::: "memory");
}

#endif
