#include "common.h"

static volatile DWORD *page;
static volatile DWORD guard_hits, av_hits;

static LONG CALLBACK veh_handler(EXCEPTION_POINTERS *info)
{
    EXCEPTION_RECORD *record = info->ExceptionRecord;
    if (record->NumberParameters < 2 || record->ExceptionInformation[1] != (ULONG_PTR)page)
        return EXCEPTION_CONTINUE_SEARCH;
    if (record->ExceptionCode == STATUS_GUARD_PAGE_VIOLATION &&
        record->ExceptionInformation[0] == 0) {
        ++guard_hits;
        return EXCEPTION_CONTINUE_EXECUTION;
    }
    if (record->ExceptionCode == STATUS_ACCESS_VIOLATION && record->ExceptionInformation[0] == 1) {
        DWORD old;
        if (!VirtualProtect((void *)page, 4096, PAGE_READWRITE, &old))
            return EXCEPTION_CONTINUE_SEARCH;
        ++av_hits;
        return EXCEPTION_CONTINUE_EXECUTION;
    }
    return EXCEPTION_CONTINUE_SEARCH;
}

static __attribute__((noinline)) unsigned stack_probe(void)
{
    volatile unsigned char stack[12 * 4096];
    unsigned sum = 0;
    for (int i = 12; i > 0; --i) stack[i * 4096 - 1] = (unsigned char)i;
    for (int i = 1; i <= 12; ++i) sum += stack[i * 4096 - 1];
    return sum;
}

void mainCRTStartup(void)
{
    PVOID handler = AddVectoredExceptionHandler(1, veh_handler);
    if (!handler) fail("VEH registration failed", 1);
    DWORD old;
    page = VirtualAlloc(NULL, 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    if (!page || !VirtualProtect((void *)page, 4096, PAGE_READWRITE | PAGE_GUARD, &old))
        fail("Guard setup failed", 2);
    (void)*page;
    if (guard_hits != 1) fail("Missing guard exception", 3);
    (void)*page;
    if (guard_hits != 1) fail("Guard fired twice", 4);
    if (!VirtualProtect((void *)page, 4096, PAGE_NOACCESS, &old))
        fail("No-access setup failed", 5);
    *page = 0x13572468;
    if (av_hits != 1 || *page != 0x13572468) fail("Write retry failed", 6);
    if (stack_probe() != 78) fail("Stack checksum mismatch", 7);
    if (!RemoveVectoredExceptionHandler(handler) || !VirtualFree((void *)page, 0, MEM_RELEASE))
        fail("Cleanup failed", 8);
    write_str("WIN64-M0 seh_guard PASS\n");
    ExitProcess(0);
}
