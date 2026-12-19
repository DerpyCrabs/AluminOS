#![forbid(unsafe_code)]

use crate::{abi::dispatch_enum, derpl_ffi::abi_dispatch as ffi};

pub fn is_geekbench_builtin_dll(dll: &str) -> bool {
    ffi::wabi_is_geekbench_builtin_dll(dll.as_bytes())
}

dispatch_enum! {
    #[allow(non_camel_case_types)]
    pub enum SystemWin32Api {
        CertControlStore, CertVerifyTimeValidity,
        LocalFileTimeToFileTime, GetThreadPreferredUILanguages, GetSystemDefaultLCID,
        GetUserDefaultUILanguage, GetFirmwareType, AssignProcessToJobObject, CancelSynchronousIo,
        CompareStringA, CompareStringOrdinal, ConnectNamedPipe, ConvertThreadToFiberEx, CopyFile2,
        CopyFileA, CreateFile2, CreateJobObjectW, CreateNamedPipeA, CreateNamedPipeW,
        CreateSemaphoreExA, CreateWaitableTimerExW, DebugBreak, DeleteProcThreadAttributeList,
        ExpandEnvironmentStringsW, FillConsoleOutputAttribute, FillConsoleOutputCharacterW,
        FindFirstFileExA, FindFirstVolumeW, FindNextVolumeW, FindResourceA, FindVolumeClose,
        FlushViewOfFile, GenerateConsoleCtrlEvent, GetActiveProcessorCount,
        GetActiveProcessorGroupCount, GetCommState, GetCommTimeouts, GetComputerNameA,
        GetConsoleCursorInfo, GetConsoleScreenBufferInfo, GetConsoleTitleW,
        GetCurrentThreadStackLimits, GetDiskFreeSpaceA, GetDiskFreeSpaceExA, GetLargePageMinimum,
        GetLogicalDriveStringsW, GetLongPathNameW, GetMaximumProcessorCount,
        GetMaximumProcessorGroupCount, GetNamedPipeHandleStateA, GetNamedPipeHandleStateW,
        GetNumaHighestNodeNumber, GetNumaNodeProcessorMask, GetPriorityClass,
        GetProcessGroupAffinity, GetProcessIoCounters, GetProcessTimes, GetShortPathNameW,
        GetSystemPowerStatus, GetThreadGroupAffinity, GetThreadId, GetThreadTimes, GetVersion,
        GetVersionExA, GetVersionExW, GetVolumePathNameW, GetVolumePathNamesForVolumeNameW,
        InitializeProcThreadAttributeList, IsThreadAFiber, K32EnumProcessModulesEx, LockFile,
        MoveFileExA, NeedCurrentDirectoryForExePathW, OpenEventW, OpenMutexA, OpenMutexW,
        PathCchSkipRoot, Process32First, Process32Next, Process32FirstW, Process32NextW,
        PssCaptureSnapshot, PssFreeSnapshot, PssQuerySnapshot, PurgeComm, QueueUserWorkItem,
        ReOpenFile, ReadDirectoryChangesW, RegisterWaitForSingleObject, SearchPathA, SearchPathW,
        SetConsoleCursorInfo, SetConsoleCursorPosition, SetConsoleTitleW, SetDllDirectoryA,
        SetFileCompletionNotificationModes, SetInformationJobObject, SetNamedPipeHandleState,
        SetPriorityClass, SetProcessInformation, SetThreadExecutionState, SetThreadGroupAffinity,
        SetWaitableTimerEx, SizeofResource, UnlockFile, UnregisterWait, UnregisterWaitEx,
        UpdateProcThreadAttribute, WaitNamedPipeW, WriteConsoleInputW, lstrcmpiA, lstrlenA,
        NtCreateKey, NtOpenKeyEx, NtSetValueKey, NtQueryValueKey, NtDeleteKey,
        RtlFormatCurrentUserKeyPath, RtlGetVersion, RtlNtStatusToDosError,
        RegDisablePredefinedCache, MapGenericMask, AddAccessAllowedAce, AddMandatoryAce,
        AdjustTokenPrivileges, AllocateAndInitializeSid,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, CreateServiceW, DeleteService,
        FreeSid, GetLengthSid, GetSecurityInfo, GetSecurityDescriptorControl,
        GetSecurityDescriptorOwner, GetSecurityDescriptorGroup, GetSecurityDescriptorSacl,
        IsValidAcl, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
        InitializeAcl, InitializeSecurityDescriptor, IsValidSecurityDescriptor,
        LookupPrivilegeValueA, LookupPrivilegeValueW, OpenProcessToken, OpenThreadToken,
        RegConnectRegistryW, RegCreateKeyExA, RegCreateKeyExW, RegCreateKeyW, RegDeleteKeyExW,
        RegDeleteKeyW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueA, RegEnumValueW, RegFlushKey,
        RegLoadKeyW, RegQueryInfoKeyW, RegSaveKeyW, RegSetValueExA, RegSetValueExW,
        SetEntriesInAclA, SetSecurityDescriptorDacl, SetSecurityDescriptorGroup,
        SetSecurityDescriptorOwner, SetSecurityInfo,
        CreateDCA,
        GetAdaptersAddresses, GetAdaptersInfo, GetIfEntry,
        CoInitialize, OleRun,
        PowerGetActiveScheme, PowerReadFriendlyName,
        RpcStringFreeA, UuidCreate, UuidToStringA,
        CM_Get_Child, CM_Get_DevNode_Registry_PropertyW, CM_Get_DevNode_Status, CM_Get_Device_IDW,
        CM_Get_Sibling, CM_Open_DevNode_Key, SetupDiGetClassDevsA,
        SetupDiGetDeviceInterfaceDetailA,
        SHFileOperationW, SHGetFolderPathA,
        PathAppendA,
        wsprintfA,
        CreateEnvironmentBlock, DestroyEnvironmentBlock, GetUserProfileDirectoryW, GetProfileType,
        GetFileVersionInfoSizeW, GetFileVersionInfoW,
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl,
        WinHttpDetectAutoProxyConfigUrl, WinHttpGetDefaultProxyConfiguration,
        WinHttpGetIEProxyConfigForCurrentUser, WinHttpGetProxyForUrl, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpWriteData,
        WSADuplicateSocketW, WSAGetOverlappedResult,
    }
}

impl SystemWin32Api {
    pub fn lookup(dll: &str, name: &str) -> Option<Self> {
        Self::from_id(ffi::wabi_system(dll.as_bytes(), name.as_bytes()))
    }
}

dispatch_enum! {
    pub enum Unavailable {
        Win32, NoMoreFiles, NotSupported, NoDevices, BadDevice, BadDeviceHandle, NoNetworkData,
        AppContainer, SecurityPackage, NamespaceProvider, NoProxyCallback, NoResult,
        NoDebugSymbols, UnspecifiedRole,
    }
}

pub fn unavailable(dll: &str, name: &str) -> Option<Unavailable> {
    Unavailable::from_id(ffi::wabi_unavailable(dll.as_bytes(), name.as_bytes()))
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
