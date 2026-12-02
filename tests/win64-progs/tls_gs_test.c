#include "common.h"
#include <intrin.h>

static volatile DWORD callback_ran;
static DWORD module_index;
static const ULONGLONG magic __attribute__((section(".tls"))) = 0x1122334455667788ULL;

static void NTAPI on_tls(PVOID module, DWORD reason, PVOID reserved)
{
    (void)module;
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) callback_ran = 1;
}

static const PIMAGE_TLS_CALLBACK callbacks[] = { on_tls, NULL };
const IMAGE_TLS_DIRECTORY64 _tls_used = {
    (ULONG_PTR)&magic, (ULONG_PTR)(&magic + 1), (ULONG_PTR)&module_index,
    (ULONG_PTR)callbacks, 0, 0
};

void mainCRTStartup(void)
{
    ULONG_PTR teb = __readgsqword(0x30);
    if (!teb || !__readgsqword(0x60)) fail("Missing TEB or PEB", 1);
    ULONG_PTR *modules = (ULONG_PTR *)__readgsqword(0x58);
    if (!callback_ran || !modules || !modules[module_index] ||
        *(volatile ULONGLONG *)modules[module_index] != magic)
        fail("Loader TLS initialization failed", 2);

    SetLastError(0x1337cafe);
    if (GetLastError() != 0x1337cafe || *(volatile DWORD *)(teb + 0x68) != 0x1337cafe)
        fail("Last error mismatch", 3);

    DWORD slot = TlsAlloc();
    LPVOID value = (LPVOID)0xdeadbeefcafebabeULL;
    if (slot == TLS_OUT_OF_INDEXES || !TlsSetValue(slot, value) || TlsGetValue(slot) != value)
        fail("Dynamic TLS mismatch", 4);
    if (slot < 64 && *(volatile ULONG_PTR *)(teb + 0x1480 + slot * 8) != (ULONG_PTR)value)
        fail("TEB slot mismatch", 5);
    if (!TlsFree(slot)) fail("TlsFree failed", 6);
    write_str("WIN64-M0 tls_gs_test PASS\n");
    ExitProcess(0);
}
