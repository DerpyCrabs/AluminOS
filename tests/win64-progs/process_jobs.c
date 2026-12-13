#define _WIN32_WINNT 0x0a00
#define COBJMACROS
#include "common.h"
#include <objbase.h>
#include <oleauto.h>
#include <intrin.h>
#include <tlhelp32.h>
#include <psapi.h>

/* Exercise the real PE loader, inherited endpoints, job admission and IOCP. */
static JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits;
static STARTUPINFOEXW startup;
static PROCESS_INFORMATION child;
static OVERLAPPED io;
static WCHAR path[512];
static WCHAR command[] = L"process_jobs.exe child";
static const WCHAR channel[] = L"\\\\.\\pipe\\aluminos-process-jobs";
static const SIZE_T mib = 1024 * 1024;

static void child_main(void)
{
    BOOL member = FALSE;
    if (!IsProcessInJob(GetCurrentProcess(), NULL, &member) || !member)
        ExitProcess(30);
    HANDLE output = GetStdHandle(STD_OUTPUT_HANDLE);
    if (GetFileType(output) != FILE_TYPE_PIPE)
        ExitProcess(31);
    void *region = VirtualAlloc(NULL, 64*mib, MEM_RESERVE, PAGE_READWRITE);
    if (!region || !VirtualAlloc(region, 18*mib, MEM_COMMIT, PAGE_READWRITE))
        ExitProcess(32);
    if (VirtualAlloc((BYTE *)region + 18*mib, 18*mib, MEM_COMMIT, PAGE_READWRITE))
        ExitProcess(33);
    if (!VirtualFree(region, 18*mib, MEM_DECOMMIT) ||
        !VirtualAlloc((BYTE *)region + 18*mib, 18*mib, MEM_COMMIT, PAGE_READWRITE) ||
        !VirtualFree(region, 0, MEM_RELEASE))
        ExitProcess(34);
    DWORD written = 0;
    if (!WriteFile(output, "done", 4, &written, NULL) || written != 4)
        ExitProcess(35);
    CloseHandle(output);
    ExitProcess(0);
}

static HANDLE check_process_info(HANDLE query)
{
    typedef LONG (WINAPI *Query)(HANDLE, ULONG, void *, ULONG, ULONG *);
    Query nt = (Query)GetProcAddress(GetModuleHandleW(L"ntdll.dll"), "NtQueryInformationProcess");
    ULONG_PTR basic[6];
    ULONG len = 0;
    if (!nt || nt(query, 0, basic, sizeof(basic), &len) || len != sizeof(basic) ||
        basic[0] != STILL_ACTIVE || !basic[1] || basic[4] != child.dwProcessId ||
        basic[5] != GetCurrentProcessId())
        fail("process basic", len);
    static WCHAR wide[512];
    static char ansi[512], module[512];
    DWORD n = 512, m = 512;
    if (!QueryFullProcessImageNameW(query, 0, wide, &n) ||
        !mem_eq(wide, path, (n + 1) * sizeof(WCHAR)) ||
        !QueryFullProcessImageNameA(query, 0, ansi, &m) || m != n ||
        GetModuleFileNameExA(query, NULL, module, 512) != n ||
        !mem_eq(ansi, module, n + 1))
        fail("child path", GetLastError());
    HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    PROCESSENTRY32W row;
    row.dwSize = sizeof(row);
    if (snap == INVALID_HANDLE_VALUE || !Process32FirstW(snap, &row))
        fail("process snapshot", GetLastError());
    do {
        if (row.th32ProcessID != child.dwProcessId) continue;
        if (row.th32ParentProcessID != GetCurrentProcessId() || !row.cntThreads ||
            !row.szExeFile[0]) fail("process ancestry", row.th32ParentProcessID);
        return snap;
    } while (Process32NextW(snap, &row));
    fail("snapshot missing child", GetLastError());
}

static void check_past(HANDLE snap)
{
    PROCESSENTRY32 row;
    row.dwSize = sizeof(row);
    BOOL found = FALSE;
    if (!Process32First(snap, &row)) fail("rewind snapshot", GetLastError());
    do {
        if (row.th32ProcessID == child.dwProcessId &&
            row.th32ParentProcessID == GetCurrentProcessId()) found = TRUE;
    } while (Process32Next(snap, &row));
    if (!found || GetLastError() != ERROR_NO_MORE_FILES || !CloseHandle(snap) ||
        Process32First(snap, &row) || GetLastError() != ERROR_INVALID_HANDLE)
        fail("snapshot lifetime", GetLastError());
    write_str("WIN64 process_info PASS\n");
}

static HANDLE check_identity(DWORD restricted)
{
    HANDLE query = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, child.dwProcessId);
    HANDLE token, wait_only, denied;
    DWORD value = 99, size = 0;
    if (!query || !OpenProcessToken(query, TOKEN_QUERY, &token) ||
        !GetTokenInformation(token, TokenHasRestrictions, &value, sizeof(value), &size) ||
        size != sizeof(value) || value != restricted)
        fail("child identity", GetLastError());
    if (OpenProcessToken(query, TOKEN_DUPLICATE, &denied) || GetLastError() != ERROR_ACCESS_DENIED ||
        !DuplicateHandle(GetCurrentProcess(), child.hProcess, GetCurrentProcess(), &wait_only,
                         SYNCHRONIZE, FALSE, 0) ||
        OpenProcessToken(wait_only, TOKEN_QUERY, &denied) || GetLastError() != ERROR_ACCESS_DENIED ||
        DuplicateHandle(GetCurrentProcess(), wait_only, GetCurrentProcess(), &denied,
                        PROCESS_QUERY_LIMITED_INFORMATION, FALSE, 0) || GetLastError() != ERROR_ACCESS_DENIED)
        fail("child identity rights", GetLastError());
    HANDLE snap = check_process_info(query);
    CloseHandle(wait_only);
    CloseHandle(token);
    CloseHandle(query);
    write_str("WIN64 child_identity PASS\n");
    return snap;
}

static void run_restricted(HANDLE primary, WCHAR *args, DWORD expected, BOOL cancel)
{
    STARTUPINFOW si = {0};
    si.cb = sizeof si;
    if (!CreateProcessAsUserW(primary, path, args, NULL, NULL, FALSE, CREATE_SUSPENDED,
            NULL, NULL, &si, &child))
        fail("restricted create", GetLastError());
    HANDLE snap = check_identity(1);
    if (ResumeThread(child.hThread) == (DWORD)-1)
        fail("restricted resume", GetLastError());
    if (cancel) {
        if (WaitForSingleObject(child.hProcess, 50) != WAIT_TIMEOUT ||
            !TerminateProcess(child.hProcess, expected))
            fail("restricted cancel", GetLastError());
    }
    DWORD code = STILL_ACTIVE;
    if (WaitForSingleObject(child.hProcess, 5000) ||
        !GetExitCodeProcess(child.hProcess, &code) || code != expected)
        fail("restricted exit", code);
    check_past(snap);
    CloseHandle(child.hProcess);
    CloseHandle(child.hThread);
}

static void test_restricted(void)
{
    static WCHAR normal[] = L"isolated_child.exe normal";
    static WCHAR guard[] = L"isolated_child.exe guard";
    static WCHAR cancel[] = L"isolated_child.exe cancel";
    static const WCHAR name[] = L"isolated_child.exe";
    DWORD end = GetModuleFileNameW(NULL, path, 512);
    if (!end || end >= 512) fail("module name", end);
    while (end && path[end-1] != '/' && path[end-1] != 92) --end;
    if (end + sizeof(name)/sizeof(*name) > 512) fail("path length", end);
    for (DWORD i = 0; i < sizeof(name)/sizeof(*name); ++i) path[end+i] = name[i];

    HANDLE source = NULL, primary = NULL;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY, &source) ||
        !CreateRestrictedToken(source, DISABLE_MAX_PRIVILEGE, 0, NULL, 0, NULL, 0, NULL, &primary))
        fail("restricted token", GetLastError());
    run_restricted(primary, normal, 37, FALSE);
    run_restricted(primary, guard, EXCEPTION_ACCESS_VIOLATION, FALSE);
    run_restricted(primary, cancel, 39, TRUE);
    CloseHandle(primary);
    CloseHandle(source);
    write_str("WIN64 isolated_child PASS\n");
    ExitProcess(0);
}

static HANDLE entered, release;
static volatile LONG result;

static VOID CALLBACK on_signal(PVOID context, BOOLEAN timeout)
{
    result = context != &result ? -1 : timeout ? 2 : 1;
    SetEvent(entered);
    WaitForSingleObject(release, 3000);
}

static void test_waits(void)
{
    HANDLE object = CreateEventW(NULL, FALSE, FALSE, NULL);
    HANDLE done = CreateEventW(NULL, FALSE, FALSE, NULL);
    entered = CreateEventW(NULL, FALSE, FALSE, NULL);
    release = CreateEventW(NULL, TRUE, FALSE, NULL);
    HANDLE wait;
    DWORD flags = WT_EXECUTEINWAITTHREAD | WT_EXECUTEONLYONCE;
    if (!RegisterWaitForSingleObject(&wait, object, on_signal, (PVOID)&result, INFINITE, flags)
        || !UnregisterWaitEx(wait, done) || WaitForSingleObject(done, 2000)
        || UnregisterWait(wait) || GetLastError() != ERROR_INVALID_HANDLE)
        fail("cancel unused wait", GetLastError());
    if (!RegisterWaitForSingleObject(&wait, object, on_signal, (PVOID)&result, INFINITE, flags)
        || !SetEvent(object) || WaitForSingleObject(entered, 2000) || result != 1)
        fail("signal wait", GetLastError());
    if (UnregisterWaitEx(wait, done) || GetLastError() != ERROR_IO_PENDING
        || WaitForSingleObject(done, 0) != WAIT_TIMEOUT || !SetEvent(release)
        || WaitForSingleObject(done, 2000))
        fail("pending completion", GetLastError());
    if (!RegisterWaitForSingleObject(&wait, object, on_signal, (PVOID)&result, 25, flags)
        || WaitForSingleObject(entered, 2000) || result != 2
        || !UnregisterWaitEx(wait, INVALID_HANDLE_VALUE))
        fail("timeout wait", GetLastError());
    if (!RegisterWaitForSingleObject(&wait, object, on_signal, (PVOID)&result, INFINITE, 0))
        fail("repeat wait", GetLastError());
    for (int i = 0; i < 2; ++i)
        if (!SetEvent(object) || WaitForSingleObject(entered, 2000) || result != 1)
            fail("repeat signal", GetLastError());
    if (!UnregisterWaitEx(wait, INVALID_HANDLE_VALUE))
        fail("join wait", GetLastError());
    CloseHandle(object);
    CloseHandle(done);
    CloseHandle(entered);
    CloseHandle(release);
    write_str("WIN64 registered_wait PASS\n");
}

static void test_file_times(void)
{
    WIN32_FIND_DATAW entry;
    WIN32_FILE_ATTRIBUTE_DATA attrs;
    BY_HANDLE_FILE_INFORMATION info;
    FILE_BASIC_INFO basic;
    FILETIME created, written;
    if (!GetModuleFileNameW(NULL, path, 512))
        fail("current executable", GetLastError());
    HANDLE file = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    if (file == INVALID_HANDLE_VALUE || !GetFileTime(file, &created, NULL, &written))
        fail("read times", GetLastError());
    Sleep(30);
    HANDLE found = FindFirstFileW(path, &entry);
    if (found == INVALID_HANDLE_VALUE || !GetFileAttributesExW(path, GetFileExInfoStandard, &attrs)
        || !GetFileInformationByHandle(file, &info)
        || !GetFileInformationByHandleEx(file, FileBasicInfo, &basic, sizeof basic))
        fail("file metadata", GetLastError());
    if (!written.dwHighDateTime || !mem_eq(&written, &attrs.ftLastWriteTime, 8)
        || !mem_eq(&written, &info.ftLastWriteTime, 8) || !mem_eq(&written, &basic.LastWriteTime, 8)
        || !mem_eq(&written, &entry.ftLastWriteTime, 8) || !mem_eq(&created, &info.ftCreationTime, 8)
        || !mem_eq(&created, &entry.ftCreationTime, 8) || !mem_eq(&created, &attrs.ftCreationTime, 8))
        fail("inconsistent file times", 0);
    FindClose(found);
    CloseHandle(file);
    write_str("WIN64 file_times PASS\n");
}

static void test_automation(void)
{
    IMalloc *allocator = NULL;
    IMalloc *alias = NULL;
    const IID iid = {2, 0, 0, {0xc0, 0, 0, 0, 0, 0, 0, 0x46}};
    if (CoGetMalloc(1, &allocator) != S_OK || !allocator ||
        IMalloc_QueryInterface(allocator, &iid, (void **)&alias) != S_OK || alias != allocator)
        fail("task allocator", 0);
    BYTE *data = IMalloc_Alloc(alias, 12);
    if (!data || IMalloc_GetSize(allocator, data) < 12)
        fail("task alloc", 0);
    data[8] = 27;
    data = CoTaskMemRealloc(data, 4096);
    if (!data || data[8] != 27)
        fail("task realloc", 0);
    IMalloc_Free(allocator, data);
    IMalloc_Release(alias);
    IMalloc_Release(allocator);
    BSTR left = SysAllocStringLen(L"x\0y", 3);
    BSTR right = SysAllocStringLen(L"z", 1);
    BSTR result = NULL;
    if (VarBstrCat(left, right, &result) != S_OK || SysStringLen(result) != 4 ||
        !mem_eq(result, L"x\0yz", 10))
        fail("concat BSTR", 0);
    SysFreeString(result);
    SysFreeString(right);
    SysFreeString(left);
    write_str("WIN64 automation PASS\n");
}

static void test_page_protection(void)
{
    MEMORY_BASIC_INFORMATION mbi;
    DWORD old;
    BYTE *block = VirtualAlloc(NULL, 65536, MEM_RESERVE, PAGE_NOACCESS);
    if (!block || !VirtualAlloc(block, 8192, MEM_COMMIT, PAGE_EXECUTE_READWRITE) ||
        !VirtualQuery(block, &mbi, sizeof(mbi)) || mbi.Protect != PAGE_EXECUTE_READWRITE ||
        mbi.RegionSize != 8192 || !VirtualProtect(block, 4096, PAGE_READWRITE, &old) ||
        old != PAGE_EXECUTE_READWRITE || !VirtualQuery(block + 4096, &mbi, sizeof(mbi)) ||
        mbi.Protect != PAGE_EXECUTE_READWRITE || mbi.RegionSize != 4096 ||
        !VirtualFree(block + 4096, 4096, MEM_DECOMMIT) ||
        !VirtualAlloc(block + 4096, 4096, MEM_COMMIT, PAGE_READWRITE) ||
        !VirtualQuery(block, &mbi, sizeof(mbi)) || mbi.RegionSize != 8192 ||
        mbi.Protect != PAGE_READWRITE || !VirtualFree(block, 0, MEM_RELEASE))
        fail("page protection", GetLastError());
    write_str("WIN64 page_protection PASS\n");
}

static void test_fast_fail(void)
{
    STARTUPINFOW info = {0};
    info.cb = sizeof info;
    static WCHAR args[] = L"process_jobs.exe fastfail";
    if (!GetModuleFileNameW(NULL, path, 512) ||
        !CreateProcessW(path, args, NULL, NULL, FALSE, 0, NULL, NULL, &info, &child))
        fail("fastfail launch", GetLastError());
    DWORD code = STILL_ACTIVE;
    if (WaitForSingleObject(child.hProcess, 5000) ||
        !GetExitCodeProcess(child.hProcess, &code) || code != 0xc0000409u)
        fail("fastfail exit", code);
    CloseHandle(child.hProcess);
    CloseHandle(child.hThread);
    write_str("WIN64 fastfail PASS\n");
}

static DWORD WINAPI exit_worker(LPVOID unused)
{
    (void)unused;
    ExitProcess(37);
}

static DWORD fls_slots[128];

static void fill_fls(void)
{
    for (DWORD i = 0; i < 128; ++i) {
        fls_slots[i] = FlsAlloc(NULL);
        if (fls_slots[i] == FLS_OUT_OF_INDEXES ||
            !FlsSetValue(fls_slots[i], (LPVOID)(ULONG_PTR)GetCurrentProcessId()))
            fail("fls allocate", i);
    }
}

static void test_fls_processes(void)
{
    static WCHAR args[] = L"process_jobs.exe fls";
    STARTUPINFOW info = { .cb = sizeof(info) };
    fill_fls();
    DWORD code = 99;
    if (!GetModuleFileNameW(NULL, path, 512) ||
        !CreateProcessW(path, args, NULL, NULL, FALSE, 0, NULL, NULL, &info, &child) ||
        WaitForSingleObject(child.hProcess, 5000) ||
        !GetExitCodeProcess(child.hProcess, &code) || code)
        fail("child fls", code);
    CloseHandle(child.hProcess);
    CloseHandle(child.hThread);
    for (DWORD i = 0; i < 128; ++i) {
        if ((ULONG_PTR)FlsGetValue(fls_slots[i]) != GetCurrentProcessId() ||
            !FlsFree(fls_slots[i]))
            fail("parent fls", i);
    }
    write_str("WIN64 process_fls PASS\n");
}

static BYTE versions[4096];

static void test_versions(void)
{
    DWORD unused = 77;
    UINT len;
    void *info;
    DWORD size = GetFileVersionInfoSizeW(L"kernel32.dll", &unused);
    if (!size || size > sizeof(versions) || unused ||
        !GetFileVersionInfoW(L"kernel32.dll", 0, size, versions) ||
        !VerQueryValueW(versions, L"\\", &info, &len) || len != sizeof(VS_FIXEDFILEINFO))
        fail("version root", GetLastError());
    VS_FIXEDFILEINFO *fixed = info;
    if (fixed->dwSignature != VS_FFI_SIGNATURE || HIWORD(fixed->dwFileVersionMS) != 10 ||
        !VerQueryValueW(versions, L"\\VarFileInfo\\Translation", &info, &len) || len != 4)
        fail("version translation", GetLastError());
    size = GetFileVersionInfoSizeA("kernel32.dll", NULL);
    if (!size || size > sizeof(versions) || !GetFileVersionInfoA("kernel32.dll", 0, size, versions) ||
        !VerQueryValueA(versions, "\\StringFileInfo\\040904B0\\OriginalFilename", &info, &len) ||
        len != 13 || !mem_eq(info, "kernel32.dll", 13) ||
        !VerQueryValueW(versions, L"\\StringFileInfo\\040904B0\\OriginalFilename", &info, &len) ||
        len != 13 || !mem_eq(info, L"kernel32.dll", 26))
        fail("version strings", GetLastError());
    if (GetFileVersionInfoSizeW(L"process_jobs.exe", NULL) || GetLastError() != ERROR_RESOURCE_DATA_NOT_FOUND)
        fail("missing version", GetLastError());
    write_str("WIN64 versions PASS\n");
}

static const WCHAR section_name[] = L"Local\\aluminos-section-test";

static void section_child(void)
{
    HANDLE h = OpenFileMappingW(FILE_MAP_WRITE, FALSE, section_name);
    volatile DWORD *p = MapViewOfFile(h, FILE_MAP_WRITE, 0, 65536, 4);
    if (!p || *p != 17) ExitProcess(61);
    *p = 29;
    CloseHandle(h);
    /* Leave this view mapped to exercise retirement of just this process. */
    ExitProcess(0);
}

static void test_file_access(void)
{
    typedef LONG (NTAPI *Query)(HANDLE, ULONG, void *, ULONG, ULONG *);
    Query query = (Query)GetProcAddress(GetModuleHandleW(L"ntdll.dll"), "NtQueryObject");
    HANDLE current = GetCurrentProcess(), ro = NULL, alias = NULL;
    HANDLE file = CreateFileW(L"rights.tmp", GENERIC_READ | GENERIC_WRITE, 0,
        NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE, NULL);
    ULONG info[14], needed;
    DWORD bytes;
    char data;
    if (!query || file == INVALID_HANDLE_VALUE || !WriteFile(file, "X", 1, &bytes, NULL) ||
        !DuplicateHandle(current, file, current, &ro, GENERIC_READ, FALSE, 0) ||
        query(ro, 0, info, sizeof(info)-1, &needed) != (LONG)0xc0000004 || needed != sizeof(info) ||
        query(ro, 0, info, sizeof(info), NULL) || info[1] != FILE_GENERIC_READ || info[2] != 2 ||
        query(file, 0, info, sizeof(info), NULL) || info[1] != (FILE_GENERIC_READ | FILE_GENERIC_WRITE))
        fail("file grants", 81);
    if (DuplicateHandle(current, ro, current, &alias, GENERIC_WRITE, FALSE, 0) ||
        GetLastError() != ERROR_ACCESS_DENIED || WriteFile(ro, "Y", 1, &bytes, NULL) ||
        GetLastError() != ERROR_ACCESS_DENIED ||
        CreateFileMappingW(ro, NULL, PAGE_READWRITE, 0, 0, NULL) ||
        GetLastError() != ERROR_ACCESS_DENIED)
        fail("file grant escalation", 82);
    if (SetFilePointer(file, 0, NULL, FILE_BEGIN) != 0 || !CloseHandle(file) ||
        !DuplicateHandle(current, ro, current, &alias, 0, FALSE,
                         DUPLICATE_CLOSE_SOURCE | DUPLICATE_SAME_ACCESS) ||
        query(ro, 0, info, sizeof(info), NULL) != (LONG)0xc0000008 ||
        query(alias, 0, info, sizeof(info), NULL) || info[1] != FILE_GENERIC_READ || info[2] != 1 ||
        !ReadFile(alias, &data, 1, &bytes, NULL) || bytes != 1 || data != 'X' || !CloseHandle(alias))
        fail("file alias lifetime", 83);
    write_str("WIN64 file_grants PASS\n");
}

static void test_sections(void)
{
    HANDLE h = CreateFileMappingW(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE,
        0, 65536 + 4097, section_name);
    DWORD *a = MapViewOfFile(h, FILE_MAP_WRITE, 0, 0, 0);
    DWORD *b = MapViewOfFile(h, FILE_MAP_READ, 0, 0, 0);
    DWORD *c = MapViewOfFile(h, FILE_MAP_WRITE, 0, 65536, 4);
    if (!a || !b || !c || a == b || c == a + 16384 ||
        (((ULONG_PTR)a | (ULONG_PTR)b | (ULONG_PTR)c) & 65535) || *c)
        fail("distinct views", GetLastError());
    MEMORY_BASIC_INFORMATION mbi;
    if (!VirtualQuery(b, &mbi, sizeof(mbi)) || mbi.AllocationBase != b ||
        mbi.Protect != PAGE_READONLY || mbi.Type != MEM_MAPPED || mbi.RegionSize != 73728 ||
        !VirtualQuery(c, &mbi, sizeof(mbi)) || mbi.Protect != PAGE_READWRITE ||
        mbi.RegionSize != 4096)
        fail("view query", GetLastError());
    *c = 17;
    if (a[16384] != 17 || b[16384] != 17) fail("shared data", 1);
    DWORD *copy = MapViewOfFile(h, FILE_MAP_COPY, 0, 65536, 4);
    if (!copy || *copy != 17) fail("copy", GetLastError());
    *copy = 16;
    if (*c != 17 || !UnmapViewOfFile(copy)) fail("copy isolation", 2);
    if (!UnmapViewOfFile(a) || UnmapViewOfFile(a) || GetLastError() != ERROR_INVALID_ADDRESS)
        fail("unmap", GetLastError());
    static WCHAR args[] = L"process_jobs.exe section";
    STARTUPINFOW info = { .cb = sizeof(info) };
    DWORD code = STILL_ACTIVE;
    if (!GetModuleFileNameW(NULL, path, 512) ||
        !CreateProcessW(path, args, NULL, NULL, FALSE, 0, NULL, NULL, &info, &child) ||
        WaitForSingleObject(child.hProcess, 5000) ||
        !GetExitCodeProcess(child.hProcess, &code) || code)
        fail("section child", code);
    CloseHandle(child.hProcess);
    CloseHandle(child.hThread);
    CloseHandle(h);
    if (*c != 29 || !UnmapViewOfFile(c) || b[16384] != 29 || !UnmapViewOfFile(b))
        fail("view lifetime", GetLastError());
    write_str("WIN64 section_views PASS\n");
}

#include "../../arch/x86_64/tests/win64-arithmetic.h"

void mainCRTStartup(void)
{
    const char *args = GetCommandLineA();
    while (*args && *args != ' ') ++args;
    if (*args && mem_eq(args, " isolated", 10))
        test_restricted();
    if (*args && mem_eq(args, " child", 7))
        child_main();

    if (*args && mem_eq(args, " fastfail", 10)) {
        __fastfail(7);
    }
    if (*args && mem_eq(args, " workerexit", 12)) {
        if (!CreateThread(NULL, 0, exit_worker, NULL, 0, NULL))
            fail("worker spawn", GetLastError());
        Sleep(5000);
        ExitProcess(99);
    }
    if (*args && mem_eq(args, " fls", 5)) {
        fill_fls();
        ExitProcess(0);
    }
    if (*args && mem_eq(args, " section", 9)) section_child();
    test_arithmetic_flags();
    test_page_protection();
    test_file_access();
    test_sections();
    test_versions();
    test_fls_processes();
    for (int i = 0; i < 2; ++i) {
        if (LoadLibraryW(L"reject_attach.dll") || GetLastError() != ERROR_DLL_INIT_FAILED ||
            GetModuleHandleW(L"reject_attach.dll"))
            fail("rejected DllMain", GetLastError());
    }
    write_str("WIN64 reject_attach PASS\n");
    test_fast_fail();
    HANDLE timer = CreateWaitableTimerW(NULL, TRUE, NULL);
    LARGE_INTEGER due;
    due.QuadPart = -300000;
    if (!timer || !SetWaitableTimer(timer, &due, 0, NULL, NULL, FALSE) ||
        !CancelWaitableTimer(timer) || WaitForSingleObject(timer, 45) != WAIT_TIMEOUT)
        fail("cancel timer", GetLastError());
    due.QuadPart = -10000;
    if (!SetWaitableTimer(timer, &due, 0, NULL, NULL, FALSE) ||
        WaitForSingleObject(timer, 500) || !CancelWaitableTimer(timer) || WaitForSingleObject(timer, 0))
        fail("signaled timer", GetLastError());
    CloseHandle(timer);
    write_str("WIN64 waitable_timer PASS\n");
    test_automation();
    test_file_times();
    test_waits();
    HANDLE job = CreateJobObjectW(NULL, NULL);
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS |
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    limits.ProcessMemoryLimit = 32*mib;
    if (!job || !SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits, sizeof limits))
        fail("job limits", GetLastError());
    HANDLE server = CreateNamedPipeW(channel, PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED,
        PIPE_TYPE_BYTE, 1, 4096, 4096, 0, NULL);
    HANDLE port = CreateIoCompletionPort(server, NULL, 77, 1);
    SECURITY_ATTRIBUTES sa = {sizeof sa, NULL, TRUE};
    HANDLE client = CreateFileW(channel, GENERIC_WRITE, 0, &sa, OPEN_EXISTING, 0, NULL);
    if (!port || server == INVALID_HANDLE_VALUE || client == INVALID_HANDLE_VALUE)
        fail("pipe", GetLastError());
    char bytes[4];
    DWORD size = 0;
    if (ReadFile(server, bytes, sizeof bytes, &size, &io) || GetLastError() != ERROR_IO_PENDING)
        fail("pending read", GetLastError());

    SIZE_T length = 0;
    InitializeProcThreadAttributeList(NULL, 2, 0, &length);
    HANDLE heap = GetProcessHeap();
    LPPROC_THREAD_ATTRIBUTE_LIST attrs = HeapAlloc(heap, 0, length);
    if (!attrs || !InitializeProcThreadAttributeList(attrs, 2, 0, &length) ||
        !UpdateProcThreadAttribute(attrs, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &client, sizeof client, NULL, NULL) ||
        !UpdateProcThreadAttribute(attrs, 0, PROC_THREAD_ATTRIBUTE_JOB_LIST, &job, sizeof job, NULL, NULL))
        fail("attributes", GetLastError());
    startup.StartupInfo.cb = sizeof startup;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdOutput = client;
    startup.lpAttributeList = attrs;
    HANDLE source = NULL, primary = NULL;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &source) ||
        !DuplicateTokenEx(source, TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY,
            NULL, SecurityImpersonation, TokenPrimary, &primary))
        fail("primary token", GetLastError());
    if (!GetModuleFileNameW(NULL, path, 512))
        fail("module name", GetLastError());
    if (CreateProcessAsUserW(source, path, command, NULL, NULL, TRUE,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED, NULL, NULL, &startup.StartupInfo, &child)
        || GetLastError() != ERROR_ACCESS_DENIED)
        fail("insufficient token access", GetLastError());
    if (!CreateProcessAsUserW(primary, path, command, NULL, NULL, TRUE,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED, NULL, NULL, &startup.StartupInfo, &child))
        fail("create", GetLastError());
    HANDLE snap = check_identity(0);
    CloseHandle(primary);
    CloseHandle(source);
    DeleteProcThreadAttributeList(attrs);
    HeapFree(heap, 0, attrs);
    if (!CloseHandle(client) || ResumeThread(child.hThread) == (DWORD)-1)
        fail("resume", GetLastError());
    ULONG_PTR key = 0;
    OVERLAPPED *completed = NULL;
    BOOL ok = GetQueuedCompletionStatus(port, &size, &key, &completed, 5000);
    DWORD code = STILL_ACTIVE;
    if (WaitForSingleObject(child.hProcess, 5000) || !GetExitCodeProcess(child.hProcess, &code) || code)
        fail("child exit", code);
    check_past(snap);
    if (!ok || size != 4 || key != 77 || completed != &io || !mem_eq(bytes, "done", 4))
        fail("completion", size);
    CloseHandle(child.hProcess);
    CloseHandle(child.hThread);
    CloseHandle(server);
    CloseHandle(port);
    CloseHandle(job);
    write_str("WIN64 process_jobs PASS\n");
    ExitProcess(0);
}
