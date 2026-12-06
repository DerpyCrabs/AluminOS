//! Additional Win32 and WinHTTP export identities used by Geekbench 7.
#![forbid(unsafe_code)]

use crate::extended_abi::canonical_system_dll;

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
        pub enum SystemWin32Api { $($($api,)*)* }

        impl SystemWin32Api {
            pub fn lookup(dll: &str, name: &str) -> Option<Self> {
                let stem = canonical_system_dll(dll);
                if stem.eq_ignore_ascii_case("psapi")
                    && (name == "EnumProcessModulesEx" || name == "K32EnumProcessModulesEx")
                {
                    return Some(Self::K32EnumProcessModulesEx);
                }
                if stem.eq_ignore_ascii_case("kernel32") && name == "OpenProcessToken" {
                    return Some(Self::OpenProcessToken);
                }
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
        CompareStringA,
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
        FindResourceA,
        FindVolumeClose,
        FlushViewOfFile,
        GenerateConsoleCtrlEvent,
        GetActiveProcessorCount,
        GetActiveProcessorGroupCount,
        GetCommState,
        GetCommTimeouts,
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
        OpenMutexA,
        OpenMutexW,
        PathCchSkipRoot,
        Process32First,
        Process32Next,
        PssCaptureSnapshot,
        PssFreeSnapshot,
        PssQuerySnapshot,
        PurgeComm,
        QueueUserWorkItem,
        ReOpenFile,
        ReadDirectoryChangesW,
        RegisterWaitForSingleObject,
        SearchPathA,
        SearchPathW,
        SetConsoleCursorInfo,
        SetConsoleCursorPosition,
        SetConsoleTitleW,
        SetDllDirectoryA,
        SetFileCompletionNotificationModes,
        SetInformationJobObject,
        SetNamedPipeHandleState,
        SetPriorityClass,
        SetProcessInformation,
        SetThreadExecutionState,
        SetThreadGroupAffinity,
        SetWaitableTimerEx,
        SizeofResource,
        UnlockFile,
        UnregisterWait,
        UnregisterWaitEx,
        UpdateProcThreadAttribute,
        WaitNamedPipeW,
        WriteConsoleInputW,
        lstrcmpiA,
        lstrlenA,
    ],
    "ntdll" => [
        RtlGetVersion,
        RtlNtStatusToDosError,
    ],
    "advapi32" => [
        AddAccessAllowedAce,
        AdjustTokenPrivileges,
        AllocateAndInitializeSid,
        ConvertStringSecurityDescriptorToSecurityDescriptorW,
        CreateServiceW,
        DeleteService,
        FreeSid,
        GetLengthSid,
        GetSecurityInfo,
        GetSidSubAuthority,
        GetSidSubAuthorityCount,
        GetTokenInformation,
        InitializeAcl,
        InitializeSecurityDescriptor,
        IsValidSecurityDescriptor,
        LookupPrivilegeValueA,
        LookupPrivilegeValueW,
        OpenProcessToken,
        OpenThreadToken,
        RegConnectRegistryW,
        RegCreateKeyExA,
        RegCreateKeyExW,
        RegCreateKeyW,
        RegDeleteKeyExW,
        RegDeleteKeyW,
        RegDeleteValueW,
        RegEnumKeyExW,
        RegEnumValueA,
        RegEnumValueW,
        RegFlushKey,
        RegLoadKeyW,
        RegQueryInfoKeyW,
        RegSaveKeyW,
        RegSetValueExA,
        RegSetValueExW,
        SetEntriesInAclA,
        SetSecurityDescriptorDacl,
        SetSecurityDescriptorGroup,
        SetSecurityDescriptorOwner,
        SetSecurityInfo,
    ],
    "gdi32" => [
        CreateDCA,
    ],
    "iphlpapi" => [
        GetAdaptersAddresses,
        GetAdaptersInfo,
        GetIfEntry,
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
        CM_Get_Child,
        CM_Get_DevNode_Registry_PropertyW,
        CM_Get_DevNode_Status,
        CM_Get_Device_IDW,
        CM_Get_Sibling,
        CM_Open_DevNode_Key,
        SetupDiGetClassDevsA,
        SetupDiGetDeviceInterfaceDetailA,
    ],
    "shell32" => [
        SHFileOperationW,
        SHGetFolderPathA,
    ],
    "shlwapi" => [
        PathAppendA,
    ],
    "user32" => [
        wsprintfA,
    ],
    "userenv" => [
        GetUserProfileDirectoryW,
        GetProfileType,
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
        WinHttpDetectAutoProxyConfigUrl,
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
