#include "common.h"
#include <immintrin.h>
#include <intrin.h>

// Keep ten independent vector accumulators live across the scheduler calls.
#define EACH_VECTOR(OP) OP(0) OP(1) OP(2) OP(3) OP(4) OP(5) OP(6) OP(7) OP(8) OP(9)
#define LOW(i) (0x1234567800000000ULL + (i))
#define HIGH(i) (0x7654321000000000ULL - (i))

static __attribute__((noinline)) ULONG_PTR current_teb(void)
{
    return __readgsqword(0x30);
}

void mainCRTStartup(void)
{
    LARGE_INTEGER freq, start, now;
    ULONG_PTR teb = current_teb();
    if (!teb || !QueryPerformanceFrequency(&freq) || freq.QuadPart <= 0 ||
        !QueryPerformanceCounter(&start)) fail("Clock or TEB unavailable", 1);

#define INIT(i) __m128i vector##i = _mm_set_epi64x(HIGH(i), LOW(i));
    EACH_VECTOR(INIT)
#undef INIT
    ULONGLONG total = 0;
    now = start;
    do {
        ULONGLONG increment = 1 + ((ULONGLONG)now.QuadPart & 1);
        __m128i delta = _mm_set1_epi64x(increment);
#define ADD(i) vector##i = _mm_add_epi64(vector##i, delta);
        EACH_VECTOR(ADD)
#undef ADD
        total += increment;
        Sleep(0);
        if (current_teb() != teb) fail("TEB changed", 2);
        if (!QueryPerformanceCounter(&now) || now.QuadPart < start.QuadPart)
            fail("Clock failed", 3);
    } while (now.QuadPart - start.QuadPart < freq.QuadPart / 25);

#define CHECK(i) do { \
        ULONGLONG actual[2], expected[] = { LOW(i) + total, HIGH(i) + total }; \
        _mm_storeu_si128((__m128i *)actual, vector##i); \
        if (!mem_eq(actual, expected, sizeof(actual))) fail("XMM mismatch", 10 + (i)); \
    } while (0);
    EACH_VECTOR(CHECK)
#undef CHECK
    write_str("WIN64-M0 xmm_context PASS\n");
    ExitProcess(0);
}
