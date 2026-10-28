#pragma once
// Native libc facade: one allocation family, checked foreign size/alignment,
// POSIX errno normalization, and default C++ allocation alignment.
#include <stddef.h>
#include <stdint.h>
#include <errno.h>
extern "C" {
void* aluminos_je_malloc(size_t);
void* aluminos_je_realloc(void*,size_t);
void aluminos_je_free(void*);
int aluminos_je_posix_memalign(void**,size_t,size_t);
size_t aluminos_je_malloc_usable_size(void*);
}
struct AluminosJemallocAllocator {
    static void* failed() { errno=ENOMEM; return nullptr; }
    void* allocate(size_t n) {
        if(n>PTRDIFF_MAX)return failed();
        int saved=errno;void*p=aluminos_je_malloc(n<16?16:n);if(!p)return failed();errno=saved;return p;
    }
    void* allocate(size_t n,size_t alignment) {
        if(!alignment||(alignment&(alignment-1))){errno=EINVAL;return nullptr;}
        if(n>PTRDIFF_MAX||alignment>PTRDIFF_MAX-n)return failed();
        if(alignment<16)alignment=16;
        int saved=errno;void*p=nullptr;int error=aluminos_je_posix_memalign(&p,alignment,n<16?16:n);
        if(error){errno=error;return nullptr;}if(!p)return failed();errno=saved;return p;
    }
    void free(void*p) {int saved=errno;aluminos_je_free(p);errno=saved;}
    void deallocate(void*p,size_t) {free(p);}
    void* reallocate(void*p,size_t n) {
        // Check before upstream; failed realloc must preserve its old owner.
        if(n>PTRDIFF_MAX)return failed();
        int saved=errno;void*q=aluminos_je_realloc(p,n<16?16:n);if(!q)return failed();errno=saved;return q;
    }
    size_t get_size(void*p) {return aluminos_je_malloc_usable_size(p);}
};
