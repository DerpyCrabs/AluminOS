/* Host-only exercise of the exact private assembly symbol, never host memcpy. */
#define _GNU_SOURCE
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

extern void *aluminos_x86_memcpy(void *, const void *, size_t);
extern int aluminos_x86_copy_abi(void *, const void *, size_t);

struct arena { unsigned char *mapping, *bytes; size_t size, total; };
static struct arena arena(size_t requested) {
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    size_t size = (requested + page - 1) / page * page;
    unsigned char *mapping = mmap(NULL, size + 2 * page, PROT_NONE,
                                 MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    assert(mapping != MAP_FAILED);
    assert(mprotect(mapping + page, size, PROT_READ | PROT_WRITE) == 0);
    return (struct arena){mapping, mapping + page, size, size + 2 * page};
}
static unsigned char pattern(size_t i) { return (unsigned char)((i * 37) ^ (i >> 7)); }
static void source(struct arena a) {
    for (size_t i = 0; i < a.size; ++i) a.bytes[i] = pattern(i);
    assert(mprotect(a.bytes, a.size, PROT_READ) == 0);
}
static void check(struct arena dst, struct arena src, size_t d, size_t s, size_t n) {
    assert(d + n <= dst.size && s + n <= src.size);
    memset(dst.bytes, 0xa5, dst.size);
    void *result = aluminos_x86_memcpy(dst.bytes + d, src.bytes + s, n);
    assert(result == dst.bytes + d);
    for (size_t i = 0; i < d; ++i) assert(dst.bytes[i] == 0xa5);
    for (size_t i = 0; i < n; ++i) assert(dst.bytes[d + i] == pattern(s + i));
    for (size_t i = d + n; i < dst.size; ++i) assert(dst.bytes[i] == 0xa5);
}
int main(void) {
    struct arena src = arena(4096), dst = arena(4096);
    source(src);
    assert(aluminos_x86_memcpy(NULL, NULL, 0) == NULL);
    assert(aluminos_x86_memcpy(dst.bytes, NULL, 0) == dst.bytes);
    size_t cases = 0;
    for (size_t n = 0; n <= 256; ++n) {
        for (size_t s = 0; s < 32; ++s) {
            for (size_t d = 0; d < 32; ++d) {
                check(dst, src, 64 + d, 64 + s, n);
                ++cases;
            }
        }
        /* Exact leading/trailing guard boundaries catch reads as well as writes
         * outside the request, independently of the alignment/sentinel matrix. */
        for (size_t s = 0; s < 2; ++s) {
            for (size_t d = 0; d < 2; ++d) {
                check(dst, src, d ? dst.size - n : 0, s ? src.size - n : 0, n);
                ++cases;
            }
        }
        assert(aluminos_x86_copy_abi(dst.bytes + 31, src.bytes + 17, n) == 0);
    }
    assert(munmap(src.mapping, src.total) == 0);
    assert(munmap(dst.mapping, dst.total) == 0);
    src = arena((1 << 20) + 4096); dst = arena((1 << 20) + 4096); source(src);
    const size_t lengths[] = {1024, 1025, 2047, 4095, 4096, 4097,
                             65535, 65536, 65537, (1 << 20) - 1, 1 << 20};
    const size_t alignments[] = {0, 1, 7, 15, 31};
    for (size_t i = 0; i < sizeof lengths / sizeof *lengths; ++i) {
        size_t n = lengths[i];
        for (size_t s = 0; s < sizeof alignments / sizeof *alignments; ++s) {
            for (size_t d = 0; d < sizeof alignments / sizeof *alignments; ++d) {
                check(dst, src, alignments[d], alignments[s], n); ++cases;
            }
        }
        check(dst, src, dst.size - n, src.size - n, n); ++cases;
        assert(aluminos_x86_copy_abi(dst.bytes + 31, src.bytes + 17, n) == 0);
    }
    assert(munmap(src.mapping, src.total) == 0);
    assert(munmap(dst.mapping, dst.total) == 0);
    printf("memcpy: %zu guarded/sentinel cases; 268 SysV/DF checks; null zero passed\n", cases);
    return 0;
}
