#include "common.h"

#include <intrin.h>

__declspec(dllimport) DWORD WINAPI attached_process(void);
static DWORD index_slot;
static volatile DWORD initialized;
static const DWORD data __attribute__((section(".tls"))) = 0xbadc0de;

static void NTAPI on_tls(PVOID module, DWORD reason, PVOID reserved)
{
    (void)module;
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH)
        initialized = attached_process();
}

static const PIMAGE_TLS_CALLBACK callbacks[] = { on_tls, NULL };
const IMAGE_TLS_DIRECTORY64 _tls_used = {
    (ULONG_PTR)&data, (ULONG_PTR)(&data + 1), (ULONG_PTR)&index_slot,
    (ULONG_PTR)callbacks, 4, 0
};

/* The parent exercises this binary with a restricted primary token. */
void mainCRTStartup(void)
{
    ULONG_PTR teb = __readgsqword(0x30);
    if (!teb || !__readgsqword(0x60) ||
        __readgsqword(0x40) != GetCurrentProcessId() ||
        __readgsqword(0x48) != GetCurrentThreadId())
        ExitProcess(41);
    DWORD **slots = (DWORD **)__readgsqword(0x58);
    if (!slots || !slots[index_slot] || slots[index_slot][0] != data ||
        slots[index_slot][1] != 0 || !initialized || initialized != GetCurrentProcessId())
        ExitProcess(45);
    SetLastError(0x1234);
    if (GetLastError() != 0x1234 || *(volatile DWORD *)(teb + 0x68) != 0x1234)
        ExitProcess(42);
    LARGE_INTEGER before, after, frequency;
    if (!QueryPerformanceFrequency(&frequency) || frequency.QuadPart <= 0 ||
        !QueryPerformanceCounter(&before) || !QueryPerformanceCounter(&after) ||
        after.QuadPart < before.QuadPart)
        ExitProcess(43);
    const char *args = GetCommandLineA();
    while (*args && *args != ' ') ++args;
    if (*args && mem_eq(args, " guard", 7)) {
        volatile BYTE *limit = (volatile BYTE *)__readgsqword(0x10);
        (void)limit[-1];
        ExitProcess(44);
    }
    if (*args && mem_eq(args, " cancel", 8)) {
        for (;;) YieldProcessor();
    }
    ExitProcess(37);
}
