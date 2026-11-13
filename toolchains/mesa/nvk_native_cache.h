/* SPDX-License-Identifier: MIT */
#ifndef NVK_NATIVE_CACHE_H
#define NVK_NATIVE_CACHE_H

#include <stdatomic.h>

/* Drain writes on the CPU which performed them, before publishing work. */
static inline void
aluminos_nvk_wc_store_fence(void)
{
#if defined(__x86_64__)
   __asm__ __volatile__("sfence" ::: "memory");
#else
   atomic_thread_fence(memory_order_seq_cst);
#endif
}

/* GPU completion is established by the caller before this CPU read fence. */
static inline void
aluminos_nvk_wc_load_fence(void)
{
#if defined(__x86_64__)
   __asm__ __volatile__("mfence" ::: "memory");
#else
   atomic_thread_fence(memory_order_seq_cst);
#endif
}

#endif
