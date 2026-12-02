#include "common.h"
#include <immintrin.h>
#include <intrin.h>

enum { workers = 8 };
static ULONG_PTR tebs[workers];
static DWORD tids[workers];
static HANDLE ready[workers], go;

static __attribute__((noinline)) ULONG_PTR current_teb(void)
{
    return __readgsqword(0x30);
}

#define VECTORS(OP) OP(0) OP(1) OP(2) OP(3) OP(4) OP(5)

static DWORD WINAPI worker(void *arg)
{
    ULONG_PTR idx = (ULONG_PTR)arg;
    DWORD marker = 0xBEEF0000u + idx;
    ULONG_PTR value = 0x100000000ULL * (idx + 1);
    tebs[idx] = current_teb();
    tids[idx] = GetCurrentThreadId();
    DWORD slot = TlsAlloc();
    if (!tebs[idx] || !tids[idx] || slot == TLS_OUT_OF_INDEXES ||
        !TlsSetValue(slot, (void *)value)) fail("Thread state unavailable", 1);
    if (!SetEvent(ready[idx]) || WaitForSingleObject(go, INFINITE) != WAIT_OBJECT_0)
        fail("Start barrier failed", 2);
    LONGLONG frequency = clock_frequency(), start = clock_ticks(), now = start;
#define INIT(i) __m128i vector##i = _mm_set_epi64x(value - (i), value + (i));
    VECTORS(INIT)
#undef INIT
    ULONGLONG sum = 0;
    do {
        ULONGLONG step = 1 + (now & 7);
        sum += step;
#define ADD(i) vector##i = _mm_add_epi64(vector##i, _mm_set1_epi64x(step * (1 + (i))));
        VECTORS(ADD)
#undef ADD
        // Successful TlsGetValue clears last error. Restore the marker before each yield.
        SetLastError(marker);
        Sleep(0);
        if (current_teb() != tebs[idx] || GetLastError() != marker ||
            (ULONG_PTR)TlsGetValue(slot) != value) fail("Thread state mismatch", 3);
        now = clock_ticks();
    } while (now - start < (frequency * 15 + 999) / 1000);
#define CHECK(i) do { \
        ULONGLONG actual[2], addition = sum * (1 + (i)); \
        ULONGLONG expected[] = { value + (i) + addition, value - (i) + addition }; \
        _mm_storeu_si128((__m128i *)actual, vector##i); \
        if (!mem_eq(actual, expected, sizeof(actual))) fail("XMM mismatch", 4); \
    } while (0);
    VECTORS(CHECK)
#undef CHECK
    if (!TlsFree(slot)) fail("TlsFree failed", 5);
    return 100 + idx;
}

void mainCRTStartup(void)
{
    HANDLE threads[workers];
    go = CreateEventA(NULL, TRUE, FALSE, NULL);
    if (!go) fail("CreateEvent failed", 6);
    for (ULONG_PTR i = 0; i < workers; ++i) {
        ready[i] = CreateEventA(NULL, FALSE, FALSE, NULL);
        if (!ready[i]) fail("CreateEvent failed", 6);
        threads[i] = CreateThread(NULL, 0, worker, (void *)i, 0, NULL);
        if (!threads[i]) fail("CreateThread failed", 7);
    }
    if (WaitForMultipleObjects(workers, ready, TRUE, INFINITE) != WAIT_OBJECT_0 ||
        !SetEvent(go) ||
        WaitForMultipleObjects(workers, threads, TRUE, INFINITE) != WAIT_OBJECT_0)
        fail("Thread wait failed", 8);
    for (DWORD i = 0; i < workers; ++i) {
        DWORD code;
        if (!GetExitCodeThread(threads[i], &code) || code != 100 + i)
            fail("Thread exit mismatch", 9);
        for (DWORD j = 0; j < i; ++j)
            if (tebs[i] == tebs[j] || tids[i] == tids[j]) fail("Thread identity reused", 10);
        CloseHandle(threads[i]);
        CloseHandle(ready[i]);
    }
    CloseHandle(go);
    write_str("WIN64-M1 mt_tls_bench PASS\n");
    ExitProcess(0);
}
