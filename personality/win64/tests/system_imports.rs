#![forbid(unsafe_code)]

use aluminos_win64::abi::{Win32Api, is_vulkan_dll};
use aluminos_win64::extended_abi::{ExtendedWin32Api, is_cp2077_builtin_dll};
use aluminos_win64::system_abi::{SystemWin32Api, is_geekbench_builtin_dll};
use aluminos_win64::winhttp::{
    ERROR_INVALID_HANDLE, ERROR_WINHTTP_HEADER_NOT_FOUND, ERROR_WINHTTP_INCORRECT_HANDLE_STATE,
    ERROR_WINHTTP_INCORRECT_HANDLE_TYPE, ERROR_WINHTTP_INVALID_URL,
    ERROR_WINHTTP_UNRECOGNIZED_SCHEME, HeaderQueryResult, INTERNET_SCHEME_HTTP,
    INTERNET_SCHEME_HTTPS, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_RECEIVE_TIMEOUT,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CONTENT_TYPE, WINHTTP_QUERY_CUSTOM,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_FLAG_REQUEST_HEADERS, WINHTTP_QUERY_LOCATION,
    WINHTTP_QUERY_RAW_HEADERS, WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_QUERY_STATUS_CODE,
    WINHTTP_QUERY_STATUS_TEXT, WinHttpHandleTable, crack_url, is_managed_http_header,
    merge_request_headers, normalize_authority, normalize_object_path, normalize_port,
    parse_header_block, query_response_header,
};

// Complete non-CRT import table from Geekbench 7.1.0 (geekbench_avx2.exe / geekbench_x86_64.exe).
// The 3 runtime-extra kernel hooks (advapi32!SystemFunction036, kernel32!AddDllDirectory,
// kernel32!RemoveDllDirectory) are verified separately in kernel win64_runtime tests.
const GEEKBENCH_IMPORTS: &[(&str, &[&str], &[u16])] = &[
    (
        "advapi32.dll",
        &[
            "AdjustTokenPrivileges",
            "AllocateAndInitializeSid",
            "ConvertStringSecurityDescriptorToSecurityDescriptorW",
            "CryptAcquireContextA",
            "CryptAcquireContextW",
            "CryptGenRandom",
            "CryptReleaseContext",
            "FreeSid",
            "GetSecurityInfo",
            "GetUserNameW",
            "LookupPrivilegeValueA",
            "LookupPrivilegeValueW",
            "OpenProcessToken",
            "RegCloseKey",
            "RegConnectRegistryW",
            "RegCreateKeyExA",
            "RegCreateKeyExW",
            "RegCreateKeyW",
            "RegDeleteKeyExW",
            "RegDeleteKeyW",
            "RegDeleteValueW",
            "RegEnumKeyExA",
            "RegEnumKeyExW",
            "RegEnumValueW",
            "RegFlushKey",
            "RegGetValueW",
            "RegLoadKeyW",
            "RegOpenKeyExA",
            "RegOpenKeyExW",
            "RegQueryInfoKeyW",
            "RegQueryValueExA",
            "RegQueryValueExW",
            "RegSaveKeyW",
            "RegSetValueExA",
            "RegSetValueExW",
            "SetEntriesInAclA",
            "SetSecurityInfo",
            "SystemFunction036",
        ],
        &[],
    ),
    (
        "api-ms-win-core-path-l1-1-0.dll",
        &["PathCchCombineEx", "PathCchSkipRoot"],
        &[],
    ),
    (
        "bcrypt.dll",
        &[
            "BCryptCloseAlgorithmProvider",
            "BCryptGenRandom",
            "BCryptOpenAlgorithmProvider",
        ],
        &[],
    ),
    ("iphlpapi.dll", &["GetAdaptersAddresses"], &[]),
    (
        "kernel32.dll",
        &[
            "AcquireSRWLockExclusive",
            "AcquireSRWLockShared",
            "AddDllDirectory",
            "AddVectoredExceptionHandler",
            "AreFileApisANSI",
            "AssignProcessToJobObject",
            "CancelIo",
            "CancelIoEx",
            "CancelSynchronousIo",
            "CloseHandle",
            "CompareStringOrdinal",
            "ConnectNamedPipe",
            "ConvertThreadToFiberEx",
            "CopyFile2",
            "CopyFileA",
            "CopyFileW",
            "CreateDirectoryW",
            "CreateEventA",
            "CreateEventExA",
            "CreateEventW",
            "CreateFiber",
            "CreateFile2",
            "CreateFileA",
            "CreateFileMappingA",
            "CreateFileMappingW",
            "CreateFileW",
            "CreateHardLinkW",
            "CreateIoCompletionPort",
            "CreateJobObjectW",
            "CreateMutexA",
            "CreateMutexW",
            "CreateNamedPipeA",
            "CreateNamedPipeW",
            "CreatePipe",
            "CreateProcessA",
            "CreateProcessW",
            "CreateSemaphoreA",
            "CreateSemaphoreExA",
            "CreateSymbolicLinkW",
            "CreateThread",
            "CreateToolhelp32Snapshot",
            "CreateWaitableTimerExW",
            "DebugBreak",
            "DeleteCriticalSection",
            "DeleteFiber",
            "DeleteFileA",
            "DeleteFileW",
            "DeleteProcThreadAttributeList",
            "DeviceIoControl",
            "DuplicateHandle",
            "EnterCriticalSection",
            "ExitProcess",
            "ExpandEnvironmentStringsW",
            "FileTimeToSystemTime",
            "FillConsoleOutputAttribute",
            "FillConsoleOutputCharacterW",
            "FindClose",
            "FindFirstFileExA",
            "FindFirstFileExW",
            "FindFirstFileW",
            "FindFirstVolumeW",
            "FindNextFileA",
            "FindNextFileW",
            "FindNextVolumeW",
            "FindVolumeClose",
            "FlsAlloc",
            "FlsGetValue",
            "FlsSetValue",
            "FlushFileBuffers",
            "FlushViewOfFile",
            "FormatMessageA",
            "FormatMessageW",
            "FreeEnvironmentStringsW",
            "FreeLibrary",
            "GenerateConsoleCtrlEvent",
            "GetACP",
            "GetActiveProcessorCount",
            "GetCommandLineW",
            "GetComputerNameA",
            "GetConsoleCP",
            "GetConsoleCursorInfo",
            "GetConsoleMode",
            "GetConsoleOutputCP",
            "GetConsoleScreenBufferInfo",
            "GetConsoleTitleW",
            "GetCurrentDirectoryW",
            "GetCurrentProcess",
            "GetCurrentProcessId",
            "GetCurrentProcessorNumber",
            "GetCurrentThread",
            "GetCurrentThreadId",
            "GetCurrentThreadStackLimits",
            "GetDiskFreeSpaceA",
            "GetDiskFreeSpaceExA",
            "GetDiskFreeSpaceExW",
            "GetDiskFreeSpaceW",
            "GetDriveTypeW",
            "GetEnvironmentStringsW",
            "GetEnvironmentVariableW",
            "GetExitCodeProcess",
            "GetExitCodeThread",
            "GetFileAttributesA",
            "GetFileAttributesExW",
            "GetFileAttributesW",
            "GetFileInformationByHandle",
            "GetFileInformationByHandleEx",
            "GetFileSize",
            "GetFileSizeEx",
            "GetFileType",
            "GetFinalPathNameByHandleW",
            "GetFullPathNameA",
            "GetFullPathNameW",
            "GetHandleInformation",
            "GetLargePageMinimum",
            "GetLastError",
            "GetLocaleInfoA",
            "GetLocaleInfoEx",
            "GetLogicalDriveStringsW",
            "GetLogicalProcessorInformationEx",
            "GetLongPathNameW",
            "GetModuleFileNameA",
            "GetModuleFileNameW",
            "GetModuleHandleA",
            "GetModuleHandleExA",
            "GetModuleHandleW",
            "GetNamedPipeHandleStateA",
            "GetNamedPipeHandleStateW",
            "GetNativeSystemInfo",
            "GetNumaHighestNodeNumber",
            "GetNumaNodeProcessorMask",
            "GetNumberOfConsoleInputEvents",
            "GetOEMCP",
            "GetOverlappedResult",
            "GetPriorityClass",
            "GetProcAddress",
            "GetProcessAffinityMask",
            "GetProcessGroupAffinity",
            "GetProcessHeap",
            "GetProcessIoCounters",
            "GetProcessTimes",
            "GetQueuedCompletionStatus",
            "GetShortPathNameW",
            "GetStartupInfoW",
            "GetStdHandle",
            "GetStringTypeW",
            "GetSystemCpuSetInformation",
            "GetSystemInfo",
            "GetSystemPowerStatus",
            "GetSystemTime",
            "GetSystemTimeAsFileTime",
            "GetSystemTimePreciseAsFileTime",
            "GetTempPathA",
            "GetTempPathW",
            "GetThreadGroupAffinity",
            "GetThreadId",
            "GetThreadTimes",
            "GetTickCount",
            "GetTickCount64",
            "GetTimeZoneInformation",
            "GetVersion",
            "GetVersionExA",
            "GetVersionExW",
            "GetVolumePathNameW",
            "GetVolumePathNamesForVolumeNameW",
            "GlobalFree",
            "GlobalMemoryStatusEx",
            "HeapAlloc",
            "HeapCompact",
            "HeapCreate",
            "HeapDestroy",
            "HeapFree",
            "HeapReAlloc",
            "HeapSize",
            "HeapValidate",
            "InitOnceBeginInitialize",
            "InitOnceComplete",
            "InitOnceExecuteOnce",
            "InitializeConditionVariable",
            "InitializeCriticalSection",
            "InitializeCriticalSectionEx",
            "InitializeProcThreadAttributeList",
            "InitializeSListHead",
            "InitializeSRWLock",
            "IsDebuggerPresent",
            "IsProcessorFeaturePresent",
            "IsThreadAFiber",
            "IsValidCodePage",
            "K32EnumProcessModulesEx",
            "K32GetProcessMemoryInfo",
            "LCMapStringEx",
            "LCMapStringW",
            "LeaveCriticalSection",
            "LoadLibraryA",
            "LoadLibraryExA",
            "LoadLibraryW",
            "LocalAlloc",
            "LocalFree",
            "LockFile",
            "LockFileEx",
            "MapViewOfFile",
            "MoveFileA",
            "MoveFileExA",
            "MoveFileExW",
            "MoveFileW",
            "MultiByteToWideChar",
            "NeedCurrentDirectoryForExePathW",
            "OpenEventW",
            "OpenFileMappingW",
            "OpenMutexW",
            "OpenProcess",
            "OutputDebugStringA",
            "OutputDebugStringW",
            "PeekNamedPipe",
            "PostQueuedCompletionStatus",
            "Process32First",
            "Process32Next",
            "PssCaptureSnapshot",
            "PssFreeSnapshot",
            "PssQuerySnapshot",
            "QueryPerformanceCounter",
            "QueryPerformanceFrequency",
            "QueueUserWorkItem",
            "RaiseException",
            "ReOpenFile",
            "ReadConsoleInputW",
            "ReadConsoleW",
            "ReadDirectoryChangesW",
            "ReadFile",
            "RegisterWaitForSingleObject",
            "ReleaseMutex",
            "ReleaseSRWLockExclusive",
            "ReleaseSRWLockShared",
            "ReleaseSemaphore",
            "RemoveDirectoryW",
            "RemoveDllDirectory",
            "RemoveVectoredExceptionHandler",
            "ResetEvent",
            "ResumeThread",
            "RtlCaptureContext",
            "RtlLookupFunctionEntry",
            "RtlVirtualUnwind",
            "SearchPathA",
            "SearchPathW",
            "SetConsoleCtrlHandler",
            "SetConsoleCursorInfo",
            "SetConsoleCursorPosition",
            "SetConsoleMode",
            "SetConsoleTextAttribute",
            "SetConsoleTitleW",
            "SetCurrentDirectoryW",
            "SetEndOfFile",
            "SetEnvironmentVariableW",
            "SetErrorMode",
            "SetEvent",
            "SetFileAttributesW",
            "SetFileCompletionNotificationModes",
            "SetFileInformationByHandle",
            "SetFilePointer",
            "SetFilePointerEx",
            "SetFileTime",
            "SetHandleInformation",
            "SetInformationJobObject",
            "SetLastError",
            "SetNamedPipeHandleState",
            "SetPriorityClass",
            "SetProcessAffinityMask",
            "SetProcessInformation",
            "SetThreadAffinityMask",
            "SetThreadExecutionState",
            "SetThreadGroupAffinity",
            "SetThreadIdealProcessor",
            "SetThreadPriority",
            "SetUnhandledExceptionFilter",
            "SetWaitableTimerEx",
            "Sleep",
            "SleepConditionVariableCS",
            "SleepConditionVariableSRW",
            "SwitchToFiber",
            "SwitchToThread",
            "SystemTimeToFileTime",
            "TerminateProcess",
            "TerminateThread",
            "TlsAlloc",
            "TlsFree",
            "TlsGetValue",
            "TlsSetValue",
            "TryAcquireSRWLockExclusive",
            "TryAcquireSRWLockShared",
            "TryEnterCriticalSection",
            "UnhandledExceptionFilter",
            "UnlockFile",
            "UnlockFileEx",
            "UnmapViewOfFile",
            "UnregisterWait",
            "UnregisterWaitEx",
            "UpdateProcThreadAttribute",
            "VerSetConditionMask",
            "VerifyVersionInfoA",
            "VirtualAlloc",
            "VirtualFree",
            "VirtualQuery",
            "WaitForMultipleObjects",
            "WaitForSingleObject",
            "WaitForSingleObjectEx",
            "WaitNamedPipeW",
            "WakeAllConditionVariable",
            "WakeConditionVariable",
            "WideCharToMultiByte",
            "WriteConsoleInputW",
            "WriteConsoleW",
            "WriteFile",
        ],
        &[],
    ),
    (
        "ole32.dll",
        &[
            "CoCreateInstance",
            "CoInitialize",
            "CoInitializeEx",
            "CoInitializeSecurity",
            "CoSetProxyBlanket",
            "CoTaskMemFree",
            "CoUninitialize",
            "OleRun",
        ],
        &[],
    ),
    ("oleaut32.dll", &[], &[2, 6, 8, 9]),
    (
        "powrprof.dll",
        &[
            "CallNtPowerInformation",
            "PowerGetActiveScheme",
            "PowerReadFriendlyName",
        ],
        &[],
    ),
    (
        "rpcrt4.dll",
        &["RpcStringFreeA", "UuidCreate", "UuidToStringA"],
        &[],
    ),
    (
        "setupapi.dll",
        &[
            "SetupDiDestroyDeviceInfoList",
            "SetupDiEnumDeviceInterfaces",
            "SetupDiGetClassDevsA",
            "SetupDiGetDeviceInterfaceDetailA",
        ],
        &[],
    ),
    (
        "shell32.dll",
        &["SHFileOperationW", "SHGetFolderPathA", "SHGetKnownFolderPath"],
        &[],
    ),
    (
        "user32.dll",
        &[
            "DispatchMessageA",
            "GetMessageA",
            "GetSystemMetrics",
            "MapVirtualKeyW",
            "TranslateMessage",
        ],
        &[],
    ),
    ("userenv.dll", &["GetUserProfileDirectoryW"], &[]),
    (
        "version.dll",
        &[
            "GetFileVersionInfoSizeW",
            "GetFileVersionInfoW",
            "VerQueryValueW",
        ],
        &[],
    ),
    (
        "winhttp.dll",
        &[
            "WinHttpCloseHandle",
            "WinHttpConnect",
            "WinHttpGetIEProxyConfigForCurrentUser",
            "WinHttpGetProxyForUrl",
            "WinHttpOpen",
            "WinHttpOpenRequest",
            "WinHttpQueryDataAvailable",
            "WinHttpQueryHeaders",
            "WinHttpReadData",
            "WinHttpReceiveResponse",
            "WinHttpSendRequest",
            "WinHttpSetOption",
        ],
        &[],
    ),
    (
        "ws2_32.dll",
        &[
            "WSADuplicateSocketW",
            "WSAGetOverlappedResult",
            "WSAIoctl",
            "WSARecv",
            "WSARecvFrom",
            "WSASend",
            "WSASendTo",
            "WSASocketW",
            "inet_pton",
        ],
        &[
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 13, 14, 16, 18, 19, 21, 22, 23, 111, 112, 115, 116,
        ],
    ),
];

fn is_kernel_extra(dll: &str, name: &str) -> bool {
    (dll.eq_ignore_ascii_case("advapi32.dll") && name == "SystemFunction036")
        || (dll.eq_ignore_ascii_case("kernel32.dll")
            && matches!(name, "AddDllDirectory" | "RemoveDllDirectory"))
}

#[test]
fn all_geekbench7_non_crt_imports_and_ordinals_resolve() {
    let mut total = 0usize;
    for &(dll, names, ordinals) in GEEKBENCH_IMPORTS {
        for &name in names {
            total += 1;
            let resolved = Win32Api::lookup(dll, name).is_some()
                || ExtendedWin32Api::lookup(dll, name).is_some()
                || SystemWin32Api::lookup(dll, name).is_some()
                || is_kernel_extra(dll, name);
            assert!(resolved, "missing Geekbench 7 named import {dll}!{name}");
        }
        for &ordinal in ordinals {
            total += 1;
            assert!(
                ExtendedWin32Api::lookup_ordinal(dll, ordinal).is_some(),
                "missing Geekbench 7 ordinal import {dll}!#{ordinal}"
            );
        }
    }
    assert_eq!(total, 432);
}

#[test]
fn all_geekbench7_companion_dll_imports_resolve() {
    // Companion DLLs loaded dynamically by Geekbench 7 (cpuidsdk64.dll, pl_opencl_x86_64.dll, amd_ags_x64.dll).
    let companion: &[(&str, &[&str], &[u16])] = &[
        (
            "kernel32.dll",
            &[
                "CompareStringA",
                "FindResourceA",
                "GetCommState",
                "GetCommTimeouts",
                "OpenMutexA",
                "PurgeComm",
                "SetDllDirectoryA",
                "SizeofResource",
                "lstrcmpiA",
                "lstrlenA",
            ],
            &[],
        ),
        (
            "advapi32.dll",
            &[
                "AddAccessAllowedAce",
                "CreateServiceW",
                "DeleteService",
                "GetLengthSid",
                "GetSidSubAuthority",
                "GetSidSubAuthorityCount",
                "GetTokenInformation",
                "InitializeAcl",
                "InitializeSecurityDescriptor",
                "IsValidSecurityDescriptor",
                "OpenThreadToken",
                "RegEnumValueA",
                "SetSecurityDescriptorDacl",
                "SetSecurityDescriptorGroup",
                "SetSecurityDescriptorOwner",
            ],
            &[],
        ),
        ("gdi32.dll", &["CreateDCA"], &[]),
        ("iphlpapi.dll", &["GetAdaptersInfo", "GetIfEntry"], &[]),
        ("oleaut32.dll", &["SysStringLen", "SysAllocStringByteLen"], &[7, 150]),
        (
            "setupapi.dll",
            &[
                "CM_Get_Child",
                "CM_Get_DevNode_Registry_PropertyW",
                "CM_Get_DevNode_Status",
                "CM_Get_Device_IDW",
                "CM_Get_Sibling",
                "CM_Open_DevNode_Key",
            ],
            &[],
        ),
        ("shlwapi.dll", &["PathAppendA"], &[]),
        ("user32.dll", &["wsprintfA"], &[]),
    ];

    let mut total = 0usize;
    for &(dll, names, ordinals) in companion {
        for &name in names {
            total += 1;
            let resolved = Win32Api::lookup(dll, name).is_some()
                || ExtendedWin32Api::lookup(dll, name).is_some()
                || SystemWin32Api::lookup(dll, name).is_some();
            assert!(resolved, "missing Geekbench 7 companion import {dll}!{name}");
        }
        for &ordinal in ordinals {
            total += 1;
            assert!(
                ExtendedWin32Api::lookup_ordinal(dll, ordinal).is_some(),
                "missing Geekbench 7 companion ordinal {dll}!#{ordinal}"
            );
        }
    }
    assert_eq!(total, 40);
}

#[test]
fn geekbench_dynamic_lookups_and_builtin_dlls_resolve() {
    assert!(is_vulkan_dll("vulkan-1.dll"));
    assert!(is_cp2077_builtin_dll("ws2_32.dll"));
    for dll in ["WINHTTP.dll", "winhttp", "USERENV.dll", "RPCRT4.dll"] {
        assert!(is_geekbench_builtin_dll(dll), "expected builtin: {dll}");
    }
    assert!(!is_geekbench_builtin_dll("unknown.dll"));
    for (dll, name) in [
        ("kernel32.dll", "GetActiveProcessorGroupCount"),
        ("kernel32.dll", "GetMaximumProcessorCount"),
        ("kernel32.dll", "GetMaximumProcessorGroupCount"),
        ("kernelbase.dll", "PathCchSkipRoot"),
        ("api-ms-win-core-path-l1-1-0.dll", "PathCchSkipRoot"),
        ("ntdll.dll", "RtlGetVersion"),
        ("ntdll.dll", "RtlNtStatusToDosError"),
        ("winhttp.dll", "WinHttpAddRequestHeaders"),
        ("winhttp.dll", "WinHttpWriteData"),
        ("winhttp.dll", "WinHttpCrackUrl"),
    ] {
        assert!(
            SystemWin32Api::lookup(dll, name).is_some(),
            "missing dynamic Geekbench lookup {dll}!{name}"
        );
    }
}

#[test]
fn winhttp_url_and_header_normalization_satisfies_native_http_rules() {
    assert_eq!(normalize_port(0, true), 443);
    assert_eq!(normalize_port(0, false), 80);
    assert_eq!(normalize_port(8443, true), 8443);

    assert_eq!(normalize_authority("browser.geekbench.com", 443, true), "browser.geekbench.com");
    assert_eq!(
        normalize_authority("browser.geekbench.com", 8443, true),
        "browser.geekbench.com:8443"
    );

    assert_eq!(normalize_object_path(None), "/");
    assert_eq!(normalize_object_path(Some("")), "/");
    assert_eq!(
        normalize_object_path(Some("api/v1/benchmarks#frag")),
        "/api/v1/benchmarks"
    );
    assert_eq!(
        normalize_object_path(Some("https://browser.geekbench.com/v6/cpu/upload?x=1 2#top")),
        "/v6/cpu/upload?x=1%202"
    );

    let parsed = parse_header_block(
        "Host: browser.geekbench.com\r\nContent-Type: application/json\r\nContent-Length: 42\r\nAccept-Encoding: gzip\r\nX-Geekbench: 7.1.0\r\n",
    );
    assert_eq!(parsed.len(), 5);
    assert!(is_managed_http_header("Content-Length"));
    assert!(is_managed_http_header("host"));
    assert!(!is_managed_http_header("Content-Type"));

    let merged = merge_request_headers(
        Some("Geekbench/7.1.0"),
        &parsed,
        &[(String::from("content-type"), String::from("application/octet-stream"))],
    );
    assert_eq!(
        merged,
        vec![
            (
                String::from("Content-Type"),
                String::from("application/octet-stream")
            ),
            (String::from("X-Geekbench"), String::from("7.1.0")),
            (String::from("User-Agent"), String::from("Geekbench/7.1.0")),
        ]
    );

    let cracked = crack_url("https://browser.geekbench.com:8443/api/v1/upload?mode=cpu").unwrap();
    assert_eq!(cracked.scheme, "https");
    assert_eq!(cracked.scheme_id, INTERNET_SCHEME_HTTPS);
    assert_eq!(cracked.host, "browser.geekbench.com");
    assert_eq!(cracked.port, 8443);
    assert_eq!(cracked.path, "/api/v1/upload");
    assert_eq!(cracked.extra, "?mode=cpu");

    let http_url = crack_url("http://example.com").unwrap();
    assert_eq!(http_url.scheme_id, INTERNET_SCHEME_HTTP);
    assert_eq!(http_url.port, 80);
    assert_eq!(http_url.path, "/");

    assert_eq!(crack_url("ftp://example.com"), Err(ERROR_WINHTTP_UNRECOGNIZED_SCHEME));
    assert_eq!(crack_url("https://:443/path"), Err(ERROR_WINHTTP_INVALID_URL));
}

#[test]
fn winhttp_handle_table_and_header_queries_round_trip() {
    let mut table = WinHttpHandleTable::new();
    let session = table.open_session(Some("Geekbench/7.1.0")).unwrap();
    assert!(table.set_timeout_option(session, WINHTTP_OPTION_RECEIVE_TIMEOUT, 45_000).is_ok());
    let conn = table.connect(session, "browser.geekbench.com", 0).unwrap();
    assert_eq!(
        table.connect(conn, "browser.geekbench.com", 443),
        Err(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE)
    );
    let req = table
        .open_request(conn, Some("post"), Some("/v7/upload"), WINHTTP_FLAG_SECURE)
        .unwrap();

    // Querying response headers before receiving a response fails cleanly.
    assert_eq!(
        table.query_headers(req, WINHTTP_QUERY_STATUS_CODE, None),
        Err(ERROR_WINHTTP_INCORRECT_HANDLE_STATE)
    );

    table
        .add_request_headers(req, "Content-Type: application/json\r\n")
        .unwrap();
    let prepared = table
        .stage_send(
            req,
            Some("X-Test: yes\r\nHost: ignored.example\r\n"),
            b"{\"score\":1234}",
            14,
        )
        .unwrap()
        .expect("single-shot request prepares immediately");
    assert_eq!(prepared.host, "browser.geekbench.com");
    assert_eq!(prepared.authority, "browser.geekbench.com");
    assert_eq!(prepared.port, 443);
    assert!(prepared.secure);
    assert_eq!(prepared.method, "POST");
    assert_eq!(prepared.path, "/v7/upload");
    assert_eq!(prepared.body, b"{\"score\":1234}");
    assert_eq!(prepared.timeout_ms, 45_000);
    assert!(prepared
        .headers
        .iter()
        .any(|(k, v)| k == "Content-Type" && v == "application/json"));
    assert!(prepared
        .headers
        .iter()
        .any(|(k, v)| k == "X-Test" && v == "yes"));
    assert!(prepared
        .headers
        .iter()
        .any(|(k, v)| k == "User-Agent" && v == "Geekbench/7.1.0"));
    assert!(!prepared
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("host")));

    let body = b"{\"url\":\"https://browser.geekbench.com/v7/cpu/99999\"}".to_vec();
    let resp_headers = vec![
        (String::from("Content-Type"), String::from("application/json")),
        (
            String::from("Location"),
            String::from("https://browser.geekbench.com/v7/cpu/99999"),
        ),
        (String::from("X-Custom"), String::from("alpha")),
        (String::from("x-custom"), String::from("beta")),
    ];
    table.complete_send(req, 201, resp_headers.clone(), body.clone()).unwrap();
    table.mark_received(req).unwrap();

    assert_eq!(
        table.query_headers(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None),
        Ok(HeaderQueryResult::Number(201))
    );
    assert_eq!(
        table.query_headers(req, WINHTTP_QUERY_STATUS_CODE, None),
        Ok(HeaderQueryResult::Text(String::from("201")))
    );
    assert_eq!(
        table.query_headers(req, WINHTTP_QUERY_STATUS_TEXT, None),
        Ok(HeaderQueryResult::Text(String::from("Created")))
    );
    assert_eq!(
        table.query_headers(
            req,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            None
        ),
        Ok(HeaderQueryResult::Number(body.len() as u32))
    );
    assert_eq!(
        table.query_headers(req, WINHTTP_QUERY_CONTENT_TYPE, None),
        Ok(HeaderQueryResult::Text(String::from("application/json")))
    );
    assert_eq!(
        table.query_headers(req, WINHTTP_QUERY_LOCATION, None),
        Ok(HeaderQueryResult::Text(String::from(
            "https://browser.geekbench.com/v7/cpu/99999"
        )))
    );
    assert_eq!(
        table.query_headers(req, WINHTTP_QUERY_CUSTOM, Some("X-Custom")),
        Ok(HeaderQueryResult::Text(String::from("alpha, beta")))
    );
    assert_eq!(
        table.query_headers(req, WINHTTP_QUERY_CUSTOM, Some("X-Missing")),
        Err(ERROR_WINHTTP_HEADER_NOT_FOUND)
    );
    assert_eq!(
        table.query_headers(
            req,
            WINHTTP_QUERY_CUSTOM | WINHTTP_QUERY_FLAG_REQUEST_HEADERS,
            Some("X-Test")
        ),
        Ok(HeaderQueryResult::Text(String::from("yes")))
    );

    let crlf = query_response_header(
        WINHTTP_QUERY_RAW_HEADERS_CRLF,
        None,
        201,
        &resp_headers,
        body.len(),
    )
    .unwrap();
    assert!(matches!(crlf, HeaderQueryResult::Text(ref s) if s.starts_with("HTTP/1.1 201 Created\r\n") && s.ends_with("\r\n\r\n")));

    let raw_nul = query_response_header(
        WINHTTP_QUERY_RAW_HEADERS,
        None,
        201,
        &resp_headers,
        body.len(),
    )
    .unwrap();
    assert!(matches!(raw_nul, HeaderQueryResult::Text(ref s) if s.ends_with("\0\0")));

    // Chunked reading until EOF (0 bytes remaining).
    assert_eq!(table.available_bytes(req), Ok(body.len()));
    let chunk1 = table.read_body(req, 16).unwrap();
    assert_eq!(chunk1, &body[..16]);
    assert_eq!(table.available_bytes(req), Ok(body.len() - 16));
    let chunk2 = table.read_body(req, 1024).unwrap();
    assert_eq!(chunk2, &body[16..]);
    assert_eq!(table.available_bytes(req), Ok(0));
    assert_eq!(table.read_body(req, 64), Ok(Vec::new()));

    // Streaming WinHttpWriteData path.
    let req2 = table
        .open_request(conn, Some("POST"), Some("/stream"), WINHTTP_FLAG_SECURE)
        .unwrap();
    assert_eq!(table.stage_send(req2, None, b"part1", 10).unwrap(), None);
    assert_eq!(table.write_data(req2, b"part2"), Ok(5));
    let deferred = table.prepare_pending_send(req2).unwrap().unwrap();
    assert_eq!(deferred.body, b"part1part2");

    assert!(table.close(req2));
    assert!(table.close(req));
    assert!(table.close(conn));
    assert!(table.close(session));
    assert!(!table.close(session));
    assert_eq!(table.available_bytes(req), Err(ERROR_INVALID_HANDLE));
}
