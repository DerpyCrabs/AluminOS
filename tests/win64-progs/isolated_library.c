#include "common.h"

static DWORD attached;

BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID reserved)
{
    (void)instance;
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH)
        attached = GetCurrentProcessId();
    return TRUE;
}

__declspec(dllexport) DWORD WINAPI attached_process(void)
{
    return attached;
}
