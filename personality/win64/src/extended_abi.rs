use crate::{abi::dispatch_enum, derpl_ffi::abi_dispatch as ffi};

/// Returns the host DLL stem for an API-set contract or system alias, without allocation.
pub fn canonical_system_dll(dll: &str) -> &str {
    // Only names synthesized by the resolver need storage independent of the caller.
    const HOSTS: &[&str] = &[
        "advapi32", "cfgmgr32", "kernel32", "normaliz", "ole32", "powrprof", "shcore",
        "shell32", "shlwapi", "ucrtbase", "user32", "version", "ws2_32", "xinput9_1_0",
    ];
    let mut buf = [0; 16];
    let len = ffi::wabi_canonical_dll(dll.as_bytes(), &mut buf);
    let base = dll.rsplit(['/', '\\']).next().unwrap();
    if let Some(name) = buf.get(..len)
        && !base.as_bytes().starts_with(name)
    {
        return HOSTS
            .iter()
            .copied()
            .find(|host| host.as_bytes() == name)
            .expect("unknown canonical DLL host");
    }
    &base[..len]
}

pub fn is_cp2077_builtin_dll(dll: &str) -> bool {
    ffi::wabi_is_cp2077_builtin_dll(dll.as_bytes())
}

dispatch_enum! {
    #[allow(non_camel_case_types)]
    pub enum ExtendedWin32Api {
        AllocConsole, AreFileApisANSI, Beep, CloseThreadpool, CloseThreadpoolTimer,
        CloseThreadpoolWait, CloseThreadpoolWork, CompareStringEx, ConvertFiberToThread,
        ConvertThreadToFiber, CopyFileExW, CreateDirectoryExW, CreateEventExW, CreateFiber,
        CreateHardLinkW, CreateIoCompletionPort, CreateMutexExW, CreateProcessA,
        CreateSemaphoreExW, CreateSymbolicLinkW, CreateThreadpool, CreateThreadpoolTimer,
        CreateThreadpoolWait, CreateThreadpoolWork, CreateWaitableTimerA, CreateWaitableTimerW,
        ChangeTimerQueueTimer, DeleteFiber, DeleteTimerQueueTimer, DeleteVolumeMountPointW,
        LocalReAlloc, SetThreadpoolThreadMaximum, SetThreadpoolThreadMinimum,
        WaitForThreadpoolWorkCallbacks, QueryDepthSList, Wow64DisableWow64FsRedirection,
        Wow64RevertWow64FsRedirection, DisableThreadLibraryCalls, ExpandEnvironmentStringsA,
        FindCloseChangeNotification, FindFirstChangeNotificationA, FindFirstChangeNotificationW,
        FindFirstFileW, FindNextChangeNotification, FlsFree, FlsGetValue, FlsGetValue2,
        FlushInstructionCache, FlushProcessWriteBuffers, FreeEnvironmentStringsA,
        FreeLibraryWhenCallbackReturns, GetConsoleCP, GetComputerNameExW, GetCurrencyFormatEx,
        GetCurrentProcessorNumber, GetDateFormatEx, GetDiskFreeSpaceExW, GetDiskFreeSpaceW,
        GetDriveTypeW, GetDynamicTimeZoneInformation, GetEnvironmentStrings,
        GetFileInformationByHandle, GetFileInformationByHandleEx, GetFileTime,
        GetFinalPathNameByHandleW, GetGeoInfoW, GetLocaleInfoA, GetLocaleInfoEx, GetLogicalDrives,
        GetLogicalProcessorInformation, GetNumberFormatEx, GetNumberOfConsoleInputEvents,
        GetQueuedCompletionStatus, GetStartupInfoA, GetStringTypeA, GetStringTypeExA,
        GetTimeFormatEx, GetUserGeoID, GetWindowsDirectoryA, GetWindowsDirectoryW, HeapCompact,
        HeapSetInformation, HeapValidate, HeapWalk, InitOnceBeginInitialize, InitOnceComplete,
        InterlockedFlushSList, InterlockedPopEntrySList, K32GetModuleFileNameExW,
        LCIDToLocaleName, LCMapStringA, LCMapStringEx, LocaleNameToLCID, LockFileEx, lstrlenW,
        OpenEventA, PeekConsoleInputA, PostQueuedCompletionStatus, QueryFullProcessImageNameA,
        QueueUserAPC, ReadConsoleA, ReadConsoleInputA, ReadConsoleInputW, ReadFileEx,
        ResolveLocaleName, RtlCaptureStackBackTrace, SetConsoleTextAttribute, SetConsoleTitleA,
        SetCurrentDirectoryW, SetFileInformationByHandle, SetHandleCount, SetLocalTime,
        SetThreadpoolTimer, SetThreadpoolWait, SetWaitableTimer, CancelWaitableTimer,
        SubmitThreadpoolWork, SwitchToFiber, SystemTimeToTzSpecificLocalTime,
        TzSpecificLocalTimeToSystemTime, UnlockFileEx, VerifyVersionInfoA,
        WaitForThreadpoolTimerCallbacks, WriteFileEx, CancelIo, CancelIoEx, CopyFileW,
        CreateEventExA, CreatePipe, CreateProcessW, CreateToolhelp32Snapshot, EnumSystemLocalesW,
        FileTimeToLocalFileTime, FileTimeToSystemTime, FindFirstFileExW, FindNextFileW, FlsAlloc,
        FlsSetValue, FreeEnvironmentStringsW, GetConsoleOutputCP, GetConsoleWindow,
        GetDateFormatW, GetEnvironmentStringsW, GetErrorMode, GetExitCodeProcess,
        GetFileAttributesExW, GetFinalPathNameByHandleA, GetLocalTime, GetLocaleInfoW,
        GetLogicalProcessorInformationEx, GetOEMCP, GetOverlappedResult, GetOverlappedResultEx,
        GetPhysicallyInstalledSystemMemory, GetProcessId, GetSystemCpuSetInformation,
        GetSystemTime, GetTempPathA, GetThreadUILanguage, GetTimeFormatW, GetTimeZoneInformation,
        GetUserDefaultLCID, GetUserDefaultLocaleName, GlobalAlloc, GlobalFree, GlobalLock,
        GlobalMemoryStatus, GlobalUnlock, HeapQueryInformation, InitializeSListHead,
        InterlockedPushEntrySList, IsValidLocale, K32EnumProcessModules, K32EnumProcesses,
        K32GetModuleBaseNameA, K32GetModuleBaseNameW, K32GetModuleFileNameExA,
        K32GetModuleInformation, K32GetPerformanceInfo, K32GetProcessMemoryInfo,
        AppPolicyGetProcessTerminationMethod, GetPerformanceInfo, GetProductInfo,
        GetThreadDescription, IsWow64Process, IsWow64Process2, SetSearchPathMode, LocalAlloc,
        MoveFileExW, OpenFileMappingW, OpenThread, PeekNamedPipe, RaiseFailFastException,
        ReadConsoleW, ReadProcessMemory, RemoveDirectoryW, RtlPcToFileHeader,
        SetConsoleCtrlHandler, SetEnvironmentVariableW, SetErrorMode, SetFileAttributesW,
        SetFileTime, SetHandleInformation, SetStdHandle, SetThreadAffinityMask,
        SetThreadIdealProcessor, SetThreadInformation, SetThreadSelectedCpuSets,
        SetThreadStackGuarantee, SleepEx, SystemTimeToFileTime, TerminateProcess, TerminateThread,
        Thread32First, Thread32Next, VerSetConditionMask, VerifyVersionInfoW, WriteConsoleW,
        lstrcmpA, MapViewOfFileEx, OpenFileMappingA, RemoveDirectoryA, GetShortPathNameA,
        CreateHardLinkA, VirtualLock, VirtualUnlock, VirtualAllocEx, VirtualFreeEx,
        VirtualProtectEx, VirtualQueryEx, CreateFiberEx, CreateTimerQueue, CreateTimerQueueTimer,
        EnterSynchronizationBarrier, RtlAddFunctionTable, RtlDeleteFunctionTable,
        GetSystemTimeAdjustment, GetThreadLocale, IsDBCSLeadByteEx, EnumSystemLocalesA,
        EnumSystemLocalesEx, InitializeSynchronizationBarrier, AttachConsole, CompareFileTime,
        CreateMemoryResourceNotification, CreateRemoteThread, CreateWaitableTimerExA,
        GetApplicationRestartSettings, GetComputerNameExA, GetComputerNameW,
        GetCurrentApplicationUserModelId, GetCurrentPackageFamilyName, GetCurrentPackageFullName,
        GetDateFormatA, GetFileAttributesExA, GetNamedPipeServerProcessId,
        GetNamedPipeClientProcessId, GetProcessHandleCount, GetProcessHeaps, GetProcessIdOfThread,
        GetProcessMitigationPolicy, GetQueuedCompletionStatusEx, GetSystemTimes,
        GetSystemWindowsDirectoryW, GetTimeFormatA, GetTimeZoneInformationForYear,
        GetUserDefaultLangID, GetUserPreferredUILanguages, GetVolumeInformationA,
        GetVolumeInformationW, GlobalReAlloc, GlobalSize, HeapLock, HeapUnlock, IsBadReadPtr,
        IsProcessInJob, K32GetMappedFileNameW, K32GetProcessImageFileNameW, K32QueryWorkingSet,
        OpenSemaphoreA, OpenSemaphoreW, PathCchCanonicalize, PowerClearRequest,
        PowerCreateRequest, PowerSetRequest, PrefetchVirtualMemory, QueryDosDeviceW,
        QueryInformationJobObject, QueryInterruptTime, QueryInterruptTimePrecise,
        QueryProcessCycleTime, QueryThreadCycleTime, QueryUnbiasedInterruptTime,
        QueryUnbiasedInterruptTimePrecise, RegisterApplicationRestart, SetCommState,
        SetCommTimeouts, SetDefaultDllDirectories, SetDllDirectoryW, SetProcessDEPPolicy,
        SetProcessMitigationPolicy, SetProcessShutdownParameters, SetThreadErrorMode,
        SignalObjectAndWait, TerminateJobObject, TransactNamedPipe, TrySubmitThreadpoolCallback,
        UnregisterApplicationRestart, WTSGetActiveConsoleSessionId,
        WaitForThreadpoolWaitCallbacks, WaitNamedPipeA, WerRegisterRuntimeExceptionModule,
        WerUnregisterRuntimeExceptionModule, WriteProcessMemory, lstrcatW, lstrcmpiW, lstrcpyW,
        lstrcpynW, GetNLSVersionEx, DisconnectNamedPipe, CallNamedPipeA, EnumResourceLanguagesA,
        SetSystemTime, CreateJobObjectA, DebugActiveProcess, DebugActiveProcessStop,
        DeleteFileTransactedW, EnumResourceNamesW, FoldStringW, GetBinaryTypeW, GetDriveTypeA,
        GetLogicalDriveStringsA, GetPrivateProfileStringA, GetPrivateProfileStringW,
        GetTempFileNameA, GetVolumeNameForVolumeMountPointW, IsBadWritePtr, Module32First,
        Module32Next, MoveFileTransactedW, MulDiv, ReplaceFileW, SetFileAttributesA,
        SetSystemPowerState, GetDllDirectoryW, GetNumaNodeProcessorMaskEx, GetNumaProcessorNode,
        GetNumaProcessorNodeEx, GetPrivateProfileIntW, GetThreadIdealProcessorEx,
        QueryMemoryResourceNotification, SetConsoleScreenBufferSize, SetConsoleWindowInfo,
        SetCriticalSectionSpinCount, WritePrivateProfileStringW,
        EnumDisplayDevicesA, GetProcessWindowStation, CreateWindowStationW, CloseWindowStation,
        SetProcessWindowStation, CreateDesktopW, GetTopWindow, GetUserObjectInformationW,
        GetWindow, GetWindowLongA, IntersectRect, IsWindowVisible, LoadStringA,
        MessageBoxIndirectA, WaitForInputIdle, BeginPaint, CallWindowProcW, CallWindowProcA,
        CharNextW, CharUpperW, CharUpperBuffW, CharLowerBuffW, CloseClipboard, CopyRect,
        DisableProcessWindowsGhosting, EmptyClipboard, EndPaint, EnumDisplayDevicesW, EnumWindows,
        FillRect, GetClipboardData, GetDesktopWindow, GetKeyNameTextA, GetMessagePos, GetParent,
        GetWindowTextA, GetWindowThreadProcessId, InvalidateRect, IsClipboardFormatAvailable,
        LoadStringW, MapVirtualKeyW, OpenClipboard, RegisterClipboardFormatW,
        RegisterDeviceNotificationW, SendMessageW, SetClipboardData, SetForegroundWindow,
        SystemParametersInfoW, TrackMouseEvent, UnregisterDeviceNotification, ValidateRect,
        GetThreadDpiAwarenessContext, GetWindowDpiAwarenessContext, AreDpiAwarenessContextsEqual,
        IsValidDpiAwarenessContext, GetAwarenessFromDpiAwarenessContext, GetSystemMetricsForDpi,
        GetDpiForWindow, EnableNonClientDpiScaling, SetThreadDpiAwarenessContext,
        ActivateKeyboardLayout, AnimateWindow, BringWindowToTop, BroadcastSystemMessageW,
        CallNextHookEx, CharLowerW, CloseDesktop, CloseGestureInfoHandle, CloseTouchInputHandle,
        CreateCaret, CreateIconIndirect, CreateSyntheticPointerDevice, DestroyCaret, DestroyIcon,
        EnableWindow, EnumChildWindows, EnumDisplaySettingsExW, EnumThreadWindows, EqualRect,
        FindWindowExW, FindWindowW, FlashWindowEx, GetAncestor, GetAutoRotationState, GetCapture,
        GetCaretBlinkTime, GetClassInfoW, GetClassLongPtrW, GetClassNameW, GetClassWord,
        GetClipboardFormatNameW, GetClipboardSequenceNumber, GetCursorInfo, GetDlgItem,
        GetDoubleClickTime, GetGUIThreadInfo, GetGestureInfo, GetIconInfo, GetKeyboardLayout,
        GetKeyboardLayoutList, GetKeyboardLayoutNameA, GetKeyboardLayoutNameW, GetKeyboardState,
        GetLastInputInfo, GetLayeredWindowAttributes, GetMessageExtraInfo, GetMessageTime,
        GetOpenClipboardWindow, GetPointerFrameTouchInfo, GetPointerDevice, GetPointerDeviceRects,
        GetPointerDevices, GetPointerPenInfo, GetPointerType, GetPropW, GetQueueStatus,
        GetRawInputDeviceInfoA, GetRawInputDeviceInfoW, GetRawInputDeviceList, GetSysColor,
        GetSystemMenu, GetThreadDesktop, GetTouchInputInfo, GetUpdateRect, GetWindowPlacement,
        GetWindowRgn, GetWindowTextLengthW, GetWindowTextW, InSendMessage, InSendMessageEx,
        InflateRect, InjectSyntheticPointerInput, IsChild, IsGUIThread, IsIconic, IsRectEmpty,
        IsWindowEnabled, KillTimer, LoadImageW, LoadKeyboardLayoutA, MapVirtualKeyExW,
        MapWindowPoints, MessageBeep, MonitorFromRect, MsgWaitForMultipleObjects,
        MsgWaitForMultipleObjectsEx, NotifyWinEvent, OpenInputDesktop, PrintWindow, PtInRect,
        RedrawWindow, RegisterPowerSettingNotification, RegisterPointerDeviceNotifications,
        RegisterTouchWindow, RegisterWindowMessageW, RemovePropW, ReplyMessage, SendInput,
        SendMessageTimeoutW, SendNotifyMessageW, SetCaretPos, SetClassLongPtrW, SetGestureConfig,
        SetKeyboardState, SetMenuItemInfoW, SetParent, SetPropW, SetRectEmpty, SetSysColors,
        SetThreadDesktop, SetTimer, SetWinEventHook, SetWindowPlacement, SetWindowsHookExW,
        ShowCaret, SystemParametersInfoA, ToUnicodeEx, TrackPopupMenu, UnhookWinEvent,
        UnhookWindowsHookEx, UnloadKeyboardLayout, UnregisterPowerSettingNotification,
        UpdateLayeredWindow, WindowFromPoint, wsprintfW, AllowSetForegroundWindow,
        AttachThreadInput, ChangeDisplaySettingsExA, CheckMenuItem, CreateDialogIndirectParamA,
        CreateIconFromResource, CreateIconFromResourceEx, LookupIconIdFromDirectoryEx,
        CreatePopupMenu, DeleteMenu, DestroyCursor, DestroyMenu, DialogBoxIndirectParamA,
        DialogBoxIndirectParamW, DialogBoxParamA, DialogBoxParamW, DisplayConfigSetDeviceInfo,
        DrawTextW, EnableMenuItem, EnableMouseInPointer, EndDialog, EnumClipboardFormats,
        EnumDesktopWindows, ExitWindowsEx, GetClassInfoExW, GetClassLongPtrA, GetClassNameA,
        GetClipCursor, GetClipboardFormatNameA, GetDlgItemInt, GetKeyNameTextW, GetMenuItemInfoW,
        GetPointerPenInfoHistory, GetPointerTouchInfo, GetPointerTouchInfoHistory,
        GetRawInputBuffer, GetShellWindow, GetUserObjectInformationA, GetWindowInfo,
        GetWindowTextLengthA, InitializeTouchInjection, InjectTouchInput, InsertMenuW,
        IsMouseInPointerEnabled, IsProcessDPIAware, IsWindowUnicode, IsZoomed, MapDialogRect,
        MapVirtualKeyA, MapVirtualKeyExA, OpenDesktopA, PostThreadMessageA, PostThreadMessageW,
        RegisterWindowMessageA, SendDlgItemMessageW, SendMessageA, SendMessageTimeoutA,
        SendNotifyMessageA, SetActiveWindow, SetClassLongPtrA, SetDlgItemInt, SetDlgItemTextA,
        SetDlgItemTextW, SetLayeredWindowAttributes, SetWindowRgn, ToUnicode, UnionRect,
        VkKeyScanExA, VkKeyScanExW, keybd_event, CopyIcon, CopyImage, DrawIconEx, FindWindowA,
        FlashWindow, GetCursor, GetPointerInfo, LoadImageA, RegisterDeviceNotificationA,
        SetCoalescableTimer, SetWindowLongA, ShutdownBlockReasonCreate, WindowFromDC,
        AddClipboardFormatListener, RemoveClipboardFormatListener, ChangeDisplaySettingsW,
        CreateDialogParamW, DestroyAcceleratorTable, DrawStateW, GetDlgItemTextW,
        GetSysColorBrush, GetWindowDisplayAffinity, InsertMenuItemW, IsDialogMessageW,
        LoadAcceleratorsW, LoadCursorFromFileW, RegisterHotKey, SetWindowDisplayAffinity,
        TranslateAcceleratorW, UnregisterHotKey,
        AbortDoc, BeginPath, ChoosePixelFormat, CloseFigure, CreateBitmap, CreateDCW,
        CreateDIBitmap, CreateFontIndirectW, CreateICW, CreateRectRgn, CreateRectRgnIndirect,
        PtInRegion, RectInRegion, EqualRgn, ExcludeClipRect, SetDCPenColor, CreateFontIndirectA,
        GdiAlphaBlend, GdiTransparentBlt, EndDoc, EndPage, EndPath, ExtCreatePen, ExtCreateRegion,
        ExtEscape, ExtSelectClipRgn, ExtTextOutW, FillPath, GdiFlush, GetCharWidth32A, GetClipBox,
        GetClipRgn, GetDIBits, GetFontData, GetFontUnicodeRanges, GetGlyphIndicesW,
        GetGlyphOutlineW, GetGraphicsMode, GetICMProfileW, GetOutlineTextMetricsA, GetRandomRgn,
        GetRegionData, GetRgnBox, GetTextMetricsA, GetTextMetricsW, GetWorldTransform,
        IntersectClipRect, LineTo, ModifyWorldTransform, MoveToEx, OffsetRgn, PolyBezierTo,
        PolyDraw, RestoreDC, SaveDC, SelectClipPath, SelectClipRgn, SetBkMode, SetBrushOrgEx,
        SetGraphicsMode, SetMapMode, SetMiterLimit, SetPixelFormat, SetPolyFillMode,
        SetStretchBltMode, SetTextAlign, SetTextColor, SetWorldTransform, StartDocW, StartPage,
        StrokeAndFillPath, StrokePath, SwapBuffers, WidenPath, AddFontMemResourceEx, CombineRgn,
        CreateFontW, DescribePixelFormat, GetBitmapBits, GetPixelFormat, GetTextExtentPoint32A,
        GetTextExtentPoint32W, RemoveFontMemResourceEx, TextOutW, AddFontResourceA,
        AddFontResourceExA, CreateFontA, EnumFontFamiliesExA, ExtTextOutA, GetCharABCWidthsW,
        GetViewportOrgEx, Polyline, RemoveFontResourceA, SetDCBrushColor, SetRectRgn,
        SetViewportOrgEx, CreateRoundRectRgn, Polygon, Rectangle, RoundRect,
        CommandLineToArgvW, DragAcceptFiles, DragFinish, DragQueryFileA, DragQueryFileW,
        ExtractIconExA, GetCurrentProcessExplicitAppUserModelID, ILCreateFromPathW, ILFree,
        IsUserAnAdmin, SHAddToRecentDocs, SHAppBarMessage, SHChangeNotify,
        SHCreateItemFromParsingName, SHGetFileInfoW, SHGetFolderPathW, SHGetKnownFolderItem,
        SHGetKnownFolderPath, SHGetMalloc, SHGetPathFromIDListW, SHGetPropertyStoreForWindow,
        SHGetSpecialFolderLocation, SHGetSpecialFolderPathA, SHGetSpecialFolderPathW,
        SHGetStockIconInfo, SHOpenFolderAndSelectItems, SHOpenWithDialog, SHParseDisplayName,
        SHQueryUserNotificationState, SetCurrentProcessExplicitAppUserModelID, ShellExecuteA,
        ShellExecuteExA, ShellExecuteExW, ShellExecuteW, Shell_NotifyIconW,
        AssocQueryStringW, IsOS, PathAppendW, PathCanonicalizeW, PathCombineW, PathFileExistsW,
        PathFindFileNameW, PathFindExtensionW, PathRemoveExtensionW, PathIsNetworkPathW,
        PathMatchSpecW, PathRemoveFileSpecW, PathUnExpandEnvStringsW, SHDeleteKeyA, SHDeleteKeyW,
        StrStrIW,
        MiniDumpWriteDump, SymCleanup, SymFromAddr, SymGetLineFromAddr64, SymGetSymFromAddr64,
        SymInitialize, SymSetOptions, EnumerateLoadedModules64,
        XInputEnable, XInputGetBatteryInformation, XInputGetCapabilities,
        XInputGetDSoundAudioDeviceGuids, XInputGetKeystroke, XInputGetState, XInputSetState,
        CloseServiceHandle, ControlService, CryptAcquireContextA, CryptAcquireContextW,
        CryptCreateHash, CryptDecrypt, CryptDestroyHash, CryptDestroyKey, CryptEncrypt,
        CryptEnumProvidersW, CryptExportKey, CryptGenRandom, CryptGetHashParam, CryptGetProvParam,
        CryptGetUserKey, CryptHashData, CryptImportKey, CryptReleaseContext, CryptSetHashParam,
        CryptSignHashW, DeregisterEventSource, EnumDynamicTimeZoneInformation,
        EnumerateTraceGuidsEx, EventActivityIdControl, EventEnabled, EventRegister,
        EventSetInformation, EventUnregister, EventWriteEx, EventWriteString, EventWriteTransfer,
        GetDynamicTimeZoneInformationEffectiveYears, OpenSCManagerA, OpenServiceA,
        QueryServiceStatus, RegEnumKeyExA, RegGetValueA, RegGetValueW, RegQueryInfoKeyA,
        RegisterEventSourceW, ReportEventW, StartServiceA, AccessCheck, ImpersonateSelf,
        RevertToSelf, GetFileSecurityW, GetUserNameA, GetUserNameW, AddAccessAllowedAceEx, AddAce,
        CheckTokenMembership, CreateProcessAsUserA, CreateRestrictedToken, GetAce,
        GetAclInformation, LookupAccountSidA, RegisterEventSourceA, ReportEventA,
        SetTokenInformation, BuildTrusteeWithSidW, ConvertSidToStringSidA, ConvertSidToStringSidW,
        ConvertStringSidToSidA, ConvertStringSidToSidW, CopySid, CreatePrivateObjectSecurityEx,
        CreateWellKnownSid, CredDeleteA, CredFree, CredReadA, CredWriteA,
        DestroyPrivateObjectSecurity, DuplicateToken, EqualSid, EventWrite, GetNamedSecurityInfoW,
        GetSecurityDescriptorDacl, GetTraceLoggerHandle, LogonUserW, LookupAccountNameW,
        LsaNtStatusToWinError, OpenSCManagerW, OpenServiceW, RegCreateKeyTransactedW,
        RegDeleteKeyValueW, RegDeleteTreeW, RegRenameKey, RegSetKeyValueW, RegisterTraceGuidsW,
        SetEntriesInAclW, SetNamedSecurityInfoW, SetThreadToken, TraceEvent, UnregisterTraceGuids,
        CloseEventLog, CreateProcessAsUserW, DuplicateTokenEx, IsValidSid, OpenEventLogA,
        QueryServiceConfigW, QueryServiceStatusEx, ReadEventLogW, RegCreateKeyA, RegDeleteTreeA,
        RegDeleteValueA, StartServiceW, CredDeleteW, CredReadW, CredWriteW,
        CLSIDFromString, CoAllowSetForegroundWindow, CoCreateFreeThreadedMarshaler, CoCreateGuid,
        CoCreateInstance, CoGetApartmentType, CoGetCallerTID, CoGetMalloc,
        CoGetInterfaceAndReleaseStream, CoIncrementMTAUsage, CoInitializeEx, CoInitializeSecurity,
        CoMarshalInterThreadInterfaceInStream, CoRegisterChannelHook, CoRegisterMessageFilter,
        CoSetProxyBlanket, CoTaskMemAlloc, CoTaskMemFree, CoTaskMemRealloc, CoUninitialize,
        CreateBindCtx, CreateStreamOnHGlobal, DoDragDrop, IIDFromString, OleDuplicateData,
        OleFlushClipboard, OleGetClipboard, OleInitialize, OleQueryLinkFromData, OleSetClipboard,
        OleUninitialize, PropVariantClear, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
        GetRestrictedErrorInfo, PropVariantCopy, RoActivateInstance, RoInitialize, RoUninitialize,
        RoGetActivationFactory, RoGetAgileReference, RoGetBufferMarshaler,
        RoSetErrorReportingFlags, StgCreateStorageEx, StringFromCLSID, StringFromGUID2,
        StringFromIID, WindowsCompareStringOrdinal, WindowsCreateString,
        WindowsCreateStringReference, WindowsDeleteString, WindowsDuplicateString,
        WindowsGetStringRawBuffer,
        SetupGetInfDriverStoreLocationW, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
        SetupDiGetDevicePropertyW, SetupDiGetDeviceRegistryPropertyW, SetupDiClassGuidsFromNameA,
        SetupDiGetDeviceInstanceIdA, SetupDiGetDeviceRegistryPropertyA, SetupDiGetClassDevsExW,
        CM_Locate_DevNodeA,
        NtAllocateVirtualMemory, NtCancelIoFileEx, NtClose, NtDeviceIoControlFile,
        NtDuplicateObject, NtFlushBuffersFileEx, NtFlushInstructionCache, NtFreeVirtualMemory,
        NtMapViewOfSection, NtOpenDirectoryObject, NtOpenFile, NtProtectVirtualMemory,
        NtQueryDirectoryFile, NtQueryDirectoryFileEx, NtQueryDirectoryObject,
        NtQueryInformationThread, NtQueryObject, NtQueryPerformanceCounter, NtQuerySection,
        NtQuerySystemInformation, NtQueryVirtualMemory, NtReadFile, NtReadVirtualMemory,
        NtSetInformationProcess, NtSetInformationThread, NtUnmapViewOfSection, NtWriteFile,
        NtYieldExecution, RtlAcquireSRWLockExclusive, RtlAcquireSRWLockShared,
        RtlAddGrowableFunctionTable, RtlAllocateHeap, RtlAnsiStringToUnicodeString,
        RtlCompareMemory, RtlCompareUnicodeString, RtlDosPathNameToNtPathName_U_WithStatus,
        RtlDuplicateUnicodeString, RtlEqualUnicodeString, RtlFreeHeap, RtlFreeUnicodeString,
        RtlGetLastNtStatus, RtlGetLastWin32Error, RtlGetNtVersionNumbers, RtlInitAnsiString,
        RtlInitUnicodeString, RtlQueryPerformanceCounter, RtlReAllocateHeap,
        RtlReleaseSRWLockExclusive, RtlReleaseSRWLockShared, RtlRunOnceExecuteOnce,
        RtlRunOnceInitialize, RtlSetLastWin32Error, RtlSleepConditionVariableSRW,
        RtlUTF8ToUnicodeN, RtlUnwind, RtlWakeAllConditionVariable, RtlGetUnloadEventTraceEx,
        CallNtPowerInformation,
        WSASetLastError, gethostname, WSAAddressToStringW, WSAIoctl, WSARecv, WSASend,
        WSASendDisconnect, WSAStringToAddressW, freeaddrinfo, getaddrinfo, getnameinfo, accept,
        bind, closesocket, connect, getpeername, getsockname, getsockopt, htonl, htons,
        ioctlsocket, inet_addr, inet_ntoa, listen, ntohl, ntohs, recv, recvfrom, select, send,
        sendto, setsockopt, shutdown, socket, gethostbyaddr, gethostbyname, getprotobyname,
        getprotobynumber, WSAGetLastError, WSAAsyncGetHostByName, WSACancelAsyncRequest,
        WSAStartup, WSACleanup, __WSAFDIsSet, FreeAddrInfoExW, GetAddrInfoExCancel,
        GetAddrInfoExW, WSARecvFrom, WSASendTo, WSASocketA, WSASocketW, inet_ntop, inet_pton,
        getservbyname, getservbyport, WSACreateEvent, WSACloseEvent, WSAEventSelect,
        WSAEnumNetworkEvents, WSAConnect, WSAAccept, WSADuplicateSocketA, WSASendMsg,
        WSCEnumProtocols, WSCGetProviderInfo, WSCGetProviderPath,
        PlaySoundW, timeGetDevCaps, timeKillEvent, timeSetEvent, mixerClose,
        mixerGetControlDetailsA, mixerGetDevCapsA, mixerGetID, mixerGetLineControlsA,
        mixerGetLineInfoA, mixerOpen, mixerSetControlDetails, waveInAddBuffer, waveInClose,
        waveInGetDevCapsA, waveInGetDevCapsW, waveInMessage, waveInOpen, waveInPrepareHeader,
        waveInReset, waveInStart, waveInUnprepareHeader, waveOutMessage,
        HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid,
        HidD_GetManufacturerString, HidD_GetPreparsedData, HidD_GetProductString,
        HidD_GetSerialNumberString, HidD_SetFeature, HidP_GetButtonCaps, HidP_GetCaps,
        HidP_GetData, HidP_GetValueCaps, HidP_MaxDataListLength, HidP_SetUsageValue,
        HidP_SetUsages,
        SysAllocString, SysAllocStringLen, SysFreeString, SysStringLen, VariantInit, VariantClear,
        VariantCopy, VariantChangeType, SafeArrayCreate, SafeArrayDestroy, SafeArrayGetDim,
        SafeArrayGetUBound, SafeArrayGetLBound, SafeArrayAccessData, SafeArrayUnaccessData,
        SafeArrayPutElement, SafeArrayGetVartype, SysStringByteLen, SysAllocStringByteLen,
        LoadTypeLib, LoadRegTypeLib, VariantTimeToSystemTime, GetErrorInfo, SetErrorInfo,
        VarUI4FromStr, VarBstrCat, VarBstrCmp, SafeArrayCreateVector,
        BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDecrypt, BCryptDeriveKey,
        BCryptDestroyHash, BCryptDestroyKey, BCryptDestroySecret, BCryptEncrypt, BCryptExportKey,
        BCryptFinalizeKeyPair, BCryptFinishHash, BCryptGenerateKeyPair,
        BCryptGenerateSymmetricKey, BCryptGetProperty, BCryptHashData, BCryptImportKeyPair,
        BCryptOpenAlgorithmProvider, BCryptSecretAgreement, BCryptSetProperty, BCryptSignHash,
        BCryptVerifySignature,
        ProcessPrng,
        CM_Get_DevNode_PropertyW, CM_Get_Device_IDA, CM_Get_Device_ID_ListW,
        CM_Get_Device_ID_List_SizeW, CM_Get_Device_Interface_List_SizeW, CM_Get_Parent,
        CM_Locate_DevNodeW, CM_MapCrToWin32Err, CM_Register_Notification,
        CM_Unregister_Notification,
        CertAddCertificateContextToStore, CertCreateCertificateContext,
        CertCreateSelfSignCertificate, CertCloseStore, CertCreateCertificateChainEngine,
        CertDuplicateCertificateContext, CertEnumCertificatesInStore, CertFindCertificateInStore,
        CertFindExtension, CertFreeCertificateChain, CertFreeCertificateChainEngine,
        CertFreeCertificateContext, CertGetCertificateChain, CertGetCertificateContextProperty,
        CertGetEnhancedKeyUsage, CertGetIntendedKeyUsage, CertGetNameStringA, CertGetNameStringW,
        CertOpenStore, CertOpenSystemStoreA, CertOpenSystemStoreW,
        CertSetCertificateContextProperty, CertStrToNameA, CertVerifyCertificateChainPolicy,
        CryptBinaryToStringA, CryptDecodeObjectEx, CryptEncodeObjectEx, CryptHashCertificate2,
        CryptMsgClose, CryptMsgGetParam, CryptProtectData, CryptQueryObject, CryptStringToBinaryA,
        CryptStringToBinaryW, CryptUnprotectData, PFXImportCertStore,
        CancelMibChangeNotify2, ConvertInterfaceGuidToLuid, FreeMibTable, GetBestInterface,
        GetBestInterfaceEx, GetExtendedTcpTable, GetIfEntry2, GetIpInterfaceTable,
        IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, NotifyAddrChange, NotifyIpInterfaceChange,
        if_indextoname,
        AcceptEx, GetAcceptExSockaddrs,
        IdnToAscii,
        InternetGetConnectedState, InternetGetConnectedStateExW, InternetQueryOptionW,
        InternetOpenW, InternetConnectW, HttpOpenRequestW, HttpAddRequestHeadersW,
        HttpSendRequestW, HttpQueryInfoW, InternetQueryDataAvailable, InternetReadFile,
        InternetCloseHandle, InternetCrackUrlW, InternetSetOptionW,
        ldap_init, ldap_memfree, ldap_set_option, ldap_sslinit, ldap_err2string, ldap_first_entry,
        ldap_next_entry, ldap_get_dn, ber_free, ldap_first_attribute, ldap_next_attribute,
        ldap_get_values_len, ldap_msgfree, ldap_bind_s, ldap_unbind_s, ldap_search_s,
        ldap_simple_bind_s, ldap_value_free_len, ldap_unbind, ldap_bind, ldap_result,
        ldap_search_st, ldap_start_tls_sA, ldap_get_option, ldap_sasl_bind_sA,
        AcceptSecurityContext, AcquireCredentialsHandleA, ApplyControlToken, CompleteAuthToken,
        DecryptMessage, DeleteSecurityContext, EncryptMessage, FreeContextBuffer,
        FreeCredentialsHandle, GetUserNameExW, InitSecurityInterfaceW, InitializeSecurityContextA,
        LsaConnectUntrusted, LsaDeregisterLogonProcess, LsaFreeReturnBuffer, LsaLogonUser,
        QueryContextAttributesA, QuerySecurityContextToken, SetContextAttributesA, TranslateNameA,
        DwmExtendFrameIntoClientArea, DwmFlush, DwmGetCompositionTimingInfo,
        DwmGetWindowAttribute, DwmInvalidateIconicBitmaps, DwmIsCompositionEnabled,
        DwmSetIconicLivePreviewBitmap, DwmSetIconicThumbnail, DwmSetWindowAttribute,
        GetDpiForMonitor, GetProcessDpiAwareness, GetScaleFactorForMonitor,
        SetProcessDpiAwareness,
        ImmAssociateContext, ImmAssociateContextEx, ImmCreateContext, ImmDestroyContext,
        ImmGetCandidateListCountW, ImmGetCandidateListW, ImmGetCompositionFontW,
        ImmGetCompositionStringA, ImmGetCompositionStringW, ImmGetContext, ImmGetConversionStatus,
        ImmGetDefaultIMEWnd, ImmGetDescriptionW, ImmGetIMEFileNameA, ImmGetIMEFileNameW,
        ImmGetOpenStatus, ImmGetProperty, ImmNotifyIME, ImmReleaseContext, ImmSetCandidateWindow,
        ImmSetCompositionFontW, ImmSetCompositionStringW, ImmSetCompositionWindow,
        ImmSetConversionStatus, ImmSetOpenStatus,
        BeginPanningFeedback, CloseThemeData, EndPanningFeedback, GetThemeColor, IsAppThemed,
        IsThemeActive, OpenThemeData, SetWindowTheme, UpdatePanningFeedback,
        DXCoreCreateAdapterFactory,
        DWriteCreateFactory,
        WTHelperProvDataFromStateData, WinVerifyTrust,
        WTSEnumerateSessionsW, WTSFreeMemory, WTSQuerySessionInformationA,
        WTSQuerySessionInformationW, WTSRegisterSessionNotification,
        WTSUnRegisterSessionNotification,
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsA,
        AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority,
        RpcStringFreeW, UuidFromStringW, UuidToStringW,
        PSCreateMemoryPropertyStore, PropVariantToString, PSStringFromPropertyKey, VariantCompare,
        CommitTransaction, CreateTransaction,
        WICConvertBitmapSource,
        DnsFree, DnsQuery_A, DnsQuery_W, DnsRecordListFree,
        DhcpRequestParams,
        CoInternetParseUrl, CreateUri,
        NetApiBufferFree, NetUserGetInfo,
        CreateStdAccessibleObject, LresultFromObject,
        UiaClientsAreListening, UiaDisconnectAllProviders, UiaGetReservedMixedAttributeValue,
        UiaGetReservedNotSupportedValue, UiaHostProviderFromHwnd, UiaRaiseAutomationEvent,
        UiaRaiseAutomationPropertyChangedEvent, UiaRaiseNotificationEvent,
        UiaRaiseStructureChangedEvent, UiaReturnRawElementProvider,
        NCryptCreatePersistedKey, NCryptDeleteKey, NCryptExportKey, NCryptFinalizeKey,
        NCryptFreeObject, NCryptImportKey, NCryptOpenStorageProvider, NCryptSetProperty,
        NCryptSignHash,
        CredUIPromptForWindowsCredentialsW,
        GetDefaultPrinterW, ClosePrinter, DeviceCapabilitiesW, DocumentPropertiesW, EnumPrintersW,
        OpenPrinterW,
        ChooseColorW, CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, PrintDlgExW,
        InitCommonControlsEx,
        ImageAddCertificate, ImageEnumerateCertificates, ImageRemoveCertificate,
        AlphaBlend, GradientFill, TransparentBlt,
        glBegin, glBindTexture, glBlendFunc, glClear, glColor4fv, glColor4ub, glDeleteTextures,
        glDisable, glDisableClientState, glEnable, glEnd, glGenTextures, glGetIntegerv,
        glGetString, glIsTexture, glLineWidth, glLoadIdentity, glMatrixMode, glOrtho,
        glPixelStorei, glRenderMode, glScissor, glShadeModel, glTexCoord2f, glTexEnvf,
        glTexImage2D, glTexParameterf, glTexParameteri, glTexSubImage2D, glTranslatef, glVertex2f,
        glViewport, wglCreateContext, wglDeleteContext, wglGetCurrentContext, wglGetCurrentDC,
        wglGetProcAddress, wglMakeCurrent, wglShareLists,
        ScriptFreeCache, ScriptItemize, ScriptPlace, ScriptShape,
        MoFreeMediaType, MoInitMediaType,
        DirectSoundCreate, DirectSoundEnumerateA, DirectSoundEnumerateW, DirectSoundCaptureCreate,
        DirectSoundCaptureEnumerateA, DirectSoundCaptureEnumerateW, GetDeviceID,
        DirectSoundFullDuplexCreate, DirectSoundCreate8, DirectSoundCaptureCreate8,
        LoadIconMetric, LoadIconWithScaleDown, SetWindowSubclass, DefSubclassProc,
    }
}

impl ExtendedWin32Api {
    pub fn lookup(dll: &str, name: &str) -> Option<Self> {
        Self::from_id(ffi::wabi_extended(dll.as_bytes(), name.as_bytes()))
    }

    pub fn lookup_ordinal(dll: &str, ordinal: u16) -> Option<Self> {
        Self::from_id(ffi::wabi_ordinal(dll.as_bytes(), ordinal))
    }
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
    use crate::system_abi::SystemWin32Api;

    #[test]
    fn canonical_names_preserve_borrowed_stems_and_resolve_long_contracts() {
        let stem = "Тест.MiXeD.Name.With.Many.Parts";
        let path = alloc::format!(r"dir/sub\{stem}.DrV");
        assert_eq!(canonical_system_dll(&path), stem);
        assert_eq!(canonical_system_dll("dir/X.dll.dll"), "X.dll");
        assert_eq!(canonical_system_dll("dir/"), "");
        assert_eq!(canonical_system_dll("WSOCK32.dll"), "ws2_32");
        assert_eq!(canonical_system_dll("dir/API-MS-WIN-DOWNLEVEL-NORMALIZ-1.dll"), "normaliz");
    }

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
            ExtendedWin32Api::lookup("psapi.dll", "GetModuleInformation"),
            Some(ExtendedWin32Api::K32GetModuleInformation)
        );
        assert_eq!(
            ExtendedWin32Api::lookup("KERNEL32.dll", "K32GetModuleInformation"),
            Some(ExtendedWin32Api::K32GetModuleInformation)
        );
        assert_eq!(
            ExtendedWin32Api::lookup("psapi.dll", "EnumProcessModules"),
            Some(ExtendedWin32Api::K32EnumProcessModules)
        );
        assert_eq!(
            ExtendedWin32Api::lookup("psapi.dll", "GetProcessMemoryInfo"),
            Some(ExtendedWin32Api::K32GetProcessMemoryInfo)
        );
        assert_eq!(
            SystemWin32Api::lookup("psapi.dll", "EnumProcessModulesEx"),
            Some(SystemWin32Api::K32EnumProcessModulesEx)
        );
        assert_eq!(
            ExtendedWin32Api::lookup("USER32.dll", "CopyRect"),
            Some(ExtendedWin32Api::CopyRect)
        );
        assert_eq!(
            ExtendedWin32Api::lookup("ntdll.dll", "NtQuerySystemInformation"),
            Some(ExtendedWin32Api::NtQuerySystemInformation)
        );
        assert_eq!(
            ExtendedWin32Api::lookup("ntdll.dll", "RtlGetNtVersionNumbers"),
            Some(ExtendedWin32Api::RtlGetNtVersionNumbers)
        );
        assert_eq!(
            ExtendedWin32Api::lookup("crypt32.dll", "CryptMsgClose"),
            Some(ExtendedWin32Api::CryptMsgClose)
        );
        assert_eq!(
            ExtendedWin32Api::lookup("shell32.dll", "SHGetSpecialFolderPathA"),
            Some(ExtendedWin32Api::SHGetSpecialFolderPathA)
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
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 1), Some(ExtendedWin32Api::accept));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 2), Some(ExtendedWin32Api::bind));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 3), Some(ExtendedWin32Api::closesocket));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 10), Some(ExtendedWin32Api::ioctlsocket));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 11), Some(ExtendedWin32Api::inet_addr));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 12), Some(ExtendedWin32Api::inet_ntoa));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("wsock32.dll", 10), Some(ExtendedWin32Api::ioctlsocket));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("wsock32.dll", 11), Some(ExtendedWin32Api::inet_addr));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("wsock32.dll", 12), Some(ExtendedWin32Api::inet_ntoa));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 18), Some(ExtendedWin32Api::select));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 23), Some(ExtendedWin32Api::socket));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 111), Some(ExtendedWin32Api::WSAGetLastError));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 115), Some(ExtendedWin32Api::WSAStartup));
        assert_eq!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", 151), Some(ExtendedWin32Api::__WSAFDIsSet));

        // Firefox / SpiderMonkey required NT & Win32 APIs and .drv canonicalization.
        assert_eq!(ExtendedWin32Api::lookup("ntdll.dll", "NtQuerySection"), Some(ExtendedWin32Api::NtQuerySection));
        assert_eq!(ExtendedWin32Api::lookup("kernel32.dll", "GetSystemTimes"), Some(ExtendedWin32Api::GetSystemTimes));
        assert_eq!(
            ExtendedWin32Api::lookup("kernel32.dll", "K32GetMappedFileNameW"),
            Some(ExtendedWin32Api::K32GetMappedFileNameW)
        );
        assert_eq!(
            ExtendedWin32Api::lookup("psapi.dll", "GetMappedFileNameW"),
            Some(ExtendedWin32Api::K32GetMappedFileNameW)
        );
        assert_eq!(canonical_system_dll("winspool.drv"), "winspool");
        assert_eq!(ExtendedWin32Api::lookup("dnsapi.dll", "DnsQuery_A"), Some(ExtendedWin32Api::DnsQuery_A));
        assert_eq!(ExtendedWin32Api::lookup("winspool.drv", "OpenPrinterW"), Some(ExtendedWin32Api::OpenPrinterW));
    }
}

#[test]
fn kernel32_pipe_endpoints_and_unwind_imports() {
    use ExtendedWin32Api::*;
    for (name, api) in [
        ("GetNamedPipeClientProcessId", GetNamedPipeClientProcessId),
        ("GetNamedPipeServerProcessId", GetNamedPipeServerProcessId),
        ("RtlDeleteFunctionTable", RtlDeleteFunctionTable),
    ] {
        assert_eq!(ExtendedWin32Api::lookup("KERNEL32.dll", name), Some(api));
    }
}

#[test]
fn automation_ordinals_match_named_exports_and_remain_library_scoped() {
    for (dll, ordinal, name) in [
        ("oleaut32.dll", 4, "SysAllocStringLen"),
        ("oleaut32.dll", 313, "VarBstrCat"),
        ("OLEAUT32.DLL", 162, "LoadRegTypeLib"),
        ("oleaut32.dll", 411, "SafeArrayCreateVector"),
        ("winspool.drv", 203, "GetDefaultPrinterW"),
        ("shlwapi.dll", 437, "IsOS"),
    ] {
        let api = ExtendedWin32Api::lookup(dll, name).unwrap();
        assert_eq!(ExtendedWin32Api::lookup_ordinal(dll, ordinal), Some(api));
        assert_ne!(ExtendedWin32Api::lookup_ordinal("ws2_32.dll", ordinal), Some(api));
    }
}

#[test]
fn pointer_device_subscription_is_a_user32_export() {
    for name in ["GetPointerDevice", "GetPointerDevices", "GetPointerPenInfo", "GetPointerDeviceRects"] {
        assert!(ExtendedWin32Api::lookup("user32.dll", name).is_some());
        assert_eq!(ExtendedWin32Api::lookup("gdi32.dll", name), None);
    }
    let name = "RegisterPointerDeviceNotifications";
    assert_eq!(ExtendedWin32Api::lookup("USER32.dll", name),
               Some(ExtendedWin32Api::RegisterPointerDeviceNotifications));
    assert_eq!(ExtendedWin32Api::lookup("gdi32.dll", name), None);
}
