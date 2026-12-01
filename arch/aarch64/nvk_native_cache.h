/* SPDX-License-Identifier: MIT */
#ifndef NVK_NATIVE_CACHE_H
#define NVK_NATIVE_CACHE_H

#if !defined(__aarch64__)
#error "ARM DMA ordering requires an AArch64 target"
#endif

/* Finish stores to the device-visible mapping before publishing GPU work. */
static inline void aluminos_nvk_wc_store_fence(void)
{
   __asm__ __volatile__("dsb oshst" ::: "memory");
}

/* GPU completion precedes CPU reads of this device-visible mapping. */
static inline void aluminos_nvk_wc_load_fence(void)
{
   __asm__ __volatile__("dsb osh" ::: "memory");
}

#endif
