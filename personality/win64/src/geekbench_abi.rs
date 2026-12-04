//! Additional Win32 and WinHTTP export identities used by Geekbench 7.
#![forbid(unsafe_code)]

use crate::cp2077_abi::canonical_system_dll;

fn dll_stem(dll: &str) -> &str {
    match dll.rsplit_once('.') {
        Some((stem, suffix)) if suffix.eq_ignore_ascii_case("dll") => stem,
        _ => dll,
    }
}

pub fn is_geekbench_builtin_dll(dll: &str) -> bool {
    let stem = dll_stem(dll);
    ["winhttp", "userenv", "rpcrt4"]
        .iter()
        .any(|candidate| stem.eq_ignore_ascii_case(candidate))
}

macro_rules! geekbench_exports {
    ($($dll:literal => [$($api:ident),* $(,)?]),* $(,)?) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum GeekbenchApi { $($($api,)*)* }

        impl GeekbenchApi {
            pub fn lookup(dll: &str, name: &str) -> Option<Self> {
                let stem = canonical_system_dll(dll);
                $(if stem.eq_ignore_ascii_case($dll) {
                    return match name {
                        $(stringify!($api) => Some(Self::$api),)*
                        _ => None,
                    };
                })*
                None
            }
        }
    };
}

geekbench_exports! {
    "kernel32" => [
        AssignProcessToJobObject,
        CancelSynchronousIo,
        CompareStringOrdinal,
        ConnectNamedPipe,
        ConvertThreadToFiberEx,
        CopyFile2,
        CopyFileA,
        CreateFile2,
        CreateJobObjectW,
        CreateNamedPipeA,
        CreateNamedPipeW,
        CreateSemaphoreExA,
        CreateWaitableTimerExW,
        DebugBreak,
        DeleteProcThreadAttributeList,
        ExpandEnvironmentStringsW,
        FillConsoleOutputAttribute,
        FillConsoleOutputCharacterW,
        FindFirstFileExA,
        FindFirstVolumeW,
        FindNextVolumeW,
        FindVolumeClose,
        FlushViewOfFile,
        GenerateConsoleCtrlEvent,
        GetActiveProcessorCount,
        GetActiveProcessorGroupCount,
        GetComputerNameA,
        GetConsoleCursorInfo,
        GetConsoleScreenBufferInfo,
        GetConsoleTitleW,
        GetCurrentThreadStackLimits,
        GetDiskFreeSpaceA,
        GetDiskFreeSpaceExA,
        GetLargePageMinimum,
        GetLogicalDriveStringsW,
        GetLongPathNameW,
        GetMaximumProcessorCount,
        GetMaximumProcessorGroupCount,
        GetNamedPipeHandleStateA,
        GetNamedPipeHandleStateW,
        GetNumaHighestNodeNumber,
        GetNumaNodeProcessorMask,
        GetPriorityClass,
        GetProcessGroupAffinity,
        GetProcessIoCounters,
        GetProcessTimes,
        GetShortPathNameW,
        GetSystemPowerStatus,
        GetThreadGroupAffinity,
        GetThreadId,
        GetThreadTimes,
        GetVersion,
        GetVersionExA,
        GetVersionExW,
        GetVolumePathNameW,
        GetVolumePathNamesForVolumeNameW,
        InitializeProcThreadAttributeList,
        IsThreadAFiber,
        K32EnumProcessModulesEx,
        LockFile,
        MoveFileExA,
        NeedCurrentDirectoryForExePathW,
        OpenEventW,
        OpenMutexW,
        PathCchSkipRoot,
        Process32First,
        Process32Next,
        PssCaptureSnapshot,
        PssFreeSnapshot,
        PssQuerySnapshot,
        QueueUserWorkItem,
        ReOpenFile,
        ReadDirectoryChangesW,
        RegisterWaitForSingleObject,
        SearchPathA,
        SearchPathW,
        SetConsoleCursorInfo,
        SetConsoleCursorPosition,
        SetConsoleTitleW,
        SetFileCompletionNotificationModes,
        SetInformationJobObject,
        SetNamedPipeHandleState,
        SetPriorityClass,
        SetProcessInformation,
        SetThreadExecutionState,
        SetThreadGroupAffinity,
        SetWaitableTimerEx,
        UnlockFile,
        UnregisterWait,
        UnregisterWaitEx,
        UpdateProcThreadAttribute,
        WaitNamedPipeW,
        WriteConsoleInputW,
    ],
    "ntdll" => [
        RtlGetVersion,
        RtlNtStatusToDosError,
    ],
    "advapi32" => [
        AdjustTokenPrivileges,
        AllocateAndInitializeSid,
        ConvertStringSecurityDescriptorToSecurityDescriptorW,
        FreeSid,
        GetSecurityInfo,
        LookupPrivilegeValueA,
        LookupPrivilegeValueW,
        OpenProcessToken,
        RegConnectRegistryW,
        RegCreateKeyExA,
        RegCreateKeyExW,
        RegCreateKeyW,
        RegDeleteKeyExW,
        RegDeleteKeyW,
        RegDeleteValueW,
        RegEnumKeyExW,
        RegEnumValueW,
        RegFlushKey,
        RegLoadKeyW,
        RegQueryInfoKeyW,
        RegSaveKeyW,
        RegSetValueExA,
        RegSetValueExW,
        SetEntriesInAclA,
        SetSecurityInfo,
    ],
    "iphlpapi" => [
        GetAdaptersAddresses,
    ],
    "ole32" => [
        CoInitialize,
        OleRun,
    ],
    "powrprof" => [
        PowerGetActiveScheme,
        PowerReadFriendlyName,
    ],
    "rpcrt4" => [
        RpcStringFreeA,
        UuidCreate,
        UuidToStringA,
    ],
    "setupapi" => [
        SetupDiGetClassDevsA,
        SetupDiGetDeviceInterfaceDetailA,
    ],
    "shell32" => [
        SHFileOperationW,
        SHGetFolderPathA,
    ],
    "userenv" => [
        GetUserProfileDirectoryW,
    ],
    "version" => [
        GetFileVersionInfoSizeW,
        GetFileVersionInfoW,
    ],
    "winhttp" => [
        WinHttpAddRequestHeaders,
        WinHttpCloseHandle,
        WinHttpConnect,
        WinHttpCrackUrl,
        WinHttpGetIEProxyConfigForCurrentUser,
        WinHttpGetProxyForUrl,
        WinHttpOpen,
        WinHttpOpenRequest,
        WinHttpQueryDataAvailable,
        WinHttpQueryHeaders,
        WinHttpReadData,
        WinHttpReceiveResponse,
        WinHttpSendRequest,
        WinHttpSetOption,
        WinHttpWriteData,
    ],
    "ws2_32" => [
        WSADuplicateSocketW,
        WSAGetOverlappedResult,
    ],
}
