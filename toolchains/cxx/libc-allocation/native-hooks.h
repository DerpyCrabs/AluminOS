#pragma once
#include <stddef.h>
#include <stdint.h>
extern "C" {
void* aluminos_libc_allocation_pool();
void* aluminos_libc_allocation_direct(void*, size_t);
void aluminos_libc_allocation_release(void*, void*);
void* aluminos_libc_allocation_tls(void*, size_t);
void aluminos_libc_allocation_tls_release(void*, void*);
void* aluminos_libc_allocation_allocator(void*, size_t);
void aluminos_libc_allocation_allocator_release(void*, void*);
uint32_t aluminos_libc_allocation_smoke();
uint32_t aluminos_libc_allocation_debug_check();
}
