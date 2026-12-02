#include "common.h"

void mainCRTStartup(void)
{
    LARGE_INTEGER freq, t0, t1;
    if (!GetCurrentProcessId() || !GetCurrentThreadId())
        fail("Invalid process/thread identifier", 1);
    if (!QueryPerformanceFrequency(&freq) || freq.QuadPart <= 0 ||
        !QueryPerformanceCounter(&t0) || !QueryPerformanceCounter(&t1) ||
        t1.QuadPart < t0.QuadPart)
        fail("Invalid performance counter", 2);

    volatile DWORD *page = VirtualAlloc(NULL, 65536, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    if (!page) fail("VirtualAlloc failed", 3);
    for (DWORD i = 0; i < 65536 / sizeof(*page); ++i)
        page[i] = 0xa57c1234u ^ i;
    for (DWORD i = 0; i < 65536 / sizeof(*page); ++i)
        if (page[i] != (0xa57c1234u ^ i)) fail("Memory pattern mismatch", 4);
    if (!VirtualFree((void *)page, 0, MEM_RELEASE)) fail("VirtualFree failed", 5);
    write_str("WIN64-M0 hello_pe PASS\n");
    ExitProcess(0);
}
