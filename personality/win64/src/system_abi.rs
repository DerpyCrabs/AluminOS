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
    "crypt32" => [
        CertVerifyTimeValidity,
    ],
    "kernel32" => [
        LocalFileTimeToFileTime,
        GetThreadPreferredUILanguages,
        GetSystemDefaultLCID,
        GetUserDefaultUILanguage,
        GetFirmwareType,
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
        Process32FirstW,
        Process32NextW,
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
        NtCreateKey,
        NtOpenKeyEx,
        NtSetValueKey,
        NtQueryValueKey,
        NtDeleteKey,
        RtlFormatCurrentUserKeyPath,
        RtlGetVersion,
        RtlNtStatusToDosError,
    ],
    "advapi32" => [
        RegDisablePredefinedCache,
        MapGenericMask,
        AddAccessAllowedAce,
        AddMandatoryAce,
        AdjustTokenPrivileges,
        AllocateAndInitializeSid,
        ConvertStringSecurityDescriptorToSecurityDescriptorW,
        CreateServiceW,
        DeleteService,
        FreeSid,
        GetLengthSid,
        GetSecurityInfo,
        GetSecurityDescriptorControl,
        GetSecurityDescriptorOwner,
        GetSecurityDescriptorGroup,
        GetSecurityDescriptorSacl,
        IsValidAcl,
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
        CreateEnvironmentBlock,
        DestroyEnvironmentBlock,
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

/// Optional facilities with a defined "unavailable" response on this platform.
/// Keep these separate from implemented calls and from unknown PE imports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unavailable {
    Win32, NoMoreFiles, NotSupported, NoDevices, BadDevice, BadDeviceHandle,
    NoNetworkData, AppContainer, SecurityPackage, NamespaceProvider, NoProxyCallback,
    NoResult, NoDebugSymbols, UnspecifiedRole,
}

pub fn unavailable(dll: &str, name: &str) -> Option<Unavailable> {
    use Unavailable::*;
    let stem = canonical_system_dll(dll);
    let response = match name {
        "ClearCommError" | "EscapeCommFunction" | "GetCommModemStatus" | "GetConsoleDisplayMode"
        | "FreeConsole" | "CreateRemoteThreadEx" | "K32QueryWorkingSetEx" | "Wow64GetThreadContext"
        | "CheckRemoteDebuggerPresent" | "SetThreadPriorityBoost" | "GetThreadPriorityBoost" => ("kernel32", Win32),
        "Module32FirstW" | "Module32NextW" => ("kernel32", NoMoreFiles),
        "DiscardVirtualMemory" => ("kernel32", NotSupported),
        "RegisterSuspendResumeNotification" | "UnregisterSuspendResumeNotification" => ("user32", Win32),
        "PowerReadACValue" | "PowerReadDCValue" => ("powrprof", NotSupported),
        "PowerDeterminePlatformRoleEx" => ("powrprof", UnspecifiedRole),
        "EvtClose" | "EvtCreateRenderContext" | "EvtNext" | "EvtQuery" | "EvtRender" => ("wevtapi", Win32),
        "GetPrinterDriverW" | "GetPrinterW" => ("winspool", Win32),
        "CertAddEncodedCertificateToStore" | "CertAddStoreToCollection" | "CertCompareCertificateName"
        | "CertControlStore" | "CertFindChainInStore" | "CertGetEnhancedKeyUsage"
        | "CertGetIntendedKeyUsage" | "CertOpenSystemStoreW" | "CryptAcquireCertificatePrivateKey"
        | "CryptMsgGetParam" | "CryptProtectMemory" | "CryptUnprotectMemory"
        | "CryptVerifyCertificateSignatureEx" => ("crypt32", Win32),
        "CryptCATAdminAcquireContext" | "CryptCATAdminCalcHashFromFileHandle"
        | "CryptCATAdminEnumCatalogFromHash" | "CryptCATAdminReleaseCatalogContext"
        | "CryptCATAdminReleaseContext" | "CryptCATCatalogInfoFromContext"
        | "WTHelperGetProvCertFromChain" | "WTHelperGetProvSignerFromChain" => ("wintrust", Win32),
        "StackWalk64" | "SymFunctionTableAccess64" | "SymGetModuleBase64"
        | "SymGetSearchPathW" | "SymSetSearchPathW" => ("dbghelp", NoDebugSymbols),
        "DhcpCApiInitialize" => ("dhcpcsvc", NotSupported),
        "CancelIPChangeNotify" => ("iphlpapi", Win32),
        "GetIfTable2" | "GetInterfaceInfo" => ("iphlpapi", NoNetworkData),
        "IpReleaseAddress" | "IpRenewAddress" => ("iphlpapi", NotSupported),
        "AcquireCredentialsHandleW" | "InitializeSecurityContextW" | "QueryContextAttributesW"
        | "QuerySecurityPackageInfoW" => ("secur32", SecurityPackage),
        "CreateAppContainerProfile" | "DeriveAppContainerSidFromAppContainerName" => ("userenv", AppContainer),
        "EnterCriticalPolicySection" | "LeaveCriticalPolicySection"
        | "RegisterGPNotification" | "UnregisterGPNotification" => ("userenv", Win32),
        "WinHttpCreateProxyResolver" | "WinHttpGetProxyForUrlEx" | "WinHttpGetProxyResult" => ("winhttp", NotSupported),
        "WinHttpSetStatusCallback" => ("winhttp", NoProxyCallback),
        "WinHttpSetTimeouts" => ("winhttp", Win32),
        "WinHttpFreeProxyResult" => ("winhttp", NoResult),
        "midiInGetNumDevs" | "midiOutGetNumDevs" | "waveInGetNumDevs" => ("winmm", NoDevices),
        "midiInGetDevCapsW" | "midiInOpen" | "midiOutGetDevCapsW" | "midiOutOpen" => ("winmm", BadDevice),
        "midiInAddBuffer" | "midiInClose" | "midiInPrepareHeader" | "midiInReset" | "midiInStart"
        | "midiInUnprepareHeader" | "midiOutClose" | "midiOutLongMsg" | "midiOutPrepareHeader"
        | "midiOutReset" | "midiOutShortMsg" | "midiOutUnprepareHeader" => ("winmm", BadDeviceHandle),
        "WSAEnumNameSpaceProvidersW" | "WSALookupServiceBeginW" | "WSALookupServiceEnd"
        | "WSALookupServiceNextW" | "WSASetServiceW" => ("ws2_32", NamespaceProvider),
        _ => return None,
    };
    stem.eq_ignore_ascii_case(response.0).then_some(response.1)
}

#[test]
fn unavailable_calls_are_scoped_to_library_and_result_contract() {
    use Unavailable::*;
    assert_eq!(unavailable("WINMM.DLL", "midiOutGetNumDevs"), Some(NoDevices));
    assert_eq!(unavailable("winmm", "midiOutOpen"), Some(BadDevice));
    assert_eq!(unavailable("winmm", "midiOutClose"), Some(BadDeviceHandle));
    assert_eq!(unavailable("kernelbase.dll", "Module32NextW"), Some(NoMoreFiles));
    assert_eq!(unavailable("winspool.drv", "GetPrinterW"), Some(Win32));
    assert_eq!(SystemWin32Api::lookup("crypt32.dll", "CertVerifyTimeValidity"), Some(SystemWin32Api::CertVerifyTimeValidity));
    assert_eq!(unavailable("custom.dll", "midiOutOpen"), None);
    assert_eq!(SystemWin32Api::lookup("api-ms-win-power-setting-l1-1-0.dll", "PowerGetActiveScheme"), Some(SystemWin32Api::PowerGetActiveScheme));
    assert_eq!(unavailable("api-ms-win-power-setting-l1-1-0.dll", "PowerReadDCValue"), Some(NotSupported));
    assert_eq!(unavailable("powrprof.dll", "PowerDeterminePlatformRoleEx"), Some(UnspecifiedRole));
    assert_eq!(unavailable("kernel32.dll", "PowerDeterminePlatformRoleEx"), None);
    for event_api in ["EvtClose", "EvtCreateRenderContext", "EvtNext", "EvtQuery", "EvtRender"] {
        assert_eq!(unavailable("WEVTAPI.DLL", event_api), Some(Win32));
        assert_eq!(unavailable("kernel32.dll", event_api), None);
    }
    assert_eq!(unavailable("winmm.dll", "midiUnknown"), None);
    assert_eq!(unavailable("winmm.dll", "MIDIOUTOPEN"), None);
}
