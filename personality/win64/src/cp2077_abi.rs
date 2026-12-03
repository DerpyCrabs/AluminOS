//! Additional Win32 export identities used by Cyberpunk 2077.

fn dll_stem(dll: &str) -> &str {
    match dll.rsplit_once('.') {
        Some((stem, suffix)) if suffix.eq_ignore_ascii_case("dll") => stem,
        _ => dll,
    }
}

pub fn is_cp2077_builtin_dll(dll: &str) -> bool {
    let stem = dll_stem(dll);
    [
        "shell32",
        "shlwapi",
        "xinput9_1_0",
        "ole32",
        "oleaut32",
        "powrprof",
        "ws2_32",
        "hid",
        "dbghelp",
    ]
    .iter()
    .any(|candidate| stem.eq_ignore_ascii_case(candidate))
}

macro_rules! exports {
    ($($dll:literal => [$($api:ident $(= $ordinal:literal)?),* $(,)?]),* $(,)?) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Cp2077Api { $($($api,)*)* }

        impl Cp2077Api {
            pub fn lookup(dll: &str, name: &str) -> Option<Self> {
                let stem = dll_stem(dll);
                $(if stem.eq_ignore_ascii_case($dll) {
                    return match name {
                        $(stringify!($api) => Some(Self::$api),)*
                        _ => None,
                    };
                })*
                None
            }

            pub fn lookup_ordinal(dll: &str, ordinal: u16) -> Option<Self> {
                let stem = dll_stem(dll);
                $($($(if ordinal == $ordinal && stem.eq_ignore_ascii_case($dll) {
                    return Some(Self::$api);
                })?)*)*
                None
            }
        }
    };
}

exports! {
    "kernel32" => [
        CancelIo,
        CancelIoEx,
        CopyFileW,
        CreateEventExA,
        CreatePipe,
        CreateProcessW,
        CreateToolhelp32Snapshot,
        EnumSystemLocalesW,
        FileTimeToLocalFileTime,
        FileTimeToSystemTime,
        FindFirstFileExW,
        FindNextFileW,
        FlsAlloc,
        FlsSetValue,
        FreeEnvironmentStringsW,
        GetConsoleOutputCP,
        GetConsoleWindow,
        GetDateFormatW,
        GetEnvironmentStringsW,
        GetErrorMode,
        GetExitCodeProcess,
        GetFileAttributesExW,
        GetFinalPathNameByHandleA,
        GetLocalTime,
        GetLocaleInfoW,
        GetLogicalProcessorInformationEx,
        GetOEMCP,
        GetOverlappedResult,
        GetOverlappedResultEx,
        GetPhysicallyInstalledSystemMemory,
        GetProcessId,
        GetSystemCpuSetInformation,
        GetSystemTime,
        GetTempPathA,
        GetThreadUILanguage,
        GetTimeFormatW,
        GetTimeZoneInformation,
        GetUserDefaultLCID,
        GetUserDefaultLocaleName,
        GlobalAlloc,
        GlobalFree,
        GlobalLock,
        GlobalMemoryStatus,
        GlobalUnlock,
        HeapQueryInformation,
        InitializeSListHead,
        InterlockedPushEntrySList,
        IsValidLocale,
        K32EnumProcessModules,
        K32EnumProcesses,
        K32GetModuleBaseNameA,
        K32GetProcessMemoryInfo,
        LocalAlloc,
        MoveFileExW,
        OpenFileMappingW,
        OpenThread,
        PeekNamedPipe,
        RaiseFailFastException,
        ReadConsoleW,
        ReadProcessMemory,
        RemoveDirectoryW,
        RtlPcToFileHeader,
        SetConsoleCtrlHandler,
        SetEnvironmentVariableW,
        SetErrorMode,
        SetFileAttributesW,
        SetFileTime,
        SetHandleInformation,
        SetStdHandle,
        SetThreadAffinityMask,
        SetThreadIdealProcessor,
        SetThreadInformation,
        SetThreadSelectedCpuSets,
        SetThreadStackGuarantee,
        SleepEx,
        SystemTimeToFileTime,
        TerminateProcess,
        TerminateThread,
        Thread32First,
        Thread32Next,
        VerSetConditionMask,
        VerifyVersionInfoW,
        WriteConsoleW,
        lstrcmpA,
    ],
    "user32" => [
        BeginPaint,
        CallWindowProcW,
        CloseClipboard,
        DisableProcessWindowsGhosting,
        EmptyClipboard,
        EndPaint,
        EnumDisplayDevicesW,
        EnumWindows,
        FillRect,
        GetClipboardData,
        GetDesktopWindow,
        GetKeyNameTextA,
        GetMessagePos,
        GetParent,
        GetWindowTextA,
        GetWindowThreadProcessId,
        InvalidateRect,
        IsClipboardFormatAvailable,
        LoadStringW,
        MapVirtualKeyW,
        OpenClipboard,
        RegisterClipboardFormatW,
        RegisterDeviceNotificationW,
        SendMessageW,
        SetClipboardData,
        SetForegroundWindow,
        SystemParametersInfoW,
        TrackMouseEvent,
        UnregisterDeviceNotification,
        ValidateRect,
    ],
    "shell32" => [
        SHGetKnownFolderPath,
        SHGetSpecialFolderPathW,
        ShellExecuteA,
    ],
    "shlwapi" => [
        PathFileExistsW,
    ],
    "dbghelp" => [
        EnumerateLoadedModules64,
    ],
    "xinput9_1_0" => [
        XInputGetState,
    ],
    "advapi32" => [
        GetUserNameA,
        GetUserNameW,
    ],
    "ole32" => [
        CoCreateGuid,
        CoCreateInstance,
        CoInitializeEx,
        CoInitializeSecurity,
        CoSetProxyBlanket,
        CoTaskMemAlloc,
        CoTaskMemFree,
        CoUninitialize,
        PropVariantClear,
        RegisterDragDrop,
        ReleaseStgMedium,
        StringFromGUID2,
    ],
    "setupapi" => [
        SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInfo,
        SetupDiGetDeviceRegistryPropertyW,
    ],
    "ntdll" => [
        RtlUnwind,
    ],
    "powrprof" => [
        CallNtPowerInformation,
    ],
    "ws2_32" => [
        accept = 1,
        bind = 2,
        closesocket = 3,
        connect = 4,
        getpeername = 5,
        getsockname = 6,
        getsockopt = 7,
        htonl = 8,
        htons = 9,
        ioctlsocket = 10,
        inet_addr = 11,
        inet_ntoa = 12,
        listen = 13,
        ntohl = 14,
        ntohs = 15,
        recv = 16,
        recvfrom = 17,
        select = 18,
        send = 19,
        sendto = 20,
        setsockopt = 21,
        shutdown = 22,
        socket = 23,
        gethostbyaddr = 51,
        gethostbyname = 52,
        WSAGetLastError = 111,
        WSAStartup = 115,
        WSACleanup = 116,
        __WSAFDIsSet = 151,
        WSARecvFrom,
        WSASendTo,
        WSASocketW,
        inet_ntop,
        inet_pton,
    ],
    "winmm" => [
        timeGetDevCaps,
    ],
    "hid" => [
        HidD_FreePreparsedData,
        HidD_GetAttributes,
        HidD_GetFeature,
        HidD_GetHidGuid,
        HidD_GetManufacturerString,
        HidD_GetPreparsedData,
        HidD_GetProductString,
        HidD_GetSerialNumberString,
        HidD_SetFeature,
        HidP_GetCaps,
        HidP_GetValueCaps,
    ],
    "oleaut32" => [
        SysAllocString = 2,
        SysFreeString = 6,
        VariantInit = 8,
        VariantClear = 9,
    ],
}
