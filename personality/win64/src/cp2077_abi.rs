//! Additional Win32 export identities used by Cyberpunk 2077.

fn dll_stem(dll: &str) -> &str {
    let base = dll.rsplit(|c| c == '\\' || c == '/').next().unwrap_or(dll);
    match base.rsplit_once('.') {
        Some((stem, suffix)) if suffix.eq_ignore_ascii_case("dll") => stem,
        _ => base,
    }
}

/// Returns the host DLL stem for an API-set contract or system alias, without allocation.
pub fn canonical_system_dll(dll: &str) -> &str {
    let stem = dll_stem(dll);
    for (prefix, host) in [
        ("api-ms-win-core-localregistry-", "advapi32"),
        ("api-ms-win-core-com-", "ole32"),
        ("api-ms-win-core-winrt-", "ole32"),
        ("api-ms-win-security-", "advapi32"),
        ("api-ms-win-eventing-", "advapi32"),
        ("api-ms-win-service-", "advapi32"),
        ("api-ms-win-devices-config-", "cfgmgr32"),
        ("api-ms-win-appmodel-runtime-", "kernel32"),
        ("api-ms-win-core-", "kernel32"),
        ("api-ms-win-downlevel-kernel32-", "kernel32"),
        ("api-ms-win-downlevel-advapi32-", "advapi32"),
        ("api-ms-win-downlevel-ole32-", "ole32"),
        ("api-ms-win-downlevel-shlwapi-", "shlwapi"),
        ("api-ms-win-downlevel-user32-", "user32"),
        ("api-ms-win-downlevel-version-", "version"),
        ("api-ms-win-downlevel-normaliz-", "normaliz"),
        ("api-ms-win-rtcore-ntuser-", "user32"),
        ("ext-ms-win-ntuser-", "user32"),
        ("api-ms-win-shcore-", "shcore"),
        ("api-ms-win-crt-", "ucrtbase"),
    ] {
        if stem
            .get(..prefix.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
        {
            return host;
        }
    }
    if stem.eq_ignore_ascii_case("kernelbase") {
        "kernel32"
    } else if stem.eq_ignore_ascii_case("cryptbase") {
        "advapi32"
    } else if stem.eq_ignore_ascii_case("combase") {
        "ole32"
    } else if stem.eq_ignore_ascii_case("msvcrt") {
        "ucrtbase"
    } else if stem.eq_ignore_ascii_case("xinput1_4") || stem.eq_ignore_ascii_case("xinput1_3") {
        "xinput9_1_0"
    } else {
        stem
    }
}

pub fn is_cp2077_builtin_dll(dll: &str) -> bool {
    let stem = dll_stem(dll);
    [
        "shell32",
        "shlwapi",
        "xinput9_1_0",
        "xinput1_4",
        "xinput1_3",
        "ole32",
        "oleaut32",
        "powrprof",
        "ws2_32",
        "hid",
        "dbghelp",
        "cfgmgr32",
        "crypt32",
        "iphlpapi",
        "mswsock",
        "normaliz",
        "wininet",
        "wldap32",
        "psapi",
        "dwmapi",
        "shcore",
        "imm32",
        "uxtheme",
        "dxcore",
        "wintrust",
        "wtsapi32",
        "avrt",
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
                let stem = canonical_system_dll(dll);
                if stem.eq_ignore_ascii_case("setupapi") {
                    match name {
                        "CM_Get_Device_ID_ListW" => return Some(Self::CM_Get_Device_ID_ListW),
                        "CM_Get_Device_ID_List_SizeW" => return Some(Self::CM_Get_Device_ID_List_SizeW),
                        "CM_Locate_DevNodeW" => return Some(Self::CM_Locate_DevNodeW),
                        _ => {}
                    }
                }
                if stem.eq_ignore_ascii_case("psapi") {
                    match name {
                        "EnumProcesses" | "K32EnumProcesses" => return Some(Self::K32EnumProcesses),
                        "EnumProcessModules" | "K32EnumProcessModules" => {
                            return Some(Self::K32EnumProcessModules)
                        }
                        "GetModuleBaseNameA" | "K32GetModuleBaseNameA" => {
                            return Some(Self::K32GetModuleBaseNameA)
                        }
                        "GetModuleBaseNameW" | "K32GetModuleBaseNameW" => {
                            return Some(Self::K32GetModuleBaseNameW)
                        }
                        "GetModuleFileNameExA" | "K32GetModuleFileNameExA" => {
                            return Some(Self::K32GetModuleFileNameExA)
                        }
                        "GetModuleFileNameExW" | "K32GetModuleFileNameExW" => {
                            return Some(Self::K32GetModuleFileNameExW)
                        }
                        "GetModuleInformation" | "K32GetModuleInformation" => {
                            return Some(Self::K32GetModuleInformation)
                        }
                        "GetProcessMemoryInfo" | "K32GetProcessMemoryInfo" => {
                            return Some(Self::K32GetProcessMemoryInfo)
                        }
                        "GetPerformanceInfo" | "K32GetPerformanceInfo" => {
                            return Some(Self::K32GetPerformanceInfo)
                        }
                        _ => {}
                    }
                }
                if stem.eq_ignore_ascii_case("kernel32") && name == "RtlUnwind" {
                    return Some(Self::RtlUnwind);
                }
                $(if stem.eq_ignore_ascii_case($dll) {
                    return match name {
                        $(stringify!($api) => Some(Self::$api),)*
                        _ => None,
                    };
                })*
                None
            }

            pub fn lookup_ordinal(dll: &str, ordinal: u16) -> Option<Self> {
                let stem = canonical_system_dll(dll);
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
        AllocConsole,
        AreFileApisANSI,
        Beep,
        CloseThreadpoolTimer,
        CloseThreadpoolWait,
        CloseThreadpoolWork,
        CompareStringEx,
        ConvertFiberToThread,
        ConvertThreadToFiber,
        CopyFileExW,
        CreateDirectoryExW,
        CreateEventExW,
        CreateFiber,
        CreateHardLinkW,
        CreateIoCompletionPort,
        CreateProcessA,
        CreateSemaphoreExW,
        CreateSymbolicLinkW,
        CreateThreadpoolTimer,
        CreateThreadpoolWait,
        CreateThreadpoolWork,
        CreateWaitableTimerA,
        DeleteFiber,
        DisableThreadLibraryCalls,
        ExpandEnvironmentStringsA,
        FindFirstFileW,
        FlsFree,
        FlsGetValue,
        FlushInstructionCache,
        FlushProcessWriteBuffers,
        FreeEnvironmentStringsA,
        FreeLibraryWhenCallbackReturns,
        GetConsoleCP,
        GetCurrencyFormatEx,
        GetCurrentProcessorNumber,
        GetDateFormatEx,
        GetDiskFreeSpaceExW,
        GetDiskFreeSpaceW,
        GetDriveTypeW,
        GetDynamicTimeZoneInformation,
        GetEnvironmentStrings,
        GetFileInformationByHandle,
        GetFileInformationByHandleEx,
        GetFileTime,
        GetFinalPathNameByHandleW,
        GetGeoInfoW,
        GetLocaleInfoA,
        GetLocaleInfoEx,
        GetLogicalDrives,
        GetLogicalProcessorInformation,
        GetNumberFormatEx,
        GetNumberOfConsoleInputEvents,
        GetQueuedCompletionStatus,
        GetStartupInfoA,
        GetStringTypeA,
        GetStringTypeExA,
        GetTimeFormatEx,
        GetUserGeoID,
        GetWindowsDirectoryA,
        GetWindowsDirectoryW,
        HeapCompact,
        HeapSetInformation,
        HeapValidate,
        HeapWalk,
        InitOnceBeginInitialize,
        InitOnceComplete,
        InterlockedFlushSList,
        InterlockedPopEntrySList,
        K32GetModuleFileNameExW,
        LCIDToLocaleName,
        LCMapStringA,
        LCMapStringEx,
        LocaleNameToLCID,
        LockFileEx,
        OpenEventA,
        PeekConsoleInputA,
        PostQueuedCompletionStatus,
        QueryFullProcessImageNameA,
        QueueUserAPC,
        ReadConsoleA,
        ReadConsoleInputA,
        ReadConsoleInputW,
        ResolveLocaleName,
        RtlCaptureStackBackTrace,
        SetConsoleTextAttribute,
        SetConsoleTitleA,
        SetCurrentDirectoryW,
        SetFileInformationByHandle,
        SetHandleCount,
        SetLocalTime,
        SetThreadpoolTimer,
        SetThreadpoolWait,
        SetWaitableTimer,
        SubmitThreadpoolWork,
        SwitchToFiber,
        SystemTimeToTzSpecificLocalTime,
        TzSpecificLocalTimeToSystemTime,
        UnlockFileEx,
        VerifyVersionInfoA,
        WaitForThreadpoolTimerCallbacks,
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
        K32GetModuleBaseNameW,
        K32GetModuleFileNameExA,
        K32GetModuleInformation,
        K32GetPerformanceInfo,
        K32GetProcessMemoryInfo,
        AppPolicyGetProcessTerminationMethod,
        GetPerformanceInfo,
        GetProductInfo,
        GetThreadDescription,
        IsWow64Process,
        IsWow64Process2,
        SetSearchPathMode,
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
        EnumDisplayDevicesA,
        GetProcessWindowStation,
        GetTopWindow,
        GetUserObjectInformationW,
        GetWindow,
        GetWindowLongA,
        IntersectRect,
        IsWindowVisible,
        LoadStringA,
        MessageBoxIndirectA,
        WaitForInputIdle,
        BeginPaint,
        CallWindowProcW,
        CloseClipboard,
        CopyRect,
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
        SHGetFolderPathW,
        SHGetKnownFolderPath,
        SHGetSpecialFolderPathA,
        SHGetSpecialFolderPathW,
        ShellExecuteA,
    ],
    "shlwapi" => [
        PathRemoveFileSpecW,
        PathFileExistsW,
    ],
    "dbghelp" => [
        MiniDumpWriteDump,
        SymCleanup,
        SymGetLineFromAddr64,
        SymGetSymFromAddr64,
        SymInitialize,
        SymSetOptions,
        EnumerateLoadedModules64,
    ],
    "xinput9_1_0" => [
        XInputEnable,
        XInputGetBatteryInformation,
        XInputGetCapabilities,
        XInputGetDSoundAudioDeviceGuids,
        XInputGetKeystroke,
        XInputGetState,
        XInputSetState,
    ],
    "advapi32" => [
        CloseServiceHandle,
        ControlService,
        CryptAcquireContextA,
        CryptAcquireContextW,
        CryptCreateHash,
        CryptDecrypt,
        CryptDestroyHash,
        CryptDestroyKey,
        CryptEncrypt,
        CryptEnumProvidersW,
        CryptExportKey,
        CryptGenRandom,
        CryptGetHashParam,
        CryptGetProvParam,
        CryptGetUserKey,
        CryptHashData,
        CryptImportKey,
        CryptReleaseContext,
        CryptSetHashParam,
        CryptSignHashW,
        DeregisterEventSource,
        EventRegister,
        EventSetInformation,
        EventUnregister,
        EventWriteTransfer,
        OpenSCManagerA,
        OpenServiceA,
        QueryServiceStatus,
        RegEnumKeyExA,
        RegGetValueA,
        RegGetValueW,
        RegQueryInfoKeyA,
        RegisterEventSourceW,
        ReportEventW,
        StartServiceA,
        AccessCheck,
        ImpersonateSelf,
        RevertToSelf,
        GetFileSecurityW,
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
        SetupGetInfDriverStoreLocationW,
        SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInfo,
        SetupDiGetDeviceRegistryPropertyW,
    ],
    "ntdll" => [
        NtQuerySystemInformation,
        RtlGetNtVersionNumbers,
        RtlRunOnceExecuteOnce,
        RtlUTF8ToUnicodeN,
        RtlUnwind,
    ],
    "powrprof" => [
        CallNtPowerInformation,
    ],
    "ws2_32" => [
        WSASetLastError = 112,
        gethostname = 57,
        WSAAddressToStringW,
        WSAIoctl,
        WSARecv,
        WSASend,
        WSASendDisconnect,
        WSAStringToAddressW,
        freeaddrinfo,
        getaddrinfo,
        getnameinfo,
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
        SysStringLen = 7,
        VariantInit = 8,
        VariantClear = 9,
        SysAllocStringByteLen = 150,
    ],
    "bcrypt" => [
        BCryptCloseAlgorithmProvider,
        BCryptCreateHash,
        BCryptDecrypt,
        BCryptDeriveKey,
        BCryptDestroyHash,
        BCryptDestroyKey,
        BCryptDestroySecret,
        BCryptEncrypt,
        BCryptExportKey,
        BCryptFinalizeKeyPair,
        BCryptFinishHash,
        BCryptGenerateKeyPair,
        BCryptGenerateSymmetricKey,
        BCryptGetProperty,
        BCryptHashData,
        BCryptImportKeyPair,
        BCryptOpenAlgorithmProvider,
        BCryptSecretAgreement,
        BCryptSignHash,
        BCryptVerifySignature,
    ],
    "cfgmgr32" => [
        CM_Get_DevNode_PropertyW,
        CM_Get_Device_ID_ListW,
        CM_Get_Device_ID_List_SizeW,
        CM_Locate_DevNodeW,
        CM_MapCrToWin32Err,
    ],
    "crypt32" => [
        CertAddCertificateContextToStore,
        CertCloseStore,
        CertCreateCertificateChainEngine,
        CertDuplicateCertificateContext,
        CertEnumCertificatesInStore,
        CertFindCertificateInStore,
        CertFindExtension,
        CertFreeCertificateChain,
        CertFreeCertificateChainEngine,
        CertFreeCertificateContext,
        CertGetCertificateChain,
        CertGetCertificateContextProperty,
        CertGetNameStringA,
        CertGetNameStringW,
        CertOpenStore,
        CryptDecodeObjectEx,
        CryptMsgClose,
        CryptQueryObject,
        CryptStringToBinaryA,
        CryptStringToBinaryW,
        PFXImportCertStore,
    ],
    "iphlpapi" => [
        IcmpCreateFile,
        IcmpSendEcho,
    ],
    "mswsock" => [
        AcceptEx,
        GetAcceptExSockaddrs,
    ],
    "normaliz" => [
        IdnToAscii,
    ],
    "wininet" => [
        InternetGetConnectedState,
    ],
    "wldap32" => [
        ldap_init = 143,
        ldap_memfree = 200,
        ldap_set_option = 211,
        ldap_sslinit = 217,
        ldap_err2string = 22,
        ldap_first_entry = 26,
        ldap_next_entry = 27,
        ldap_get_dn = 30,
        ber_free = 301,
        ldap_first_attribute = 32,
        ldap_next_attribute = 33,
        ldap_get_values_len = 35,
        ldap_msgfree = 41,
        ldap_bind_s = 45,
        ldap_unbind_s = 46,
        ldap_search_s = 50,
        ldap_simple_bind_s = 60,
        ldap_value_free_len = 79,
    ],
    "dwmapi" => [
        DwmExtendFrameIntoClientArea,
        DwmFlush,
        DwmGetWindowAttribute,
        DwmIsCompositionEnabled,
        DwmSetWindowAttribute,
    ],
    "shcore" => [
        GetDpiForMonitor,
        GetProcessDpiAwareness,
        GetScaleFactorForMonitor,
        SetProcessDpiAwareness,
    ],
    "imm32" => [
        ImmAssociateContext,
        ImmAssociateContextEx,
        ImmGetCompositionStringW,
        ImmGetContext,
        ImmReleaseContext,
        ImmSetCompositionWindow,
    ],
    "uxtheme" => [
        CloseThemeData,
        IsAppThemed,
        IsThemeActive,
        OpenThemeData,
        SetWindowTheme,
    ],
    "dxcore" => [
        DXCoreCreateAdapterFactory,
    ],
    "wintrust" => [
        WinVerifyTrust,
    ],
    "wtsapi32" => [
        WTSEnumerateSessionsW,
        WTSFreeMemory,
        WTSQuerySessionInformationA,
        WTSQuerySessionInformationW,
        WTSRegisterSessionNotification,
        WTSUnRegisterSessionNotification,
    ],
    "avrt" => [
        AvRevertMmThreadCharacteristics,
        AvSetMmThreadCharacteristicsA,
        AvSetMmThreadCharacteristicsW,
        AvSetMmThreadPriority,
    ],
}

/// Maps Windows KNOWNFOLDERID `Data1` values to persistent user directories
/// under the writable `/home/browser` profile root.
pub fn known_folder_for_guid_data1(data1: u32) -> &'static str {
    match data1 {
        // FOLDERID_Documents {FDD39AD0-238F-46AF-ADB4-6C85480369C7}
        0xfdd3_9ad0 => r"C:\home\browser\win64\Documents",
        // FOLDERID_LocalAppData {F1B32785-6FBA-4FCF-9D55-7B8E7F157091}
        0xf1b3_2785 => r"C:\home\browser\win64\AppData\Local",
        // FOLDERID_LocalAppDataLow {A520A1A4-1780-4FF6-BD18-167343C5AF16}
        0xa520_a1a4 => r"C:\home\browser\win64\AppData\LocalLow",
        // FOLDERID_RoamingAppData {3EB685DB-65F9-4CF6-A03A-E3EF65729F3D}
        0x3eb6_85db => r"C:\home\browser\win64\AppData\Roaming",
        // FOLDERID_Profile {5E6C858F-0E22-4760-9AFE-EA3317B67173}
        0x5e6c_858f => r"C:\home\browser\win64",
        // FOLDERID_SavedGames {4C5C32FF-BB9D-43B0-B5B4-2D72E54EAAA4} and fallback
        _ => r"C:\home\browser\win64\Saved Games",
    }
}

/// Maps legacy CSIDL values (low byte) to persistent user directories.
pub fn special_folder_for_csidl(csidl: u32) -> &'static str {
    match csidl & 0xff {
        0x05 => r"C:\home\browser\win64\Documents",
        0x1a => r"C:\home\browser\win64\AppData\Roaming",
        0x1c => r"C:\home\browser\win64\AppData\Local",
        0x28 => r"C:\home\browser\win64",
        _ => r"C:\home\browser\win64\Saved Games",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geekbench_abi::GeekbenchApi;

    #[test]
    fn canonical_system_dll_unifies_api_sets_and_paths() {
        assert_eq!(canonical_system_dll("KERNELBASE.dll"), "kernel32");
        assert_eq!(
            canonical_system_dll(r"C:\Windows\System32\api-ms-win-core-synch-l1-2-0.dll"),
            "kernel32"
        );
        assert_eq!(
            canonical_system_dll("api-ms-win-appmodel-runtime-l1-1-2.dll"),
            "kernel32"
        );
        assert_eq!(
            canonical_system_dll("api-ms-win-security-systemfunctions-l1-1-0.dll"),
            "advapi32"
        );
        assert_eq!(
            canonical_system_dll("api-ms-win-eventing-provider-l1-1-0.dll"),
            "advapi32"
        );
        assert_eq!(
            canonical_system_dll("api-ms-win-service-management-l1-1-0.dll"),
            "advapi32"
        );
        assert_eq!(canonical_system_dll("cryptbase.dll"), "advapi32");
        assert_eq!(
            canonical_system_dll("api-ms-win-core-com-l1-1-0.dll"),
            "ole32"
        );
        assert_eq!(canonical_system_dll("combase.dll"), "ole32");
        assert_eq!(
            canonical_system_dll("api-ms-win-rtcore-ntuser-window-l1-1-0.dll"),
            "user32"
        );
        assert_eq!(
            canonical_system_dll("ext-ms-win-ntuser-uicontext-ext-l1-1-0.dll"),
            "user32"
        );
        assert_eq!(
            canonical_system_dll("api-ms-win-shcore-scaling-l1-1-1.dll"),
            "shcore"
        );
        assert_eq!(
            canonical_system_dll("api-ms-win-crt-runtime-l1-1-0.dll"),
            "ucrtbase"
        );
        assert_eq!(canonical_system_dll("xinput1_4.dll"), "xinput9_1_0");
    }

    #[test]
    fn psapi_aliases_k32_exports_and_new_builtin_dlls_register() {
        assert_eq!(
            Cp2077Api::lookup("psapi.dll", "GetModuleInformation"),
            Some(Cp2077Api::K32GetModuleInformation)
        );
        assert_eq!(
            Cp2077Api::lookup("KERNEL32.dll", "K32GetModuleInformation"),
            Some(Cp2077Api::K32GetModuleInformation)
        );
        assert_eq!(
            Cp2077Api::lookup("psapi.dll", "EnumProcessModules"),
            Some(Cp2077Api::K32EnumProcessModules)
        );
        assert_eq!(
            Cp2077Api::lookup("psapi.dll", "GetProcessMemoryInfo"),
            Some(Cp2077Api::K32GetProcessMemoryInfo)
        );
        assert_eq!(
            GeekbenchApi::lookup("psapi.dll", "EnumProcessModulesEx"),
            Some(GeekbenchApi::K32EnumProcessModulesEx)
        );
        assert_eq!(
            Cp2077Api::lookup("USER32.dll", "CopyRect"),
            Some(Cp2077Api::CopyRect)
        );
        assert_eq!(
            Cp2077Api::lookup("ntdll.dll", "NtQuerySystemInformation"),
            Some(Cp2077Api::NtQuerySystemInformation)
        );
        assert_eq!(
            Cp2077Api::lookup("ntdll.dll", "RtlGetNtVersionNumbers"),
            Some(Cp2077Api::RtlGetNtVersionNumbers)
        );
        assert_eq!(
            Cp2077Api::lookup("crypt32.dll", "CryptMsgClose"),
            Some(Cp2077Api::CryptMsgClose)
        );
        assert_eq!(
            Cp2077Api::lookup("shell32.dll", "SHGetSpecialFolderPathA"),
            Some(Cp2077Api::SHGetSpecialFolderPathA)
        );
        for dll in [
            "psapi.dll",
            "dwmapi.dll",
            "shcore.dll",
            "imm32.dll",
            "uxtheme.dll",
            "dxcore.dll",
            "wintrust.dll",
            "wtsapi32.dll",
            "avrt.dll",
        ] {
            assert!(is_cp2077_builtin_dll(dll), "missing builtin {dll}");
        }
    }
}
