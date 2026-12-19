use crate::{
    abi::Win32Api,
    derpl_ffi::{
        abi_dispatch::wabi_lookup,
        pe_loader::{
            WpeFixed,
            safe::{wpe_api, wpe_fixed, wpe_native},
        },
    },
    extended_abi::ExtendedWin32Api,
    system_abi::SystemWin32Api,
};

#[derive(Debug)]
pub enum Api {
    Core(Win32Api),
    Extended(ExtendedWin32Api),
    System(SystemWin32Api),
}

pub fn lookup(dll: &str, name: &str) -> Option<Api> {
    let mut kind = 0;
    let mut identity = [0; 128];
    let (status, len) = wpe_api(dll.as_bytes(), name.as_bytes(), &mut kind, &mut identity);
    if status != 0 || len == 0 {
        return None;
    }
    let api = wabi_lookup(dll.as_bytes(), name.as_bytes());
    match (kind, api.category) {
        (1, 0) => Win32Api::from_id(api.id).map(Api::Core),
        (2, 1) => ExtendedWin32Api::from_id(api.id).map(Api::Extended),
        (3, 2) => SystemWin32Api::from_id(api.id).map(Api::System),
        _ => None,
    }
}

pub fn forwarded_library(dll: &str, name: &str) -> Option<&'static str> {
    let mut bytes = [0; 32];
    let (status, len) = wpe_native(dll.as_bytes(), name.as_bytes(), 1, 0, &mut bytes);
    if status != 0 {
        return None;
    }
    match &bytes[..len] {
        b"kernel32.dll" => Some("kernel32.dll"),
        b"ucrtbase.dll" => Some("ucrtbase.dll"),
        _ => None,
    }
}

#[doc(hidden)]
pub fn native<'a>(dll: &str, name: &str, bytes: &'a mut [u8]) -> &'a str {
    let (status, len) = wpe_native(dll.as_bytes(), name.as_bytes(), 5, 0, bytes);
    if status != 0 {
        return "";
    }
    core::str::from_utf8(&bytes[..len]).unwrap_or_default()
}

#[doc(hidden)]
pub fn fixed(name: &str) -> WpeFixed {
    let mut result = WpeFixed::default();
    assert!(wpe_fixed(name.as_bytes(), &mut result));
    result
}

#[macro_export]
macro_rules! win64_software_graphics_exports {
    ($emit:ident, $dll:expr, $name:expr) => {{
        let library = $dll;
        let mut bytes = [0; 128];
        let symbol = $crate::exports::native(library, $name, &mut bytes);
        $emit!(library, symbol,
            "dxgi" => {
                "win32_no_factory" => win32_no_factory,
                "win32_no_factory2" => win32_no_factory2,
            },
            "d3d11" => {
                "win32_no_device" => win32_no_device,
                "win32_no_swap_chain" => win32_no_swap_chain,
            },
        )
    }};
}

#[macro_export]
macro_rules! win64_gdi_exports {
    ($emit:ident, $dll:expr, $name:expr) => {{
        let library = $dll;
        let mut bytes = [0; 128];
        let symbol = $crate::exports::native(library, $name, &mut bytes);
        $emit!(library, symbol,
            "gdi32" | "gdi32full" => {
                "CreateCompatibleDC" => CreateCompatibleDC,
                "DeleteDC" => DeleteDC,
                "CreateCompatibleBitmap" => CreateCompatibleBitmap,
                "CreateDIBSection" => CreateDIBSection,
                "SelectObject" => SelectObject,
                "DeleteObject" => DeleteObject,
                "GetObjectA" => GetObjectA,
                "GetObjectW" => GetObjectW,
                "GetCurrentObject" => GetCurrentObject,
                "GetObjectType" => GetObjectType,
                "BitBlt" => BitBlt,
                "StretchBlt" => StretchBlt,
                "StretchDIBits" => StretchDIBits,
                "SetDIBitsToDevice" => SetDIBitsToDevice,
                "GetDIBits" => GetDIBits,
                "SetDIBits" => SetDIBits,
                "PatBlt" => PatBlt,
                "CreateSolidBrush" => CreateSolidBrush,
                "CreatePen" => CreatePen,
                "GetStockObject" => GetStockObject,
                "SetPixel" => SetPixel,
                "GetPixel" => GetPixel,
                "SetBkColor" => SetBkColor,
                "SetTextColor" => SetTextColor,
                "SetBkMode" => SetBkMode,
                "GdiFlush" => GdiFlush,
                "GetDeviceCaps" => GetDeviceCaps,
            },
            "user32" => {
                "GetDC" => GetDC,
                "GetDCEx" => GetDCEx,
                "GetWindowDC" => GetWindowDC,
                "ReleaseDC" => ReleaseDC,
                "BeginPaint" => BeginPaint,
                "EndPaint" => EndPaint,
                "FillRect" => FillRect,
                "InvalidateRect" => InvalidateRect,
                "ValidateRect" => ValidateRect,
                "UpdateWindow" => UpdateWindow,
            },
        )
    }};
}

#[macro_export]
macro_rules! win64_audio_exports {
    ($emit:ident, $dll:expr, $name:expr) => {{
        let library = $dll;
        let mut bytes = [0; 128];
        let symbol = $crate::exports::native(library, $name, &mut bytes);
        $emit!(library, symbol,
            "winmm" => {
                "waveOutGetNumDevs" => waveOutGetNumDevs,
                "waveOutGetDevCapsW" => waveOutGetDevCapsW,
                "waveOutGetDevCapsA" => waveOutGetDevCapsA,
                "waveOutOpen" => waveOutOpen,
                "waveOutPrepareHeader" => waveOutPrepareHeader,
                "waveOutUnprepareHeader" => waveOutUnprepareHeader,
                "waveOutWrite" => waveOutWrite,
                "waveOutReset" => waveOutReset,
                "waveOutClose" => waveOutClose,
                "waveOutPause" => waveOutPause,
                "waveOutRestart" => waveOutRestart,
                "waveOutGetPosition" => waveOutGetPosition,
                "waveOutGetVolume" => waveOutGetVolume,
                "waveOutSetVolume" => waveOutSetVolume,
            },
        )
    }};
}

#[macro_export]
macro_rules! win64_winsock_exports {
    ($emit:ident, $dll:expr, $name:expr) => {{
        let library = $dll;
        let mut bytes = [0; 128];
        let symbol = $crate::exports::native(library, $name, &mut bytes);
        $emit!(library, symbol,
            "ws2_32" => {
                "WSAStartup" => WSAStartup,
                "WSACleanup" => WSACleanup,
                "WSAGetLastError" => WSAGetLastError,
                "WSASetLastError" => WSASetLastError,
                "socket" => socket,
                "WSASocketA" => WSASocketA,
                "WSASocketW" => WSASocketW,
                "closesocket" => closesocket,
                "shutdown" => shutdown,
                "connect" => connect,
                "bind" => bind,
                "listen" => listen,
                "accept" => accept,
                "send" => send,
                "recv" => recv,
                "WSASend" => WSASend,
                "WSARecv" => WSARecv,
                "sendto" => sendto,
                "recvfrom" => recvfrom,
                "WSASendTo" => WSASendTo,
                "WSARecvFrom" => WSARecvFrom,
                "WSASendMsg" => WSASendMsg,
                "WSASendDisconnect" => WSASendDisconnect,
                "select" => select,
                "__WSAFDIsSet" => __WSAFDIsSet,
                "WSAPoll" => WSAPoll,
                "getsockopt" => getsockopt,
                "setsockopt" => setsockopt,
                "ioctlsocket" => ioctlsocket,
                "WSAIoctl" => WSAIoctl,
                "getsockname" => getsockname,
                "getpeername" => getpeername,
                "getaddrinfo" => getaddrinfo,
                "freeaddrinfo" => freeaddrinfo,
                "GetAddrInfoW" => GetAddrInfoW,
                "FreeAddrInfoW" => FreeAddrInfoW,
                "getnameinfo" => getnameinfo,
                "GetNameInfoW" => GetNameInfoW,
                "gethostbyname" => gethostbyname,
                "gethostbyaddr" => gethostbyaddr,
                "gethostname" => gethostname,
                "inet_addr" => inet_addr,
                "inet_ntoa" => inet_ntoa,
                "inet_pton" => inet_pton,
                "InetPtonW" => InetPtonW,
                "inet_ntop" => inet_ntop,
                "InetNtopW" => InetNtopW,
                "htons" => htons,
                "htonl" => htonl,
                "ntohs" => ntohs,
                "ntohl" => ntohl,
                "WSAAddressToStringW" => WSAAddressToStringW,
                "WSAStringToAddressW" => WSAStringToAddressW,
                "WSAGetOverlappedResult" => WSAGetOverlappedResult,
                "WSADuplicateSocketW" => WSADuplicateSocketW,
                "WSADuplicateSocketA" => WSADuplicateSocketA,
                "WSACreateEvent" => WSACreateEvent,
                "WSACloseEvent" => WSACloseEvent,
                "WSAResetEvent" => WSAResetEvent,
                "WSASetEvent" => WSASetEvent,
                "WSAWaitForMultipleEvents" => WSAWaitForMultipleEvents,
                "WSAEventSelect" => WSAEventSelect,
                "WSAEnumNetworkEvents" => WSAEnumNetworkEvents,
                "WSAConnect" => WSAConnect,
                "WSAAccept" => WSAAccept,
                "getservbyname" => getservbyname,
                "getservbyport" => getservbyport,
                "WSALookupServiceBeginW" => WSALookupServiceBeginW,
                "WSALookupServiceNextW" => WSALookupServiceNextW,
                "WSALookupServiceEnd" => WSALookupServiceEnd,
                "WSANSPIoctl" => WSANSPIoctl,
            },
            "iphlpapi" => {
                "GetAdaptersInfo" => GetAdaptersInfo,
                "GetNetworkParams" => GetNetworkParams,
                "NotifyAddrChange" => NotifyAddrChange,
                "CancelIPChangeNotify" => CancelIPChangeNotify,
            },
        )
    }};
}

#[macro_export]
macro_rules! win64_extended_exports {
    ($emit:ident, $dll:expr, $name:expr) => {{
        let library = $dll;
        let mut bytes = [0; 128];
        let symbol = $crate::exports::native(library, $name, &mut bytes);
        $emit!(library, symbol,
            "kernel32" => {
                "DelayLoadFailureHook" => DelayLoadFailureHook,
                "ResolveDelayLoadedAPI" => ResolveDelayLoadedAPI,
                "LocalLock" => LocalLock,
                "LocalUnlock" => LocalUnlock,
                "LocalSize" => LocalSize,
                "FindResourceExW" => FindResourceExW,
                "FindNLSString" => FindNLSString,
                "GetCurrentPackageId" => GetCurrentPackageId,
                "AppPolicyGetThreadInitializationType" => AppPolicyGetThreadInitializationType,
                "SetDefaultDllDirectories" => SetDefaultDllDirectories,
                "AddDllDirectory" => AddDllDirectory,
                "RemoveDllDirectory" => RemoveDllDirectory,
                "IsValidLocaleName" => IsValidLocaleName,
                "EnumSystemLocalesEx" => EnumSystemLocalesEx,
            },
            "ole32" => {
                "CoWaitForMultipleHandles" => CoWaitForMultipleHandles,
                "SetRestrictedErrorInfo" => SetRestrictedErrorInfo,
                "RoGetMatchingRestrictedErrorInfo" => RoGetMatchingRestrictedErrorInfo,
            },
            "shcore" => {
                "SHStrDupW" => SHStrDupW,
            },
            "shlwapi" => {
                "PathIsFileSpecW" => PathIsFileSpecW,
            },
            "advapi32" => {
                "IsTextUnicode" => IsTextUnicode,
                "DecryptFileW" => DecryptFileW,
                "DuplicateEncryptionInfoFile" => DuplicateEncryptionInfoFile,
            },
            "comctl32" => {
                "LoadIconMetric" => LoadIconMetric,
                "LoadIconWithScaleDown" => LoadIconWithScaleDown,
                "SetWindowSubclass" => SetWindowSubclass,
                "DefSubclassProc" => DefSubclassProc,
                "CreateStatusWindowW" => CreateStatusWindowW,
                "ImageList_Create" => ImageList_Create,
                "ImageList_Destroy" => ImageList_Destroy,
                "ImageList_Draw" => ImageList_Draw,
                "ImageList_GetIconSize" => ImageList_GetIconSize,
                "ImageList_ReplaceIcon" => ImageList_ReplaceIcon,
                "ImageList_SetBkColor" => ImageList_SetBkColor,
            },
            "gdi32" => {
                "EnumFontsW" => EnumFontsW,
                "GetTextFaceW" => GetTextFaceW,
                "LPtoDP" => LPtoDP,
                "SetAbortProc" => SetAbortProc,
                "SetViewportExtEx" => SetViewportExtEx,
                "SetWindowExtEx" => SetWindowExtEx,
            },
            "user32" => {
                "CheckDlgButton" => CheckDlgButton,
                "CheckRadioButton" => CheckRadioButton,
                "CreateDialogIndirectParamW" => CreateDialogIndirectParamW,
                "DrawFocusRect" => DrawFocusRect,
                "DrawTextExW" => DrawTextExW,
                "GetDlgCtrlID" => GetDlgCtrlID,
                "GetSubMenu" => GetSubMenu,
                "IsDlgButtonChecked" => IsDlgButtonChecked,
                "SetScrollPos" => SetScrollPos,
                "SystemParametersInfoForDpi" => SystemParametersInfoForDpi,
                "LoadMenuW" => LoadMenuW,
            },
            "comdlg32" => {
                "ChooseFontW" => ChooseFontW,
                "FindTextW" => FindTextW,
                "GetFileTitleW" => GetFileTitleW,
                "PageSetupDlgW" => PageSetupDlgW,
                "ReplaceTextW" => ReplaceTextW,
            },
            "propsys" => {
                "PSGetPropertyDescriptionListFromString" => PSGetPropertyDescriptionListFromString,
                "PropVariantToStringVectorAlloc" => PropVariantToStringVectorAlloc,
            },
            "shell32" => {
                "ShellAboutW" => ShellAboutW,
            },
            "urlmon" => {
                "FindMimeFromData" => FindMimeFromData,
            },
            "winspool" => {
                "GetPrinterDriverW" => GetPrinterDriverW,
            },
            "iphlpapi" => {
                "if_nametoindex" => if_nametoindex,
            },
            "secur32" | "security" => {
                "InitSecurityInterfaceW" => InitSecurityInterfaceW,
                "InitSecurityInterfaceA" => InitSecurityInterfaceA,
            },
            "ws2_32" => {
                "WSASetLastError" => WSASetLastError,
                "gethostname" => gethostname,
            },
        )
    }};
}

#[macro_export]
macro_rules! win64_crt_exports {
    ($emit:ident, $dll:expr, $name:expr) => {{
        let library = $dll;
        let mut bytes = [0; 128];
        let symbol = $crate::exports::native(library, $name, &mut bytes);
        $emit!(library, symbol,
            "ucrtbase" => {
                "crt_zero" => crt_zero,
                "crt_abort" => crt_abort,
                "crt_atexit" => crt_atexit,
                "crt_cexit" => crt_cexit,
                "crt_commode" => crt_commode,
                "crt_winmain_args" => crt_winmain_args,
                "crt_vswprintf" => crt_vswprintf,
                "crt_wcsrchr" => crt_wcsrchr,
                "crt_wtol" => crt_wtol,
                "crt_iswdigit" => crt_iswdigit,
                "crt_exception_copy" => crt_exception_copy,
                "crt_continue_search" => crt_continue_search,
                "crt_current_exception" => crt_current_exception,
                "crt_exception_context" => crt_exception_context,
                "msvcrt_c_specific_handler" => msvcrt_c_specific_handler,
                "msvcrt_lc_codepage_func" => msvcrt_lc_codepage_func,
                "msvcrt_dllonexit" => msvcrt_dllonexit,
                "msvcrt_iob_func" => msvcrt_iob_func,
                "MSVCRT_MB_CUR_MAX" => (&MSVCRT_MB_CUR_MAX as *const core::sync::atomic::AtomicI32),
                "msvcrt_amsg_exit" => msvcrt_amsg_exit,
                "msvcrt_getcwd" => msvcrt_getcwd,
                "msvcrt_onexit" => msvcrt_onexit,
                "msvcrt_putenv" => msvcrt_putenv,
                "crt_setjmp" => crt_setjmp,
                "msvcrt_stricmp" => msvcrt_stricmp,
                "msvcrt_ultoa" => msvcrt_ultoa,
                "crt_noop_1" => crt_noop_1,
                "msvcrt_vsnprintf" => msvcrt_vsnprintf,
                "msvcrt_vsnprintf_s" => msvcrt_vsnprintf_s,
                "msvcrt_vsnwprintf" => msvcrt_vsnwprintf,
                "msvcrt_bsearch" => msvcrt_bsearch,
                "crt_exit" => crt_exit,
                "msvcrt_feof" => msvcrt_feof,
                "msvcrt_fprintf" => msvcrt_fprintf,
                "msvcrt_fwprintf" => msvcrt_fwprintf,
                "msvcrt_printf" => msvcrt_printf,
                "msvcrt_signal" => msvcrt_signal,
                "msvcrt_sprintf" => msvcrt_sprintf,
                "msvcrt_strcspn" => msvcrt_strcspn,
                "msvcrt_vfprintf" => msvcrt_vfprintf,
                "msvcrt_vsprintf" => msvcrt_vsprintf,
                "msvcrt_vsprintf_s" => msvcrt_vsprintf_s,
                "msvcrt_wcschr" => msvcrt_wcschr,
            },
        )
    }};
}

#[macro_export]
macro_rules! win64_fixed_exports {
    (@emit $emit:ident, $($name:ident($($arg:ident),*),)*) => {
        $emit! {
            $(({
                let result = $crate::exports::fixed(stringify!($name));
                if result.winsock {
                    WSASetLastError(result.error as i32);
                } else if result.error != 0 {
                    fail(result.error);
                }
                result.value
            }; $name($($arg),*),))*
        }
    };
    ($emit:ident) => {
        $crate::win64_fixed_exports!(@emit $emit,
            SetProcessAffinityMask(_a, _b),
            FreeLibrary(_a),
            IsValidCodePage(_a),
            SetConsoleMode(_a, _b),
            HeapDestroy(_a),
            LoadCursorA(_a, _b),
            LoadCursorW(_a, _b),
            LoadIconA(_a, _b),
            LoadIconW(_a, _b),
            ShowCursor(_a),
            MessageBoxA(_a, _b, _c, _d),
            MessageBoxW(_a, _b, _c, _d),
            GetDC(_a),
            ReleaseDC(_a, _b),
            CreateCompatibleDC(_a),
            DeleteDC(_a),
            GetStockObject(_a),
            RtlDllShutdownInProgress(),
            SetThreadDescription(_a, _b),
            DeviceIoControl(_a, _b, _c, _d, _e, _f, _g, _h),
            SetThreadContext(_a, _b),
            SetupDiEnumDeviceInterfaces(_a, _b, _c, _d, _e),
            SetupDiGetDeviceInterfaceDetailW(_a, _b, _c, _d, _e, _f),
            IsDebuggerPresent(),
            SetUnhandledExceptionFilter(_a),
            UnhandledExceptionFilter(_a),
            TimeBeginPeriod(_a),
            TimeEndPeriod(_a),
            SetConsoleCtrlHandler(_a, _b),
            SetThreadIdealProcessor(_a, _b),
            SetThreadInformation(_a, _b, _c, _d),
            SetThreadSelectedCpuSets(_a, _b, _c),
            SetThreadStackGuarantee(_a),
            TerminateThread(_a, _b),
            IsValidLocale(_a, _b),
            SetupDiDestroyDeviceInfoList(_a),
            VirtualLock(_a, _b),
            VirtualUnlock(_a, _b),
            RtlAddFunctionTable(_a, _b, _c),
            SetSystemTime(_a),
            ReportEventA(_a, _b, _c, _d, _e, _f, _g, _h, _i),
            RegisterEventSourceA(_a, _b),
            SafeArrayAccessData(_array, _data),
            SafeArrayUnaccessData(_array),
            SafeArrayGetLBound(_array, _dim, _out),
            SafeArrayGetUBound(_array, _dim, _out),
            SafeArrayGetVartype(_array, _out),
            SafeArrayPutElement(_array, _indices, _value),
            SafeArrayDestroy(_array),
            SafeArrayCreate(_vt, _dims, _bounds),
            SafeArrayCreateVector(_vt, _lower, _count),
            SafeArrayGetDim(_array),
            SetErrorInfo(_res, _info),
            RoSetErrorReportingFlags(_flags),
            EventEnabled(_reg, _desc),
            EventWriteEx(_reg, _desc, _filter, _flags, _act, _rel, _cnt, _data),
            EventWriteString(_reg, _level, _kw, _str),
            CloseThreadpool(_pool),
            SetThreadpoolThreadMaximum(_pool, _max),
            HidP_MaxDataListLength(_ty, _ppd),
            SendDlgItemMessageW(_dlg, _id, _msg, _w, _l),
            SetDlgItemTextW(_dlg, _id, _text),
            RtlDeleteFunctionTable(_table),
            GlobalUnlock(_a),
            CoInitializeSecurity(_a, _b, _c, _d, _e, _f, _g, _h, _i),
            CoSetProxyBlanket(_a, _b, _c, _d, _e, _f, _g, _h),
            RegisterDragDrop(_a, _b),
            WSACleanup(),
            HidD_FreePreparsedData(_a),
            HidD_GetAttributes(_a, _b),
            HidD_GetFeature(_a, _b, _c),
            HidD_GetManufacturerString(_a, _b, _c),
            HidD_GetPreparsedData(_a, _b),
            HidD_GetProductString(_a, _b, _c),
            HidD_GetSerialNumberString(_a, _b, _c),
            HidD_SetFeature(_a, _b, _c),
            DwmFlush(),
            DwmSetWindowAttribute(_a, _b, _c, _d),
            ImmAssociateContext(_a, _b),
            ImmGetCompositionStringW(_a, _b, _c, _d),
            ImmGetContext(_a),
            CloseThemeData(_a),
            IsAppThemed(),
            IsThemeActive(),
            OpenThemeData(_a, _b),
            SetWindowTheme(_a, _b, _c),
            WTSFreeMemory(_a),
            WinVerifyTrust(_a, _b, _c),
            IcmpCloseHandle(_handle),
            SetThreadpoolThreadMinimum(_pool, _min),
            ImmAssociateContextEx(_a, _b, _c),
            ImmReleaseContext(_a, _b),
            ImmSetCompositionWindow(_a, _b),
            WTSRegisterSessionNotification(_a, _b),
            WTSUnRegisterSessionNotification(_a),
            AvRevertMmThreadCharacteristics(_a),
            AvSetMmThreadPriority(_a, _b),
            DXCoreCreateAdapterFactory(_a, _b),
            WTSEnumerateSessionsW(_a, _b, _c, _d, _e),
            WTSQuerySessionInformationA(_a, _b, _c, _d, _e),
            WTSQuerySessionInformationW(_a, _b, _c, _d, _e),
            RegisterDeviceNotificationW(_a, _b, _c),
            UnregisterDeviceNotification(_a),
            SetupDiEnumDeviceInfo(_a, _b, _c),
            SetupDiGetDeviceRegistryPropertyW(_a, _b, _c, _d, _e, _f, _g),
            Thread32First(_a, _b),
            Thread32Next(_a, _b),
            ShellExecuteA(_a, _b, _c, _d, _e, _f),
            XInputGetBatteryInformation(_a, _b, _c),
            XInputGetCapabilities(_a, _b, _c),
            XInputGetDSoundAudioDeviceGuids(_a, _b, _c),
            XInputGetState(_a, _b),
            XInputSetState(_a, _b),
            XInputGetKeystroke(_a, _b, _c),
            XInputEnable(_a),
            HidP_GetButtonCaps(_a, _b, _c, _d),
            HidP_GetCaps(_a, _b),
            HidP_GetData(_a, _b, _c, _d, _e, _f),
            HidP_GetValueCaps(_a, _b, _c, _d),
            HidP_SetUsageValue(_a, _b, _c, _d, _e, _f, _g, _h),
            HidP_SetUsages(_a, _b, _c, _d, _e, _f, _g, _h),
            EnumDynamicTimeZoneInformation(_index, _info),
            GetDynamicTimeZoneInformationEffectiveYears(_info, _first, _last),
            EnumerateTraceGuidsEx(_class, _in_buf, _in_len, _out_buf, _out_len, _ret_len),
            DialogBoxParamW(_inst, _tmpl, _parent, _proc, _init),
            CallNtPowerInformation(_a, _b, _c, _d, _e),
            accept(_a, _b, _c),
            listen(_a, _b),
            WSAAsyncGetHostByName(_hwnd, _msg, _name, _buf, _buflen),
            gethostbyaddr(_a, _b, _c),
            gethostbyname(_a),
            getprotobyname(_a),
            getprotobynumber(_a),
            WSACancelAsyncRequest(_task),
            CryptDecrypt(_a, _b, _c, _d, _e, _f),
            CryptDestroyKey(_a),
            CryptEncrypt(_a, _b, _c, _d, _e, _f, _g),
            CryptEnumProvidersW(_a, _b, _c, _d, _e, _f),
            CryptExportKey(_a, _b, _c, _d, _e, _f),
            CryptGetProvParam(_a, _b, _c, _d, _e),
            CryptGetUserKey(_a, _b, _c),
            CryptImportKey(_a, _b, _c, _d, _e, _f),
            CryptSetHashParam(_a, _b, _c, _d),
            CryptSignHashW(_a, _b, _c, _d, _e, _f),
            DeregisterEventSource(_a),
            RegisterEventSourceW(_a, _b),
            ReportEventW(_a, _b, _c, _d, _e, _f, _g, _h, _i),
            ImpersonateSelf(_a),
            RevertToSelf(),
            GetFileSecurityW(_a, _b, _c, _d, _e),
            CertCreateCertificateChainEngine(_a, _b),
            CertFindCertificateInStore(_a, _b, _c, _d, _e, _f),
            CertFindExtension(_a, _b, _c),
            CertGetCertificateContextProperty(_a, _b, _c, _d),
            CertGetNameStringA(_a, _b, _c, _d, _e, _f),
            CertGetNameStringW(_a, _b, _c, _d, _e, _f),
            CertCreateSelfSignCertificate(_a, _b, _c, _d, _e, _f, _g, _h),
            CertSetCertificateContextProperty(_a, _b, _c, _d),
            CertStrToNameA(_a, _b, _c, _d, _e, _f, _g),
            CryptBinaryToStringA(_a, _b, _c, _d, _e),
            CryptDecodeObjectEx(_a, _b, _c, _d, _e, _f, _g, _h),
            CryptEncodeObjectEx(_a, _b, _c, _d, _e, _f, _g),
            CryptHashCertificate2(_a, _b, _c, _d, _e, _f, _g),
            CryptQueryObject(_a, _b, _c, _d, _e, _f, _g, _h, _i, _j, _k),
            CryptStringToBinaryA(_a, _b, _c, _d, _e, _f, _g),
            CryptStringToBinaryW(_a, _b, _c, _d, _e, _f, _g),
            PFXImportCertStore(_a, _b, _c),
            MiniDumpWriteDump(_a, _b, _c, _d, _e, _f, _g),
            SymCleanup(_a),
            SymGetLineFromAddr64(_a, _b, _c, _d),
            SymGetSymFromAddr64(_a, _b, _c, _d),
            SymInitialize(_a, _b, _c),
            IcmpSendEcho(_a, _b, _c, _d, _e, _f, _g, _h),
            AllocConsole(),
            Beep(_a, _b),
            ConvertFiberToThread(),
            ConvertThreadToFiber(_a),
            CreateFiber(_a, _b, _c),
            CreateSymbolicLinkW(_a, _b, _c),
            DeleteVolumeMountPointW(_a),
            HeapWalk(_a, _b),
            PeekConsoleInputA(_a, _b, _c, _d),
            ReadConsoleA(_a, _b, _c, _d, _e),
            ReadConsoleInputA(_a, _b, _c, _d),
            ReadConsoleInputW(_a, _b, _c, _d),
            SetConsoleTextAttribute(_a, _b),
            SetConsoleTitleA(_a),
            SetHandleCount(_a),
            SetLocalTime(_a),
            IdnToAscii(_a, _b, _c, _d, _e),
            SetupGetInfDriverStoreLocationW(_a, _b, _c, _d, _e, _f),
            MessageBoxIndirectA(_a),
            BCryptDeriveKey(_a, _b, _c, _d, _e, _f, _g),
            BCryptDestroySecret(_a),
            BCryptExportKey(_a, _b, _c, _d, _e, _f, _g),
            BCryptFinalizeKeyPair(_a, _b),
            BCryptGenerateKeyPair(_a, _b, _c, _d),
            BCryptImportKeyPair(_a, _b, _c, _d, _e, _f, _g),
            BCryptSecretAgreement(_a, _b, _c, _d),
            BCryptSignHash(_a, _b, _c, _d, _e, _f, _g, _h),
            BCryptVerifySignature(_a, _b, _c, _d, _e, _f, _g),
            CM_Get_DevNode_PropertyW(_a, _b, _c, _d, _e, _f),
            CM_Get_Device_ID_ListW(_a, _b, _c, _d),
            CM_Get_Device_ID_List_SizeW(_a, _b, _c),
            CM_Locate_DevNodeW(_a, _b, _c),
            CertFreeCertificateChainEngine(_a),
            DeleteFiber(_a),
            FreeLibraryWhenCallbackReturns(_a, _b),
            RtlCaptureStackBackTrace(_a, _b, _c, _d),
            SwitchToFiber(_a),
            ldap_init(_a, _b),
            ldap_memfree(_a),
            ldap_sslinit(_a, _b, _c),
            ldap_err2string(_a),
            ldap_first_entry(_a, _b),
            ldap_next_entry(_a, _b),
            ldap_get_dn(_a, _b),
            ber_free(_a, _b),
            ldap_first_attribute(_a, _b, _c),
            ldap_next_attribute(_a, _b, _c),
            ldap_get_values_len(_a, _b, _c),
            ldap_msgfree(_a),
            ldap_value_free_len(_a),
            ldap_unbind(_a),
            ldap_bind(_a, _b, _c, _d),
            ldap_result(_a, _b, _c, _d, _e),
            ldap_search_st(_a, _b, _c, _d, _e, _f, _g, _h),
            ldap_start_tls_sA(_a, _b, _c, _d, _e),
            ldap_get_option(_a, _b, _c),
            ldap_sasl_bind_sA(_a, _b, _c, _d, _e, _f, _g),
            CreateFiberEx(_a, _b, _c, _d, _e),
            EnumSystemLocalesA(_a, _b),
            GetNLSVersionEx(_a, _b, _c),
            CallNamedPipeA(_a, _b, _c, _d, _e, _f, _g),
            EnumResourceLanguagesA(_a, _b, _c, _d, _e),
            TranslateNameA(_a, _b, _c, _d, _e),
            DeleteSecurityContext(_a),
            FreeContextBuffer(_a),
            FreeCredentialsHandle(_a),
            EnterSynchronizationBarrier(_a, _b),
            CreateTimerQueueTimer(_a, _b, _c, _d, _e, _f, _g),
            InitializeSynchronizationBarrier(_a, _b, _c),
            CreateTimerQueue(),
            AcceptSecurityContext(_a, _b, _c, _d, _e, _f, _g, _h, _i),
            AcquireCredentialsHandleA(_a, _b, _c, _d, _e, _f, _g, _h, _i),
            ApplyControlToken(_a, _b),
            DecryptMessage(_a, _b, _c, _d),
            EncryptMessage(_a, _b, _c, _d),
            InitializeSecurityContextA(_a, _b, _c, _d, _e, _f, _g, _h, _i, _j, _k, _l),
            QueryContextAttributesA(_a, _b, _c),
            QuerySecurityContextToken(_a, _b),
            SetContextAttributesA(_a, _b, _c, _d),
            IcmpCreateFile(),
            WaitForInputIdle(_a, _b),
            AreFileApisANSI(),
            DisableThreadLibraryCalls(_a),
            GetLogicalDrives(),
            AcceptEx(_a, _b, _c, _d, _e, _f, _g, _h),
            ldap_set_option(_a, _b, _c),
            ldap_bind_s(_a, _b, _c, _d),
            ldap_unbind_s(_a),
            ldap_search_s(_a, _b, _c, _d, _e, _f, _g),
            ldap_simple_bind_s(_a, _b, _c),
        );
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    macro_rules! signatures {
        ($(($result:expr; $name:ident($($arg:ident),*),))*) => {
            #[test]
            fn fixed_signatures_match_catalog() {
                $(
                    let args: &[&str] = &[$(stringify!($arg)),*];
                    assert_eq!(fixed(stringify!($name)).arity, args.len(), "{}", stringify!($name));
                )*
            }
        };
    }
    win64_fixed_exports!(signatures);

    #[test]
    fn aliases_and_forwarding_preserve_case() {
        assert!(matches!(
            lookup("kernel32.dll", "GetTempPath2W"),
            Some(Api::Core(Win32Api::GetTempPathW))
        ));
        assert!(lookup("kernel32.dll", "gettemppath2w").is_none());
        assert_eq!(
            forwarded_library("NTDLL.DLL", "memmove"),
            Some("ucrtbase.dll")
        );
        assert_eq!(native("ws2_32", "InetPtonA", &mut [0; 128]), "inet_pton");
    }
}
