//! Additional Win32 export identities used by Cyberpunk 2077.

fn dll_stem(dll: &str) -> &str {
    let base = dll.rsplit(|c| c == '\\' || c == '/').next().unwrap_or(dll);
    match base.rsplit_once('.') {
        Some((stem, suffix))
            if suffix.eq_ignore_ascii_case("dll") || suffix.eq_ignore_ascii_case("drv") =>
        {
            stem
        }
        _ => base,
    }
}

/// Returns the host DLL stem for an API-set contract or system alias, without allocation.
pub fn canonical_system_dll(dll: &str) -> &str {
    let stem = dll_stem(dll);
    for (prefix, host) in [
        ("api-ms-win-core-localregistry-", "advapi32"),
        ("api-ms-win-core-registry-", "advapi32"),
        ("api-ms-win-core-version-", "version"),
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
        ("api-ms-win-downlevel-shell32-", "shell32"),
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
    } else if stem.eq_ignore_ascii_case("wsock32") {
        "ws2_32"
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
        "bcryptprimitives",
        "wsock32",
        "secur32",
        "rpcrt4",
        "propsys",
        "ktmw32",
        "windowscodecs",
        "dwrite",
        "dnsapi",
        "dhcpcsvc",
        "urlmon",
        "netapi32",
        "oleacc",
        "uiautomationcore",
        "ncrypt",
        "credui",
        "winspool",
        "comdlg32",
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
                if stem.eq_ignore_ascii_case("kernel32") && name == "RtlCompareMemory" {
                    return Some(Self::RtlCompareMemory);
                }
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
                        "GetMappedFileNameW" | "K32GetMappedFileNameW" => {
                            return Some(Self::K32GetMappedFileNameW)
                        }
                        "GetProcessImageFileNameW" | "K32GetProcessImageFileNameW" => {
                            return Some(Self::K32GetProcessImageFileNameW)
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
        GetComputerNameExW,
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
        lstrlenW,
        OpenEventA,
        PeekConsoleInputA,
        PostQueuedCompletionStatus,
        QueryFullProcessImageNameA,
        QueueUserAPC,
        ReadConsoleA,
        ReadConsoleInputA,
        ReadConsoleInputW,
        ReadFileEx,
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
        WriteFileEx,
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
        MapViewOfFileEx,
        OpenFileMappingA,
        RemoveDirectoryA,
        GetShortPathNameA,
        CreateHardLinkA,
        VirtualLock,
        VirtualUnlock,
        VirtualAllocEx,
        VirtualFreeEx,
        VirtualProtectEx,
        VirtualQueryEx,
        CreateFiberEx,
        CreateTimerQueue,
        CreateTimerQueueTimer,
        EnterSynchronizationBarrier,
        RtlAddFunctionTable,
        GetSystemTimeAdjustment,
        GetThreadLocale,
        IsDBCSLeadByteEx,
        EnumSystemLocalesA,
        EnumSystemLocalesEx,
        InitializeSynchronizationBarrier,
        AttachConsole,
        CompareFileTime,
        CreateMemoryResourceNotification,
        CreateRemoteThread,
        CreateWaitableTimerExA,
        GetApplicationRestartSettings,
        GetComputerNameExA,
        GetComputerNameW,
        GetCurrentApplicationUserModelId,
        GetCurrentPackageFamilyName,
        GetCurrentPackageFullName,
        GetDateFormatA,
        GetFileAttributesExA,
        GetNamedPipeServerProcessId,
        GetProcessHandleCount,
        GetProcessHeaps,
        GetProcessIdOfThread,
        GetProcessMitigationPolicy,
        GetQueuedCompletionStatusEx,
        GetSystemTimes,
        GetSystemWindowsDirectoryW,
        GetTimeFormatA,
        GetTimeZoneInformationForYear,
        GetUserDefaultLangID,
        GetUserPreferredUILanguages,
        GetVolumeInformationA,
        GetVolumeInformationW,
        GlobalReAlloc,
        GlobalSize,
        HeapLock,
        HeapUnlock,
        IsBadReadPtr,
        IsProcessInJob,
        K32GetMappedFileNameW,
        K32GetProcessImageFileNameW,
        K32QueryWorkingSet,
        OpenSemaphoreA,
        PathCchCanonicalize,
        PowerClearRequest,
        PowerCreateRequest,
        PowerSetRequest,
        PrefetchVirtualMemory,
        QueryDosDeviceW,
        QueryInformationJobObject,
        QueryInterruptTime,
        QueryInterruptTimePrecise,
        QueryProcessCycleTime,
        QueryThreadCycleTime,
        QueryUnbiasedInterruptTime,
        QueryUnbiasedInterruptTimePrecise,
        RegisterApplicationRestart,
        SetCommState,
        SetCommTimeouts,
        SetDefaultDllDirectories,
        SetDllDirectoryW,
        SetProcessDEPPolicy,
        SetProcessMitigationPolicy,
        SetProcessShutdownParameters,
        SetThreadErrorMode,
        SignalObjectAndWait,
        TerminateJobObject,
        TransactNamedPipe,
        TrySubmitThreadpoolCallback,
        UnregisterApplicationRestart,
        WTSGetActiveConsoleSessionId,
        WaitForThreadpoolWaitCallbacks,
        WaitNamedPipeA,
        WerRegisterRuntimeExceptionModule,
        WerUnregisterRuntimeExceptionModule,
        WriteProcessMemory,
        lstrcatW,
        lstrcmpiW,
        lstrcpyW,
        lstrcpynW,
        GetNLSVersionEx,
        DisconnectNamedPipe,
        CallNamedPipeA,
        EnumResourceLanguagesA,
        SetSystemTime,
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
        GetThreadDpiAwarenessContext,
        AreDpiAwarenessContextsEqual,
        GetSystemMetricsForDpi,
        GetDpiForWindow,
        EnableNonClientDpiScaling,
        SetThreadDpiAwarenessContext,
        ActivateKeyboardLayout,
        AnimateWindow,
        BringWindowToTop,
        BroadcastSystemMessageW,
        CallNextHookEx,
        CharLowerW,
        CloseDesktop,
        CloseGestureInfoHandle,
        CloseTouchInputHandle,
        CreateCaret,
        CreateIconIndirect,
        CreateSyntheticPointerDevice,
        DestroyCaret,
        DestroyIcon,
        EnableWindow,
        EnumChildWindows,
        EnumDisplaySettingsExW,
        EnumThreadWindows,
        EqualRect,
        FindWindowExW,
        FindWindowW,
        FlashWindowEx,
        GetAncestor,
        GetAutoRotationState,
        GetCapture,
        GetCaretBlinkTime,
        GetClassInfoW,
        GetClassLongPtrW,
        GetClassNameW,
        GetClassWord,
        GetClipboardFormatNameW,
        GetClipboardSequenceNumber,
        GetCursorInfo,
        GetDlgItem,
        GetDoubleClickTime,
        GetGUIThreadInfo,
        GetGestureInfo,
        GetIconInfo,
        GetKeyboardLayout,
        GetKeyboardLayoutList,
        GetKeyboardLayoutNameA,
        GetKeyboardLayoutNameW,
        GetKeyboardState,
        GetLastInputInfo,
        GetLayeredWindowAttributes,
        GetMessageExtraInfo,
        GetMessageTime,
        GetOpenClipboardWindow,
        GetPointerFrameTouchInfo,
        GetPointerType,
        GetPropW,
        GetQueueStatus,
        GetRawInputDeviceInfoA,
        GetRawInputDeviceInfoW,
        GetRawInputDeviceList,
        GetSysColor,
        GetSystemMenu,
        GetThreadDesktop,
        GetTouchInputInfo,
        GetUpdateRect,
        GetWindowPlacement,
        GetWindowRgn,
        GetWindowTextLengthW,
        GetWindowTextW,
        InSendMessage,
        InSendMessageEx,
        InflateRect,
        InjectSyntheticPointerInput,
        IsChild,
        IsGUIThread,
        IsIconic,
        IsRectEmpty,
        IsWindowEnabled,
        KillTimer,
        LoadImageW,
        LoadKeyboardLayoutA,
        MapVirtualKeyExW,
        MapWindowPoints,
        MessageBeep,
        MonitorFromRect,
        MsgWaitForMultipleObjects,
        MsgWaitForMultipleObjectsEx,
        NotifyWinEvent,
        OpenInputDesktop,
        PrintWindow,
        PtInRect,
        RedrawWindow,
        RegisterPowerSettingNotification,
        RegisterTouchWindow,
        RegisterWindowMessageW,
        RemovePropW,
        ReplyMessage,
        SendInput,
        SendMessageTimeoutW,
        SendNotifyMessageW,
        SetCaretPos,
        SetClassLongPtrW,
        SetGestureConfig,
        SetKeyboardState,
        SetMenuItemInfoW,
        SetParent,
        SetPropW,
        SetRectEmpty,
        SetSysColors,
        SetThreadDesktop,
        SetTimer,
        SetWinEventHook,
        SetWindowPlacement,
        SetWindowsHookExW,
        ShowCaret,
        SystemParametersInfoA,
        ToUnicodeEx,
        TrackPopupMenu,
        UnhookWinEvent,
        UnhookWindowsHookEx,
        UnloadKeyboardLayout,
        UnregisterPowerSettingNotification,
        UpdateLayeredWindow,
        WindowFromPoint,
        wsprintfW,
    ],
    "gdi32" => [
        AbortDoc,
        BeginPath,
        ChoosePixelFormat,
        CloseFigure,
        CreateBitmap,
        CreateDCW,
        CreateDIBitmap,
        CreateFontIndirectW,
        CreateICW,
        CreateRectRgn,
        EndDoc,
        EndPage,
        EndPath,
        ExtCreatePen,
        ExtCreateRegion,
        ExtEscape,
        ExtSelectClipRgn,
        ExtTextOutW,
        FillPath,
        GdiFlush,
        GetCharWidth32A,
        GetClipBox,
        GetClipRgn,
        GetDIBits,
        GetFontData,
        GetFontUnicodeRanges,
        GetGlyphIndicesW,
        GetGlyphOutlineW,
        GetGraphicsMode,
        GetICMProfileW,
        GetOutlineTextMetricsA,
        GetRandomRgn,
        GetRegionData,
        GetRgnBox,
        GetTextMetricsA,
        GetTextMetricsW,
        GetWorldTransform,
        IntersectClipRect,
        LineTo,
        ModifyWorldTransform,
        MoveToEx,
        OffsetRgn,
        PolyBezierTo,
        PolyDraw,
        RestoreDC,
        SaveDC,
        SelectClipPath,
        SelectClipRgn,
        SetBkMode,
        SetBrushOrgEx,
        SetGraphicsMode,
        SetMapMode,
        SetMiterLimit,
        SetPixelFormat,
        SetPolyFillMode,
        SetStretchBltMode,
        SetTextAlign,
        SetTextColor,
        SetWorldTransform,
        StartDocW,
        StartPage,
        StrokeAndFillPath,
        StrokePath,
        SwapBuffers,
        WidenPath,
    ],
    "shell32" => [
        CommandLineToArgvW,
        DragQueryFileW,
        GetCurrentProcessExplicitAppUserModelID,
        ILCreateFromPathW,
        ILFree,
        SHAddToRecentDocs,
        SHChangeNotify,
        SHCreateItemFromParsingName,
        SHGetFileInfoW,
        SHGetFolderPathW,
        SHGetKnownFolderItem,
        SHGetKnownFolderPath,
        SHGetPathFromIDListW,
        SHGetPropertyStoreForWindow,
        SHGetSpecialFolderLocation,
        SHGetSpecialFolderPathA,
        SHGetSpecialFolderPathW,
        SHGetStockIconInfo,
        SHOpenFolderAndSelectItems,
        SHParseDisplayName,
        SHQueryUserNotificationState,
        SetCurrentProcessExplicitAppUserModelID,
        ShellExecuteA,
        ShellExecuteExW,
        ShellExecuteW,
        Shell_NotifyIconW,
    ],
    "shlwapi" => [
        AssocQueryStringW,
        IsOS,
        PathAppendW,
        PathCombineW,
        PathFileExistsW,
        PathFindFileNameW,
        PathIsNetworkPathW,
        PathMatchSpecW,
        PathRemoveFileSpecW,
        PathUnExpandEnvStringsW,
        StrStrIW,
    ],
    "dbghelp" => [
        MiniDumpWriteDump,
        SymCleanup,
        SymFromAddr,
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
        AddAccessAllowedAceEx,
        AddAce,
        CheckTokenMembership,
        CreateProcessAsUserA,
        CreateRestrictedToken,
        GetAce,
        GetAclInformation,
        LookupAccountSidA,
        RegisterEventSourceA,
        ReportEventA,
        SetTokenInformation,
        BuildTrusteeWithSidW,
        ConvertSidToStringSidA,
        ConvertSidToStringSidW,
        CopySid,
        CreatePrivateObjectSecurityEx,
        CreateWellKnownSid,
        CredDeleteA,
        CredFree,
        CredReadA,
        CredWriteA,
        DestroyPrivateObjectSecurity,
        DuplicateToken,
        EqualSid,
        EventWrite,
        GetNamedSecurityInfoW,
        GetSecurityDescriptorDacl,
        GetTraceLoggerHandle,
        LogonUserW,
        LookupAccountNameW,
        LsaNtStatusToWinError,
        OpenSCManagerW,
        OpenServiceW,
        RegCreateKeyTransactedW,
        RegDeleteKeyValueW,
        RegDeleteTreeW,
        RegRenameKey,
        RegSetKeyValueW,
        RegisterTraceGuidsW,
        SetEntriesInAclW,
        SetNamedSecurityInfoW,
        SetThreadToken,
        TraceEvent,
        UnregisterTraceGuids,
    ],
    "ole32" => [
        CLSIDFromString,
        CoAllowSetForegroundWindow,
        CoCreateFreeThreadedMarshaler,
        CoCreateGuid,
        CoCreateInstance,
        CoGetApartmentType,
        CoGetCallerTID,
        CoGetInterfaceAndReleaseStream,
        CoIncrementMTAUsage,
        CoInitializeEx,
        CoInitializeSecurity,
        CoMarshalInterThreadInterfaceInStream,
        CoRegisterChannelHook,
        CoRegisterMessageFilter,
        CoSetProxyBlanket,
        CoTaskMemAlloc,
        CoTaskMemFree,
        CoTaskMemRealloc,
        CoUninitialize,
        CreateBindCtx,
        CreateStreamOnHGlobal,
        DoDragDrop,
        IIDFromString,
        OleDuplicateData,
        OleFlushClipboard,
        OleGetClipboard,
        OleInitialize,
        OleQueryLinkFromData,
        OleSetClipboard,
        OleUninitialize,
        PropVariantClear,
        RegisterDragDrop,
        ReleaseStgMedium,
        RevokeDragDrop,
        RoActivateInstance,
        RoGetActivationFactory,
        RoGetAgileReference,
        StgCreateStorageEx,
        StringFromCLSID,
        StringFromGUID2,
        StringFromIID,
        WindowsCompareStringOrdinal,
        WindowsCreateString,
        WindowsCreateStringReference,
        WindowsDeleteString,
        WindowsGetStringRawBuffer,
    ],
    "setupapi" => [
        SetupGetInfDriverStoreLocationW,
        SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInfo,
        SetupDiGetDevicePropertyW,
        SetupDiGetDeviceRegistryPropertyW,
    ],
    "ntdll" => [
        NtCancelIoFileEx,
        NtClose,
        NtDeviceIoControlFile,
        NtDuplicateObject,
        NtFlushBuffersFileEx,
        NtMapViewOfSection,
        NtOpenDirectoryObject,
        NtOpenFile,
        NtQueryDirectoryObject,
        NtQueryInformationThread,
        NtQueryObject,
        NtQuerySection,
        NtQuerySystemInformation,
        NtQueryVirtualMemory,
        NtReadFile,
        NtReadVirtualMemory,
        NtUnmapViewOfSection,
        NtWriteFile,
        RtlAcquireSRWLockExclusive,
        RtlAcquireSRWLockShared,
        RtlAddGrowableFunctionTable,
        RtlAllocateHeap,
        RtlAnsiStringToUnicodeString,
        RtlCompareMemory,
        RtlCompareUnicodeString,
        RtlDosPathNameToNtPathName_U_WithStatus,
        RtlDuplicateUnicodeString,
        RtlEqualUnicodeString,
        RtlFreeHeap,
        RtlFreeUnicodeString,
        RtlGetLastNtStatus,
        RtlGetLastWin32Error,
        RtlGetNtVersionNumbers,
        RtlInitAnsiString,
        RtlInitUnicodeString,
        RtlQueryPerformanceCounter,
        RtlReAllocateHeap,
        RtlReleaseSRWLockExclusive,
        RtlReleaseSRWLockShared,
        RtlRunOnceExecuteOnce,
        RtlRunOnceInitialize,
        RtlSetLastWin32Error,
        RtlSleepConditionVariableSRW,
        RtlUTF8ToUnicodeN,
        RtlUnwind,
        RtlWakeAllConditionVariable,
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
        inet_addr = 10,
        inet_ntoa = 11,
        ioctlsocket = 12,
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
        getprotobyname = 53,
        getprotobynumber = 54,
        WSAGetLastError = 111,
        WSAStartup = 115,
        WSACleanup = 116,
        __WSAFDIsSet = 151,
        WSARecvFrom,
        WSASendTo,
        WSASocketA,
        WSASocketW,
        inet_ntop,
        inet_pton,
        getservbyname = 55,
        getservbyport = 56,
        WSACreateEvent,
        WSACloseEvent,
        WSAEventSelect,
        WSAEnumNetworkEvents,
        WSAConnect,
        WSAAccept,
        WSADuplicateSocketA,
        WSASendMsg,
        WSCEnumProtocols,
        WSCGetProviderInfo,
        WSCGetProviderPath,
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
    "bcryptprimitives" => [
        ProcessPrng,
    ],
    "cfgmgr32" => [
        CM_Get_DevNode_PropertyW,
        CM_Get_Device_ID_ListW,
        CM_Get_Device_ID_List_SizeW,
        CM_Get_Device_Interface_List_SizeW,
        CM_Locate_DevNodeW,
        CM_MapCrToWin32Err,
        CM_Register_Notification,
        CM_Unregister_Notification,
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
        CancelMibChangeNotify2,
        FreeMibTable,
        GetBestInterfaceEx,
        GetIpInterfaceTable,
        IcmpCreateFile,
        IcmpSendEcho,
        NotifyIpInterfaceChange,
        if_indextoname,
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
        InternetGetConnectedStateExW,
        InternetQueryOptionW,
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
        ldap_unbind = 13,
        ldap_bind = 16,
        ldap_result = 36,
        ldap_search_st = 51,
        ldap_start_tls_sA = 88,
        ldap_get_option = 136,
        ldap_sasl_bind_sA = 330,
    ],
    "secur32" => [
        AcceptSecurityContext,
        AcquireCredentialsHandleA,
        DeleteSecurityContext,
        FreeContextBuffer,
        FreeCredentialsHandle,
        GetUserNameExW,
        InitSecurityInterfaceW,
        InitializeSecurityContextA,
        LsaConnectUntrusted,
        LsaDeregisterLogonProcess,
        LsaFreeReturnBuffer,
        LsaLogonUser,
        QuerySecurityContextToken,
        TranslateNameA,
    ],
    "dwmapi" => [
        DwmExtendFrameIntoClientArea,
        DwmFlush,
        DwmGetCompositionTimingInfo,
        DwmGetWindowAttribute,
        DwmInvalidateIconicBitmaps,
        DwmIsCompositionEnabled,
        DwmSetIconicLivePreviewBitmap,
        DwmSetIconicThumbnail,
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
        ImmGetCompositionFontW,
        ImmGetCompositionStringA,
        ImmGetCompositionStringW,
        ImmGetContext,
        ImmGetDefaultIMEWnd,
        ImmGetDescriptionW,
        ImmGetIMEFileNameW,
        ImmGetOpenStatus,
        ImmGetProperty,
        ImmNotifyIME,
        ImmReleaseContext,
        ImmSetCandidateWindow,
        ImmSetCompositionFontW,
        ImmSetCompositionWindow,
        ImmSetOpenStatus,
    ],
    "uxtheme" => [
        BeginPanningFeedback,
        CloseThemeData,
        EndPanningFeedback,
        GetThemeColor,
        IsAppThemed,
        IsThemeActive,
        OpenThemeData,
        SetWindowTheme,
        UpdatePanningFeedback,
    ],
    "dxcore" => [
        DXCoreCreateAdapterFactory,
    ],
    "dwrite" => [
        DWriteCreateFactory,
    ],
    "wintrust" => [
        WTHelperProvDataFromStateData,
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
    "rpcrt4" => [
        RpcStringFreeW,
        UuidFromStringW,
        UuidToStringW,
    ],
    "propsys" => [
        PSCreateMemoryPropertyStore,
        PropVariantToString,
        VariantCompare,
    ],
    "ktmw32" => [
        CommitTransaction,
        CreateTransaction,
    ],
    "windowscodecs" => [
        WICConvertBitmapSource,
    ],
    "dnsapi" => [
        DnsFree,
        DnsQuery_A,
        DnsQuery_W,
        DnsRecordListFree,
    ],
    "dhcpcsvc" => [
        DhcpRequestParams,
    ],
    "urlmon" => [
        CoInternetParseUrl,
        CreateUri,
    ],
    "netapi32" => [
        NetApiBufferFree,
        NetUserGetInfo,
    ],
    "oleacc" => [
        CreateStdAccessibleObject,
        LresultFromObject,
    ],
    "uiautomationcore" => [
        UiaClientsAreListening,
        UiaGetReservedMixedAttributeValue,
        UiaGetReservedNotSupportedValue,
        UiaHostProviderFromHwnd,
        UiaRaiseAutomationEvent,
        UiaRaiseAutomationPropertyChangedEvent,
        UiaReturnRawElementProvider,
    ],
    "ncrypt" => [
        NCryptFreeObject,
        NCryptSignHash,
    ],
    "credui" => [
        CredUIPromptForWindowsCredentialsW,
    ],
    "winspool" => [
        ClosePrinter,
        DeviceCapabilitiesW,
        DocumentPropertiesW,
        EnumPrintersW,
        OpenPrinterW,
    ],
    "comdlg32" => [
        ChooseColorW,
        PrintDlgExW,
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
            "dnsapi.dll",
            "dhcpcsvc.dll",
            "urlmon.dll",
            "netapi32.dll",
            "oleacc.dll",
            "uiautomationcore.dll",
            "ncrypt.dll",
            "credui.dll",
            "winspool.drv",
            "comdlg32.dll",
        ] {
            assert!(is_cp2077_builtin_dll(dll), "missing builtin {dll}");
        }
    }

    #[test]
    fn winsock_ordinals_and_firefox_delay_loaded_apis_match_win64_abi() {
        // Windows ws2_32.dll / wsock32.dll ordinal assignments used by NSPR/Firefox.
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 1), Some(Cp2077Api::accept));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 2), Some(Cp2077Api::bind));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 3), Some(Cp2077Api::closesocket));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 10), Some(Cp2077Api::inet_addr));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 11), Some(Cp2077Api::inet_ntoa));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 12), Some(Cp2077Api::ioctlsocket));
        assert_eq!(Cp2077Api::lookup_ordinal("wsock32.dll", 10), Some(Cp2077Api::inet_addr));
        assert_eq!(Cp2077Api::lookup_ordinal("wsock32.dll", 11), Some(Cp2077Api::inet_ntoa));
        assert_eq!(Cp2077Api::lookup_ordinal("wsock32.dll", 12), Some(Cp2077Api::ioctlsocket));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 18), Some(Cp2077Api::select));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 23), Some(Cp2077Api::socket));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 111), Some(Cp2077Api::WSAGetLastError));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 115), Some(Cp2077Api::WSAStartup));
        assert_eq!(Cp2077Api::lookup_ordinal("ws2_32.dll", 151), Some(Cp2077Api::__WSAFDIsSet));

        // Firefox / SpiderMonkey required NT & Win32 APIs and .drv canonicalization.
        assert_eq!(Cp2077Api::lookup("ntdll.dll", "NtQuerySection"), Some(Cp2077Api::NtQuerySection));
        assert_eq!(Cp2077Api::lookup("kernel32.dll", "GetSystemTimes"), Some(Cp2077Api::GetSystemTimes));
        assert_eq!(
            Cp2077Api::lookup("kernel32.dll", "K32GetMappedFileNameW"),
            Some(Cp2077Api::K32GetMappedFileNameW)
        );
        assert_eq!(
            Cp2077Api::lookup("psapi.dll", "GetMappedFileNameW"),
            Some(Cp2077Api::K32GetMappedFileNameW)
        );
        assert_eq!(canonical_system_dll("winspool.drv"), "winspool");
        assert_eq!(Cp2077Api::lookup("dnsapi.dll", "DnsQuery_A"), Some(Cp2077Api::DnsQuery_A));
        assert_eq!(Cp2077Api::lookup("winspool.drv", "OpenPrinterW"), Some(Cp2077Api::OpenPrinterW));
    }
}
